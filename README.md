# VM Runner

Run a project's explicit commands in a Tart macOS VM or a dedicated Parallels
Windows VM on Apple Silicon. VM Runner handles source transport, isolation,
artifact collection and cleanup. GitHub Actions can use one-job workers for
enrolled workflows, with GitHub owning the queue and conclusions. Each project
owns its build, test and dependency policy. The host controller, source and
artifact tools, and Windows guest helper are native Rust executables.

## Install

Install the host commands on macOS or Linux with rustup and a native linker.
Set `vm_runner_revision` to a reviewed VM Runner commit and `vm_runner_rust`
to the version in that revision's [rust-toolchain](rust-toolchain).
Adjust `vm_runner_rustup` if your rustup executable is installed elsewhere.
See [Cargo.toml](Cargo.toml) for the minimum supported Rust version.

```sh
vm_runner_revision=FULL_COMMIT_SHA
vm_runner_rust=PINNED_RUST_VERSION
vm_runner_rustup="${CARGO_HOME:-$HOME/.cargo}/bin/rustup"
vm_runner_installation="/absolute/path/to/vm-runner-installation"
"$vm_runner_rustup" toolchain install "$vm_runner_rust" --profile minimal
"$vm_runner_rustup" run "$vm_runner_rust" cargo install --locked \
  --git https://github.com/naviapps/vm-runner.git \
  --rev "$vm_runner_revision" --root "$vm_runner_installation" \
  --bin vm-runner --bin vm-runner-receipt vm-runner
export PATH="$vm_runner_installation/bin:$PATH"
vm-runner --help
vm-runner-receipt --help
```

For later sessions, keep the installation's `bin` on `PATH` or call the
executables by absolute path. For offline installations, copy both verified
executables to the same directory. If Cargo installed an older release under
the package name `vm-runner-receipt`, add `--force` to replace those binaries
in the same installation root.

Use `vm-runner` for VM execution and preparing local sources. VM execution needs
an Apple Silicon macOS host and a VM profile. Use the `vm-runner-receipt`
companion to inspect saved results or when a source transfer requires its
versioned commands. Windows guests need the pinned
[ARM64 helper](docs/OPERATIONS.md#windows-arm64) on the execution host.

## Verify the installation

Validate the bundled configuration on macOS or Linux before provisioning a VM.

```sh
vm-runner config-example | vm-runner --config /dev/stdin preflight --config-only
```

The command prints JSON listing the example profile and repository names.
This check needs no VM provider, controller state or GitHub access.

## Run an independent project

Use a provisioned VM profile or [set one up and probe it](docs/OPERATIONS.md#configuration-and-first-probe).
Start with the [macOS or Windows example](examples/minimal/README.md) to
run a sample project in the guest and verify its output and receipt. The
sample uses the guest's built-in shell and runs without GitHub enrollment.
For your own project, pass its Git worktree and test command to
[`verify-workspace`](docs/LOCAL-VERIFICATION.md#direct-development-feedback).

## Documentation

**Job authors**

- [Local verification](docs/LOCAL-VERIFICATION.md#direct-development-feedback)
  for workspace runs, private dependencies, networking and stdin.
- [JSON plans](docs/LOCAL-VERIFICATION.md#local-execution-api-and-cli),
  [receipt checks](docs/LOCAL-VERIFICATION.md#read-one-local-receipt) and
  [source and archive commands](docs/LOCAL-VERIFICATION.md#source-and-archive-commands)
  for automated runs and offline evidence.
- [Actions workflows](docs/OPERATIONS.md#workflow-eligibility) for job labels,
  checkout and artifact retention.

**Host operators**

- [Host setup](docs/OPERATIONS.md#host-setup) and
  [configuration reference](docs/OPERATIONS.md#configuration-reference).
- [Prepared macOS bases](docs/OPERATIONS.md#macos-profile-adoption-and-storage-migration)
  and [Windows ARM64 profiles](docs/OPERATIONS.md#windows-arm64).
- [Controller operation](docs/OPERATIONS.md#operation),
  [Windows recovery](docs/WINDOWS-TRANSPORT.md) and
  [launchd releases and rollback](docs/CONTROLLER-RELEASE.md).

## Develop VM Runner

Clone the repository to run source and installed CLI checks on
macOS or Linux:

```sh
git clone https://github.com/naviapps/vm-runner.git
cd vm-runner
# Review mise.toml before trusting it.
mise trust mise.toml
mise run check
```

Use `mise exec -- cargo run --locked -- --help` for the main CLI from
a checkout. Run the companion with `--bin vm-runner-receipt`.

[Source CI](.github/workflows/check.yml) runs the checks with the tools pinned
in [mise.toml](mise.toml). `mise run lint` uses Arbitre and ShellCheck for offline
workflow lint. The document and workflow tools are loaded only for
`mise run lint` and `mise run format`. `mise run check-rust` includes the
installed CLI fixture. Use `mise run check-package` to run just that fixture.
The fixtures need no VM or controller configuration. The
[native lifecycle check](docs/OPERATIONS.md#native-lifecycle-check) runs on an
authorized dedicated worker.

### Build distributions

Follow the [host executable build instructions](docs/CONTROLLER-RELEASE.md#build-host-executables)
when preparing a controller release.

## License

VM Runner is available under the [MIT License](LICENSE).
