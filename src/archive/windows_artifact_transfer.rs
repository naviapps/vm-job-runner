//! Receive Windows guest artifact batches and publish the verified archive on the host.

use super::{
    DIRECTORY_FLAGS, Result, new_private_file, open_root, stat_identity, writer::ArchiveStream,
};
use crate::archive_writer::{WINDOWS_ARTIFACT_CHUNK_BYTES, WINDOWS_ARTIFACT_CHUNKS_PER_REQUEST};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustix::fs::{AtFlags, Mode, RenameFlags, fchmod, fstat, openat, renameat_with, statat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::File;
use std::io::Write;
use std::path::Path;

#[cfg(test)]
mod tests;

pub(crate) fn publish(
    staging: &Path,
    name: &OsStr,
    size: u64,
    expected: &str,
    fetch: impl FnMut(u64, u64) -> Result<Vec<u8>>,
    approve: impl FnOnce() -> Result<()>,
) -> Result<()> {
    const CHANGED: &str = "Guest artifact changed before publication";
    const PENDING: &str = "pending";
    if Path::new(name).file_name() != Some(name) {
        return Err("Expected an artifact destination filename".into());
    }
    let parent = staging.parent().ok_or(CHANGED)?;
    let stage_name = staging.file_name().ok_or(CHANGED)?;
    let destination = open_root(parent)?;
    let original = fstat(&destination)?;
    let stage = File::from(openat(
        &destination,
        stage_name,
        DIRECTORY_FLAGS,
        Mode::empty(),
    )?);
    let stage_info = fstat(&stage)?;
    if stage_info.st_uid != rustix::process::geteuid().as_raw() || stage_info.st_mode & 0o077 != 0 {
        return Err("Expected a private artifact staging directory".into());
    }
    let mut file = new_private_file(&stage, PENDING)?;
    receive(&mut file, size, expected, fetch)?;
    fchmod(&file, Mode::RUSR | Mode::WUSR)?;
    file.sync_all()?;
    let before = fstat(&file)?;
    if before.st_uid != stage_info.st_uid
        || before.st_nlink != 1
        || before.st_mode & 0o7777 != 0o600
        || u64::try_from(before.st_size)? != size
    {
        return Err(CHANGED.into());
    }
    let staged = fstat(&stage)?;

    // The controller checks its deadline before the final identity checks and rename.
    approve()?;
    let current = fstat(open_root(parent)?)?;
    if (original.st_dev, original.st_ino) != (current.st_dev, current.st_ino)
        || (staged.st_uid, staged.st_mode) != (stage_info.st_uid, stage_info.st_mode)
        || stat_identity(&statat(
            &destination,
            stage_name,
            AtFlags::SYMLINK_NOFOLLOW,
        )?) != stat_identity(&staged)
        || stat_identity(&statat(&stage, PENDING, AtFlags::SYMLINK_NOFOLLOW)?)
            != stat_identity(&before)
    {
        return Err(CHANGED.into());
    }
    match renameat_with(&stage, PENDING, &destination, name, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST) => Err("Refusing to replace an existing artifact".into()),
        Err(error) => Err(error.into()),
    }
}

fn artifact_line_size(bytes: usize) -> usize {
    bytes.div_ceil(3) * 4 + 1
}

fn receive(
    file: &mut File,
    size: u64,
    expected: &str,
    mut fetch: impl FnMut(u64, u64) -> Result<Vec<u8>>,
) -> Result<()> {
    const MALFORMED: &str = "Guest artifact transfer truncated or malformed";
    const MISMATCH: &str = "Guest artifact size or checksum differs";
    let chunk_bytes = WINDOWS_ARTIFACT_CHUNK_BYTES as usize;
    let batch_bytes = WINDOWS_ARTIFACT_CHUNK_BYTES * WINDOWS_ARTIFACT_CHUNKS_PER_REQUEST;
    let decode_bytes = size.min(WINDOWS_ARTIFACT_CHUNK_BYTES) as usize;
    let mut decoded = vec![0; decode_bytes.div_ceil(3) * 3];
    let mut output = ArchiveStream::new(file, size, MISMATCH);
    while output.position() < size {
        let offset = output.position();
        let bytes = (size - offset).min(batch_bytes) as usize;
        let chunks = (0..bytes)
            .step_by(chunk_bytes)
            .map(|offset| (bytes - offset).min(chunk_bytes));
        let encoded = fetch(offset, chunks.len() as u64)?;
        let encoded_size = chunks.clone().map(artifact_line_size).sum::<usize>();
        if encoded.len() > encoded_size {
            return Err("Guest artifact exceeds encoded batch size limit".into());
        }
        if encoded.len() < encoded_size {
            return Err(MALFORMED.into());
        }
        for (line, count) in encoded.chunks(artifact_line_size(chunk_bytes)).zip(chunks) {
            let Some((b'\n', line)) = line.split_last() else {
                return Err(MALFORMED.into());
            };
            let length = STANDARD
                .decode_slice(line, &mut decoded)
                .map_err(|_| "Guest artifact contains invalid Base64")?;
            if length != count {
                return Err(MALFORMED.into());
            }
            output.write_all(&decoded[..length])?;
        }
    }
    let (bytes, digest) = output.finish()?;
    if bytes != size || digest != expected {
        return Err(MISMATCH.into());
    }
    Ok(())
}
