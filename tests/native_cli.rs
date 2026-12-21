#![cfg(unix)]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const RUNNER: &str = env!("CARGO_BIN_EXE_vm-job-runner");
const RECEIPT: &str = env!("CARGO_BIN_EXE_vm-job-runner-receipt");

fn runner(root: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(RUNNER);
    command
        .args(arguments)
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", root.join("missing-host-tools"));
    command
}

fn run(root: &Path, arguments: &[&str]) -> Output {
    runner(root, arguments).output().unwrap()
}

#[test]
fn native_example_and_config_only_preflight_require_no_runtime_or_host_state() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let example = run(path, &["config-example"]);
    assert!(example.status.success(), "{:?}", example.stderr);
    assert_eq!(example.stdout, include_bytes!("../config.example.toml"));
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);

    let mut check = runner(
        path,
        &["--config", "/dev/stdin", "preflight", "--config-only"],
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    check
        .stdin
        .take()
        .unwrap()
        .write_all(&example.stdout)
        .unwrap();
    let result = check.wait_with_output().unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap(),
        json!({
            "repositories": ["example/desktop-app"],
            "profiles": ["macos-26", "macos-27", "windows-11"]
        })
    );
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);

    let config = path.join("local.toml");
    fs::write(&config, "[host]\nstate = \"relative\"\n[profiles]\n").unwrap();
    let arguments = [
        "--config",
        config.to_str().unwrap(),
        "preflight",
        "--config-only",
    ];
    let rejected = run(path, &arguments);
    assert_eq!(rejected.status.code(), Some(2));
    assert!(rejected.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("host.state must be an absolute path")
    );
    assert_eq!(fs::read_dir(path).unwrap().count(), 1);
}

#[test]
fn native_launch_agent_uses_its_executable_and_explicit_environment() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("local.toml");
    fs::write(&config, "[host]\nstate = \"~/state\"\ntart_home = \"${TART_HOME}\"\nlaunch_agent_label = \"com.fixture.runner\"\n[profiles]\n").unwrap();
    let tart_home = root.path().join("external tart");
    let result = Command::new(RUNNER)
        .args(["--config", config.to_str().unwrap(), "launch-agent"])
        .env_clear()
        .env("HOME", root.path())
        .env("TART_HOME", &tart_home)
        .env("GH_TOKEN", "management-secret")
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    assert!(!String::from_utf8_lossy(&result.stdout).contains("management-secret"));
    let agent: Value = plist::from_bytes(&result.stdout).unwrap();
    let executable = Path::new(RUNNER).canonicalize().unwrap();
    assert_eq!(
        agent["ProgramArguments"],
        json!([
            executable,
            "--config",
            config.canonicalize().unwrap(),
            "serve"
        ])
    );
    assert_eq!(
        agent["WorkingDirectory"],
        json!(executable.parent().unwrap())
    );
    assert_eq!(agent["Label"], "com.fixture.runner");
    assert_eq!(agent["EnvironmentVariables"]["TART_HOME"], json!(tart_home));
    assert_eq!(agent["EnvironmentVariables"].as_object().unwrap().len(), 2);
    assert_eq!(
        agent["StandardOutPath"],
        json!(
            root.path()
                .join("Library/Logs/vm-job-runner/controller.log")
        )
    );
    assert!(!root.path().join("state").exists());
}

#[test]
fn native_host_operations_work_with_only_the_bundled_binaries() {
    let root = tempfile::tempdir().unwrap();
    let installation = root.path().join("installation/bin");
    let outside = root.path().join("outside");
    fs::create_dir_all(&installation).unwrap();
    fs::create_dir(&outside).unwrap();
    let executable = installation.join("vm-job-runner");
    let receipt = installation.join("vm-job-runner-receipt");
    fs::copy(RUNNER, &executable).unwrap();
    fs::copy(RECEIPT, &receipt).unwrap();
    let config = root.path().join("config.toml");
    fs::write(&config, "[host]\nstate = \"~/state\"\n[profiles]\n").unwrap();
    let installed = |binary: &Path| {
        let mut command = Command::new(binary);
        command
            .current_dir(&outside)
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", root.path().join("missing-host-tools"));
        command
    };
    let call = |arguments: &[&str]| {
        installed(&executable)
            .args(["--config", config.to_str().unwrap()])
            .args(arguments)
            .output()
            .unwrap()
    };
    let help = call(&["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("verify-workspace"));
    for (binary, name) in [
        (&executable, "vm-job-runner"),
        (&receipt, "vm-job-runner-receipt"),
    ] {
        for subcommand in ["snapshot-workspace", "prepare-local-sources"] {
            let help = installed(binary)
                .args([subcommand, "--help"])
                .output()
                .unwrap();
            assert!(
                help.status.success(),
                "{name} {subcommand}: {:?}",
                help.stderr
            );
            let usage = format!("Usage: {name} {subcommand}");
            let text = String::from_utf8_lossy(&help.stdout);
            assert!(
                text.lines()
                    .any(|line| line.starts_with(&usage) && line.contains("<WORKSPACE>")),
                "{:?}",
                help.stdout
            );
            let invalid = installed(binary).arg(subcommand).output().unwrap();
            assert_eq!(invalid.status.code(), Some(2));
            assert!(invalid.stdout.is_empty());
            let stderr = String::from_utf8_lossy(&invalid.stderr);
            assert!(
                stderr
                    .lines()
                    .any(|line| line.starts_with(&usage) && line.contains("<WORKSPACE>")),
                "{:?}",
                invalid.stderr
            );
        }
    }
    let companion = installed(&receipt)
        .arg("--tart-extractor-protocol")
        .output()
        .unwrap();
    assert!(companion.status.success(), "{:?}", companion.stderr);
    assert!(
        String::from_utf8_lossy(&companion.stdout)
            .trim()
            .parse::<u32>()
            .unwrap()
            > 0
    );
    let protocol = call(&["--tart-extractor-protocol"]);
    assert_eq!(protocol.status.code(), Some(2));
    let protocol = installed(&executable)
        .arg("--tart-extractor-protocol")
        .output()
        .unwrap();
    assert!(protocol.status.success(), "{:?}", protocol.stderr);
    assert_eq!(protocol.stdout, companion.stdout);
    for arguments in [vec!["preflight"], vec!["recover"], vec!["serve", "--once"]] {
        let result = call(&arguments);
        assert!(
            result.status.success(),
            "{arguments:?}: {:?}",
            result.stderr
        );
    }
    let result = call(&["probe", "missing"]);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("Unknown VM profile"));
    let guard = call(&["hold-idle"]);
    assert_eq!(guard.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&guard.stderr).contains("interactive terminal"));
    let queue = call(&["queue-status", "test/disabled", "1"]);
    assert_eq!(queue.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&queue.stderr).contains("Repository is not enabled"));

    let worker = fs::OpenOptions::new()
        .write(true)
        .open(root.path().join("state/controller.lock"))
        .unwrap();
    rustix::fs::flock(
        &worker,
        rustix::fs::FlockOperation::NonBlockingLockExclusive,
    )
    .unwrap();
    let blocked = call(&["serve", "--once"]);
    assert_eq!(blocked.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("owns this host: controller.lock"));
    let daemon = fs::OpenOptions::new()
        .write(true)
        .open(root.path().join("state/daemon.lock"))
        .unwrap();
    rustix::fs::flock(
        &daemon,
        rustix::fs::FlockOperation::NonBlockingLockExclusive,
    )
    .unwrap();
    let blocked = call(&["serve", "--once"]);
    assert_eq!(blocked.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("owns this host: daemon.lock"));
}

#[test]
fn receipt_diagnostics_read_fractional_timings_and_reject_duplicate_fields() {
    let root = tempfile::tempdir().unwrap();
    let receipt = root.path().join("lease.json");
    let record = r#"{
        "schema": 1,
        "lease": "01234567-89ab-4cde-8f01-23456789abcd",
        "state": "finished",
        "exitCode": 0,
        "timings": [
            {"name": "operation", "status": "completed", "seconds": 0.125},
            {"name": "cleanup-vm", "status": "completed", "seconds": 2.5e-3}
        ],
        "context": {"results": [{"name": "fixture"}]}
    }"#;
    let inspect = |data: &str| {
        fs::write(&receipt, data).unwrap();
        Command::new(RECEIPT)
            .arg(&receipt)
            .args(["--require-success", "--diagnostics"])
            .output()
            .unwrap()
    };

    let result = inspect(record);
    assert!(result.status.success(), "{:?}", result.stderr);
    let summary: Value = serde_json::from_slice(&result.stdout).unwrap();
    let phases = &summary["diagnostics"]["phases"];
    assert_eq!(phases[0]["seconds"].as_f64(), Some(0.125));
    assert_eq!(phases[1]["seconds"].as_f64(), Some(0.0025));

    for duplicate in [
        record.replace(r#""schema": 1,"#, r#""schema": 1, "schema": 1,"#),
        record.replace(
            r#""name": "fixture""#,
            r#""name": "fixture", "name": "other""#,
        ),
    ] {
        let rejected = inspect(&duplicate);
        assert_eq!(rejected.status.code(), Some(2));
        assert!(rejected.stdout.is_empty());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("duplicate JSON fields"));
    }
}

#[test]
fn scratch_tart_collection_extracts_the_archive_and_reports_its_receipt() {
    let root = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let staging = root.path().canonicalize().unwrap();
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_ustar();
    let member = &b"saved result"[..];
    header.set_size(member.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, "artifacts/result.txt", member)
        .unwrap();
    let bytes = tar.into_inner().unwrap();
    let source = staging.join("input.tar");
    fs::write(&source, &bytes).unwrap();

    let output = Command::new(RECEIPT)
        .arg("--collect-tart-v3")
        .arg(&staging)
        .args(["artifacts", "1048576"])
        .current_dir(&staging)
        .stdin(fs::File::open(source).unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(receipt["bytes"], bytes.len());
    assert_eq!(receipt["sha256"], sha256);
    assert_eq!(receipt.as_object().unwrap().len(), 5);
    for key in ["stageIdentity", "stagedIdentity", "directoryIdentity"] {
        assert_eq!(receipt[key].as_array().unwrap().len(), 6, "{key}");
    }
    assert_eq!(fs::read(staging.join("guest-results.tar")).unwrap(), bytes);
    assert_eq!(
        fs::read(staging.join("artifacts/result.txt")).unwrap(),
        member
    );
}

#[test]
fn candidate_config_uses_successful_publication_without_changing_the_current_configuration() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("local.toml");
    let receipt = root.path().join("lease.json");
    let candidate_config = root.path().join("candidate.toml");
    let source = format!(
        r#"[host]
state = "~/state"
tart_home = "~/tart"
tart = "/missing/tart"
poll_seconds = 90

[profiles.macos-26]
provider = "tart"
enabled = false
image = "ghcr.io/example/image@sha256:{digest}"
os_major = 26
cpu = 6
memory = 16384
tools_root = "/opt/tools"
path = ["/opt/tools/bin"]

[profiles.macos-26.environment]
KIND = "configured"

[profiles.macos-27]
provider = "tart"
enabled = false
image = "ghcr.io/example/future@sha256:{digest}"
cpu = 4
memory = 8192

[repositories."example/app"]
enabled = false
id = 1
workflows = [".github/workflows/check.yml"]
profiles = ["macos-26", "macos-27"]
visibility = "private"
default_branch = "main"
events = ["push"]
collect_artifacts = false
"#,
        digest = "a".repeat(64)
    );
    fs::write(&config, &source).unwrap();
    let original: toml::Table = source.parse().unwrap();
    let configured = serde_json::to_value(&original["profiles"]["macos-26"]).unwrap();
    let mut executed = configured.clone();
    executed["environment"]["KIND"] = json!("provisioning");
    executed["path"] = json!(["/tmp/bin"]);
    let identity = |name: &str, inode: u64| {
        json!({
            "path": root.path().join("tart/vms").join(name),
            "device": 17, "inode": inode, "ecid": "ecid", "macAddress": "mac",
        })
    };
    let arguments = [
        "--config",
        config.to_str().unwrap(),
        "candidate-config",
        "macos-26",
        receipt.to_str().unwrap(),
    ];
    for from_seed in [false, true] {
        let mut prepared = json!({"name": "candidate-26", "identity": identity("candidate-26", 1234), "manifest_sha256":"b".repeat(64)});
        let seed = from_seed
            .then(|| json!({"name": "apple-seed", "identity": identity("apple-seed", 5678)}));
        let mut candidate = executed.clone();
        if from_seed {
            candidate.as_object_mut().unwrap().remove("image");
        } else {
            prepared["image"] = configured["image"].clone();
        }
        candidate["prepared_base"] = prepared.clone();
        let record = json!({
            "schema": 1, "lease": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            "state": "finished", "exitCode": 0, "backend": "tart", "profileName": "macos-26",
            "host": {"state": root.path().join("state"), "tart_home": root.path().join("tart"), "tart": "/missing/tart"},
            "configuredProfile": configured, "vmProfile": executed,
            "basePublication": {"name": "candidate-26", "seed": seed},
            "publishedClone": prepared, "candidateProfile": candidate,
        });
        let record_bytes = serde_json::to_vec(&record).unwrap();
        fs::write(&receipt, &record_bytes).unwrap();
        let result = run(root.path(), &arguments);
        assert!(result.status.success(), "{:?}", result.stderr);
        let generated: toml::Table = std::str::from_utf8(&result.stdout)
            .unwrap()
            .parse()
            .unwrap();
        let mut expected = original.clone();
        let profile = expected["profiles"]["macos-26"].as_table_mut().unwrap();
        if from_seed {
            profile.remove("image");
        }
        profile.insert(
            "prepared_base".into(),
            serde_json::from_value(prepared).unwrap(),
        );
        assert_eq!(generated, expected);
        assert_eq!(fs::read_to_string(&config).unwrap(), source);
        assert_eq!(fs::read(&receipt).unwrap(), record_bytes);
        fs::write(&candidate_config, &result.stdout).unwrap();
        let checked = run(
            root.path(),
            &[
                "--config",
                candidate_config.to_str().unwrap(),
                "preflight",
                "--config-only",
            ],
        );
        assert!(checked.status.success(), "{:?}", checked.stderr);

        let invalid = [
            ("state", json!("cleanup-required")),
            ("exitCode", json!(1)),
            ("backend", json!("parallels")),
            ("profileName", json!("macos-27")),
            ("configuredProfile", json!({})),
            ("host", json!({})),
            ("publishedClone", Value::Null),
            ("candidateProfile", json!({})),
        ];
        for (field, value) in [
            ("manifest_sha256", json!("not-a-digest")),
            ("identity", json!({"path": "/vm"})),
            ("name", json!("../unsafe")),
        ] {
            let mut broken = record.clone();
            broken["publishedClone"][field] = value.clone();
            broken["candidateProfile"]["prepared_base"][field] = value.clone();
            if field == "name" {
                broken["basePublication"]["name"] = value;
            }
            fs::write(&receipt, serde_json::to_vec(&broken).unwrap()).unwrap();
            let rejected = run(root.path(), &arguments);
            assert_eq!(rejected.status.code(), Some(2), "{field}");
            assert!(rejected.stdout.is_empty(), "{field}");
        }
        for (field, value) in invalid {
            let mut broken = record.clone();
            broken[field] = value;
            fs::write(&receipt, serde_json::to_vec(&broken).unwrap()).unwrap();
            let rejected = run(root.path(), &arguments);
            assert_eq!(rejected.status.code(), Some(2), "{field}");
            assert!(rejected.stdout.is_empty(), "{field}");
        }
        assert_eq!(fs::read_to_string(&config).unwrap(), source);
        assert!(!root.path().join("state").exists());
        assert!(!root.path().join("tart").exists());
    }
}
