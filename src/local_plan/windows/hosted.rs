//! Native hosted Actions worker using the same owned Parallels baseline as local jobs.

use super::transfer::UploadSource;
use super::{
    DEFAULT_TIMEOUT, HELPER_PROTOCOL, Windows, WindowsHelper, capture_helper, failure, guest,
    make_provider, transport, transport_lost,
};
use crate::archive::sources::SourceArchive;
use crate::controller_runtime::hosted::HostedProvider;
use crate::local_plan::{Job, Provider, new_lease};
use crate::windows_runner_status::{RETURN_CODE, RunnerPhase};
use crate::{Check, archive, config, digest::DigestReader, receipt, windows_host_policy};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::fs::File;
use std::io::{self, Seek, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const LOG_LIMIT: u64 = 64 * 1024 * 1024;
const LOG_CHUNK: usize = 1024 * 1024;
const STATUS_LIMIT: usize = 32 * 1024;
const RUNNER_INSTALL_TIMEOUT: Duration = Duration::from_secs(720);
const ARTIFACT_RECOVERY_TIMEOUT: Duration = Duration::from_secs(180);
// The previous hosted path allowed three 120-second RPCs for each archive
// inspection or bounded batch. Preserve that complete collection budget.
const ARTIFACT_TIMEOUT: Duration = Duration::from_secs(
    (1 + archive::MAXIMUM_BYTES.div_ceil(
        crate::archive_writer::WINDOWS_ARTIFACT_CHUNK_BYTES
            * crate::archive_writer::WINDOWS_ARTIFACT_CHUNKS_PER_REQUEST,
    )) * (3 * DEFAULT_TIMEOUT.as_secs() + 2 * 3),
);

pub(crate) fn admit(host: &Value, profile: &Value) -> Check<WindowsHelper> {
    capture_helper(host, profile)
}

pub(crate) fn provider(job: &Job, helper: Option<WindowsHelper>) -> Check<Box<dyn HostedProvider>> {
    Ok(Box::new(HostedWindows {
        vm: make_provider(job, helper)?,
        state: Value::Null,
        identities: Map::new(),
        runner_log: None,
        log_offset: 0,
    }))
}

struct HostedWindows {
    vm: Windows,
    state: Value,
    identities: Map<String, Value>,
    runner_log: Option<File>,
    log_offset: u64,
}

struct InstallScripts {
    install: String,
    inspect: String,
}

fn installation_scripts(
    directory: &str,
    work_folder: &str,
    digest: &str,
    cache: Option<&str>,
) -> InstallScripts {
    let archive = guest::join(directory, "runner.zip");
    let completion = guest::join(directory, "runner.sha256");
    let paths = format!(
        "{}$h={};$d={};$z={};$m={};",
        guest::RUNNER_PATH_CHECK,
        guest::quote(digest),
        guest::quote(directory),
        guest::quote(&archive),
        guest::quote(&completion),
    );
    let verify = concat!(
        "function Assert-RunnerArchive($p){",
        "if(-not(Test-RunnerPath $p $false) -or ",
        "(Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() -cne $h){",
        "throw 'Runner checksum mismatch or archive missing'}};",
    );
    let state = concat!(
        "if(-not(Test-RunnerPath $d $true)){'absent'}",
        "elseif((Test-RunnerPath $m $false) -and ",
        "(Test-RunnerPath $z $false) -and ",
        "(Test-RunnerPath ($d+'\\run.cmd') $false) -and ",
        "[IO.File]::ReadAllText($m) -ceq $h -and ",
        "(Get-FileHash -LiteralPath $z -Algorithm SHA256).Hash.ToLowerInvariant() -ceq $h)",
        "{'complete'}else{'incomplete'}",
    );
    let mut install = format!(
        "{paths}{verify}if(Test-RunnerPath $d $true){{throw 'Runner directory already exists'}};"
    );
    if let Some(cache) = cache {
        install.push_str(&format!(
            "$c={};if(-not(Test-RunnerPath $c $false)){{'cache-missing';return}};Assert-RunnerArchive $c;",
            guest::quote(cache),
        ));
    }
    install.push_str(&format!(
        "New-Item -ItemType Directory -Path $d -ErrorAction Stop|Out-Null;$w={};if(-not(Test-RunnerPath $w $true)){{New-Item -ItemType Directory -Path $w -ErrorAction Stop|Out-Null}};",
        guest::quote(work_folder),
    ));
    install.push_str(&guest::private_acl(&[directory, work_folder]));
    if cache.is_some() {
        install.push_str("if(-not(Test-RunnerPath $c $false)){throw 'Runner cache changed before copy'};[IO.File]::Copy($c,$z,$false);");
    } else {
        install.push_str(guest::RECEIVE_BOOTSTRAP_FILE);
        install.push_str("Receive-RunnerFile $z;");
    }
    install.push_str("Assert-RunnerArchive $z;Expand-Archive -LiteralPath $z -DestinationPath $d;[IO.File]::WriteAllText($m,$h);");
    install.push_str(state);
    InstallScripts {
        install,
        inspect: format!("{paths}{state}"),
    }
}

fn stream_runner_payload(source: &File, digest: &str, output: &mut impl Write) -> io::Result<()> {
    let mut source = source.try_clone()?;
    let expected = source.metadata()?.len();
    source.rewind()?;
    let mut reader = DigestReader::new(&mut source, expected);
    transport::write_base64_lines(&mut reader, output)?;
    if reader.finish_consumed()? != digest {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Verified runner archive changed during transfer",
        ));
    }
    source.rewind()?;
    Ok(())
}

fn stdout_text(bytes: &[u8]) -> Check<&str> {
    Ok(std::str::from_utf8(bytes)?.trim())
}

impl HostedWindows {
    fn inspect_installation(&self, job: &mut Job, script: &str) -> Check<Vec<u8>> {
        let until = Instant::now() + DEFAULT_TIMEOUT;
        for attempt in 0..3 {
            match self.vm.powershell(job, script, &[], until, true, true) {
                Ok(output) => return Ok(output.stdout),
                Err(error) if transport_lost(&*error) && attempt < 2 => {
                    transport::pause(Duration::from_secs(3), until)?;
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("bounded runner installation inspection")
    }

    fn install_archive(
        &self,
        job: &mut Job,
        source: &File,
        digest: &str,
        cache: Option<&str>,
    ) -> Check<bool> {
        let scripts =
            installation_scripts(&self.vm.paths.work, &self.vm.workspace_root, digest, cache);
        for attempt in 0..3 {
            let until = Instant::now() + RUNNER_INSTALL_TIMEOUT;
            let reply = if cache.is_some() {
                self.vm
                    .powershell(job, &scripts.install, &[], until, true, true)
                    .map(|output| output.stdout)
            } else {
                let command = self.vm.guest_command(job, until, true)?;
                transport::run_bootstrap_stream(
                    command,
                    &scripts.install,
                    |stdin| stream_runner_payload(source, digest, stdin),
                    until,
                    &mut job.log,
                )
                .map(|output| output.stdout)
                .map_err(Into::into)
            };
            let reply = match reply {
                Ok(value) => {
                    if cache.is_some() && stdout_text(&value)? == "cache-missing" {
                        if attempt == 0 {
                            return Ok(false);
                        }
                        return Err(
                            "Runner cache missing after an unacknowledged installation".into()
                        );
                    }
                    value
                }
                Err(error) if transport_lost(&*error) => {
                    let observation = self.inspect_installation(job, &scripts.inspect)?;
                    if stdout_text(&observation)? == "absent" && attempt < 2 {
                        transport::pause(
                            Duration::from_secs(3),
                            Instant::now() + Duration::from_secs(3),
                        )?;
                        continue;
                    }
                    observation
                }
                Err(error) => return Err(error),
            };
            if stdout_text(&reply)? != "complete" {
                return Err(
                    "Runner installation is partial or changed; restore the baseline".into(),
                );
            }
            return Ok(true);
        }
        Err("Runner installation transport failed; see vm.log".into())
    }

    fn owner(&self, job: &Job) -> Check<Value> {
        let record = &job.receipt["guestRunner"];
        let nonce = record["nonce"]
            .as_str()
            .ok_or("Windows runner nonce missing")?;
        let helper = &job.receipt["windowsHelper"];
        if !record.as_object().is_some_and(|fields| fields.len() == 3)
            || record["directory"] != self.vm.paths.work
            || receipt::local_job_lease(nonce) != Some(nonce)
            || record["sourceSHA256"] != helper["sha256"]
            || helper["protocol"] != HELPER_PROTOCOL
            || record["sourceSHA256"] != job.host["windows_source_helper_sha256"]
        {
            return Err(
                "Windows runner supervision requires its exact native helper and recorded claim"
                    .into(),
            );
        }
        Ok(json!({"nonce": nonce, "sourceSHA256": record["sourceSHA256"]}))
    }

    fn request(
        &mut self,
        job: &mut Job,
        action: &str,
        extra: Map<String, Value>,
        until: Instant,
    ) -> Check<Value> {
        let owner = self.owner(job)?;
        let mut payload = json!({
            "directory": self.vm.paths.work,
            "lease": self.vm.paths.lease,
            "action": action,
            "nonce": owner["nonce"],
            "sourceSHA256": owner["sourceSHA256"],
        });
        payload
            .as_object_mut()
            .expect("runner request object")
            .extend(extra);
        let payload = serde_json::to_vec(&payload)?;
        let script = self.vm.helper_script(
            job,
            &guest::helper_command(&["--hosted-runner-windows-v1"], true),
        )?;
        let launch = action == "launch";
        let attempts = if launch { 1 } else { 3 };
        let timeout = Duration::from_secs(if launch { 30 } else { 10 });
        for attempt in 0..attempts {
            let stage_deadline = (Instant::now() + timeout).min(until);
            match self.vm.powershell(
                job,
                &script,
                &payload,
                stage_deadline,
                true,
                action != "status",
            ) {
                Ok(_) if launch => return Ok(Value::Null),
                Ok(reply) => {
                    if action == "status" && reply.stdout.len() > STATUS_LIMIT {
                        return Err("Windows runner status exceeds its byte limit".into());
                    }
                    return serde_json::from_slice(&reply.stdout)
                        .map_err(|_| "Malformed Windows runner response".into());
                }
                Err(error) if transport_lost(&*error) && attempt + 1 < attempts => {
                    transport::pause(Duration::from_secs(1), until)?;
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!("bounded runner request attempts")
    }

    fn accept_state(&mut self, job: &Job, state: Value) -> Check<RunnerPhase> {
        let owner = self.owner(job)?;
        let (phase, identities) =
            windows_host_policy::runner_state(&owner, &state, &self.state, &self.identities)?;
        self.identities = identities;
        self.state = state;
        Ok(phase)
    }

    fn observe(&mut self, job: &mut Job, until: Instant) -> Check<RunnerPhase> {
        let state = self.request(job, "status", Map::new(), until)?;
        let phase = self.accept_state(job, state)?;
        if job.receipt["guestRunnerState"] != self.state {
            job.receipt["guestRunnerState"] = self.state.clone();
            job.save()?;
        }
        Ok(phase)
    }

    fn collect_with_timeout(
        &mut self,
        job: &mut Job,
        destination: &Path,
        timeout: Duration,
    ) -> Check<Value> {
        match self.vm.collect_archive(
            job,
            destination,
            archive::MAXIMUM_BYTES,
            Instant::now() + timeout,
        )? {
            None => Ok(Value::Null),
            Some(result) => Ok(
                json!({"path": destination, "bytes": result["bytes"], "sha256": result["sha256"]}),
            ),
        }
    }
}

impl HostedProvider for HostedWindows {
    fn work_folder(&self) -> String {
        self.vm.workspace_root.clone()
    }

    fn create(&mut self, job: &mut Job) -> Check<()> {
        self.vm.create(job)
    }

    fn boot(&mut self, job: &mut Job) -> Check<()> {
        self.vm.boot_vm(job)
    }

    fn inspect(&mut self, job: &mut Job) -> Check<Value> {
        self.vm.inspect(job)
    }

    fn prepare_sources(&mut self, job: &mut Job) -> Check<()> {
        let helper = self
            .vm
            .helper
            .as_ref()
            .ok_or("Missing captured Windows source helper")?;
        if job.host["windows_source_helper_sha256"] != helper.sha256 {
            return Err("Captured Windows helper differs from its host pin".into());
        }
        job.receipt["sourceHelperSHA256"] = json!(helper.sha256);
        Ok(())
    }

    fn install_runner(&mut self, job: &mut Job, source: &File, digest: &str) -> Check<()> {
        if !receipt::lower_hex(digest, &[64]) {
            return Err("Invalid runner archive digest".into());
        }
        let profile = config::windows_profile(
            job.host.as_object().ok_or("Missing Windows host")?,
            job.profile.as_object().ok_or("Missing Windows profile")?,
        )?;
        let installed = if let Some(cache) = profile.get("runner_cache").and_then(Value::as_str) {
            self.install_archive(
                job,
                source,
                digest,
                Some(&guest::join(cache, &format!("{digest}.zip"))),
            )?
        } else {
            false
        };
        if !installed {
            self.install_archive(job, source, digest, None)?;
        }
        job.receipt["runnerCacheHit"] = json!(installed);
        job.save()?;
        self.vm
            .install_helper(job, Instant::now() + DEFAULT_TIMEOUT)
    }

    fn install_sources(&mut self, job: &mut Job, source: &SourceArchive) -> Check<()> {
        // The writer seals an independent, verified upload descriptor before
        // publishing the copy retained with the job receipt.
        self.vm
            .install_git_sources(job, UploadSource::Hosted(source))
    }

    fn launch(&mut self, job: &mut Job, secret: &str, runner_log: &File) -> Check<()> {
        if job.receipt.get("guestRunner").is_some() || secret.is_empty() {
            return Err("Runner launch requires its exact unclaimed private job directory".into());
        }
        let directory = self.vm.paths.work.clone();
        let profile = job.profile.as_object().ok_or("Missing Windows profile")?;
        let mut environment = config::guest_env(profile.get("environment"), true)?;
        for name in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
        ] {
            environment.insert(name.into(), Value::Null);
        }
        environment.extend(serde_json::from_value::<Map<String, Value>>(json!({
            "GIT_CONFIG_GLOBAL": guest::join(&directory, "gitconfig"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_TERMINAL_PROMPT": "0",
        }))?);
        environment.extend(config::hosted_guest_metadata(
            &directory,
            true,
            Value::Null,
            None,
        )?);
        let paths = config::windows_tool_path(profile)?;
        let helper_digest = job.receipt["windowsHelper"]["sha256"]
            .as_str()
            .ok_or("Missing reviewed Windows helper")?
            .to_owned();
        job.receipt["guestRunner"] =
            json!({"directory": directory, "nonce": new_lease()?, "sourceSHA256": helper_digest});
        job.save()?;
        self.runner_log = Some(runner_log.try_clone()?);
        let until = Instant::now() + Duration::from_secs(30);
        if self.observe(job, until)? != RunnerPhase::Absent {
            return Err("Windows runner control is already claimed".into());
        }
        let fields = json!({"path": paths, "environment": environment, "secret": secret});
        for attempt in 0..3 {
            if Instant::now() >= until {
                break;
            }
            job.receipt["guestRunnerLaunchRequests"] = json!(attempt + 1);
            job.save()?;
            match self.request(
                job,
                "launch",
                fields.as_object().expect("launch object").clone(),
                until,
            ) {
                Ok(_) => {
                    job.receipt["guestRunnerLaunch"] = json!("acknowledged");
                    break;
                }
                Err(error)
                    if transport_lost(&*error)
                        || failure(&*error).is_some_and(|error| {
                            matches!(error, transport::Failure::Transport)
                        }) =>
                {
                    job.receipt["guestRunnerLaunch"] = json!("unacknowledged");
                    job.receipt["guestRunnerLaunchTransportLosses"] = json!(attempt + 1);
                    job.save()?;
                    if attempt == 2
                        || Instant::now() >= until
                        || self.observe(job, until)? != RunnerPhase::Absent
                    {
                        break;
                    }
                    transport::pause(Duration::from_secs(1), until)?;
                }
                Err(error) => return Err(error),
            }
        }
        drop(fields);
        job.save()?;
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            match self.observe(job, until)? {
                RunnerPhase::Running | RunnerPhase::Exited => return Ok(()),
                RunnerPhase::Failed | RunnerPhase::Lost => {
                    return Err("Windows runner failed or disappeared during launch".into());
                }
                RunnerPhase::Absent | RunnerPhase::Starting => {
                    transport::pause(Duration::from_secs(1), until)?
                }
            }
        }
        Err("Windows runner launch remains ambiguous; restore the baseline without replay".into())
    }

    fn poll(&mut self, job: &mut Job, deadline: Instant) -> Check<Option<i32>> {
        match self.observe(job, deadline)? {
            RunnerPhase::Running => Ok(None),
            RunnerPhase::Exited => {
                let code = self.state[RETURN_CODE]
                    .as_i64()
                    .ok_or("Windows runner exit code missing")?;
                if !(0..=i64::from(u32::MAX)).contains(&code) {
                    return Err("Invalid Windows runner exit code".into());
                }
                Ok(Some(code as i32))
            }
            _ => Err("Windows runner lost or failed after launch confirmation".into()),
        }
    }

    fn wait(&mut self, job: &mut Job, timeout: Duration) -> Check<()> {
        let until = Instant::now() + timeout;
        while Instant::now() < until {
            if self.poll(job, until)?.is_some() {
                return Ok(());
            }
            transport::pause(Duration::from_secs(1), until)?;
        }
        Err("Windows runner did not exit before the deadline".into())
    }

    fn collect_artifacts(&mut self, job: &mut Job, destination: &Path) -> Check<Value> {
        self.collect_with_timeout(job, destination, ARTIFACT_TIMEOUT)
    }

    fn recover_artifacts(&mut self, job: &mut Job, destination: &Path) -> Check<Value> {
        self.owner(job)?;
        let previous = job.receipt["guestRunnerState"].clone();
        if !matches!(
            RunnerPhase::from_status(&previous),
            Some(RunnerPhase::Running | RunnerPhase::Exited)
        ) || !self.verified_running(job)?
        {
            return Err("Recovery requires the recorded Windows job and running VM".into());
        }
        self.accept_state(job, previous)?;
        self.wait(job, Duration::from_secs(30))?;
        if !self.verified_running(job)? {
            return Err("Recovery requires the same exited Windows runner".into());
        }
        self.collect_with_timeout(job, destination, ARTIFACT_RECOVERY_TIMEOUT)
    }

    fn collect_logs(&mut self, job: &mut Job) -> Check<()> {
        if job.receipt.get("guestRunner").is_none() {
            return Ok(());
        }
        if RunnerPhase::from_status(&self.state) != Some(RunnerPhase::Exited) {
            return Err("Runner logs may only be transported after observed exit".into());
        }
        let until = Instant::now() + Duration::from_secs(60);
        let mut observed_size = None;
        while self.log_offset < LOG_LIMIT {
            let values = json!({"offset": self.log_offset});
            let result = self.request(
                job,
                "logs",
                values.as_object().expect("log request object").clone(),
                until,
            )?;
            let data = result["data"]
                .as_str()
                .ok_or("Invalid Windows runner log chunk")?;
            if data.len() > LOG_CHUNK.div_ceil(3) * 4 {
                return Err("Windows runner log chunk exceeds limit".into());
            }
            let chunk = STANDARD.decode(data)?;
            let size = result["size"]
                .as_u64()
                .ok_or("Invalid Windows runner log size")?;
            let truncated = result["truncated"]
                .as_bool()
                .ok_or("Invalid Windows runner log truncation flag")?;
            if result["offset"].as_u64() != Some(self.log_offset)
                || chunk.len() > LOG_CHUNK
                || size < self.log_offset + chunk.len() as u64
                || self.log_offset + chunk.len() as u64 > LOG_LIMIT
                || truncated != (size > LOG_LIMIT)
                || observed_size.is_some_and(|previous| previous != size)
                || (chunk.is_empty() && self.log_offset < size.min(LOG_LIMIT))
            {
                return Err("Windows runner log changed or truncated".into());
            }
            observed_size = Some(size);
            let log = self
                .runner_log
                .as_mut()
                .ok_or("Missing private runner log")?;
            log.write_all(&chunk)?;
            log.flush()?;
            self.log_offset += chunk.len() as u64;
            job.receipt["guestRunnerLog"] =
                json!({"bytes": self.log_offset, "truncated": truncated});
            if self.log_offset >= size.min(LOG_LIMIT) {
                break;
            }
        }
        job.save()
    }

    fn verified_running(&mut self, job: &mut Job) -> Check<bool> {
        let until = Instant::now() + DEFAULT_TIMEOUT;
        let details = self.vm.verify(job, until)?;
        if details["State"] != "running" {
            return Ok(false);
        }
        self.vm.require_running(job, &details, until)?;
        Ok(true)
    }

    fn cleanup(&mut self, job: &mut Job) -> Check<()> {
        self.vm.cleanup(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_exact_runner_archive_in_independent_base64_chunks() {
        use sha2::Digest;
        let mut source = tempfile::tempfile().unwrap();
        let bytes = vec![37; 2 * 1024 * 1024 + 7];
        source.write_all(&bytes).unwrap();
        let digest = crate::digest::hex_digest(&sha2::Sha256::digest(&bytes));
        let mut wire = Vec::new();
        stream_runner_payload(&source, &digest, &mut wire).unwrap();
        let decoded = std::str::from_utf8(&wire)
            .unwrap()
            .lines()
            .flat_map(|line| STANDARD.decode(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(decoded, bytes);
        assert_eq!(source.stream_position().unwrap(), 0);
        assert!(stream_runner_payload(&source, &"0".repeat(64), &mut io::sink()).is_err());
    }

    #[test]
    fn lost_launch_acknowledgment_observes_the_same_claim_and_retains_terminal_log() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path();
        let launcher = directory.join("prlctl");
        let home = directory.join("machine.pvm");
        fs::create_dir(&home).unwrap();
        let lease = "aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa";
        let name = format!("vm-job-runner-{lease}");
        let digest = "b".repeat(64);
        let host = json!({"prlctl": launcher, "windows_source_helper_sha256": digest});
        let profile = json!({
            "provider": "parallels", "home": home,
            "vm_id": "bbbbbbbb-bbbb-4bbb-bbbb-bbbbbbbbbbbb",
            "vm_name": "vm-job-runner-fixture", "baseline": "{cccccccc-cccc-4ccc-cccc-cccccccccccc}",
            "os_build": 26100,
            "work_root": r"C:\work", "workspace_root": r"C:\source",
        });
        let details = json!({"ID": profile["vm_id"], "Name": profile["vm_name"], "Home": home, "State":"running"});
        fs::write(
            directory.join("details"),
            serde_json::to_vec(&json!([details])).unwrap(),
        )
        .unwrap();
        fs::write(&launcher, r#"#!/bin/sh
set -eu
root=$(dirname "$0")
if [ "$1" = list ]; then cat "$root/details"; exit; fi
[ "$1" = exec ]
printf '%s\n' "$*" >> "$root/arguments"
IFS= read -r script
payload=$(cat)
nonce=$(printf '%s' "$payload" | sed -n 's/.*"nonce":"\([^"]*\)".*/\1/p')
digest=$(printf '%s' "$payload" | sed -n 's/.*"sourceSHA256":"\([^"]*\)".*/\1/p')
case "$payload" in
  *'"action":"launch"'*)
    [ "$3" = --current-user ]
    case "$payload" in *'"secret":"fixture-jit-secret"'*) ;; *) exit 2 ;; esac
    case "$payload" in *'"VM_JOB_RUNNER_ARTIFACTS_DIR":"C:\\work\\vm-job-runner-aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa\\artifacts"'*) ;; *) exit 2 ;; esac
    case "$payload" in *'"VM_JOB_RUNNER_SOURCE_MANIFEST":"C:\\work\\vm-job-runner-aaaaaaaa-aaaa-4aaa-aaaa-aaaaaaaaaaaa\\sources\\manifest.json"'*) ;; *) exit 2 ;; esac
    case "$payload" in *'"VM_JOB_RUNNER_PREPARED_MANIFEST_SHA256":null'*) ;; *) exit 2 ;; esac
    case "$payload" in *'"VM_JOB_RUNNER_SOURCE_COMMIT":null'*) ;; *) exit 2 ;; esac
    case "$payload" in *'"VM_JOB_RUNNER_TOOLS_ROOT":null'*) ;; *) exit 2 ;; esac
    [ ! -e "$root/claim" ]
    printf '%s' "$nonce" > "$root/claim"
    printf '%s\n' launch >> "$root/events"
    exit 255
    ;;
  *'"action":"status"'*)
    [ "$3" = powershell.exe ]
    case "$payload" in *'"secret"'*) exit 2 ;; esac
    printf '%s\n' status >> "$root/events"
    if [ -e "$root/claim" ]; then
      [ "$(cat "$root/claim")" = "$nonce" ]
      phase=running; code=; created=10
      if [ -e "$root/exited" ]; then phase=exited; code=',"returncode":0'; fi
      if [ -e "$root/foreign" ]; then created=11; fi
      printf '{"nonce":"%s","sourceSHA256":"%s","phase":"%s","supervisor":{"pid":10,"created":%s},"runner":{"pid":11,"created":20}%s}\n' "$nonce" "$digest" "$phase" "$created" "$code"
    else
      printf '{"nonce":"%s","sourceSHA256":"%s","phase":"absent"}\n' "$nonce" "$digest"
    fi
    ;;
  *'"action":"logs"'*)
    [ "$3" = --current-user ]
    printf '{"offset":0,"size":10,"truncated":false,"data":"b3duZWQgbG9nCg=="}\n'
    ;;
  *) exit 2 ;;
esac
"#).unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
        let mut job = Job {
            host,
            profile,
            receipt: json!({"kind":"actions", "lease":lease, "name": name, "windowsHelper": {"lease": lease, "sha256": digest, "protocol": HELPER_PROTOCOL}}),
            directory: directory.to_owned(),
            state_directory: directory.to_owned(),
            log: File::create(directory.join("vm.log")).unwrap(),
            executable_sha256: digest,
            uploaded: false,
            command_input: None,
        };
        let mut provider = HostedWindows {
            vm: make_provider(&job, None).unwrap(),
            state: Value::Null,
            identities: Map::new(),
            runner_log: None,
            log_offset: 0,
        };
        job.receipt["vmIdentity"] = provider.vm.identity(&details).unwrap();
        let pid = std::process::id();
        let crate::process_identity::Observation::Identity(identity) =
            crate::process_identity::observe(&pid.to_string(), true, Some(Duration::from_secs(5)))
                .unwrap()
        else {
            panic!("fixture process observation failed")
        };
        job.receipt["vmProcess"] = json!({"pid": pid, "identity": identity});
        let runner_log = File::create(directory.join("runner.log")).unwrap();
        provider
            .launch(&mut job, "fixture-jit-secret", &runner_log)
            .unwrap();
        assert_eq!(job.receipt["guestRunnerLaunch"], "unacknowledged");
        assert_eq!(job.receipt["guestRunnerLaunchRequests"], 1);
        assert_eq!(
            fs::read_to_string(directory.join("events")).unwrap(),
            "status\nlaunch\nstatus\nstatus\n"
        );
        assert!(
            !fs::read_to_string(directory.join("arguments"))
                .unwrap()
                .contains("fixture-jit-secret")
        );
        assert!(
            !fs::read_to_string(directory.join("receipt.json"))
                .unwrap()
                .contains("fixture-jit-secret")
        );
        fs::write(directory.join("foreign"), b"").unwrap();
        assert!(
            provider
                .poll(&mut job, Instant::now() + Duration::from_secs(5))
                .is_err()
        );
        fs::remove_file(directory.join("foreign")).unwrap();
        fs::write(directory.join("exited"), b"").unwrap();
        assert_eq!(
            provider
                .poll(&mut job, Instant::now() + Duration::from_secs(5))
                .unwrap(),
            Some(0)
        );
        provider.collect_logs(&mut job).unwrap();
        assert_eq!(
            fs::read(directory.join("runner.log")).unwrap(),
            b"owned log\n"
        );
        assert_eq!(
            job.receipt["guestRunnerLog"],
            json!({"bytes":10, "truncated":false})
        );

        let arguments = fs::read(directory.join("arguments")).unwrap();
        job.receipt["vmProcess"]["identity"] = json!("foreign-process");
        let error = provider
            .poll(&mut job, Instant::now() + Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Windows VM process ownership changed; refusing local transport"
        );
        assert_eq!(fs::read(directory.join("arguments")).unwrap(), arguments);
    }

    #[test]
    fn runner_installation_inspection_never_recreates_a_partial_directory() {
        let scripts = installation_scripts(
            "C:\\work\\a'b",
            "C:\\source",
            &"a".repeat(64),
            Some("C:\\cache\\runner.zip"),
        );
        assert!(scripts.install.contains("'C:\\work\\a''b'"));
        assert!(scripts.install.contains("'cache-missing'"));
        assert!(scripts.install.contains("[IO.File]::Copy($c,$z,$false)"));
        assert!(
            scripts
                .inspect
                .contains("[IO.File]::ReadAllText($m) -ceq $h")
        );
        assert!(scripts.inspect.contains("'incomplete'"));
        assert!(!scripts.inspect.contains("New-Item"));
        assert!(!scripts.inspect.contains("Expand-Archive"));
    }
}
