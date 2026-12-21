# Independent project check

This example checks the same test cases with the system shell on macOS and
PowerShell on Windows. It needs no additional packages or private dependencies.
Its JSON result records the guest platform, process architecture and input digest.

Install [VM Runner](../../README.md#install) and
[configure and probe a VM profile](../../docs/OPERATIONS.md#configuration-and-first-probe).
Use the full lowercase commit SHA from the installation step. The commands fetch
that commit into a temporary repository and create a new project with the sample files.

```sh
vm_runner_revision=FULL_COMMIT_SHA
example_project="/absolute/path/to/vm-runner-example"
example_results="/absolute/path/to/vm-runner-example-results"
(
  set -eu
  sample_source=$(mktemp -d)
  trap 'rm -rf "$sample_source"' EXIT
  git -C "$sample_source" init --quiet --bare --template= --object-format=sha1
  git -C "$sample_source" fetch --depth=1 --no-tags -- \
    https://github.com/naviapps/vm-runner.git "$vm_runner_revision"
  fetched_revision=$(git -C "$sample_source" rev-parse --verify 'FETCH_HEAD^{commit}')
  if [ "$fetched_revision" != "$vm_runner_revision" ]; then
    printf '%s\n' 'Set vm_runner_revision to the full commit SHA used for installation.' >&2
    exit 1
  fi
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ATTR_NOSYSTEM=1
  sample_archive="$sample_source/minimal-source.tar"
  git -C "$sample_source" -c core.attributesFile=/dev/null archive --output="$sample_archive" \
    'FETCH_HEAD:examples/minimal/source'
  mkdir "$example_project"
  tar -xf "$sample_archive" -C "$example_project"
  git -C "$example_project" init --initial-branch=main --template=
  git -C "$example_project" -c core.attributesFile=/dev/null add --force .
  git -C "$example_project" -c user.name="VM Runner Example" \
    -c user.email="example@example.invalid" -c commit.gpgSign=false \
    commit -m "Add independent verification sample"
)
```

From the macOS host, choose the command for your guest. Use the profile name
in your configuration. Choose a separate results directory, such as a sibling
of the example project, outside controller state.

### macOS guest

```sh
vm-runner --config /absolute/path/to/local.toml verify-workspace macos-26 \
  --workspace "$example_project" \
  --results "$example_results" \
  -- /bin/sh check.sh '{artifacts}/sample.json'
```

### Windows guest

```sh
vm-runner --config /absolute/path/to/local.toml verify-workspace windows-11 \
  --workspace "$example_project" \
  --results "$example_results" \
  -- 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' \
  -NoProfile -NonInteractive -ExecutionPolicy Bypass -File check.ps1 \
  -Result '{artifacts}\sample.json'
```

### Verify the result

Use the job directory printed by `verify-workspace`.

```sh
job_directory=/absolute/path/to/printed/job-directory
vm-runner-receipt "$job_directory" --require-success --verify-artifact-archive
```

The command checks the recorded finished state, exit code and retained
artifact archive. Read the sample report from the archive on the host. For a
macOS job, run `tar -xOf "$job_directory/guest-results.tar" artifacts/sample.json`.
For a Windows job, run `unzip -p "$job_directory/artifacts.zip" sample.json`.
The report should show `"result": "passed"`, three cases, the guest platform
and architecture, and the SHA-256 of `cases.txt`. If a job fails, inspect the
[receipt diagnostics](../../docs/LOCAL-VERIFICATION.md#read-one-local-receipt).
Each invocation creates a fresh VM job and repeats the check.
