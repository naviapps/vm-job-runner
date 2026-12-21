#[cfg(unix)]
fn main() -> std::process::ExitCode {
    vm_job_runner::receipt_main()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("vm-job-runner-receipt requires a Unix host");
    std::process::ExitCode::FAILURE
}
