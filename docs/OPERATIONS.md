# Host and controller operation

Use this guide to provision a VM host, manage repository enrollment and recover
owned jobs. Job authors can start with [local verification](LOCAL-VERIFICATION.md)
or [workflow eligibility](#workflow-eligibility). For launchd installation,
switches and rollback, use [Controller releases](CONTROLLER-RELEASE.md).

## Host setup

### Host tools

Install [VM Job Runner](../README.md#install) on an Apple Silicon macOS host
for VM execution. Install the tools for your chosen providers and workflows.

| Use                                          | Host tools                                                                 |
| -------------------------------------------- | -------------------------------------------------------------------------- |
| Local Git capture and Git source preparation | Git.                                                                       |
| Actions management and private source export | Authenticated `gh`.                                                        |
| Actions runner archive download              | System `/usr/bin/curl`.                                                    |
| macOS workers                                | Native Tart.                                                               |
| Windows workers                              | Parallels Desktop, `prlctl` and the [pinned ARM64 helper](#windows-arm64). |

Set `host.tart` to the native [Tart executable](https://github.com/openai/tart/releases/tag/2.43.0).
This release supports guest-agent execution and offline guest networking.
The Homebrew example points to the app executable rather than the shell launcher.
With another Homebrew prefix, append `/libexec/tart.app/Contents/MacOS/tart` to
`brew --prefix tart`.
Complete OS and Xcode setup in the appropriate guest. If an interrupted job
needs cleanup, run `recover` with its previous configuration before changing
the provider executable path.

### Configuration and first probe

Generate a private copy of the bundled example without overwriting
an existing host configuration:

```sh
(
  umask 077
  set -C
  vm-job-runner config-example >local.toml
)
```

[`config.example.toml`](../config.example.toml) is the bundled template.
`config-example` prints it unchanged, with disabled examples and placeholder
identities that require host-specific configuration. A checkout ignores its root `local.toml`
and `mise.local.toml`. Keep host configurations in private storage.

The example puts state, leases and receipts under
`~/Library/Application Support/vm-job-runner/state`. Keep this directory on internal
storage. Actions and direct verification must share its exact path. The example
Tart inventory is `~/.tart`. Windows storage is set by the Parallels profile's
`home`.

Keep the same execution domain and configured state path for all jobs using
those VMs.

Keep only the profiles and host resources you intend to use. A Parallels-only
configuration needs `host.state` and `host.prlctl`, without Tart paths or tools.
Set each Parallels profile's `os_build` to the integer Windows build number
expected in its configured baseline.
Omit `repositories` and `runner` on a host configured exclusively for local
verification and probes.

For an external Tart store, set `host.tart_volume_uuid` to the APFS **Volume UUID**
reported by `diskutil info` for the mounted volume. The pinned store must already
exist on that volume. While the volume is unavailable, the controller leaves
its macOS jobs and any Windows jobs using unavailable external storage queued.
A remount of the same
volume can change its device number. The stopped base still has to match its
registered path, inode and guest identifiers. Moving the files to another volume
requires verifying and recording the bases at the new location.

A profile with an immutable vendor `image` can fetch that image when it first
clones. A profile with a [prepared base](#macos-profile-adoption-and-storage-migration)
uses the exact identity of a stopped VM in its configured Tart inventory.

Validate a candidate configuration before touching host state. This mode uses
the same native TOML loader as ordinary `preflight` and can run without a
controller lease, VM tools or GitHub access. Use the [configuration reference](#configuration-reference) for supported
settings and the bundled template for starting values.

```sh
vm-job-runner --config local.toml preflight --config-only
```

On a new, dedicated host with no controller running, try the macOS probe:

```sh
vm-job-runner --config local.toml probe macos-26
```

The sample disables all Actions repositories and profiles. The explicit probe
checks the selected host executable before opening the shared controller state.
It does not enroll a repository or start the daemon. Replace the placeholder
Windows VM and snapshot IDs before any Windows probe.

### Configuration reference

Use `vm-job-runner --config PATH COMMAND` for configured commands. Quote paths
containing spaces. See [config.example.toml](../config.example.toml) for the
complete shape. The loader reports unknown keys by table.

**Host.** Set `host.state` to the private state directory. Tart needs `tart`
and `tart_home`. Parallels needs `prlctl`, plus `windows_source_helper` and
`windows_source_helper_sha256` for [execution](#windows-arm64). Optional
`tart_volume_uuid` pins the external Tart store. For Actions, `gh` selects an
absolute CLI path (defaults to PATH lookup). Set `poll_seconds` between 5 and
3,600 seconds (default: 30). See [workflow labels](#workflow-eligibility) and
[launchd](#run-under-launchd) for `runner_label`, `run_label_prefix` and
`launch_agent_label`.

**All profiles.** In `[profiles.NAME]`, set `provider` to `"tart"` or
`"parallels"`. Use lowercase letters and digits in hyphen-separated names.
`enabled` controls Actions (default: false). `path` prepends guest tool
directories and `environment` sets string values. `boot_timeout` and
`job_timeout` default to 300 and 3,600 seconds. Choose values from 1 to 86,400
seconds. Windows requires integers, as does the direct workspace command's
timeout.

**Tart profiles.** Choose `cpu` from 1 to 14 and `memory` from 1,024 to
32,768 MiB. Pin an `image` with an immutable `@sha256:…` digest or use a
prepared base. Set `os_major` for probes, prepared bases and Actions.
`tools_root` selects an absolute guest tool path. `clone_timeout` defaults
to 1,800 seconds. For a prepared base, set `tools_root` and configure the
`[profiles.NAME.prepared_base]` table with `name`, `manifest_sha256` and the
[stopped VM identity](#macos-profile-adoption-and-storage-migration). A base
derived from a vendor image repeats the profile's `image` pin in that table.
For a local Apple restore base, omit both image fields.

**Parallels profiles.** Supply `home`, `vm_name`, `vm_id`, `baseline`,
`os_build`, `work_root` and `workspace_root`. Use lowercase UUIDs for
`vm_id` and `baseline`, with braces only around the baseline UUID. Set
`dedicated = true` for names without the `vm-job-runner-` prefix. Optional
`git` (.exe), `runner_cache` and `tools_root` are absolute guest paths on a
local drive outside both job roots. See [Windows ARM64](#windows-arm64)
for guest preparation.

**Actions enrollment.** Under `[repositories."OWNER/REPO"]`, specify the
numeric `id`, workflow file paths in `workflows` and configured names in
`profiles`. `enabled` and `collect_artifacts` default to false. Set
`visibility`, `default_branch` and `events` for the expected
[workflow eligibility](#workflow-eligibility). Configure `source_manifest`
and nested `sources` together for [private dependencies](#private-dependency-enrollment).
Pin `url` and lowercase `sha256` under `[runner.macos]`, `[runner.windows]`
or both, for the official ARM64 runner releases used by the enabled
repositories' selected profiles.

Use absolute paths or paths starting with `~` for host settings. Host paths
must stay within their declared directory without parent traversal. To
read a host path from an environment variable, use the exact TOML value shown
below and export the variable to an absolute path before running VM Job Runner
or generating the LaunchAgent.

| Setting                      | TOML string value                          |
| ---------------------------- | ------------------------------------------ |
| `host.tart_home`             | `"${TART_HOME}"`                           |
| `host.windows_source_helper` | `"${VM_JOB_RUNNER_WINDOWS_SOURCE_HELPER}"` |
| Parallels profile `home`     | `"${VM_JOB_RUNNER_WINDOWS_VM_HOME}"`       |

The generated LaunchAgent saves only these explicitly referenced path variables.
Regenerate it to change their values. Use [preflight and probe](#configuration-and-first-probe)
to check the configuration and the actual guest separately.

## macOS profile adoption and storage migration

Use a separate candidate configuration and set `host.tart_home` to the absolute
path of its Tart inventory. Keep the same `host.state` to share the execution
lease. During a Tart storage move, retain the repository allowlists, runner
pins and Windows profiles.

A pinned vendor image can run directly. Use `prepared_base` when a project
needs a locally prepared VM with a sealed tool manifest.

### Create a candidate base

Run a project-owned [local plan](LOCAL-VERIFICATION.md#local-execution-api-and-cli)
with `publishBase` to install tools in an owned Tart clone and retain a new
stopped base. The selected profile must specify `os_major` and an absolute
guest `tools_root`. Start from its pinned vendor image or existing prepared
base. The guest account must be able to shut down macOS noninteractively with
`sudo -n /sbin/shutdown -h now`.

Keep the provisioning recipe and inputs outside controller state. Install and
check the tools, write `manifest.json` under `tools_root` describing their
inputs and revisions, and remove temporary setup files. Keep repositories,
credentials and runner registrations out of the resulting image. The runner
removes its lease-owned guest work directory before publication. Leave its
lease marker intact.

For example, in a private copy of the current configuration `provision.toml`, set
`tools_root = "/Users/admin/tools"` in the macOS 26 vendor image profile,
adjusting the path to its guest account. The following source-free recipe
installs a small executable and its manifest. Choose a new base name for each
candidate.

```sh
recipe=$(mktemp -d)
cat >"$recipe/provision.sh" <<'SH'
set -eu
tools_root=$1
mkdir -p "$tools_root"
cat >"$tools_root/example-check" <<'TOOL'
#!/bin/sh
set -eu
test "$(/usr/bin/uname -m)" = arm64
printf 'example-check 1\n'
TOOL
chmod 755 "$tools_root/example-check"
"$tools_root/example-check"
tool_sha256=$(shasum -a 256 "$tools_root/example-check" | cut -d ' ' -f 1)
printf '{"example-check":{"sha256":"%s"}}\n' "$tool_sha256" >"$tools_root/manifest.json"
SH
recipe_bytes=$(stat -f %z "$recipe/provision.sh")
recipe_sha256=$(shasum -a 256 "$recipe/provision.sh" | cut -d ' ' -f 1)

cat >"$recipe/plan.json" <<EOF
{
  "schema": 1,
  "commandInput": {
    "path": "$recipe/provision.sh",
    "bytes": $recipe_bytes,
    "sha256": "$recipe_sha256"
  },
  "steps": [
    { "argv": ["/bin/sh", "-s", "--", "{tools_root}"], "stdin": true, "timeout": 60 }
  ],
  "publishBase": { "name": "macos-26-example-v1" }
}
EOF
vm-job-runner --config provision.toml preflight --config-only
job_directory=$(vm-job-runner --config provision.toml run-local-plan macos-26 \
  --results "$recipe/results" --candidate-config candidate.toml <"$recipe/plan.json")
```

The execution lease is shared with local jobs and Actions. Publication follows
successful installation, checks and any requested collection and postprocessing.
The runner hashes the nonempty JSON manifest (an ordinary file of at most 1 MiB),
checks the optional `manifestSha256`, syncs the guest and observes clean shutdown
before cloning. The destination must be a new name. An existing base is
preserved. A failed or interrupted publication can require inspection of a
partial destination through the recovery receipt. When the recipe needs
additional files, supply a checksummed source TAR as for a regular local plan.

### Start from a local seed

For a VM created from an Apple restore image, complete the initial
[macOS setup](#macos-arm64) and shut it down cleanly. Read the stopped seed's
identity from the Tart inventory used by the runner.

```sh
vm-job-runner-receipt --tart-host-v1 fingerprint "$tart_home/vms/$seed"
```

Add `seed` to the plan's `publishBase` object with its local VM `name` and the
complete fingerprint as `identity`. Use a valid configured Tart profile with
the seed's observed `os_major`, desired `tools_root` and resource settings.
The seed overrides the profile's clone source for this plan. Provisioning
uses the same steps and does not require an existing tool manifest in the seed.
The published candidate has no vendor image provenance.

### Use an externally built Tart base

Packer or another image builder can prepare a local base directly in the
configured Tart inventory. Keep the build recipe and inputs, including the exact
SHA-256 of the final guest `tools_root/manifest.json`. The manifest must be an
ordinary, nonempty JSON file of at most 1 MiB. Shut down the candidate cleanly
and complete the build before capturing its fingerprint. Wait for native
acceptance before enabling an Actions profile.

Use a valid configuration template with the same `host.state` as the controller,
the candidate's `host.tart_home`, and a Tart profile with the candidate's
`os_major`, absolute guest `tools_root` and tool settings. Capture the
fingerprint in a private directory:

```sh
(
  umask 077
  set -C
  vm-job-runner-receipt --tart-host-v1 fingerprint "$tart_home/vms/$base_name" >base-identity.json
)
vm-job-runner --config template.toml candidate-config macos-27 \
  --local-base "$base_name" base-identity.json "$manifest_sha256" --output candidate.toml
vm-job-runner --config candidate.toml preflight --config-only
vm-job-runner --config candidate.toml probe macos-27
```

The command checks the exact fingerprint and stopped Tart inventory entry
without starting the guest. It writes a new mode-0600 configuration with
`prepared_base` in the chosen profile and removes that profile's previous
vendor `image` pin, if present. The template and VM are read-only inputs.
The probe takes the shared execution lease and boots a disposable clone. It
checks the manifest against the configured SHA-256 before running guest
inspection and records the observed digest in `preparedManifestSHA256`.
Retain the fingerprint and probe receipt alongside the build evidence.

### Verify and adopt the candidate

The result directory printed by `run-local-plan` contains `lease.json` and
`vm.log`. Retain the plan, exact provisioning inputs and finished receipt in
private maintenance storage. `provisioningInputs` records the exact plan digest
and the size and SHA-256 of supplied archives and command input.
`guestShutdownCompleted` records clean shutdown, and `publishedClone` includes
the base `name`, `manifest_sha256`, disk `identity` and vendor image provenance
when present.

The optional `--candidate-config OUTPUT` creates a new mode-0600 configuration
from the exact successful publication receipt. The output parent directory
must already exist, and the output name must be unused before provisioning.
If candidate configuration creation fails, the finished receipt and published
base remain available. For an earlier successful job, generate the configuration
separately instead:

```sh
(
  umask 077
  set -C
  vm-job-runner --config provision.toml candidate-config macos-26 \
    "$job_directory/lease.json" >candidate.toml
)
```

`candidate-config` requires a finished successful receipt matching the selected
configured profile and host storage settings. It prints an updated configuration
with the published `prepared_base` and its image provenance. Temporary plan
overrides of `path` and `environment` apply only to provisioning. Keep the
source configuration and the previous base available for rollback.

If relocating a previously prepared stopped base to another Tart inventory,
refresh its `identity` with the same `fingerprint` command at the new path.
The candidate still needs to pass verification with its recorded tool manifest.

1. Verify a fresh clone of each candidate and run representative checks for its
   intended consumers. Cover the project's native toolchain and any cold
   dependency setup. For the sample tool, use an existing Git workspace:

   ```sh
   vm-job-runner --config candidate.toml preflight --config-only
   vm-job-runner --config candidate.toml verify-workspace macos-26 \
     --workspace /absolute/path/to/project --results "$recipe/acceptance" \
     -- '{tools_root}/example-check'
   ```

   If a consumer pins the old manifest, update its approved value together with
   the profile after verifying the candidate.
2. Keep the original configuration, release and stopped Tart base for
   rollback. Use the [idle switch](CONTROLLER-RELEASE.md#switch-an-idle-host)
   to point launchd at the verified release and candidate configuration. Do
   not move controller state as part of the VM storage change. If state must be
   moved separately, recover outstanding jobs and stop the idle controller,
   then move its state intact and update every configuration that uses it.
3. [Verify the switched release](CONTROLLER-RELEASE.md#verify-and-roll-back)
   with self-hosted jobs for the affected profiles and consumers. Ensure each
   receipt's clone source identifies the candidate inventory. Local probes and
   UI tests provide separate evidence.
4. Retire the old base or inventory only after macOS CI works without it. Check
   the live configuration, process and outstanding recovery records for old
   base or storage references, and stop or finish any jobs that still use them.
   Delete only the identified stopped Tart VMs. For a storage migration, retire
   the old owned Tart storage after checking all VMs in it are stopped. Preserve
   unrelated storage, Parallels VMs, snapshots and their backups.

## Operation

### Start and recover the controller

Keep base images stopped and free of repositories, runner registrations and secrets.
Enable a profile only after its native OS checks pass. Enable a repository only
when its workflows' toolchains and source-access credentials are provisioned.
Select those ready profiles in each repository's `profiles` list. Before relying on
a profile for builds or UI tests, verify those workloads on the prepared guest.

```sh
vm-job-runner --config local.toml preflight
vm-job-runner --config local.toml probe macos-27
vm-job-runner --config local.toml probe windows-11
vm-job-runner --config local.toml serve --once
vm-job-runner --config local.toml serve
vm-job-runner --config local.toml recover
```

`serve --once` processes one queued eligible job and exits. It exits
immediately when no job qualifies. `serve` waits for more jobs. Stop with Ctrl-C
or SIGTERM. On shutdown the controller stops its worker, deletes a Tart clone or restores the
designated Windows baseline, and deregisters its runner. SIGKILL/power loss requires
`recover` (also run before every serve/probe). Both local and Actions jobs keep
their recovery receipts under the private `state/jobs` directory. A local job
writes `active-lease.json` before creating a VM and renames it to `lease.json`
after cleanup. A new local job or controller recovery uses that journal to
clean up a dead owner. Changed identities or incomplete cleanup block execution.
Recovery of a lost local job records a failure. Actions recovery can
retain a terminal GitHub conclusion after verifying the exact job and
runner. A live owner retains its lease, and a pending Actions receipt
requires controller recovery. Complete pending recovery with the original controller before upgrading for
access to its matching receipt and helper formats.
Recovery checks disk identity and PID/start-time/command identity before stopping
anything. VM Job Runner reads the private jobs directory for recovery and queue
diagnostics and rejects linked, replaced or conflicting records. Queue reports
use stable receipt snapshots and bounded owner process observations. Actions
recovery checks unfinished receipts before cleanup.
An unverified partial clone or changed identity needs inspection. Keep one state
directory per host.
If GitHub identity verification fails, recovery still cleans up its verified
local VM. The receipt stays pending with the verification error. Restore the
approved repository enrollment and GitHub access to retry runner cleanup.

If a stopped/lost guest cannot acknowledge cancellation, the controller waits for
normal cancellation and then force-cancels that same run attempt before removing
its busy registration. It never force-cancels a newer attempt or a VM with changed ownership.
Normal deadline/shutdown first gives the live worker time to acknowledge
cancellation. Lost workers can require GitHub's five-minute server cancellation
window. Incomplete provider cleanup blocks new execution.

Full `preflight` takes the execution lease, checks the native Tart executable
for enabled Tart profiles and verifies enabled repository identities. Use
`probe PROFILE` to check a specific provisioned guest, including a profile
disabled for Actions. Probes take the lease, recover pending jobs, and start a
disposable clone or the dedicated Windows VM.

Discovery selects the oldest eligible run from a complete GitHub inventory.
Consistent inventory and exact run/attempt eligibility are checked before
registration. For rejected candidates, read `queueRejection` in the receipt.
Use `host.poll_seconds` to set the interval for the enrolled repository count
and API budget. Incomplete inventories leave affected jobs queued.

### Diagnose a queued run

For a run that appears stuck in the queue, use the installed VM Job Runner
read-only diagnostic.

```sh
vm-job-runner --config local.toml queue-status OWNER/REPO RUN_ID
```

The diagnostic writes JSON to stdout. Exit status 0 means the diagnostic
completed, even if it found a queue stall. Invalid configuration or a GitHub API
error exits nonzero. It compares the direct run and its exact-attempt jobs with
the enrolled branch's workflow-run indexes for `queued`, `in_progress`, and `pending`. Each
index and the exact-attempt job list is bounded to three pages (300 entries),
and an incomplete or changing snapshot is reported explicitly. The report also
checks canonical repository identity, its configured visibility/default branch, and the
controller's repository, workflow, and profile allowlists.

Read `finding` first: `not_in_controller_index` means the direct API showed a
queued eligible job but the run was absent from all three complete lists.
`job_profile_not_allowed` means no queued job matched the permitted runner labels.
`worker_busy` means another execution was observed on the host. An incomplete
index or job list is inconclusive, even when no matching entry was seen.

An eligible job visible to discovery may still be waiting for selection.
The diagnostic reads local state without acquiring the execution lease. If the run is changing
state, repeat the diagnostic once after a polling interval. It reports the
current queue state, which can change as the job runs. The diagnostic does not dispatch or cancel runs,
restart the controller, or change local state.

### Run under launchd

For the first installation or a later switch, use [Controller releases](CONTROLLER-RELEASE.md).
It stages and verifies a versioned release and plist before installing it.

The generated agent uses a fixed `PATH`. Homebrew and macOS system directories
keep their precedence, with the Nix system profile `/run/current-system/sw/bin`
as a fallback. Set an absolute [`host.gh`](#github-access) to select a different
GitHub CLI without changing which other tools the agent finds.

The agent uses standard scheduling so native guest-control subprocesses do not
inherit launchd's Background resource class. It still releases the execution
lease while idle.

For a new installation, set `host.launch_agent_label` to use your own launchd
identity. Omitting it uses `com.naviapps.vm-job-runner`. Keep the same label when
switching an existing controller. Follow the [idle switch procedure](CONTROLLER-RELEASE.md#switch-an-idle-host)
for service inspection and shutdown.
launchd opens `~/Library/Logs/vm-job-runner/controller.log` before the controller starts,
so the log stays in the user Library even when VMs are on an external disk.
Stop the agent before manual `probe`, `recover` or `serve --once` operations.
The daemon lease permits only one poller. A separate execution lease serializes
Actions and local VM jobs. Idle polling releases it for `verify-workspace`.
A busy execution fails locally before creating a VM or result.
Recreate the agent when changing its immutable release or config path. The
generated plist contains no credentials and leaves host power and security
settings to the operator.

### Receipts and artifacts

Receipts and VM/runner output live in the configured state directory. Each receipt identifies
the exact repository ID, source SHA, run, attempt, job, VM and runner.
`controllerSHA256` records the running executable's SHA-256. Successful
runner exit alone is not job success: GitHub's terminal conclusion is authoritative.
Both providers allow up to 90 seconds for GitHub's terminal result to propagate
after runner exit, within the overall job deadline.
Job timeout and boot timeout are separate. Tart guest readiness and prepared-tool
manifest verification share one boot deadline. No source checkout, host folder,
clipboard, audio or USB sharing is configured. No GitHub artifact/cache upload is
added by this controller. Retain or remove local logs under the owner's retention policy.

Repositories can explicitly enable local artifact collection. A workflow writes
its native results/packages below `VM_JOB_RUNNER_ARTIFACTS_DIR`. After GitHub reports a terminal
job result, the controller retains a checksummed ZIP beside the local receipt before
restoring the guest. The host enforces a 64 MiB transfer limit and publishes only a
complete archive at a fresh path. Symlinks also reserve the destination. Project
acceptance verifies the retained output separately.

Collection rejects path escapes, links and conflicting names. Keep caches
outside the artifact directory. The receipt preserves GitHub's terminal
conclusion if collection fails. Read the separate controller outcome and VM
cleanup fields and inspect `vm.log` for collection diagnostics.

See [Windows Actions artifact recovery](WINDOWS-TRANSPORT.md#recover-actions-artifacts)
for interrupted jobs and [Windows transport and acceptance](WINDOWS-TRANSPORT.md)
for guest runner ownership and lifecycle checks.

## GitHub access

Authenticate `gh` on the host as the controller user. A launchd service
needs access to that authentication in its service environment. The generated
plist includes only explicitly configured path variables. Set `host.gh` to an
absolute executable path
to use the same CLI for controller API requests, private dependency sources and
the controller's maintenance commands. The default resolves `gh` on `PATH`.
A dedicated GitHub App installation token
or fine-grained token can be supplied to `gh` through `GH_TOKEN`, restricted to the
selected repositories: repository Administration write for JIT runner
registration/removal, Actions write for cancellation/readback, and Metadata read.
For private dependency sources, grant the host credential Contents read on each
private repository whose pin files or source the controller reads.
Existing host CLI authentication also works for supervised setup. Do not give the
management credential to a guest, a workflow secret, a command-line argument or a
base image. The controller transmits a one-job JIT configuration through stdin.
The official runner clears its environment input before running the job.
Workflow checkout uses its own `GITHUB_TOKEN`. For cross-repository checkout,
use an authorized read-only credential or the source archive below. Update a
runner archive's official URL and SHA-256 together. VM Job Runner verifies host-cached
archives against the configured digest and repairs a mismatched cache with a
verified download. An interrupted download or a mismatched replacement leaves the
existing cache file in place.

Prepared guests can supply the official archive at `runner_cache\<sha256>.zip`
on Windows or `tools_root/runner-cache/<sha256>.tar.gz` on macOS. A hit avoids transfer from the host, but the worker
still copies the archive into a fresh private job directory and verifies its hash
before extraction. The worker falls back to transfer when the guest cache is
absent. An unsafe or corrupt cache fails the job. Runner registration is ephemeral for every Actions job.

### Private dependency enrollment

To deliver Git dependencies, set `source_manifest` in the enrolled project's
host configuration. Each source entry binds a GitHub repository to its numeric
ID, expected visibility and default branch. For example, add these settings to
the corresponding tables in the host configuration.

```toml
[repositories."example/desktop-app"]
# Keep the project's existing ID, workflows and profiles here.
source_manifest = "ci/sources.json"

[repositories."example/desktop-app".sources."example/build-tools"]
id = 2
visibility = "private"
default_branch = "main"
```

Commit the manifest at that project-relative path. Map each enrolled GitHub
repository's exact HTTPS clone URL to its full lowercase commit SHA. This binds
host-authenticated fetches to the URLs approved by the enrollment.

```json
{
  "https://github.com/example/build-tools.git": "0123456789abcdef0123456789abcdef01234567"
}
```

The host reads the manifest at the workflow's exact commit, validates the
repository identities and fetches the approved pins with its `gh` credential.
The guest restores each verified pack to a job-local bare repository and rewrites
the enrolled HTTPS URL to that repository. The workflow receives
`VM_JOB_RUNNER_SOURCE_MANIFEST` pointing to `sources/manifest.json` with each captured
`revision`, `pack` filename and `sha256`. Projects can use the same pins for
[local execution](LOCAL-VERIFICATION.md#prepare-private-source-inputs).

### Workflow eligibility

Only allowlisted workflows in selected repository IDs and exact ARM64
profile/run/attempt labels are eligible. Each repository selects its expected
`visibility`, `default_branch` and `events`. The defaults are private, `main`,
and push/manual runs. Explicit scheduled runs and public repositories are also
supported. The allowlist excludes fork, PR and workflow-run events. Each eligible run must
originate in the enrolled repository on its expected default branch.

`host.runner_label` defaults to `vm-job-runner` and `host.run_label_prefix` defaults to
`vm-job-runner-run`. For example, a macOS job using those defaults and a `macos-26`
profile selects:

```yaml
runs-on:
  - self-hosted
  - macOS
  - ARM64
  - vm-job-runner
  - macos-26
  - ${{ format('vm-job-runner-run-{0}-{1}-{2}', github.run_id, github.run_attempt, 'macos-26') }}
```

All labels must match exactly. Give each profile one job per workflow run. The
run-specific label prevents an unrelated queued run from claiming a new VM.
Use the configured `self-hosted` labels for VM jobs. Repository
identity, visibility and default-branch changes fail closed until enrollment
is updated.

For a Windows job, use `Windows` and the enrolled Windows profile in both
profile labels. Ask the host owner for the enrolled workflow, profile names
and label values before changing `runs-on`. The workflow supplies its own
checkout, build and test steps. For working checkout, lifecycle and
provider-specific shell examples, see the [reference workflow](../.github/workflows/runner-check.yml).
Write retained output to
`VM_JOB_RUNNER_ARTIFACTS_DIR` if the host owner enabled
[collection](#receipts-and-artifacts). When the repository uses
[private source delivery](#private-dependency-enrollment), use
`VM_JOB_RUNNER_SOURCE_MANIFEST` for the restored source evidence. Tart Actions
jobs also receive `VM_JOB_RUNNER_TOOLS_ROOT` when configured and
`VM_JOB_RUNNER_PREPARED_MANIFEST_SHA256` when a prepared base was verified.

### Native lifecycle check

Use the [runner lifecycle workflow](../.github/workflows/runner-check.yml) from
an enrolled controller. It runs only by manual dispatch. Enroll
`.github/workflows/runner-check.yml` for `workflow_dispatch`. Its label inputs
match the bundled defaults. For a controller with custom labels, enter the
values from `host.runner_label` and `host.run_label_prefix` when dispatching.

Before dispatching, confirm the host owner has authorized the selected profile
and that the controller can take the execution lease. A Windows profile must
refer to the designated VM and its clean baseline. Use the success case to
verify normal execution, the failure case to observe the guest's nonzero exit,
and the wait case to observe cancellation after the job has started. The macOS
success case also runs the Rust checks, including the installed CLI fixture.
[Source CI](../.github/workflows/check.yml) covers documentation, shell and
workflow lint.

Check both the GitHub conclusion and the controller receipt for runner
deregistration and VM cleanup. For an unfinished receipt, follow the
[interrupted-job recovery procedure](#start-and-recover-the-controller).

## Platform boundary

### macOS ARM64

Use a pinned ARM64 [Tart vendor image](https://tart.run/quick-start/#vm-images) with a
working guest agent, such as the image in the macOS 26 example profile. For a
custom toolchain, follow [candidate base creation](#create-a-candidate-base).
To [start from a reviewed Apple restore image](https://tart.run/quick-start/#creating-a-macos-vm-image-from-scratch),
create a dedicated seed VM with the native Tart executable and the inventory
configured in the candidate host settings.

```sh
tart='/absolute/path/to/tart.app/Contents/MacOS/tart'
tart_home='/absolute/path/to/tart-inventory'
seed=macos-arm64-seed
TART_HOME="$tart_home" "$tart" create --from-ipsw=/absolute/path/to/restore.ipsw "$seed"
TART_HOME="$tart_home" "$tart" run "$seed"
```

Finish macOS setup in the guest with a dedicated non-root account. Install
the [Tart guest agent](https://github.com/openai/tart-guest-agent) so Tart can
execute commands after login. With Homebrew use
`brew install openai/tools/tart-guest-agent`. Install the vendor's
[LaunchAgent plist](https://github.com/cirruslabs/macos-image-templates/blob/main/data/tart-guest-agent.plist)
under `~/Library/LaunchAgents`. In `ProgramArguments`, use the installed agent
path and `--run-rpc`. Set `WorkingDirectory` to the guest account's home.
Load it in that account with
`launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/org.cirruslabs.tart-guest-agent.plist"`.
The guest account must log in after each boot, including when the controller
starts a headless clone. Enable automatic login for that isolated account if
needed. From a second host terminal, confirm `tart exec` can run `/usr/bin/id -u` as the
non-root account, `/usr/bin/uname -m` returns `arm64`, and
`/usr/bin/sw_vers -productVersion` reports the intended OS.
Complete any required OS setup and agreements in the guest. When the seed is
ready, shut it down through macOS and use the [local seed](#start-from-a-local-seed)
procedure to create a prepared base.

Profiles that install Git source archives need `/usr/bin/git` from the
guest's selected Xcode or Command Line Tools. Build the reviewed native
controller for ARM64 and a macOS deployment target that the oldest selected
guest supports. Before boot, the controller captures
the executable and archive bytes, validating the executable's architecture and
deployment target. The guest checks both transferred files before publishing
Git URL rewrites.

Set `path` and `environment` for tools required by both Actions and
`verify-workspace`. For example, a guest with Homebrew tools and Xcode can use
the following settings in its existing macOS profile.

```toml
[profiles.macos-26]
path = ["/opt/homebrew/bin"]

[profiles.macos-26.environment]
DEVELOPER_DIR = "/Applications/Xcode.app/Contents/Developer"
```

Set `tools_root` to use the `{tools_root}` placeholder in a local command or
to configure a [prepared base](#macos-profile-adoption-and-storage-migration).
Verify the profile with the [independent project example](../examples/minimal/README.md)
and follow the [readiness checks](#start-and-recover-the-controller) before
enabling it for Actions.

### Windows ARM64

Use a **dedicated Parallels VM** with stable hardware identity, a licensed and
activated OS, installed tools and a clean, powered-off baseline. Use a
[Parallels edition with `prlctl` support](https://kb.parallels.com/en/129781).
Open Parallels Desktop as the controller user and complete any first-run prompts
before probing. If `prlctl` cannot initialize in unattended mode, open Parallels
Desktop in that user's logged-in session and confirm that `prlctl list -a` sees
the designated stopped VM before retrying. If converting an existing VM, keep a
backup until the replacement passes native acceptance. Set `dedicated = true`
explicitly if its registered name does not start with `vm-job-runner-`. Jobs
restore the configured baseline, so keep interactive work in a separate VM.

Enable Parallels guest control and preserve Windows activation. The runner
checks the following fields in `prlctl list -i -j` before startup. See the
[sharing policy](../src/windows_host_policy.rs).

- Disable `Host Shared Folders`, `Guest Shared Folders`, `Shared Profile` and
  `SmartMount`.
- Turn off `Shared clipboard mode`, `Shared cloud`, `Host-to-guest apps sharing`
  and `Guest-to-host apps sharing`.
- Turn off `Automatic sharing cameras`, `Automatic sharing bluetooth`,
  `Automatic sharing smart cards` and `Automatic sharing gamepads`.
- Turn off `Share host location` and `Public SSH keys synchronization`.
- Remove or disable the sound device (`Hardware.sound0`).
- Keep `TPM enabled` set to `yes` and `EFI Secure boot` set to `on`.

Boot readiness waits for a logged-in, unlocked input desktop as well as guest
control. An early PowerShell response alone does not make the desktop ready.
Prepare the native session and its login, lock and sleep policies as the VM
owner. The controller keeps the system awake for the lifetime of a job. For
offline Git source delivery, install
[Git for Windows](https://gitforwindows.org/) and set `git` to the executable's
absolute path. Build the native ARM64 guest helper from the same reviewed
VM Job Runner revision. From that checkout on Windows ARM64, use PowerShell 7.4 or
later with `rustup` and the ARM64 MSVC build tools installed. The controller
uses PowerShell for guest transport and the helper for native runner supervision,
local commands, source ZIP transfer, and artifact collection.

```powershell
./scripts/build-windows-helper.ps1
```

[The script](../scripts/build-windows-helper.ps1) installs the Rust toolchain pinned in [rust-toolchain](../rust-toolchain),
runs the helper tests, builds `target/aarch64-pc-windows-msvc/release/vm-job-runner-source-pack.exe`,
checks its protocol, and prints its lowercase SHA-256.

The [source checks](https://github.com/naviapps/vm-job-runner/actions/workflows/check.yml)
run the same script and retain the tested ARM64 helper for successful main pushes.
Verify that the run's event is `push`, its head SHA is the reviewed revision,
and its conclusion is `success`. Download only the artifact from that run and
compare the local SHA-256 with the hash in its Windows helper build log.

```sh
gh run view --repo naviapps/vm-job-runner RUN_ID --json event,headSha,conclusion
gh run download --repo naviapps/vm-job-runner RUN_ID --name vm-job-runner-source-pack-arm64 \
  --dir /absolute/path/to/new-helper-directory
shasum -a 256 /absolute/path/to/new-helper-directory/vm-job-runner-source-pack.exe
```

Copy the reviewed executable to the controller. Set
`host.windows_source_helper` to its absolute path and
`host.windows_source_helper_sha256` to its lowercase SHA-256. VM Job Runner
validates the native ARM64 executable and digest while capturing the exact
bytes for transfer before acquiring the Windows worker. The guest checks the
protocol before using the helper. With the example profile, create empty
work and workspace directories.

```powershell
New-Item -ItemType Directory -Force -Path 'C:\vm-job-runner\work', 'C:\w'
```

Install the tools each project requires and set the profile's `path` and
`environment` for local and Actions jobs. Windows jobs also prepend the
configured Git directory when present. For example, this profile adds an
operator-installed bin directory and enables backtraces for Rust programs.

```toml
[profiles.windows-11]
path = ['C:\vm-job-runner\tools\bin']

[profiles.windows-11.environment]
RUST_BACKTRACE = "1"
```

The official ARM64 runner is installed in a
new private work directory for each job. Do not seal sources or runner credentials
into the baseline. Keep `workspace_root` short (for example `C:\w`): GitHub nests
repository names inside it, and SDK artifacts add deep framework paths. Git's
long-path setting is isolated in a per-job config file. The profile's `work_root` must
exist and be empty in the stopped baseline. Its `workspace_root` must be empty
if present.

### Publish a Windows baseline

While preparing the guest, read its Windows build number in PowerShell. Use the
result as the integer `os_build` in the [private profile](#configuration-reference).
See the [Windows operating system properties](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-operatingsystem).

```powershell
(Get-CimInstance Win32_OperatingSystem).BuildNumber
```

After installing and checking tools, disconnect setup media, remove setup
inputs and recheck isolation. Shut down the guest cleanly. Register it in
Parallels for the controller user and create a powered-off baseline snapshot.
Inspect the designated VM and its snapshots from the host with the read-only
commands in the [Parallels CLI reference](https://download.parallels.com/desktop/v19/docs/en_US/Parallels%20Desktop%20Command-Line%20Reference.pdf#page=14).

```sh
prlctl='/absolute/path/to/prlctl'
vm_id='DEDICATED_VM_UUID'
"$prlctl" list -i -j "$vm_id"
"$prlctl" snapshot-list "$vm_id" -j
```

Use the listed `ID`, `Name` and `Home` for `vm_id`, `vm_name` and `home`.
Confirm the VM's `State` is `stopped`. Use the designated snapshot's GUID for
`baseline` and confirm its `state` is `poweroff`. The runner restores that
snapshot after each job.

```sh
vm-job-runner --config local.toml preflight --config-only
probe_directory=$(vm-job-runner --config local.toml probe windows-11) &&
  cat "$probe_directory/receipt.json"
```

The probe checks native guest identity and desktop readiness. Its receipt
records `state` as `finished` and `outcome` as `passed` after successful cleanup.
Run the [independent Windows project example](../examples/minimal/README.md#windows-guest)
or [project-native acceptance](LOCAL-VERIFICATION.md#local-windows-arm64-acceptance).
Use the result directory printed by that run to verify its finished lease.

```sh
vm-job-runner-receipt /path/to/project-result/lease.json --require-success
```

Check the project's results. In its `lease.json`, compare `vmIdentity.id` and
`restoredBaseline` with the expected VM and snapshot UUIDs. Retain the old
baseline until native acceptance passes. Before enrolling the profile, verify
the intended tools. Before relying on it for Actions, run a [self-hosted lifecycle check](#native-lifecycle-check).
