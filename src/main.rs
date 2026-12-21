#[cfg(unix)]
fn main() -> std::process::ExitCode {
    vm_job_runner::runner_main()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("vm-job-runner requires a Unix host");
    std::process::ExitCode::FAILURE
}
