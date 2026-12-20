//! Validate Windows guest observations without issuing VM or guest commands.

use crate::Check;
use crate::windows_runner_status::{
    OWNER_FIELDS, PHASE, PROCESS_FIELDS, RETURN_CODE, RunnerPhase, status_fields,
};
use serde::Deserialize;
use serde_json::{Map, Value};

impl RunnerPhase {
    pub(crate) fn from_status(state: &Value) -> Option<Self> {
        let phase = &state[PHASE];
        if !phase.is_string() {
            return None;
        }
        Self::deserialize(phase).ok()
    }
}

pub(crate) fn runner_state(
    owner: &Value,
    state: &Value,
    previous: &Value,
    identities: &Map<String, Value>,
) -> Check<(RunnerPhase, Map<String, Value>)> {
    let fields = status_fields(state).ok_or("Invalid Windows runner state")?;
    if OWNER_FIELDS
        .iter()
        .any(|key| owner.get(key).is_none() || state.get(key) != owner.get(key))
    {
        return Err("Windows runner state ownership changed".into());
    }
    let phase = RunnerPhase::from_status(state).ok_or("Unknown Windows runner state")?;
    if phase != RunnerPhase::Exited && fields.contains_key(RETURN_CODE) {
        return Err("Unexpected Windows runner exit code".into());
    }
    if phase == RunnerPhase::Absent && PROCESS_FIELDS.iter().any(|key| fields.contains_key(*key)) {
        return Err("Absent Windows runner has process identities".into());
    }
    if !previous.is_null() {
        let previous_phase =
            RunnerPhase::from_status(previous).ok_or("Invalid previous Windows runner state")?;
        if matches!(
            previous_phase,
            RunnerPhase::Exited | RunnerPhase::Failed | RunnerPhase::Lost
        ) && previous != state
        {
            return Err("Windows runner terminal state changed".into());
        }
        if (previous_phase != RunnerPhase::Absent && phase == RunnerPhase::Absent)
            || (previous_phase == RunnerPhase::Running && phase == RunnerPhase::Starting)
        {
            return Err("Windows runner state regressed".into());
        }
    }

    let mut identities = identities.clone();
    for key in PROCESS_FIELDS {
        let identity = &state[key];
        if identity.is_null() {
            continue;
        }
        if !identity.as_object().is_some_and(|fields| fields.len() == 2)
            || !["pid", "created"]
                .iter()
                .all(|key| identity[*key].as_u64().is_some_and(|value| value > 0))
        {
            return Err("Invalid Windows runner process identity".into());
        }
        if identities
            .get(key)
            .is_some_and(|previous| previous != identity)
        {
            return Err("Windows runner process ownership changed".into());
        }
        identities.insert(key.to_owned(), identity.clone());
    }
    if matches!(phase, RunnerPhase::Running | RunnerPhase::Exited)
        && PROCESS_FIELDS.iter().any(|key| state[*key].is_null())
    {
        return Err("Windows runner process identities missing".into());
    }
    if phase == RunnerPhase::Exited && state[RETURN_CODE].as_i64().is_none() {
        return Err("Windows runner exit code missing".into());
    }
    Ok((phase, identities))
}

pub(crate) fn sharing_policy(details: &Value) -> Check<()> {
    let hardware = details["Hardware"].as_object();
    let audio_enabled = match hardware {
        None => true,
        Some(hardware) => match hardware.get("sound0") {
            None => false,
            Some(sound) => {
                sound.as_object().is_none()
                    || sound
                        .get("enabled")
                        .is_some_and(|enabled| !disabled(enabled))
            }
        },
    };
    if [
        "Host Shared Folders",
        "Guest Shared Folders",
        "Shared Profile",
        "SmartMount",
    ]
    .iter()
    .any(|section| !disabled(&details[*section]["enabled"]))
        || [
            ("Miscellaneous Sharing", "Shared clipboard mode"),
            ("Miscellaneous Sharing", "Shared cloud"),
            ("Shared Applications", "Host-to-guest apps sharing"),
            ("Shared Applications", "Guest-to-host apps sharing"),
            ("USB and Bluetooth", "Automatic sharing cameras"),
            ("USB and Bluetooth", "Automatic sharing bluetooth"),
            ("USB and Bluetooth", "Automatic sharing smart cards"),
            ("USB and Bluetooth", "Automatic sharing gamepads"),
            ("Advanced", "Share host location"),
            ("Advanced", "Public SSH keys synchronization"),
        ]
        .iter()
        .any(|(section, field)| details[*section][*field] != "off")
        || audio_enabled
    {
        return Err("CI guest sharing policy changed".into());
    }
    if details["Security"]["TPM enabled"] != "yes" || details["EFI Secure boot"] != "on" {
        return Err("Windows CI TPM/Secure Boot policy changed".into());
    }
    Ok(())
}

fn disabled(value: &Value) -> bool {
    value == false || value.as_u64() == Some(0)
}

pub(crate) fn guest_mismatch(value: &Value) -> Option<&'static str> {
    let guest = &value["guest"];
    if guest["architecture"] != "Arm64" {
        Some("architecture")
    } else if !guest["session"].as_u64().is_some_and(|session| session > 0) {
        Some("session")
    } else if guest["activated"] != true {
        Some("activated")
    } else if guest["build"].as_str().is_none() || guest["build"] != value["build"] {
        Some("build")
    } else if guest["workEntries"].as_u64() != Some(0) {
        Some("workEntries")
    } else if guest["workspaceEntries"].as_u64() != Some(0) {
        Some("workspaceEntries")
    } else {
        None
    }
}

pub(crate) fn baseline_snapshot(value: &Value) -> Check<Value> {
    let invalid = "Windows baseline must be an existing powered-off snapshot";
    let baseline = value["baseline"].as_str().ok_or(invalid)?;
    let snapshot = &value["snapshots"][baseline];
    if snapshot["state"] != "poweroff" {
        return Err(invalid.into());
    }
    Ok(snapshot.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_phase_uses_the_v1_string_vocabulary() -> Check<()> {
        for (phase, wire) in [
            (RunnerPhase::Absent, "absent"),
            (RunnerPhase::Starting, "starting"),
            (RunnerPhase::Running, "running"),
            (RunnerPhase::Exited, "exited"),
            (RunnerPhase::Failed, "failed"),
            (RunnerPhase::Lost, "lost"),
        ] {
            assert_eq!(serde_json::to_value(phase)?, json!(wire));
            assert_eq!(
                RunnerPhase::from_status(&json!({"phase": wire})),
                Some(phase)
            );
        }

        let owner = json!({"nonce": "claim", "sourceSHA256": "a".repeat(64)});
        let mut status = owner.clone();
        status["phase"] = json!({"lost": null});
        let error = runner_state(&owner, &status, &Value::Null, &Map::new()).unwrap_err();
        assert_eq!(error.to_string(), "Unknown Windows runner state");
        Ok(())
    }

    #[test]
    fn terminal_status_requires_raw_record_equality() -> Check<()> {
        let owner = json!({"nonce": "claim", "sourceSHA256": "a".repeat(64)});
        let mut status = owner.clone();
        status["phase"] = json!("lost");
        let (phase, identities) = runner_state(&owner, &status, &Value::Null, &Map::new())?;
        assert_eq!(phase, RunnerPhase::Lost);

        let (phase, _) = runner_state(&owner, &status, &status, &identities)?;
        assert_eq!(phase, RunnerPhase::Lost);

        let mut changed = status.clone();
        changed["supervisor"] = Value::Null;
        let error = runner_state(&owner, &changed, &status, &identities).unwrap_err();
        assert_eq!(error.to_string(), "Windows runner terminal state changed");
        Ok(())
    }
}
