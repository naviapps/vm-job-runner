//! Wire request shared by the Windows local provider and its guest helper.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub action: String,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub environment: BTreeMap<String, Option<String>>,
    pub path: Vec<String>,
    pub timeout: f64,
    pub input: Option<String>,
}
