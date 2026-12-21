//! Direct local verification for an independent Git workspace.

use crate::{Check, archive, cli_policy, local_plan, workspace_command};
use clap::Parser;
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(args_override_self = true)]
pub(crate) struct Arguments {
    profile: String,
    #[arg(long, value_name = "PATH", allow_hyphen_values = true)]
    workspace: PathBuf,
    #[arg(long, value_name = "PATH", allow_hyphen_values = true)]
    results: PathBuf,
    /// Guest command timeout (1..86400 seconds).
    #[arg(long, value_name = "SECONDS", allow_negative_numbers = true)]
    timeout: Option<i64>,
    /// Source, dependency archive and stdin limit (1..67108864 bytes).
    #[arg(long, value_name = "BYTES", allow_negative_numbers = true)]
    maximum_bytes: Option<i64>,
    /// Offline Git source ZIP.
    #[arg(long, value_name = "PATH", allow_hyphen_values = true)]
    sources: Option<PathBuf>,
    /// Workspace-relative file pinning the repositories in --sources.
    #[arg(long, value_name = "PATH", allow_hyphen_values = true)]
    source_manifest: Option<String>,
    /// Require captured source content digest before boot.
    #[arg(
        long = "expect-content-sha256",
        value_name = "SHA",
        allow_hyphen_values = true
    )]
    expect_content: Option<String>,
    /// Require a Tart source snapshot digest before boot.
    #[arg(
        long = "expect-snapshot-sha256",
        value_name = "SHA",
        allow_hyphen_values = true
    )]
    expect_snapshot: Option<String>,
    /// Print active job state directory before VM creation.
    #[arg(long = "announce-job-directory")]
    announce: bool,
    /// Disconnect Tart Ethernet while retaining its agent.
    #[arg(long = "guest-offline")]
    offline: bool,
    /// Send a regular local file to Tart guest standard input.
    #[arg(long, value_name = "FILE", allow_hyphen_values = true)]
    guest_stdin: Option<PathBuf>,
    /// Guest executable and literal arguments. Use -- before the executable.
    #[arg(value_name = "COMMAND", required = true, trailing_var_arg = true)]
    argv: Vec<String>,
}

fn workspace_root(path: &Path) -> Check<PathBuf> {
    let root = path
        .canonicalize()
        .map_err(|error| format!("--workspace: {}: {error}", path.display()))?;
    match root.join(".git").symlink_metadata() {
        Ok(_) => Ok(root),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(
            "--workspace: Select the root of a Git worktree (the directory containing .git)".into(),
        ),
        Err(error) => Err(format!("--workspace: {error}").into()),
    }
}

fn results_root(path: &Path, workspace: &Path) -> Check<PathBuf> {
    if let Ok(info) = path.symlink_metadata()
        && (!info.is_dir() || info.file_type().is_symlink())
    {
        return Err("Result path collides with existing data".into());
    }
    let absolute = std::path::absolute(path)?;
    // Resolve aliases of the existing ancestor even when results are not yet created.
    let mut ancestor = absolute.as_path();
    let mut tail = Vec::new();
    let mut resolved = loop {
        match ancestor.canonicalize() {
            Ok(path) => break path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                tail.push(ancestor.file_name().ok_or("Invalid result path")?);
                ancestor = ancestor.parent().ok_or("Invalid result path")?;
            }
            Err(error) => return Err(error.into()),
        }
    };
    for name in tail.into_iter().rev() {
        resolved.push(name);
    }
    if resolved.starts_with(workspace) || workspace.starts_with(&resolved) {
        return Err("Result and source directories must not overlap".into());
    }
    Ok(resolved)
}

fn private_file(path: &Path) -> Check<fs::File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

fn preflight(
    options: &Arguments,
    profile: &Value,
    windows: bool,
) -> Check<workspace_command::Preparation> {
    workspace_command::preflight(workspace_command::Preflight {
        windows,
        argv: &options.argv,
        profile,
        timeout: options.timeout,
        maximum_bytes: options.maximum_bytes,
        sources: options.sources.is_some(),
        source_manifest: options.source_manifest.is_some(),
        expect_content_sha256: options.expect_content.as_deref(),
        expect_snapshot_sha256: options.expect_snapshot.as_deref(),
        guest_offline: options.offline,
        guest_stdin: options.guest_stdin.is_some(),
    })
}

fn capture_stdin(path: &Path, staged: &Path, limit: u64) -> Check<Value> {
    let mut file = private_file(staged)?;
    let evidence = archive::capture_file(path, limit, &mut file).map_err(|error| {
        format!(
            "--guest-stdin: {}",
            error.to_string().trim_start_matches("Input capture ")
        )
    })?;
    file.set_permissions(fs::Permissions::from_mode(0o400))?;
    file.sync_all()?;
    Ok(evidence)
}

fn capture(
    options: &Arguments,
    root: &Path,
    staging: &Path,
    limit: u64,
    windows: bool,
) -> Check<(Value, Option<Value>)> {
    let info = root.metadata()?;
    let request = archive::workspace::Request {
        root: (info.dev(), info.ino()),
        expect_content_sha256: options.expect_content.clone(),
        expect_snapshot_sha256: options.expect_snapshot.clone(),
        source_manifest: options.source_manifest.clone(),
    };
    let source_zip = options.sources.as_ref().map(fs::canonicalize).transpose()?;
    let format = if windows { "zip" } else { "tar" };
    archive::direct_workspace::prepare(root, staging, limit, format, source_zip.as_deref(), request)
}

fn plan(
    options: &Arguments,
    prepared: workspace_command::Preparation,
    (source, sources): (Value, Option<Value>),
    input: Option<Value>,
    staging: &Path,
    windows: bool,
) -> Check<local_plan::Plan> {
    let profile = &options.profile;
    let archive = &source["archive"];
    let selection = &source["sourceFiles"];
    let text = |value: &Value, name: &str| -> Check<String> {
        Ok(value[name]
            .as_str()
            .ok_or_else(|| format!("Missing workspace capture {name}"))?
            .to_owned())
    };
    let bytes = |value: &Value| -> Check<u64> {
        value["bytes"]
            .as_u64()
            .ok_or("Missing workspace capture bytes".into())
    };
    let source_spec = local_plan::SourceSpec {
        kind: text(archive, "format")?,
        path: staging.join("workspace.archive"),
        bytes: bytes(archive)?,
        sha256: text(archive, "sha256")?,
        read_only: false,
    };
    let request = workspace_command::Request {
        windows,
        argv: options.argv.clone(),
        environment: prepared.environment,
        tools_root: prepared.tools_root,
        source_commit: text(&source, "commit")?,
        source_fingerprint: text(&source, "contentSha256")?,
        selection_file: text(selection, "file")?,
        selection_sha256: text(selection, "sha256")?,
        sources: sources.is_some(),
    };
    let mut workspace =
        json!({"kind":"direct-workspace", "profile":profile, "command":options.argv});
    workspace["source"] = source;
    let git_sources = if let Some(sources) = sources {
        let spec = local_plan::GitSourceSpec {
            path: staging.join("sources.zip"),
            bytes: bytes(&sources)?,
            sha256: text(&sources, "sha256")?,
            manifest_sha256: text(&sources, "manifestSHA256")?,
        };
        workspace["sources"] = sources;
        Some(spec)
    } else {
        None
    };
    let command_input = if let Some(input) = input {
        let spec = local_plan::CommandInput {
            path: staging.join("command.stdin"),
            bytes: bytes(&input)?,
            sha256: text(&input, "sha256")?,
        };
        workspace["commandInput"] = input;
        Some(spec)
    } else {
        None
    };
    let step = workspace_command::native_step(
        request,
        prepared.timeout as f64,
        options.guest_stdin.is_some(),
    )?;
    let mut plan =
        local_plan::Plan::direct_workspace(profile, windows, source_spec, workspace, step);
    plan.git_sources = git_sources;
    plan.digest_owner_identity = command_input.is_some();
    plan.command_input = command_input;
    plan.announce_job_directory = options.announce;
    plan.guest_offline = options.offline;
    Ok(plan)
}

pub(crate) fn run(config_path: &Path, options: Arguments, output: impl Write) -> Check<ExitCode> {
    let config =
        cli_policy::load_file(config_path).map_err(|error| format!("--config: {error}"))?;
    let profile_name = &options.profile;
    let profiles = config["profiles"]
        .as_object()
        .ok_or("Missing configured profiles")?;
    let profile = profiles.get(profile_name).ok_or_else(|| {
        let names = profiles
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let names = if names.is_empty() { "none" } else { &names };
        format!("Unknown VM profile '{profile_name}' (configured profiles: {names})")
    })?;
    let windows = profile["provider"] == "parallels";
    let root = workspace_root(&options.workspace)?;
    let results = results_root(&options.results, &root)?;
    let prepared = preflight(&options, profile, windows)?;
    let limit = prepared.maximum_bytes;
    let temporary = tempfile::Builder::new()
        .prefix("workspace-source-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let staging = temporary.path().canonicalize()?;
    if staging.starts_with(&root) {
        return Err(
            "Workspace capture requires temporary storage outside the source directory".into(),
        );
    }
    let input = options
        .guest_stdin
        .as_ref()
        .map(|path| capture_stdin(path, &staging.join("command.stdin"), limit))
        .transpose()?;
    let capture = capture(&options, &root, &staging, limit, windows)?;
    let plan = plan(&options, prepared, capture, input, &staging, windows)?;
    local_plan::run_direct(config, profile_name, &results, plan, output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::process::Command;

    fn args(arguments: &[&str]) -> Arguments {
        Arguments::try_parse_from(
            ["verify-workspace"]
                .into_iter()
                .chain(arguments.iter().copied()),
        )
        .unwrap()
    }

    fn git(root: &Path, arguments: &[&str]) {
        assert!(
            Command::new("/usr/bin/git")
                .current_dir(root)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", root.parent().unwrap())
                .args(arguments)
                .status()
                .unwrap()
                .success()
        );
    }

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("source");
        fs::create_dir(&root).unwrap();
        git(
            &root,
            &["init", "--quiet", "--template=", "--object-format=sha1"],
        );
        fs::write(root.join("script.txt"), "committed bytes").unwrap();
        git(&root, &["add", "script.txt"]);
        git(
            &root,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.com",
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "fixture",
            ],
        );
        fs::write(root.join("script.txt"), "dirty bytes").unwrap();
        (temporary, root)
    }

    #[test]
    fn direct_plan_preserves_source_receipt_and_literal_guest_argv() -> Check<()> {
        let (temporary, root) = workspace();
        for windows in [false, true] {
            let command = if windows {
                "{tools_root}\\test.exe"
            } else {
                "{tools_root}/test"
            };
            let mut arguments = vec![
                "fixture",
                "--workspace",
                "src",
                "--results=results",
                "--timeout",
                "25",
                "--announce-job-directory",
            ];
            if !windows {
                arguments.push("--");
            }
            let guest = [
                command,
                "",
                "--help",
                "--config",
                "--",
                "$(literal); &",
                "{other}",
                "{workspace}",
                "{artifacts}",
                "{work}",
                "{lease}",
            ];
            arguments.extend(guest);
            let mut options = args(&arguments);
            assert_eq!(options.argv, guest);
            options.guest_stdin = (!windows).then(|| temporary.path().join("guest input"));
            let profile = if windows {
                json!({"provider":"parallels","tools_root":r"C:\Tools","path":[r"C:\Extra"],"environment":{"CUSTOM":"{workspace}"}})
            } else {
                json!({"provider":"tart","tools_root":"/tools","path":["/explicit/bin"],"environment":{"CUSTOM":"{workspace}"}})
            };
            let prepared = preflight(&options, &profile, windows)?;
            let scratch = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in(temporary.path())?;
            let staging = scratch.path().canonicalize()?;
            let captured = capture(&options, &root, &staging, archive::MAXIMUM_BYTES, windows)?;
            let expected_source = captured.0.clone();
            assert_eq!(expected_source["dirty"], true);
            let digest = crate::digest::hex_digest(&Sha256::digest(b"dirty bytes"));
            assert_eq!(expected_source["files"]["script.txt"]["sha256"], digest);
            let input = if let Some(path) = &options.guest_stdin {
                fs::write(path, b"")?;
                Some(capture_stdin(
                    path,
                    &staging.join("command.stdin"),
                    archive::MAXIMUM_BYTES,
                )?)
            } else {
                None
            };
            let mut expected_workspace = json!({
                "kind": "direct-workspace",
                "profile": "fixture",
                "command": options.argv,
                "source": expected_source,
            });
            if let Some(input) = &input {
                expected_workspace["commandInput"] = input.clone();
            }
            let job = plan(&options, prepared, captured, input, &staging, windows)?;
            let workspace = job.workspace.as_ref().unwrap();
            assert_eq!(workspace.to_string(), expected_workspace.to_string());
            let source = job.source.as_ref().unwrap();
            assert_eq!(source.kind, if windows { "zip" } else { "tar" });
            assert_eq!(
                source.bytes,
                expected_source["archive"]["bytes"].as_u64().unwrap()
            );
            assert_eq!(
                source.sha256,
                expected_source["archive"]["sha256"].as_str().unwrap()
            );
            assert!(job.announce_job_directory);
            let step = &job.steps[0];
            assert_eq!(step.stdin, !windows);
            assert_eq!(step.timeout, 25.0);
            assert_eq!(step.cwd.as_deref(), Some("{workspace}"));
            let environment = &step.env;
            assert_eq!(
                environment["VM_JOB_RUNNER_SOURCE_FINGERPRINT"],
                expected_source["contentSha256"]
            );
            assert_eq!(
                environment.get("VM_JOB_RUNNER_SOURCE_MANIFEST"),
                Some(&Value::Null)
            );
            assert_eq!(
                environment.get("VM_JOB_RUNNER_PREPARED_MANIFEST_SHA256"),
                Some(&Value::Null)
            );
            assert_eq!(environment["CUSTOM"], "{workspace}");
            assert_eq!(environment["VM_JOB_RUNNER_ARTIFACTS_DIR"], "{artifacts}");
            let argv = &step.argv;
            assert_eq!(argv[argv.len() - guest.len() + 1..], guest[1..]);
            let archive = fs::File::open(staging.join("workspace.archive"))?;
            let metadata = archive.metadata()?;
            assert_eq!(metadata.permissions().mode() & 0o7777, 0o400);
            assert_eq!(metadata.len(), source.bytes);
            if windows {
                let mut zip = zip::ZipArchive::new(archive)?;
                let mut content = String::new();
                zip.by_name("script.txt")?.read_to_string(&mut content)?;
                assert_eq!(content, "dirty bytes");
                assert_eq!(
                    environment["VM_JOB_RUNNER_SOURCE_FILES"],
                    r"{workspace}\.vm-job-runner-source-files.json"
                );
                assert_eq!(job.collect.as_ref().unwrap().kind, "windows");
            } else {
                let mut tar = tar::Archive::new(archive);
                let mut names = Vec::new();
                for entry in tar.entries()? {
                    names.push(entry?.path()?.into_owned());
                }
                assert!(names.contains(&PathBuf::from("source/script.txt")));
                assert!(names.contains(&PathBuf::from("source/.vm-job-runner-source-files.json")));
                assert_eq!(
                    environment["VM_JOB_RUNNER_SOURCE_FILES"],
                    "{workspace}/.vm-job-runner-source-files.json"
                );
                assert_eq!(
                    environment["PATH"],
                    "/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"
                );
                assert_eq!(workspace["commandInput"]["bytes"], 0);
                assert!(workspace["commandInput"].get("path").is_none());
                assert!(job.digest_owner_identity);
                assert_eq!(job.command_input.as_ref().unwrap().bytes, 0);
            }
        }
        Ok(())
    }

    #[test]
    fn verifies_direct_preflight_and_result_isolation_before_capture() -> Check<()> {
        let (temporary, root) = workspace();
        let profile = json!({"provider":"tart"});
        let mut options = args(&[
            "fixture",
            "--workspace",
            "src",
            "--results",
            "results",
            "--",
            "/usr/bin/true",
        ]);
        options.expect_content = Some("a".repeat(64));
        options.expect_snapshot = Some("b".repeat(64));
        assert!(preflight(&options, &profile, false).is_err());
        options.expect_snapshot = None;
        let scratch = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(temporary.path())?;
        let error = capture(
            &options,
            &root,
            &scratch.path().canonicalize()?,
            archive::MAXIMUM_BYTES,
            false,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Workspace content SHA-256 differs"),
            "{error}"
        );
        assert!(results_root(&root.join("results"), &root).is_err());
        assert!(results_root(root.parent().unwrap(), &root).is_err());
        let alias = temporary.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias)?;
        assert!(results_root(&alias.join("deeper/results"), &root).is_err());
        let results = root.with_file_name("other").join("deeper/results");
        assert_eq!(results_root(&results, &root)?, results);
        assert!(!results.exists());
        Ok(())
    }

    #[test]
    fn preflight_validates_workspace_limits_and_prefers_cli_timeout() -> Check<()> {
        let mut options = args(&[
            "fixture",
            "--workspace",
            "src",
            "--results",
            "results",
            "--",
            "/usr/bin/true",
        ]);
        let mut profile = json!({"provider":"tart"});
        let prepared = preflight(&options, &profile, false)?;
        assert_eq!(prepared.timeout, 3600);
        assert_eq!(prepared.maximum_bytes, archive::MAXIMUM_BYTES);

        profile["job_timeout"] = json!(24);
        assert_eq!(preflight(&options, &profile, false)?.timeout, 24);

        profile["job_timeout"] = json!(24.0);
        let error = preflight(&options, &profile, false).err().unwrap();
        assert!(error.to_string().contains("--timeout must be an integer"));

        options.timeout = Some(86400);
        options.maximum_bytes = Some(1);
        let prepared = preflight(&options, &profile, false)?;
        assert_eq!(prepared.timeout, 86400);
        assert_eq!(prepared.maximum_bytes, 1);

        options.timeout = Some(86401);
        let error = preflight(&options, &profile, false).err().unwrap();
        assert!(error.to_string().contains("--timeout=86401 is outside"));

        options.maximum_bytes = Some(-1);
        let error = preflight(&options, &profile, false).err().unwrap();
        assert!(error.to_string().contains("--maximum-bytes=-1 is outside"));
        Ok(())
    }
}
