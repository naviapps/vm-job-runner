use super::{
    Result, WINDOWS_ARTIFACT_CHUNK_BYTES, WINDOWS_ARTIFACT_CHUNKS_PER_REQUEST, hex_digest,
    publish_windows_artifact_batches,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;

struct Publication {
    _root: tempfile::TempDir,
    staging: PathBuf,
    destination: PathBuf,
}

impl Publication {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let path = root.path().canonicalize()?;
        let staging = path.join("staging");
        fs::DirBuilder::new().mode(0o700).create(&staging)?;
        Ok(Self {
            _root: root,
            staging,
            destination: path.join("artifact.zip"),
        })
    }

    fn publish(
        &self,
        expected: &[u8],
        fetch: impl FnMut(u64, u64) -> Result<Vec<u8>>,
        approve: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        publish_windows_artifact_batches(
            &self.staging,
            self.destination.file_name().unwrap(),
            expected.len() as u64,
            &hex_digest(&Sha256::digest(expected)),
            fetch,
            approve,
        )
    }
}

fn encode(data: &[u8]) -> Vec<u8> {
    let mut batch = String::new();
    for chunk in data.chunks(WINDOWS_ARTIFACT_CHUNK_BYTES as usize) {
        STANDARD.encode_string(chunk, &mut batch);
        batch.push('\n');
    }
    batch.into_bytes()
}

#[test]
fn publishes_the_checked_private_file_after_approving_multiple_batches() -> Result<()> {
    let publication = Publication::new()?;
    let chunk_bytes = WINDOWS_ARTIFACT_CHUNK_BYTES as usize;
    let chunks = WINDOWS_ARTIFACT_CHUNKS_PER_REQUEST;
    let batch_bytes = chunk_bytes * chunks as usize;
    let mut data = Vec::new();
    for index in 0..chunks {
        data.resize(data.len() + chunk_bytes, index as u8);
    }
    data.extend_from_slice(b"final chunk");

    let mut batches = [
        ((0, chunks), &data[..batch_bytes]),
        ((batch_bytes as u64, 1), &data[batch_bytes..]),
    ]
    .into_iter();
    let mut staged_identity = None;
    publication.publish(
        &data,
        |offset, count| {
            let (request, batch) = batches.next().expect("one request for each batch");
            assert_eq!((offset, count), request);
            assert!(!publication.destination.exists());
            Ok(encode(batch))
        },
        || {
            assert!(!publication.destination.exists());
            let pending = publication.staging.join("pending");
            assert_eq!(fs::read(&pending)?, data);
            let staged = fs::metadata(pending)?;
            assert_eq!(staged.mode() & 0o7777, 0o600);
            staged_identity = Some((staged.dev(), staged.ino()));
            Ok(())
        },
    )?;
    assert!(batches.next().is_none());
    let published = fs::metadata(&publication.destination)?;
    assert_eq!(staged_identity, Some((published.dev(), published.ino())));
    assert_eq!(published.mode() & 0o7777, 0o600);
    assert_eq!(fs::read(&publication.destination)?, data);
    Ok(())
}

#[test]
fn rejects_malformed_batches_before_approval() -> Result<()> {
    for (batch, diagnostic) in [
        (b"YQ==".as_slice(), "truncated or malformed"),
        (b"*Q==\n", "invalid Base64"),
        (b"YWJj\n", "truncated or malformed"),
        (b"YQ==\n\n", "encoded batch size limit"),
        (b"", "truncated or malformed"),
    ] {
        let publication = Publication::new()?;
        let result = publication.publish(
            b"a",
            |_, _| Ok(batch.to_vec()),
            || panic!("malformed batches must fail before approval"),
        );
        assert!(result.unwrap_err().to_string().contains(diagnostic));
        assert!(!publication.destination.exists());
    }
    Ok(())
}

#[test]
fn rejects_a_malformed_later_chunk_before_approval() -> Result<()> {
    let publication = Publication::new()?;
    let data = vec![b'a'; WINDOWS_ARTIFACT_CHUNK_BYTES as usize + 1];
    let mut batch = encode(&data);
    *batch.last_mut().unwrap() = b'\r';
    let result = publication.publish(
        &data,
        |_, _| Ok(batch.clone()),
        || panic!("every chunk must be valid before approval"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("truncated or malformed")
    );
    assert!(!publication.destination.exists());
    Ok(())
}

#[test]
fn rejects_a_checksum_mismatch_before_approval() -> Result<()> {
    let publication = Publication::new()?;
    let result = publication.publish(
        b"b",
        |_, _| Ok(b"YQ==\n".to_vec()),
        || panic!("a checksum mismatch must fail before approval"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("size or checksum differs")
    );
    assert!(!publication.destination.exists());
    Ok(())
}

#[test]
fn rejects_a_staging_directory_with_nonprivate_permissions() -> Result<()> {
    let publication = Publication::new()?;
    fs::set_permissions(&publication.staging, fs::Permissions::from_mode(0o755))?;
    let result = publication.publish(
        b"a",
        |_, _| panic!("a private staging directory is required before transfer"),
        || panic!("a private staging directory is required before approval"),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("private artifact staging directory")
    );
    assert!(!publication.destination.exists());
    Ok(())
}

#[test]
fn rejects_a_staged_file_replaced_during_approval() -> Result<()> {
    let publication = Publication::new()?;
    let result = publication.publish(
        b"a",
        |_, _| Ok(b"YQ==\n".to_vec()),
        || {
            let pending = publication.staging.join("pending");
            let original = publication.staging.join("original");
            fs::rename(&pending, &original)?;
            fs::copy(original, pending)?;
            Ok(())
        },
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("changed before publication")
    );
    assert!(!publication.destination.exists());
    Ok(())
}

#[test]
fn preserves_an_artifact_created_before_the_final_rename() -> Result<()> {
    let publication = Publication::new()?;
    let result = publication.publish(
        b"a",
        |_, _| Ok(b"YQ==\n".to_vec()),
        || {
            fs::write(&publication.destination, b"retained")?;
            Ok(())
        },
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Refusing to replace an existing artifact")
    );
    assert_eq!(fs::read(&publication.destination)?, b"retained");
    Ok(())
}
