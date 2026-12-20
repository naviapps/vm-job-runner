//! Publish complete files without overwriting an existing name.

use super::{Result, new_private_file, open_root};
use crate::staging;
use rustix::fs::{AtFlags, Mode, RenameFlags, fchmod, fstat, renameat_with, unlinkat};
use rustix::process::geteuid;
use std::ffi::OsStr;
use std::fs::File;
use std::path::Path;

pub(super) fn publish<T>(
    parent: &Path,
    name: &OsStr,
    mode: Mode,
    label: &str,
    write: impl FnOnce(&mut File) -> Result<T>,
) -> Result<(T, File)> {
    let directory = open_root(parent)?;
    let original = fstat(&directory)?;
    if original.st_uid != geteuid().as_raw() || original.st_mode & 0o077 != 0 {
        return Err(format!(
            "Expected a private {label} output directory owned by the current user"
        )
        .into());
    }

    let (mut staged, staged_path) = staging::create(parent, ".vm-runner-output-", name, |leaf| {
        new_private_file(&directory, leaf)
    })?;
    let staged_name = staged_path.file_name().expect("temporary filename");
    let result = (|| {
        let value = write(&mut staged)?;
        fchmod(&staged, mode)?;
        let current = fstat(open_root(parent)?)?;
        if (
            current.st_dev,
            current.st_ino,
            current.st_uid,
            current.st_mode,
        ) != (
            original.st_dev,
            original.st_ino,
            original.st_uid,
            original.st_mode,
        ) {
            return Err(format!("Output directory changed before {label} publication").into());
        }
        renameat_with(
            &directory,
            staged_name,
            &directory,
            name,
            RenameFlags::NOREPLACE,
        )?;
        Ok((value, staged))
    })();
    if result.is_err() {
        unlinkat(&directory, staged_name, AtFlags::empty())?;
    }
    result
}
