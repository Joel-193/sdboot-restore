//! External commands.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, ensure};

/// What a successful command printed.
pub struct Output {
    pub stdout: String,
    pub stderr: String,
}

/// Runs a command without a shell. Fails, with its stderr, if it does.
pub fn run<S: AsRef<OsStr>>(program: &str, args: &[S]) -> Result<Output> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        // Out of the terminal's group, so Ctrl+C does not reach the command.
        .process_group(0)
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    ensure!(
        output.status.success(),
        "{program} failed ({}): {stderr}",
        output.status
    );
    Ok(Output {
        stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        stderr,
    })
}
