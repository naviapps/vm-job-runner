//! Acquire durable host leases and checkpoint the controller's private receipts.

use crate::{Check, archive::open_directory, staging};
use rustix::fs::{
    AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat, fchmod, flock, fstat,
    openat, renameat, renameat_with, statat, unlinkat,
};
use rustix::io::Errno;
use rustix::process::getuid;
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{DirBuilder, File};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

const ACTIVE: &str = "active-lease.json";
const TERMINAL: &str = "lease.json";
const BUSY: &str = "Another controller or local execution owns this host: ";

fn same_directory(initial: &Stat, path: &Path) -> Check<()> {
    let current = fstat(open_directory(path)?)?;
    if (initial.st_dev, initial.st_ino, initial.st_uid)
        != (current.st_dev, current.st_ino, current.st_uid)
    {
        return Err("State directory changed before publication".into());
    }
    Ok(())
}

pub(crate) fn acquire(directory: &Path, name: &OsStr) -> Check<File> {
    let invalid = "State directory must be owned by the controller user";
    if !matches!(name.to_str(), Some("controller.lock" | "daemon.lock")) {
        return Err("Invalid host execution lease name".into());
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let state = open_directory(directory).map_err(|_| invalid)?;
    let initial = fstat(&state)?;
    if initial.st_uid != getuid().as_raw() {
        return Err(invalid.into());
    }
    fchmod(&state, Mode::from_raw_mode(0o700))?;
    let lock = File::from(openat(
        &state,
        name,
        OFlags::WRONLY
            | OFlags::APPEND
            | OFlags::CREATE
            | OFlags::NOFOLLOW
            | OFlags::CLOEXEC
            | OFlags::NONBLOCK,
        Mode::from_raw_mode(0o600),
    )?);
    let opened = fstat(&lock)?;
    if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile
        || opened.st_uid != getuid().as_raw()
        || opened.st_nlink != 1
    {
        return Err("Unsafe host execution lease file".into());
    }
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(Errno::WOULDBLOCK) => return Err(format!("{BUSY}{}", name.to_string_lossy()).into()),
        Err(error) => return Err(error.into()),
    }
    same_directory(&initial, directory)?;
    let named = statat(&state, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(named.st_mode) != FileType::RegularFile
        || (named.st_dev, named.st_ino) != (opened.st_dev, opened.st_ino)
    {
        return Err("Host execution lease file changed while acquiring it".into());
    }
    Ok(lock)
}

fn directory_and_name(path: &Path) -> Check<(&Path, &OsStr)> {
    let parent = path.parent().ok_or("Missing state document parent")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let name = path.file_name().ok_or("Missing state document filename")?;
    Ok((parent, name))
}

pub(crate) fn write_receipt(
    path: &Path,
    receipt: &Value,
    sync: impl FnOnce(&File) -> io::Result<()>,
) -> Check<()> {
    let (parent, name) = directory_and_name(path)?;
    let directory = open_directory(parent)?;
    let initial = fstat(&directory)?;
    let (mut staged, staged_path) = staging::create(parent, ".vm-runner-receipt-", name, |leaf| {
        Ok(File::from(openat(
            &directory,
            leaf,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?))
    })?;
    let staged_name = staged_path.file_name().expect("temporary receipt filename");
    let published = (|| {
        {
            let mut output = BufWriter::new(&mut staged);
            serde_json::to_writer_pretty(&mut output, receipt)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
        staged.sync_all()?;
        same_directory(&initial, parent)?;
        renameat(&directory, staged_name, &directory, name)?;
        Ok(())
    })();
    if let Err(error) = published {
        unlinkat(&directory, staged_name, AtFlags::empty())?;
        return Err(error);
    }
    sync(&directory)?;
    Ok(())
}

pub(crate) fn finish_local(path: &Path) -> Check<()> {
    let (parent, name) = directory_and_name(path)?;
    if name != ACTIVE {
        return Err("Expected an active local job receipt".into());
    }
    let directory = open_directory(parent)?;
    let initial = fstat(&directory)?;
    same_directory(&initial, parent)?;
    if let Err(error) = renameat_with(
        &directory,
        name,
        &directory,
        TERMINAL,
        RenameFlags::NOREPLACE,
    ) {
        if error == Errno::EXIST {
            return Err("Local job already has a terminal receipt".into());
        }
        return Err(error.into());
    }
    directory.sync_all()?;
    Ok(())
}

pub(crate) fn sync_parents(path: &Path) -> Check<()> {
    for parent in path.ancestors().skip(1) {
        File::open(if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        })?
        .sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn checkpoint_replace_failure_preserves_existing_name_and_removes_staged_file() {
        let state = tempfile::tempdir().unwrap();
        let receipt = state.path().join("receipt.json");
        fs::create_dir(&receipt).unwrap();
        fs::write(receipt.join("prior"), b"existing").unwrap();
        assert!(write_receipt(&receipt, &json!({"new": true}), File::sync_all).is_err());
        assert_eq!(fs::read(receipt.join("prior")).unwrap(), b"existing");
        assert_eq!(fs::read_dir(state.path()).unwrap().count(), 1);
    }

    #[test]
    fn directory_sync_failure_keeps_the_published_checkpoint() {
        let state = tempfile::tempdir().unwrap();
        let receipt = state.path().join("receipt.json");
        fs::write(&receipt, b"old").unwrap();
        let error = write_receipt(&receipt, &json!({"new": true}), |_| {
            Err(io::Error::other("sync blocked"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "sync blocked");
        assert_eq!(fs::read(&receipt).unwrap(), b"{\n  \"new\": true\n}\n");
        assert_eq!(fs::read_dir(state.path()).unwrap().count(), 1);
    }

    #[test]
    fn active_receipt_finalization_never_overwrites_existing_terminal_file() {
        let state = tempfile::tempdir().unwrap();
        let active = state.path().join(ACTIVE);
        let terminal = state.path().join(TERMINAL);
        fs::write(&active, b"active").unwrap();
        fs::write(&terminal, b"existing").unwrap();
        assert!(finish_local(&active).is_err());
        assert_eq!(fs::read(&active).unwrap(), b"active");
        assert_eq!(fs::read(&terminal).unwrap(), b"existing");
        fs::remove_file(&terminal).unwrap();
        finish_local(&active).unwrap();
        assert!(!active.exists());
        assert_eq!(fs::read(&terminal).unwrap(), b"active");
    }
}
