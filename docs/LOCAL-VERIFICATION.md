# Local verification

Use a [configured profile](OPERATIONS.md#configuration-and-first-probe) with
the tools your guest command needs. Run the [minimal example](../examples/minimal/README.md)
for a complete macOS and Windows check. For a caller-supplied archive or multiple
steps, use a [JSON plan](#local-execution-api-and-cli).

## Direct development feedback

```text
vm-job-runner --config PATH verify-workspace PROFILE --workspace DIRECTORY --results DIRECTORY [OPTIONS] -- COMMAND [ARGUMENTS ...]
```

Select the root of a Git worktree. VM Job Runner captures tracked files and unignored
working files, including dirty edits, without changing HEAD or the index. Exclude
files using `.gitignore` or the repository's `info/exclude`. Capture ignores system
and global Git configuration, including a global `core.excludesFile`. Use
non-overlapping directories for the workspace and `--results`, such as siblings.
Keep results outside controller state. Every invocation captures fresh source and
runs the command. Write artifacts to `VM_JOB_RUNNER_ARTIFACTS_DIR` to retain them
after success or failure when collection succeeds.

| Option                                 | Effect                                                                                                                                                                        |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--timeout SECONDS`                    | Guest command limit from 1 to 86,400 seconds. Defaults to the profile's `job_timeout` or 3,600 seconds.                                                                       |
| `--maximum-bytes BYTES`                | Individual limit for workspace files, the dependency archive and stdin. Range 1 byte to 64 MiB, default 64 MiB. Archive transport has its own bound.                          |
| `--expect-content-sha256 SHA256`       | Check the captured source bytes before boot. See [source identity](#verify-the-captured-source).                                                                              |
| `--expect-snapshot-sha256 SHA256`      | Check complete snapshot identity before boot on Tart. Choose one of the two source expectations.                                                                              |
| `--sources ZIP --source-manifest PATH` | Install [pinned Git dependencies](#prepare-private-source-inputs). Supply both options, with a workspace-relative manifest path. Windows also needs the profile's `git` path. |
| `--announce-job-directory`             | Print the active state path before VM creation.                                                                                                                               |
| `--guest-offline`                      | Disconnect [Tart guest networking](#run-tart-without-guest-networking).                                                                                                       |
| `--guest-stdin FILE`                   | Replay a regular file as [Tart guest input](#supply-standard-input).                                                                                                          |

The command receives literal arguments after `--`. Use an absolute guest
`.exe` or `.com` path on Windows. Use [path placeholders](#local-execution-api-and-cli)
for job-local paths, and the profile's `path` and `environment` to select guest tools.

### Observe a run

For long runs, add `--announce-job-directory` before `--`. After recording the
lease and before creating the VM, the runner prints `Job directory: PATH` to
standard error. Use that state directory to follow `vm.log` from another
terminal. Once cleanup finishes, standard output prints the exported job
directory under `--results`. If cleanup fails, it prints the active state
directory with the recovery journal and log.
For a lost Windows command response, see [local native commands](WINDOWS-TRANSPORT.md#local-native-commands).

### Supply standard input

For Tart, pass `--guest-stdin FILE` before `--` when a command reads from standard
input. For example, send a shell script kept outside the source workspace.

```sh
vm-job-runner --config local.toml verify-workspace macos-26 \
  --workspace /absolute/path/to/sdk --results /absolute/path/to/results \
  --guest-stdin /absolute/path/to/guest-check.sh \
  -- /bin/sh -s -- '{workspace}'
```

The host runner copies a regular file's exact bytes before acquiring the
VM lease and applies `--maximum-bytes` to this input separately. The
`workspace.commandInput` field in `lease.json` records only the byte count and
SHA-256. Source checks cover the workspace. Supply the stdin file for each run.
For these runs, local recovery records a digest of the owner process identity
instead of its command line. Use this version of the runner to recover an
interrupted `--guest-stdin` run.

## Verify the captured source

To require previously recorded source content, pass `--expect-content-sha256 SHA256`
before `--`. Use `workspace.source.contentSha256` from `lease.json`, the same digest
provided to the guest as `VM_JOB_RUNNER_SOURCE_FINGERPRINT`. The receipt also records a
broader `workspace.source.fingerprint` that includes Git and index metadata.
The host runner reads and rechecks the local Git selection, index, and
actual file bytes before packaging or acquiring the VM lease. It determines
whether the index or worktree differs from the recorded commit without running
project filters or hooks. A content match binds the captured file map, including dirty files. The receipt preserves
the dirty and index state and each captured file's hash. The guest receives the
observed Git `HEAD` as `VM_JOB_RUNNER_SOURCE_COMMIT`. Producer reports can use that
commit and `VM_JOB_RUNNER_SOURCE_FINGERPRINT` together without copying Git metadata.

For a direct Tart run, preview the exact source identity with
[the host CLI](../README.md#install).

```sh
vm-job-runner snapshot-workspace /absolute/path/to/sdk
```

The report contains `snapshotSha256`, which binds the commit, dirty flag,
`contentSha256`, file and byte counts, and the `sourceFiles` descriptor. The
preview reads the workspace without creating an archive or acquiring a lease.
If you save the report, keep it outside the workspace.

Copy `snapshotSha256` from a trusted preview and pass it before `--`:

```sh
vm-job-runner --config local.toml verify-workspace macos-26 \
  --workspace /absolute/path/to/sdk --results /absolute/path/to/results \
  --expect-snapshot-sha256 SNAPSHOT_SHA256 \
  -- /usr/bin/make check
```

The runner compares that digest with its fresh capture before packaging or
acquiring the lease. The preview's byte limit applies to captured source files.
The run also checks the archive and VM profile.
For a repeat run, use `workspace.source.snapshotSha256` from a trusted, finished
direct Tart `lease.json`. The digest is available even if the guest command
failed. Supply the command and any stdin file or offline source ZIP again.
Older receipts and previews remain readable. For a record without
`snapshotSha256`, use its `contentSha256` with `--expect-content-sha256` to check
the files, or preview the same trusted source to obtain the snapshot digest.

The captured tree has no Git metadata. These direct-workspace variables let
a guest program identify its input and choose where to put results.

| Variable                            | Value                                                                                                                           |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `VM_JOB_RUNNER_ARTIFACTS_DIR`       | Job-local output directory collected by VM Job Runner.                                                                          |
| `VM_JOB_RUNNER_SOURCE_COMMIT`       | Observed Git HEAD of the source workspace.                                                                                      |
| `VM_JOB_RUNNER_SOURCE_FINGERPRINT`  | Captured file content SHA-256, also recorded as `workspace.source.contentSha256`.                                               |
| `VM_JOB_RUNNER_SOURCE_FILES`        | Absolute path to `.vm-job-runner-source-files.json`, a version 1 selection with a sorted `files` array of captured POSIX names. |
| `VM_JOB_RUNNER_SOURCE_FILES_SHA256` | SHA-256 of the selection file's bytes.                                                                                          |
| `VM_JOB_RUNNER_SOURCE_MANIFEST`     | Installed Git source manifest path when supplied via `--sources`.                                                               |

The selection file is limited to 16 MiB. Use it for input enumeration even if
the guest creates files later in the run. Use the content fingerprint or the
[guest verifier](#verify-source-inside-tart) to attest source bytes. Keep the
reserved selection file name free in the workspace. Windows omits validated
macOS framework links and records each omission. Its selection lists only
transferred files. Other Windows source links, submodules and unresolved Git
index entries are rejected. A source or index change during capture requires a
fresh run.

### Verify source inside Tart

An owned Tart acceptance check can run the matching `vm-job-runner-receipt` executable
before and after its command. Use a reviewed macOS arm64 executable from the same
VM Job Runner revision as the host. Keep it outside the captured source root. Pass
the exact commit, content SHA-256 and selection SHA-256 from the trusted host plan
(`commit`, `contentSha256` and `sourceFiles.sha256` in the preview).

For a direct Tart run, supply the executable as [command input](#supply-standard-input)
and stage it in a temporary guest directory:

```sh
vm-job-runner --config local.toml verify-workspace macos-26 \
  --workspace /absolute/path/to/sdk --results /absolute/path/to/results \
  --expect-snapshot-sha256 SNAPSHOT_SHA256 \
  --guest-stdin /trusted/macos-arm64/vm-job-runner-receipt \
  -- /bin/sh -c '
    set -eu
    helper=$(/usr/bin/mktemp -d /tmp/vm-job-runner-verify.XXXXXXXX)
    trap "/bin/rm -f $helper/receipt; /bin/rmdir $helper" EXIT
    /bin/cat > "$helper/receipt"
    /bin/chmod 700 "$helper/receipt"
    "$helper/receipt" --verify-selected-source-v1 "$@"
    status=0
    /usr/bin/make check || status=$?
    "$helper/receipt" --verify-selected-source-v1 "$@" .build
    exit "$status"
  ' source-check '{workspace}' COMMIT CONTENT_SHA256 SELECTION_SHA256 67108864
```

The byte limit applies to selected source files and link targets. The verifier
checks the guest's source metadata, selected bytes, executable bits and link
targets without Git or network access. It rejects unexpected paths by default.
Each optional directory argument allows one exact, source-relative generated
directory. The verifier skips its contents and still checks all selected files.
These checks attest the tree at each invocation. A matching check exits zero and
prints a JSON summary. A mismatch exits 2 with a diagnostic on standard error.
This command applies to Tart source snapshots. Windows transport can omit
framework links and has a different filesystem contract.

## Prepare private source inputs

Create a JSON file inside the workspace that maps each Git repository's HTTPS
clone URL to a full lowercase commit SHA. Use the same URLs as the project's
dependencies. For example, `ci/git-pins.json` could contain these two entries.
Replace the sample URLs and SHAs with the addresses and commits you use.

```json
{
  "https://git.example.org/platform/build-tools.git": "0123456789abcdef0123456789abcdef01234567",
  "https://forge.example.net/widgets/core.git": "89abcdef0123456789abcdef0123456789abcdef"
}
```

Supply an existing local checkout or bare mirror for each URL. Each checkout
must contain its pinned commit, which can be unpublished. VM Job Runner exports
the pinned commit and its tree offline, including when the working tree has edits.

```sh
vm-job-runner prepare-local-sources /absolute/path/to/sdk \
  --source-manifest ci/git-pins.json \
  --repository https://git.example.org/platform/build-tools.git=/absolute/path/to/build-tools \
  --repository https://forge.example.net/widgets/core.git=/absolute/path/to/core \
  --output /absolute/path/to/sources.zip
```

The command captures the pin file, validates the repository mapping, verifies Git
packs in bounded batches, and writes them to the ZIP in URL order. It verifies the
staged checksum and rechecks the pin file's identity before publishing to a new
path outside the workspace and dependency repositories. It prints the published
path. Keep archives containing private source in private storage.

`prepare-local-sources` works without a host configuration. Add `--receipt` to
obtain the archive's byte count, SHA-256 and Git source manifest alongside its
publication receipt. Use this metadata to submit an archive in a
[local execution plan](#local-execution-api-and-cli).

Pass the archive and the same pin file together before `--`. Direct execution uses
local mirrors without injecting credentials or fetching private dependencies.
It retains the host-verified ZIP through transfer. The guest checks its length
and checksum before creating any mirrors.

```sh
vm-job-runner --config /absolute/path/to/local.toml verify-workspace macos-26 \
  --workspace /absolute/path/to/sdk --results /absolute/path/to/results \
  --sources /absolute/path/to/sources.zip --source-manifest ci/git-pins.json \
  -- /usr/bin/make check
```

Like controller preparation, the ZIP contains `manifest.json` and numbered Git
packs. Offline archives use Stored or Deflated ZIP members, and the manifest can
be up to 16 KiB. Before VM work, the host freezes the ZIP and checks size, hashes and exact
pins from the captured pin file, including dirty edits. The runner extracts one
verified pack at a time, and Git checks its commit and tree in a temporary bare
repository. The workspace and ZIP must each fit `--maximum-bytes`. Regenerate older
bundle archives from their original pins and local repositories using the command above.

Under the lease, each provider installs the archive before execution. The local
mirrors resolve canonical URLs using job-private `GIT_CONFIG_GLOBAL`,
`GIT_CONFIG_NOSYSTEM=1`, `GIT_TERMINAL_PROMPT=0` and `VM_JOB_RUNNER_SOURCE_MANIFEST`.
The direct run records the archive digest and resolved sources in
`lease.json` under `workspace.sources`, and the selected helper digest in
`workspace.sourceHelperSHA256`. These captured inputs are available even if the
guest could not start. Temporary inputs are retired after execution.

Callers with their own archive format can use the host Git pack functions in the
[local execution API](#local-execution-api-and-cli).

## Run Tart without guest networking

Use `--guest-offline` before `--` when a direct Tart check must run without guest
network access. Tart must support `tart run --net-fd`. The command checks for that option
before cloning. The guest's Ethernet has one
private local endpoint that discards frames. The Tart guest agent still carries
commands, source archives and artifacts. Supply tools and dependencies ahead
of time using a prepared base and, when needed, a [Git source archive](#prepare-private-source-inputs).

This option restricts the guest Ethernet. Host image retrieval may still use
the network.
The lease receipt records `guestNetwork` after the guest agent is ready, including
whether the endpoint closed during cleanup. Windows does not accept this flag.
Normal Tart jobs and Actions keep their usual networking.

## Prepared guest environments

Use [candidate base creation and adoption](OPERATIONS.md#macos-profile-adoption-and-storage-migration)
to record the identity and tool manifest of a prepared macOS base. The profile
checks the stopped base's disk identity before cloning and its
`tools_root/manifest.json` before project code. A missing or changed base or
manifest fails the job. The guest is always a separate clone.

For Windows, follow the [baseline setup](OPERATIONS.md#windows-arm64) and
[baseline publication procedure](OPERATIONS.md#publish-a-windows-baseline). Source-only caches
and public tool bases have separate provenance and must not be interchanged.

On macOS and Windows, set profile `path` and `environment` to select project
tools and any caches prepared by the operator. Cleanup discards job changes.

## Local execution API and CLI

Use [`vm-job-runner verify-workspace`](../README.md#run-an-independent-project) to
run a command from a Git workspace. It captures the workspace automatically.
For an archive prepared and validated by the caller, submit a version 1 JSON
plan to `vm-job-runner run-local-plan`:

```sh
vm-job-runner --config /absolute/path/to/local.toml run-local-plan macos-26 \
  --results /absolute/path/to/results <plan.json
```

For example, a Tart plan for a source TAR containing the project files at its
root can have the following structure. Supply the actual archive path, byte
count and lowercase SHA-256.

```json
{
  "schema": 1,
  "context": { "project": "tooling-check" },
  "source": {
    "kind": "tar",
    "path": "/absolute/path/to/source.tar",
    "bytes": 10240,
    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
  },
  "steps": [
    {
      "argv": [
        "/bin/sh",
        "-c",
        "mkdir -m 700 \"$1\"; exec /usr/bin/make check",
        "check",
        "{artifacts}"
      ],
      "cwd": "{workspace}",
      "env": { "VM_JOB_RUNNER_ARTIFACTS_DIR": "{artifacts}" },
      "timeout": 900
    }
  ],
  "collect": { "kind": "tart", "root": "artifacts", "timeout": 300, "maximumBytes": 67108864 }
}
```

Pass `--config PATH` before the command. The runner accepts a plan up to 16 MiB.
Use a checksummed `tar` source for Tart or a [`zip` source for Parallels](#local-windows-arm64-acceptance).
Only source-free Tart `publishBase` recipes may omit `source`. Keep exported results outside controller state. Local and Actions jobs share
the [execution lease](OPERATIONS.md#start-and-recover-the-controller). The
runner publishes results after cleanup with an atomic rename. If export fails,
the canonical receipt and log remain in controller state.

Each step requires explicit `argv` and a positive `timeout` in seconds. `cwd`
selects a guest directory and `env` applies string values or removes variables
with null values. Profile `path` prepends guest tool directories. Placeholders
`{workspace}` (also `{guest}`), `{work}`, `{artifacts}`, `{lease}` and
`{tools_root}` expand to job paths, the lease identity and the configured tool
root in argv, cwd and environment values. To export the configured tool path
in a plan step, set `VM_JOB_RUNNER_TOOLS_ROOT` to `{tools_root}` explicitly. Use
`receiptChecks` to compare the observed `preparedManifestSHA256` against a tool
manifest pin. Use absolute `.exe` or `.com` commands on Windows. The transport
preserves literal argv, including empty and quoted arguments. Management
credentials stay on the host.

### Optional fields for scripted runs

- `prefix` for the job's name prefix (default: `vm-job-`), `context` for caller
  metadata, and `announceJobDirectory` to print active state before VM creation.
- `profileOverrides` to replace the profile's `path` and/or `environment`
  for this job.
- `guestOffline` for Tart Ethernet isolation. `commandInput` specifies a captured
  regular input file with `path`, `bytes` and `sha256`. Pair it with at least one
  Tart step using `stdin: true`. Tart also supports `digestOwnerIdentity: true`
  to hash the owner process identity, which is automatic with `commandInput`.
- `workspace` for a producer's workspace metadata object. VM Job Runner copies it
  into the receipt. Use `context` for project inputs and claims.
- `receiptChecks` compares top-level receipt fields against an expected `equals`
  value. `probes` runs explicit guest commands before source transfer. A probe has the
  same argv, cwd, env and timeout fields as a step and a `stdout` expectation
  using exactly one of `equals`, `trimmedEquals`, `containsLine` or `versionMajor`.
  A successful receipt check or probe can set an entry in `context` using a
  `record` array of field names. A probe can set `recordValue` explicitly.
- `gitSources` for a prepared offline source ZIP with `path`, `bytes`, `sha256`
  and `manifestSha256`. Each provider verifies and installs that ZIP before the
  first step. Set the canonical `VM_JOB_RUNNER_SOURCE_MANIFEST` to
  `{work}/sources/manifest.json`, `GIT_CONFIG_GLOBAL` to `{work}/gitconfig`,
  `GIT_CONFIG_NOSYSTEM` to `1` and `GIT_TERMINAL_PROMPT` to `0` for steps that
  resolve dependencies through the installed mirrors.
- `collect` for one Tart root directory with optional `exclude` patterns,
  `timeout` and `maximumBytes`, or the fixed Windows `artifacts` directory
  with `kind: "windows"`, `timeout` and `maximumBytes`. The collection deadline
  defaults to 300 seconds. The size cap defaults to 64 MiB, which is also the
  Windows maximum.
- `retainedFiles` for caller-selected host input files with `name`, `path`,
  `bytes` and `sha256`. They are captured into the private results directory.
- `postprocess` with an absolute host executable in `argv` and a bounded
  `timeout`. The executable receives a JSON request on stdin with the result
  directory, receipt, profile and guest paths. It may return a JSON object
  containing `context`, `artifactsCollected`, `exitCode` or `error`.
  This is suitable for project-owned checks of collected evidence.
- `publishBase` for [Tart candidate base creation](OPERATIONS.md#create-a-candidate-base).
  Add `--candidate-config OUTPUT` after `--results DIRECTORY` to create a private,
  new configuration from this job's finished successful publication receipt.
  Specify a new VM `name`, an optional expected `manifestSha256`, and an optional
  stopped local `seed` with `name` and exact `identity`. A provisioning plan can
  omit `source` when it publishes a Tart base using commands and command input.

### Plan results

Both local commands exit 0 after successful execution and cleanup, 1 for a
recorded job failure or interruption, or 2 for a CLI error. Each job has a
UUID, private result directory and `vm.log`. The runner records progress in
`active-lease.json` and publishes `lease.json` after successful cleanup. The receipt
records ownership, VM identity, execution and cleanup outcomes, artifact
hashes and the caller's test evidence in `context`. Use the project's native
acceptance criteria to interpret that evidence.

For an uploaded operation, the runner attempts collection after failure or
interruption before cleanup. Tart collection verifies the raw and expanded
sizes and accepts ordinary files and directories beneath the selected root.
It refuses links, traversal, sparse files, existing destinations, and names
that collide after case folding or Unicode normalization.
Extracted files use private permissions and retain the owner's executable bit.
Partial captures are discarded. VM Job Runner retains complete checksummed
archives and extracted diagnostics. Collection and checkpoint failures still
lead to ownership-checked cleanup. An uncertain VM identity or incomplete
cleanup requires the retained recovery receipt and log.

## Source and archive commands

Use `vm-job-runner` for workspace previews and local source preparation. Match
`vm-job-runner-receipt` to the runner revision when using the companion's source and
archive commands. See the [command implementations](../src/lib.rs) and
[integration fixtures](../tests).

| Task                                                               | Command or reference                                                                                              |
| ------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------- |
| Preview a Git worktree or pin dependencies from local repositories | [Snapshot identity](#verify-the-captured-source) and [private source inputs](#prepare-private-source-inputs)      |
| List or verify captured files inside Tart                          | `--list-selected-source-v1 ROOT SELECTION_SHA256` and [`--verify-selected-source-v1`](#verify-source-inside-tart) |
| Write, stage or inspect a custom Tart source TAR                   | [Explicit Tart source archives](#prepare-an-explicit-tart-source-archive)                                         |
| Write a selected Windows source ZIP                                | [Local Windows acceptance](#local-windows-arm64-acceptance)                                                       |
| Export, validate or restore pinned Git inputs                      | [Git pack integrations](#integrate-pinned-git-packs)                                                              |
| Capture or restore a standalone compressed file                    | [Gzip files](#capture-a-standalone-gzip-file)                                                                     |
| Fingerprint a stopped Tart VM or create a candidate config         | [Prepared bases](OPERATIONS.md#macos-profile-adoption-and-storage-migration)                                      |
| Collect from a retained Tart TAR or verify selected archived files | [Read one local receipt](#read-one-local-receipt)                                                                 |

For Windows artifact collection and recovery, use the top-level workflows
described in [Windows transport](WINDOWS-TRANSPORT.md).

### Prepare an explicit Tart source archive

For a caller-supplied TAR, capture a private read-only copy and require its
expected digest using:

```sh
vm-job-runner-receipt --stage-tart-source-v1 SOURCE_TAR /private/staging/source.tar SHA256
```

For a larger upload, set `source.readOnly` to `true` and use a single ordinary
`0400` file in a caller-owned `0700` directory. The runner exposes that sealed file
through a read-only Tart directory share and the guest verifies its length and
SHA-256 before extracting it. Leave `lease.json` at the guest's workspace root
available for VM Job Runner. Source transfer records its own timing and failures.

To construct a source TAR from selected local files and directories, submit a
JSON inventory to `vm-job-runner-receipt --write-tart-trees-v1 MAXIMUM_BYTES` or
`vm-job-runner-receipt --write-tart-source-v1 OUTPUT MAXIMUM_BYTES`. The former
writes the TAR on stdout and its receipt on stderr. The latter writes the sealed
TAR to a fresh absolute path in a private directory and prints the receipt.

The inventory has a `trees` array. Each tree contains an absolute resolved
`root`, archive-relative `prefix` and relative `members` array. Optional `files`
are single ordinary files with a resolved `source`, an archive `name`, an
expected `sha256` and optional numeric `mode`. The receipt contains the archive
byte count and hash, emitted file hashes and literal symbolic links. Set
`include_members` to `true` to obtain the exact member inventory. File entries
include their byte `offset`, `size` and `mode`. Symbolic links report literal
`target` and fully resolved archive-relative `destination`.

Before transfer, inspect an existing sealed TAR using:

```sh
vm-job-runner-receipt --read-tart-source-members-v1 </private/staging/source.tar
```

The verifier checks headers, paths, links, padding and the end marker while
skipping ordinary file contents by seeking. It accepts uncompressed USTAR and
GNU TAR with regular files, directories, symbolic links, GNU long names and
local PAX path, linkpath and basic metadata.

### Integrate pinned Git packs

To export a single Git pack at a pinned SHA-1 commit, use
`vm-job-runner-receipt --export-source-git-pack-v1 local REPOSITORY DESTINATION REVISION`.
It publishes the verified pack to a fresh file in the private destination
and returns the SHA-256 digest. Use the `github HTTPS_URL DESTINATION REVISION GH_EXECUTABLE`
form for an authorized GitHub source, or pipe an [export request](../tests/source_git_pack.rs)
to `--export-source-git-packs-v1 DESTINATION` to export a batch.

Restore a transferred pack into a fresh bare mirror with
`vm-job-runner-receipt --restore-source-git-pack-v1 MIRROR REVISION SHA256 SIZE [POLICY_JSON] < PACK`.
Redirect stdin from the ordinary pack file. Supply `POLICY_JSON` to verify the
committed tree before publishing. With a policy, use an absolute mirror path
whose parent is owned by the caller, has no symbolic link components and allows
writes only by the owner. A restore without a tree policy requires a private
parent directory.

For a member of a sealed TAR, use
`vm-job-runner-receipt --restore-tart-source-git-pack-v1 MIRROR REVISION SHA256 OFFSET SIZE POLICY_JSON < SOURCE_TAR`.
The verifier reads the declared range, validates the pack and committed tree,
and publishes the new mirror.

To prepare a detached checkout from an ordinary pack file, use
`vm-job-runner-receipt --prepare-source-git-checkout-v1 CHECKOUT REVISION SHA256 SIZE POLICY_JSON [PROTECTED_DIRECTORY ...] < PACK`.
The checkout may already contain the listed protected directories. To validate
a committed tree independently, send the policy on stdin to
`--validate-committed-git-tree-v1 REPOSITORY REVISION`. See the
[Git pack fixtures](../tests/source_git_pack.rs) for request and policy examples.

Inside an owned Tart guest, send a previously verified source ZIP to
`--install-tart-sources-v1 DIRECTORY EXACT_BYTES SHA256 < SOURCES_ZIP`. The
destination is an absolute private job directory with unused `sources` and
`gitconfig` paths. For captured standalone packs already in the guest
workspace, use `--prepare-guest-git-sources-v1 WORKSPACE < PLAN_JSON` with the
[checkout and mirror plan](../src/archive/sources/guest/batch.rs) and the
request examples in the Git pack fixtures.

### Capture a standalone gzip file

Use `vm-job-runner-receipt capture-gzip INPUT OUTPUT MAXIMUM_BYTES IDENTITY_JSON`
for a nonempty regular file at an absolute path. Supply the identity of the
opened source file as a JSON array containing its device, inode, size,
modification seconds and nanoseconds, and change seconds and nanoseconds.
The command verifies the original identity, reads exactly the declared bytes,
and rechecks the file and path before publishing a deterministic `0600` gzip
file at a fresh absolute path in a private directory. It writes a receipt
containing `bytes`, `sha256` and `gzipSha256` to stdout.

Use `vm-job-runner-receipt restore-gzip INPUT OUTPUT SIZE SHA256` to restore the
executable offline with the original size and digest. Use absolute paths with
no symbolic link components and a fresh output path in an existing private
directory. The restored file is published with mode `0700` after verification.

## Read one local receipt

For offline verification on macOS or Linux, follow the
[host installation](../README.md#install) with `--bin vm-job-runner-receipt` as
the only `--bin` option and run `vm-job-runner-receipt --help` to check the install.
Use its own installation directory to keep a previous version available.
Install both executables for workspace execution and live artifact collection.

Use the exact job directory printed by the local runner or its recorded
`lease.json` path to produce a small JSON record for a handoff or checkpoint:

```sh
vm-job-runner-receipt /absolute/path/to/job-directory
vm-job-runner-receipt /absolute/path/to/job-directory/lease.json
vm-job-runner-receipt --result-root /absolute/path/to/results
vm-job-runner-receipt /absolute/path/to/tart-workspace-job \
  --expect-commit FULL_COMMIT_SHA --expect-source-sha256 WORKSPACE_CONTENT_SHA256 \
  --require-success
```

`--result-root` looks only at direct children named like local jobs. It requires
exactly one job entry and checks the receipt's identity against its directory.
Unfinished job entries seen in that scan also count. Use the exact directory
or receipt path when the result root contains several jobs or is in concurrent use.

The command reads one `lease.json` snapshot and reports its path, SHA-256, lease,
state and exit code. Direct workspace runs report the
captured workspace's Git commit, content digest and dirty flag. A workspace may
be a staging checkout. Its recorded commit identifies that checkout.
Local Windows uploads report the transport's `sourceArchive` byte count,
SHA-256 and completion state. Completion records that the guest verified and
extracted the transferred ZIP. The project supplies its own build and test evidence.
`--expect-commit` checks only the recorded revision and fails if none is recorded.
On Tart, `--expect-source-sha256` compares `contentSha256` for a direct workspace.
Use the workspace content digest used with `verify-workspace --expect-content-sha256`.
On Parallels, the option requires a completed upload and compares
`sourceArchive.sha256` from the transferred ZIP. The workspace provenance fingerprint
also includes Git metadata and differs from the workspace content digest.
Caller-provided context stays in `lease.json` for the caller to interpret.

To inspect a recorded failure after cleanup, omit `--require-success`. That
option requires a recorded finished state and zero exit code. For jobs that
still have only `active-lease.json`, see [controller recovery](OPERATIONS.md#start-and-recover-the-controller).
The command needs no controller configuration and does not query a VM. Use
project-owned evidence for test assertions and check actual VM state separately
when required.

For failure triage, add `--diagnostics`. The JSON includes recorded phase states
and durations, which failure fields were set, and the path to the ordinary
`vm.log` file when present. This helps distinguish a failed guest command from
artifact collection or cleanup. It does not read the log or include raw error
text, which can contain inline guest commands in older receipts.
Successful recovery clears the active cleanup error. The phase list keeps
failed cleanup attempts, and the recovered job retains its failing exit code.

To check a retained archive, add `--verify-artifact-archive`. It streams the
job directory's `guest-results.tar` (Tart) or `artifacts.zip` (Parallels), checks
its recorded size and SHA-256, and includes the verified `artifactArchive`
descriptor in the JSON. A missing archive or mismatch fails the command.
It works on failed jobs that retained an archive.

Repeat `--verify-artifact-member PATH` to compare existing files with members of
the retained Tart TAR or Windows ZIP. Use exact archive-relative paths with
forward slashes. In Tart these start with the archive root, such as
`artifacts/tooling-check.json`. In Windows acceptance they can start with a
project output directory, such as `native/summary.json`, or name a root file.
The command checks the raw archive against the receipt and compares each selected
member with the ordinary existing file at the same relative path beside the
receipt. Windows member verification also checks the ZIP paths and the total
expanded size before reading selected members. JSON includes `artifactArchive`
and the verified member names, sizes and SHA-256 digests in `artifactMembers`.
The command only reads existing files.

Archived runs can retain the receipt and raw TAR after retiring duplicate
extracted results. Verify the retained archive first with
`--verify-artifact-archive`. To extract an archived Tart result, use the checked TAR collector in an empty
private scratch directory: `vm-job-runner-receipt --collect-tart-v3 STAGING ROOT MAXIMUM_BYTES < guest-results.tar`.
To check selected files from either archive in scratch, put copies of the
original `lease.json` and retained archive beside them at their original relative
paths. Pass the copied receipt explicitly with `--verify-artifact-member`.

## Local Windows ARM64 acceptance

Select the exact [Windows ARM64 profile](OPERATIONS.md#windows-arm64) and keep
work, workspace and tools roots separate. For a Git checkout, use `verify-workspace`.
For a project-selected source archive, validate its file and dependency revisions
and supply a plan as described above. Configure the matching
[reviewed Windows ARM64 helper](OPERATIONS.md#windows-arm64) before the local job.

The companion command `vm-job-runner-receipt --write-source-zip-v1 MAXIMUM_BYTES`
accepts a JSON inventory on stdin. Supply an absolute, resolved `root` and a
`members` array of objects with an exact relative POSIX `name` and lowercase
`sha256`. An optional `aliases` array accepts up to two objects with the same
fields and an absolute, resolved `source` file path. Selected inputs must be
user-owned regular files with a single link. The writer checks each digest and
emits files in name order with mode `0600`. Both the expanded content and the
streamed ZIP must fit `MAXIMUM_BYTES`, a positive byte count up to 64 MiB.
The ZIP goes to stdout and a compact JSON object with `bytes` and `sha256` goes
to stderr on success. Write stdout to a private staging file and use the
result only after the command succeeds.

Submit a plan with `source.kind` set to `zip`, the captured archive's absolute
path, byte count and digest, and `collect.kind` set to `windows`. For example,
use these fields for a project-native acceptance executable:

```json
{
  "steps": [
    {
      "argv": ["{tools_root}\\acceptance.exe", "--results", "{artifacts}"],
      "cwd": "{workspace}",
      "env": { "CARGO_HOME": "{work}\\cargo-cache" },
      "timeout": 900
    }
  ],
  "collect": { "kind": "windows", "timeout": 300 }
}
```

The pinned guest helper verifies the captured ZIP under the lease, extracts it
within the upload deadline, and executes native commands using explicit argv
and a private working directory. Each command is attempted once. The guest
command deadline allows 15 seconds of host transport response grace. See the
[Windows source transfer](WINDOWS-TRANSPORT.md#source-transfer) and
[local command](WINDOWS-TRANSPORT.md#local-native-commands) contracts for bounded
recovery and uncertain responses.

The job's work and workspace directories have exclusive lease ownership.
The runner rejects links and reparse points at those paths. The artifact collector reads
`{work}\artifacts` under a shared deadline. The host verifies the ZIP's paths,
size and SHA-256 before retaining `artifacts.zip`. Collection skips empty
output trees. The configured baseline restoration removes job changes.

After the private workspace exists, collection is attempted after command failure
or interruption. Cleanup restores the configured stopped baseline under the job's
lease. A lost command response stops the plan. Add `--diagnostics` when reading
the receipt to distinguish command, artifact and cleanup outcomes, and follow
the [Windows recovery guide](WINDOWS-TRANSPORT.md) for an unfinished lease.
The project owns its test assertions and interprets the caller's `context`.
