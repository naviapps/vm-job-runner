//! Wire contract for the Windows source upload helper.

use crate::archive_policy::WINDOWS_SOURCE_CHUNK_BYTES;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) const ENCODED_CHUNK_BYTES: u64 = WINDOWS_SOURCE_CHUNK_BYTES.div_ceil(3) * 4;
// Permit two long Windows paths even when every UTF-16 code unit is escaped in JSON.
pub(crate) const MAXIMUM_FRAME_BYTES: u64 = ENCODED_CHUNK_BYTES + 512 * 1024;
pub(crate) const NOT_STARTED: u8 = 75;
pub(crate) const INCOMPLETE: u8 = 76;

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Request<'a> {
    Chunk {
        work: PathBuf,
        lease: String,
        offset: u64,
        sha256: String,
        data: &'a str,
    },
    Extract(Extraction),
    Extracted(Extraction),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Extraction {
    pub work: PathBuf,
    pub workspace: PathBuf,
    pub lease: String,
    pub bytes: u64,
    pub sha256: String,
}
