//! Reserve temporary names for descriptor-relative publication.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use tempfile::{Builder, TempPath};

pub(crate) fn create<T>(
    parent: &Path,
    prefix: &str,
    destination: &OsStr,
    mut create_at: impl FnMut(&OsStr) -> io::Result<T>,
) -> io::Result<(T, TempPath)> {
    let staged = Builder::new()
        .prefix(prefix)
        // The caller owns cleanup relative to the directory used for creation.
        .disable_cleanup(true)
        .make_in(parent, |path| {
            let name = path.file_name().expect("temporary entry name");
            if name == destination {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            create_at(name)
        })?;
    Ok(staged.into_parts())
}
