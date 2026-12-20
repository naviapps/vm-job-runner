//! Wire vocabulary for hosted Windows runner status v1.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub(crate) const OWNER_FIELDS: [&str; 2] = ["nonce", "sourceSHA256"];
pub(crate) const PROCESS_FIELDS: [&str; 2] = ["supervisor", "runner"];
pub(crate) const PHASE: &str = "phase";
pub(crate) const RETURN_CODE: &str = "returncode";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RunnerPhase {
    Absent,
    Starting,
    Running,
    Exited,
    Failed,
    Lost,
}

pub(crate) fn status_fields(state: &Value) -> Option<&Map<String, Value>> {
    state.as_object().filter(|fields| {
        fields.keys().all(|key| {
            let key = key.as_str();
            OWNER_FIELDS.contains(&key)
                || PROCESS_FIELDS.contains(&key)
                || matches!(key, PHASE | RETURN_CODE)
        })
    })
}
