//! Actions that change the system. The same list is printed by `--dry-run` or
//! executed, so what is shown is what would be done.

use std::fmt::{self, Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Error, Result, ensure};

use crate::{command, ui};

pub enum Action {
    /// A plain rename. Unlike `mv`, never falls back to copying and deleting,
    /// and never replaces the destination.
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    RemoveEmptyDir(PathBuf),
    RemoveTree(PathBuf),
    Run {
        program: &'static str,
        args: Vec<String>,
    },
}

impl Action {
    pub fn rename(from: impl Into<PathBuf>, to: impl Into<PathBuf>) -> Self {
        Self::Rename {
            from: from.into(),
            to: to.into(),
        }
    }

    pub fn run(program: &'static str, args: &[&str]) -> Self {
        Self::Run {
            program,
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
        }
    }

    fn apply(&self) -> Result<()> {
        match self {
            Self::Rename { from, to } => {
                ensure!(!exists(to)?, "{} already exists", to.display());
                fs::rename(from, to)?;
            }
            Self::RemoveEmptyDir(path) => fs::remove_dir(path)?,
            Self::RemoveTree(path) => fs::remove_dir_all(path)?,
            Self::Run { program, args } => {
                let output = command::run(program, args)?;
                for line in output.stderr.lines() {
                    ui::progress(format_args!("    {line}"));
                }
            }
        }
        Ok(())
    }
}

impl Display for Action {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Rename { from, to } => write!(f, "mv {} {}", from.display(), to.display()),
            Self::RemoveEmptyDir(path) => write!(f, "rmdir {}", path.display()),
            Self::RemoveTree(path) => write!(f, "rm -r {}", path.display()),
            Self::Run { program, args } => write!(f, "{program} {}", args.join(" ")),
        }
    }
}

/// An action failed after the first `done` ones had succeeded.
pub struct Failure {
    pub done: usize,
    pub error: Error,
}

/// Executes the actions in order and stops at the first failure.
pub fn execute(actions: &[Action]) -> Result<(), Failure> {
    for (done, action) in actions.iter().enumerate() {
        ui::progress(format_args!("  + {action}"));
        action
            .apply()
            .with_context(|| format!("step {} of {} failed: {action}", done + 1, actions.len()))
            .map_err(|error| Failure { done, error })?;
    }
    Ok(())
}

pub fn show(actions: &[Action]) {
    for action in actions {
        ui::progress(format_args!("  [dry-run] {action}"));
    }
}

/// Like `Path::exists`, but does not follow links nor hide errors.
pub fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("cannot check {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::temp_dir;

    #[test]
    fn stops_at_the_first_failure() {
        let dir = temp_dir("plan-failure");
        fs::create_dir(dir.join("a")).unwrap();
        fs::create_dir(dir.join("taken")).unwrap();
        let actions = [
            Action::rename(dir.join("a"), dir.join("b")),
            Action::rename(dir.join("b"), dir.join("taken")),
            Action::RemoveEmptyDir(dir.join("taken")),
        ];
        let failure = execute(&actions).err().unwrap();
        assert_eq!(failure.done, 1);
        let message = format!("{:#}", failure.error);
        assert!(message.contains("step 2 of 3 failed"), "{message}");
        assert!(message.contains("already exists"), "{message}");
        assert!(dir.join("b").is_dir() && dir.join("taken").is_dir());
    }

    #[test]
    fn looks_like_the_bash_script() {
        assert_eq!(
            Action::rename("/x/@", "/x/@.b").to_string(),
            "mv /x/@ /x/@.b"
        );
        assert_eq!(
            Action::run("bootctl", &["set-oneshot", "a.conf"]).to_string(),
            "bootctl set-oneshot a.conf"
        );
    }
}
