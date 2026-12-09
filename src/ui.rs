//! Messages and questions for the user.

use std::fmt::Display;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};

use anyhow::{Context, Result, ensure};

/// Writes a result to stdout.
pub fn print(text: &str) -> Result<()> {
    io::stdout()
        .write_all(text.as_bytes())
        .context("cannot write to standard output")
}

/// Progress line. Never fails nor panics: losing the terminal must not stop a
/// restore halfway.
pub fn progress(text: impl Display) {
    let _ = writeln!(io::stdout(), "{text}");
}

pub fn info(text: impl Display) {
    progress(format_args!("==> {text}"));
}

pub fn warn(text: impl Display) {
    let _ = writeln!(io::stderr(), "sdboot-restore: {text}");
}

/// Asks on the terminal, not on stdin, which may be redirected. Anything but
/// `expected` cancels.
pub fn confirm(question: &str, expected: &str) -> Result<()> {
    let context = "cannot ask for confirmation without a terminal";
    let mut output = File::options()
        .write(true)
        .open("/dev/tty")
        .context(context)?;
    let input = File::open("/dev/tty").context(context)?;
    write!(output, "{question} Type '{expected}' to continue: ").context(context)?;
    let mut answer = String::new();
    BufReader::new(input)
        .read_line(&mut answer)
        .context(context)?;
    ensure!(answer.trim() == expected, "cancelled");
    Ok(())
}
