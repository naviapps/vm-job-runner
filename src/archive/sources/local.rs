//! Prepare offline Git source ZIPs from local repositories.

use super::{
    MAXIMUM_PIN_BYTES, Pin, SourceOrigin, SourceZip, StagedSourceZip, WRITTEN_ARCHIVE_CHANGED,
    fetch_git_pack, pins, reply, require_private_directory,
};
use crate::archive::{
    DIRECTORY_FLAGS, MAXIMUM_BYTES, MAXIMUM_ZIP_ENTRIES, Result, SourceMember, capture_pins,
    open_root, stat_identity,
};
use crate::staging;
use clap::Parser;
use rustix::fs::{AtFlags, Mode, RenameFlags, Stat, fstat, mkdirat, openat, renameat_with, statat};
use rustix::io::Errno;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

struct LocalSourcePlan {
    pins: Vec<Pin>,
    origins: BTreeMap<String, PathBuf>,
    pin_identity: Stat,
}

impl LocalSourcePlan {
    fn read(workspace: &Path, manifest: &str, origins: BTreeMap<String, PathBuf>) -> Result<Self> {
        let mut content = Vec::new();
        let pin_identity =
            capture_pins(workspace, manifest, MAXIMUM_PIN_BYTES as u64, &mut content)?;
        let mut pins = pins::read(&content, None)?;
        pins.sort_unstable_by(|left, right| left.url.cmp(&right.url));
        if pins.iter().map(|pin| &pin.url).ne(origins.keys()) {
            return Err("Local repositories must match the source manifest exactly".into());
        }
        if pins.len() >= MAXIMUM_ZIP_ENTRIES {
            return Err("Source archive has too many entries".into());
        }
        Ok(Self {
            pins,
            origins,
            pin_identity,
        })
    }

    fn write(self, stage: &StagedSourceZip<'_>, limit: u64) -> Result<(Value, Stat, Stat)> {
        let mut archive = SourceZip::create(&stage.directory, stage.name, limit)?;
        archive.append_pins(
            stage,
            self.pins,
            |_| Ok(()),
            || false,
            |stage, pin, _| {
                let origin = &self.origins[&pin.url];
                fetch_git_pack(stage, SourceOrigin::Local(origin), &pin.revision)
            },
            |pin, error| {
                format!(
                    "Cannot export the pinned local commit for {}: {error}",
                    pin.url
                )
            },
        )?;
        let receipt = archive.finish(true)?;
        let staged = stage.capture_written(&receipt, io::sink())?;
        Ok((receipt, staged, self.pin_identity))
    }
}

const OUTPUT_EXISTS: &str = "Source archive output already exists";
const PINS_CHANGED: &str = "Workspace pins changed while preparing offline sources";

fn recheck_pins(workspace: &Path, manifest: &str, before: &Stat) -> Result<()> {
    let directory = open_root(workspace).map_err(|_| PINS_CHANGED)?;
    let member = SourceMember::open(&directory, manifest).map_err(|_| PINS_CHANGED)?;
    if stat_identity(&member.before) != stat_identity(before) {
        return Err(PINS_CHANGED.into());
    }
    Ok(())
}

fn prepare(
    workspace: &Path,
    manifest: &str,
    output: &Path,
    mut origins: BTreeMap<String, PathBuf>,
) -> Result<(PathBuf, Value)> {
    let name = output
        .file_name()
        .ok_or("Expected a source archive filename")?;
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let directory = open_root(&parent)?;
    let original = fstat(&directory)?;
    let recheck_parent = || -> Result<()> {
        let current = fstat(open_root(&parent)?)?;
        if (original.st_dev, original.st_ino) != (current.st_dev, current.st_ino) {
            return Err("Source archive output directory changed during preparation".into());
        }
        Ok(())
    };
    match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Err(OUTPUT_EXISTS.into()),
        Err(Errno::NOENT) => (),
        Err(error) => return Err(error.into()),
    }

    let workspace = workspace.canonicalize()?;
    for origin in origins.values_mut() {
        *origin = origin.canonicalize()?;
    }
    let mut source_ids = HashSet::new();
    for source in std::iter::once(&workspace).chain(origins.values()) {
        let info = source.metadata()?;
        source_ids.insert((info.dev(), info.ino()));
    }
    for ancestor in parent.ancestors() {
        let info = ancestor.metadata()?;
        if source_ids.contains(&(info.dev(), info.ino())) {
            return Err(
                "Source archive output must be outside the workspace and dependencies".into(),
            );
        }
    }
    let plan = LocalSourcePlan::read(&workspace, manifest, origins)?;

    let (_, temporary) = staging::create(&parent, ".local-sources-", name, |leaf| {
        mkdirat(&directory, leaf, Mode::RWXU).map_err(Into::into)
    })?;
    let scratch: &Path = &temporary;
    let scratch_name = scratch
        .file_name()
        .ok_or("Expected a source staging directory")?;
    let staged_directory: File =
        openat(&directory, scratch_name, DIRECTORY_FLAGS, Mode::empty())?.into();
    require_private_directory(&staged_directory)?;
    let stage = StagedSourceZip {
        parent: scratch,
        directory: staged_directory,
        name: OsStr::new("pending"),
    };
    let result = (|| -> Result<_> {
        recheck_parent()?;
        let (receipt, staged, pins) = plan.write(&stage, MAXIMUM_BYTES)?;
        recheck_pins(&workspace, manifest, &pins)?;
        recheck_parent()?;
        stage.recheck_directory()?;
        let current = statat(&stage.directory, stage.name, AtFlags::SYMLINK_NOFOLLOW)?;
        if current.st_mode & 0o077 != 0 || stat_identity(&current) != stat_identity(&staged) {
            return Err(WRITTEN_ARCHIVE_CHANGED.into());
        }
        match renameat_with(
            &stage.directory,
            stage.name,
            &directory,
            name,
            RenameFlags::NOREPLACE,
        ) {
            Ok(()) => Ok((parent.join(name), receipt)),
            Err(Errno::EXIST) => Err(OUTPUT_EXISTS.into()),
            Err(error) => Err(error.into()),
        }
    })();
    let cleanup = recheck_parent()
        .and_then(|()| stage.recheck_directory())
        .and_then(|()| Ok(fs::remove_dir_all(scratch)?));
    result.and_then(|published| cleanup.map(|()| published))
}

#[derive(Parser)]
pub(crate) struct Arguments {
    workspace: PathBuf,
    #[arg(
        long,
        value_name = "RELATIVE_PATH",
        allow_hyphen_values = true,
        overrides_with = "source_manifest"
    )]
    source_manifest: String,
    #[arg(
        long = "repository",
        value_name = "URL=LOCAL_PATH",
        required = true,
        allow_hyphen_values = true
    )]
    repositories: Vec<OsString>,
    #[arg(
        long,
        value_name = "SOURCES_ZIP",
        allow_hyphen_values = true,
        overrides_with = "output"
    )]
    output: PathBuf,
    /// Write a JSON receipt containing the published ZIP path and digests.
    #[arg(long = "receipt")]
    report_receipt: bool,
}

pub(crate) fn command(arguments: Arguments, mut output: impl Write) -> Result<()> {
    let Arguments {
        workspace,
        source_manifest: manifest,
        repositories,
        output: destination,
        report_receipt,
    } = arguments;
    let mut origins = BTreeMap::new();
    for mapping in repositories {
        let error = "Supply each local source once as URL=LOCAL_PATH";
        let mut parts = mapping.as_bytes().splitn(2, |byte| *byte == b'=');
        let url = std::str::from_utf8(parts.next().ok_or(error)?).map_err(|_| error)?;
        let path = parts.next().filter(|path| !path.is_empty()).ok_or(error)?;
        if url.is_empty() || origins.contains_key(url) {
            return Err(error.into());
        }
        origins.insert(url.to_owned(), PathBuf::from(OsStr::from_bytes(path)));
    }
    if report_receipt {
        let parent = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()?;
        if destination.file_name().and_then(OsStr::to_str).is_none() || parent.to_str().is_none() {
            return Err("Source archive receipt requires a UTF-8 output path".into());
        }
    }
    let (published, mut receipt) = prepare(&workspace, &manifest, &destination, origins)?;
    if report_receipt {
        receipt["path"] = published
            .to_str()
            .ok_or("Source archive receipt requires a UTF-8 output path")?
            .into();
        reply(&mut output, receipt)?;
    } else {
        output.write_all(published.as_os_str().as_bytes())?;
        output.write_all(b"\n")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{archive::sources::offline_query, digest::hex_digest};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::io::Read;

    #[test]
    fn json_receipt_reports_the_published_archive_and_exact_manifest() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let repository = root.join("repository");
        let workspace = root.join("workspace");
        fs::create_dir(&repository).unwrap();
        fs::create_dir(&workspace).unwrap();
        let git_root = open_root(&repository).unwrap();
        let git = |arguments| offline_query(&git_root, arguments, None, "Create fixture").unwrap();
        git(&["init", "--template=", "--object-format=sha1"]);
        fs::write(repository.join("fixture.txt"), b"exact source").unwrap();
        git(&["add", "fixture.txt"]);
        git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--no-gpg-sign",
            "-m",
            "Fixture",
        ]);
        let revision = String::from_utf8(git(&["rev-parse", "HEAD"])).unwrap();
        let revision = revision.trim();
        let url = "https://github.com/test/dependency.git";
        let pins = workspace.join("pins.json");
        let destination = root.join("sources.zip");
        let arguments = [
            workspace.into_os_string(),
            "--source-manifest".into(),
            "pins.json".into(),
            "--output".into(),
            destination.clone().into_os_string(),
            "--repository".into(),
            format!("{url}={}", repository.display()).into(),
            "--receipt".into(),
        ];
        fs::write(
            &pins,
            serde_json::to_vec(&json!({(url): "1".repeat(40)})).unwrap(),
        )
        .unwrap();
        let parse = || {
            Arguments::try_parse_from(
                std::iter::once(OsString::from("prepare-local-sources")).chain(arguments.clone()),
            )
            .unwrap()
        };
        let error = command(parse(), io::sink()).unwrap_err();
        assert!(error.to_string().starts_with(&format!(
            "Cannot export the pinned local commit for {url}: "
        )));
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);

        fs::write(pins, serde_json::to_vec(&json!({(url): revision})).unwrap()).unwrap();
        let mut result = Vec::new();
        command(parse(), &mut result).unwrap();
        let receipt: Value = serde_json::from_slice(&result).unwrap();
        assert_eq!(receipt["path"], json!(destination));
        let bytes = fs::read(&destination).unwrap();
        assert_eq!(receipt["bytes"], bytes.len() as u64);
        assert_eq!(receipt["sha256"], hex_digest(&Sha256::digest(&bytes)));
        let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes)).unwrap();
        let mut manifest = Vec::new();
        archive
            .by_name("manifest.json")
            .unwrap()
            .read_to_end(&mut manifest)
            .unwrap();
        assert_eq!(
            receipt["manifestSHA256"],
            hex_digest(&Sha256::digest(&manifest))
        );
        assert_eq!(
            receipt["manifest"],
            serde_json::from_slice::<Value>(&manifest).unwrap()
        );
    }
}
