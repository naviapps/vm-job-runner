//! Run host commands with bounded stdout and a deadline.

use crate::{
    Check,
    archive_writer::MAXIMUM_BYTES,
    process_supervisor::{kill_group, read_when_ready},
};
use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub(crate) fn run(
    command: Command,
    args: &[&str],
    input: Option<File>,
    operation: &str,
    timeout: u64,
) -> Check<Vec<u8>> {
    run_until(
        command,
        args,
        input,
        operation,
        Instant::now() + Duration::from_secs(timeout),
    )
}

pub(crate) fn run_until(
    command: Command,
    args: &[&str],
    input: Option<File>,
    operation: &str,
    deadline: Instant,
) -> Check<Vec<u8>> {
    if Instant::now() >= deadline {
        return Err(format!("{operation} timed out").into());
    }
    let child = start(command, args, input.map_or_else(Stdio::null, Stdio::from))?;
    finish(child, deadline, operation, None, || true)
}

pub(crate) fn run_cancellable(
    command: Command,
    args: &[&str],
    operation: &str,
    timeout: u64,
    cancelled: impl Fn() -> bool,
) -> Check<Vec<u8>> {
    if cancelled() {
        return Err(format!("{operation} interrupted").into());
    }
    let child = start(command, args, Stdio::null())?;
    finish(
        child,
        Instant::now() + Duration::from_secs(timeout),
        operation,
        Some(&cancelled),
        || true,
    )
}

pub(crate) fn run_with_input(
    command: Command,
    args: &[&str],
    write_input: impl FnOnce(ChildStdin) -> io::Result<()> + Send,
    operation: &str,
    timeout: u64,
) -> Check<Vec<u8>> {
    let mut child = start(command, args, Stdio::piped())?;
    let input = child.stdin.take().expect("piped host command input");
    let deadline = Instant::now() + Duration::from_secs(timeout);
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || write_input(input));
        // Keep the group leader unreaped until the writer also releases its pipe.
        let output = finish(child, deadline, operation, None, || writer.is_finished());
        let written = writer.join().map_err(|_| "Git input writer panicked")?;
        output.and_then(|bytes| {
            written?;
            Ok(bytes)
        })
    })
}

fn start(mut command: Command, args: &[&str], input: Stdio) -> Check<Child> {
    Ok(command
        .process_group(0)
        .args(args)
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?)
}

fn finish(
    mut child: Child,
    deadline: Instant,
    operation: &str,
    cancelled: Option<&dyn Fn() -> bool>,
    ready_to_reap: impl Fn() -> bool,
) -> Check<Vec<u8>> {
    match output(&mut child, deadline, operation, cancelled, ready_to_reap) {
        Ok((status, bytes)) if status.success() => Ok(bytes),
        Ok(_) => Err(format!("{operation} failed").into()),
        Err(error) => {
            kill_group(&mut child);
            Err(error)
        }
    }
}

fn output(
    child: &mut Child,
    deadline: Instant,
    operation: &str,
    cancelled: Option<&dyn Fn() -> bool>,
    ready_to_reap: impl Fn() -> bool,
) -> Check<(ExitStatus, Vec<u8>)> {
    let mut pipe = child
        .stdout
        .take()
        .ok_or("Git metadata output was not captured")?;
    let timeout = || {
        if cancelled.is_some_and(|check| check()) {
            return Err(format!("{operation} interrupted"));
        }
        deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| format!("{operation} timed out"))
    };
    let mut bytes = Vec::new();
    let mut buffer = [0; 65536];
    loop {
        let count = read_when_ready(&mut pipe, &mut buffer, || {
            let remaining = timeout().map_err(io::Error::other)?;
            Ok(if cancelled.is_some() {
                remaining.min(Duration::from_millis(100))
            } else {
                remaining
            })
        })?;
        if count == 0 {
            break;
        }
        if bytes.len() as u64 + count as u64 > MAXIMUM_BYTES {
            return Err(format!("{operation} exceeds size limit").into());
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    loop {
        if cancelled.is_some_and(|check| check()) {
            return Err(format!("{operation} interrupted").into());
        }
        if ready_to_reap()
            && let Some(status) = child.try_wait()?
        {
            return Ok((status, bytes));
        }
        std::thread::sleep(timeout()?.min(Duration::from_millis(5)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn deadline_reaps_descendants_holding_stdout() {
        let fixture = tempfile::tempdir().unwrap();
        let started = fixture.path().join("started");
        let marker = fixture.path().join("late");
        let result = run_until(
            Command::new("/bin/sh"),
            &[
                "-c",
                "touch \"$1\"; (sleep 1.5; touch \"$2\") & exit 0",
                "fixture",
                started.to_str().unwrap(),
                marker.to_str().unwrap(),
            ],
            None,
            "Fixture",
            Instant::now() + Duration::from_secs(1),
        );
        assert_eq!(result.unwrap_err().to_string(), "Fixture timed out");
        assert!(started.exists());
        std::thread::sleep(Duration::from_millis(700));
        assert!(!marker.exists());
    }

    #[test]
    fn deadline_reaps_descendants_holding_input_after_stdout_closes() {
        let fixture = tempfile::tempdir().unwrap();
        let started = fixture.path().join("started");
        let marker = fixture.path().join("late");
        let result = run_with_input(
            Command::new("/bin/sh"),
            &[
                "-c",
                "touch \"$1\"; exec 3<&0; (sleep 1.5; touch \"$2\") <&3 >/dev/null & exit 0",
                "fixture",
                started.to_str().unwrap(),
                marker.to_str().unwrap(),
            ],
            |mut input| input.write_all(&vec![0; 1024 * 1024]),
            "Fixture",
            1,
        );
        assert_eq!(result.unwrap_err().to_string(), "Fixture timed out");
        assert!(started.exists());
        std::thread::sleep(Duration::from_millis(700));
        assert!(!marker.exists());
    }
}
