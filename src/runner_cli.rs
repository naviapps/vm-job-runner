//! Public native entry point for configuration, local verification, and Actions.

use crate::{
    Check, archive, candidate_config, cli_policy, controller_runtime, local_plan, local_workspace,
    run_receipt,
};
use clap::{Parser, Subcommand};
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const PROGRAM: &str = "vm-job-runner";

/// VM Job Runner executes project jobs in isolated virtual machines.
#[derive(Parser)]
#[command(name = PROGRAM)]
struct Cli {
    /// Host configuration. Required for commands that operate on a host.
    #[arg(
        long,
        value_name = "PATH",
        allow_hyphen_values = true,
        overrides_with = "config"
    )]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the bundled example configuration.
    ConfigExample,
    /// Generate configuration for a prepared Tart base.
    CandidateConfig {
        profile: String,
        /// Read a successful publication receipt and write TOML to stdout.
        #[arg(value_name = "RECEIPT_JSON", required_unless_present = "local_base")]
        receipt: Option<PathBuf>,
        /// Verify a stopped local base against its fingerprint and manifest digest.
        #[arg(
            long,
            num_args = 3,
            value_names = ["NAME", "FINGERPRINT_JSON", "MANIFEST_SHA256"],
            allow_hyphen_values = true,
            conflicts_with = "receipt",
            requires = "output"
        )]
        local_base: Option<Vec<OsString>>,
        /// Write the local base configuration to a new file.
        #[arg(
            long,
            value_name = "PATH",
            requires = "local_base",
            allow_hyphen_values = true
        )]
        output: Option<PathBuf>,
    },
    /// Verify the configured host and repository identities.
    Preflight {
        /// Validate configuration without host tools or GitHub access.
        #[arg(long, overrides_with = "config_only")]
        config_only: bool,
    },
    /// Print the host's launchd service configuration.
    LaunchAgent,
    #[command(flatten)]
    Source(SourceCommand),
    /// Recover unfinished VM jobs.
    Recover,
    /// Probe an explicitly provisioned VM profile.
    Probe { profile: String },
    /// Run the Actions controller.
    Serve {
        /// Process the queue once and exit.
        #[arg(long)]
        once: bool,
    },
    /// Hold the execution lease during an idle controller switch.
    HoldIdle,
    /// Diagnose a known queued Actions run without acting on it.
    QueueStatus {
        #[arg(value_name = "OWNER/REPO")]
        repository: String,
        #[arg(allow_negative_numbers = true)]
        run_id: i64,
    },
    /// Verify a local source snapshot in a provisioned VM.
    VerifyWorkspace(local_workspace::Arguments),
    /// Read a validated JSON plan from stdin and execute it in a provisioned VM.
    RunLocalPlan {
        profile: String,
        #[arg(long, value_name = "DIRECTORY", allow_hyphen_values = true)]
        results: PathBuf,
        #[arg(long, value_name = "OUTPUT", allow_hyphen_values = true)]
        candidate_config: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum SourceCommand {
    /// Inspect a local Git worktree snapshot.
    #[command(args_override_self = true)]
    SnapshotWorkspace {
        workspace: PathBuf,
        /// Limit the snapshot to this many bytes.
        #[arg(
            long,
            value_name = "BYTES",
            default_value_t = archive::MAXIMUM_BYTES,
            value_parser = clap::value_parser!(u64).range(1..=archive::MAXIMUM_BYTES)
        )]
        maximum_bytes: u64,
    },
    /// Prepare an offline ZIP from pinned Git sources.
    PrepareLocalSources(archive::sources::local::Arguments),
}

impl SourceCommand {
    fn run(self, output: impl Write) -> Check<()> {
        match self {
            Self::SnapshotWorkspace {
                workspace,
                maximum_bytes,
            } => {
                let snapshot = archive::workspace::snapshot(&workspace, maximum_bytes)?;
                let mut output = BufWriter::new(output);
                serde_json::to_writer_pretty(&mut output, &snapshot)?;
                writeln!(output)?;
                output.flush()?;
                Ok(())
            }
            Self::PrepareLocalSources(options) => archive::sources::local::command(options, output),
        }
    }
}

#[derive(Parser)]
struct SourceCli {
    #[command(subcommand)]
    command: SourceCommand,
}

pub(crate) fn run_source_command(
    program: &str,
    arguments: impl Iterator<Item = OsString>,
) -> Check<()> {
    SourceCli::parse_from(std::iter::once(OsString::from(program)).chain(arguments))
        .command
        .run(io::stdout().lock())
}

fn native_preflight(config: &Path) -> Check<()> {
    let config = cli_policy::load_file(config).map_err(|error| format!("--config: {error}"))?;
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &cli_policy::preflight(&config)["summary"])?;
    writeln!(output)?;
    Ok(())
}

impl Cli {
    fn run(self) -> Check<ExitCode> {
        let config = |command| {
            self.config
                .as_deref()
                .ok_or_else(|| format!("--config is required for {command}"))
        };
        match self.command {
            Command::ConfigExample => io::stdout()
                .lock()
                .write_all(include_bytes!("../config.example.toml"))?,
            Command::CandidateConfig {
                profile,
                receipt,
                local_base,
                output,
            } => {
                let config = config("candidate-config")?;
                match (receipt, local_base.as_deref(), output) {
                    (Some(receipt), None, None) => {
                        candidate_config::write(config, &profile, &receipt, io::stdout().lock())?;
                    }
                    (None, Some([name, fingerprint, digest]), Some(output)) => {
                        candidate_config::write_local(
                            config,
                            &profile,
                            name.to_str().ok_or("VM name must be UTF-8")?,
                            Path::new(fingerprint),
                            digest.to_str().ok_or("Manifest SHA-256 must be UTF-8")?,
                            &output,
                        )?
                    }
                    _ => unreachable!(
                        "clap requires either a receipt or the local base arguments and output"
                    ),
                }
            }
            Command::Preflight { config_only } => {
                let config = config("preflight")?;
                if config_only {
                    native_preflight(config)?;
                } else {
                    controller_runtime::preflight(config)?;
                }
            }
            Command::LaunchAgent => cli_policy::launch_native_agent(
                config("launch-agent")?,
                &std::env::current_exe()?.canonicalize()?,
                io::stdout().lock(),
            )?,
            Command::Source(command) => command.run(io::stdout().lock())?,
            Command::Recover => controller_runtime::recover(config("recover")?)?,
            Command::Probe { profile } => controller_runtime::probe(config("probe")?, &profile)?,
            Command::Serve { once } => return controller_runtime::serve(config("serve")?, once),
            Command::HoldIdle => controller_runtime::hold_idle(config("hold-idle")?)?,
            Command::QueueStatus { repository, run_id } => controller_runtime::queue_status(
                config("queue-status")?,
                &repository,
                run_id,
                io::stdout().lock(),
            )?,
            Command::VerifyWorkspace(options) => {
                return local_workspace::run(
                    config("verify-workspace")?,
                    options,
                    io::stdout().lock(),
                );
            }
            Command::RunLocalPlan {
                profile,
                results,
                candidate_config,
            } => {
                return local_plan::run(
                    config("run-local-plan")?,
                    &profile,
                    &results,
                    candidate_config.as_deref(),
                    io::stdin().lock(),
                    io::stdout().lock(),
                );
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn run(arguments: Vec<OsString>) -> Check<ExitCode> {
    // These positional protocols are used by another runner, including in the guest.
    if matches!(
        arguments.get(1).and_then(|argument| argument.to_str()),
        Some("--tart-extractor-protocol" | "--install-tart-sources-v1")
    ) {
        run_receipt(PROGRAM, arguments.into_iter().skip(1))?;
        return Ok(ExitCode::SUCCESS);
    }
    Cli::parse_from(arguments).run()
}

pub(crate) fn main() -> ExitCode {
    match run(std::env::args_os().collect()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{PROGRAM}: {error}");
            ExitCode::from(2)
        }
    }
}
