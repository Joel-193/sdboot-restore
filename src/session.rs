//! Privileged access to the top level of the btrfs file system: checks, lock,
//! temporary mount and signals.

use std::fs::{self, DirBuilder, File, TryLockError};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use anyhow::{Context, Result, bail, ensure};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::{command, ui};

const LOCK_FILE: &str = "/run/lock/sdboot-restore.lock";

#[derive(Clone, Copy, PartialEq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
}

#[derive(Default)]
struct State {
    mounted: Option<PathBuf>,
    /// Signals are only remembered while this is set.
    critical: bool,
    interrupted: bool,
}

/// The mounted top level (`subvolid=5`). Unmounted when dropped, and also when
/// a signal ends the program.
pub struct Session {
    top: PathBuf,
    state: Arc<Mutex<State>>,
    _lock: Option<File>,
}

impl Session {
    /// For the commands that only read, which can run at any time.
    pub fn open_shared(device: &str) -> Result<Self> {
        ensure_root()?;
        Self::mount(device, Access::ReadOnly, None)
    }

    /// Fails if another instance is making changes.
    pub fn open_exclusive(device: &str, access: Access) -> Result<Self> {
        ensure_root()?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(LOCK_FILE)
            .with_context(|| format!("cannot open the lock {LOCK_FILE}"))?;
        match lock.try_lock() {
            Ok(()) => Self::mount(device, access, Some(lock)),
            Err(TryLockError::WouldBlock) => bail!("another sdboot-restore is running"),
            Err(TryLockError::Error(error)) => {
                Err(error).with_context(|| format!("cannot lock {LOCK_FILE}"))
            }
        }
    }

    fn mount(device: &str, access: Access, lock: Option<File>) -> Result<Self> {
        let top = PathBuf::from(format!("/run/sdboot-restore.{}", process::id()));
        let state = Arc::new(Mutex::new(State::default()));
        handle_signals(Arc::clone(&state))?;

        // Holding the state makes a signal wait until the mount is recorded.
        let mut guard = lock_state(&state);
        DirBuilder::new()
            .mode(0o700)
            .create(&top)
            .with_context(|| format!("cannot create {}", top.display()))?;
        let options = match access {
            Access::ReadOnly => "subvolid=5,ro",
            Access::ReadWrite => "subvolid=5",
        };
        let target = top.to_string_lossy();
        if let Err(error) = command::run("mount", &["-t", "btrfs", "-o", options, device, &target])
        {
            let _ = fs::remove_dir(&top);
            return Err(error).with_context(|| format!("cannot mount {device}"));
        }
        guard.mounted = Some(top.clone());
        drop(guard);
        Ok(Self {
            top,
            state,
            _lock: lock,
        })
    }

    pub fn top(&self) -> &Path {
        &self.top
    }

    /// Runs `work` without letting Ctrl+C, a closed terminal or SIGTERM stop it
    /// halfway. Returns its result and whether one of those happened.
    pub fn critical<T>(&self, work: impl FnOnce() -> T) -> (T, bool) {
        lock_state(&self.state).critical = true;
        let result = work();
        let mut state = lock_state(&self.state);
        state.critical = false;
        (result, state.interrupted)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unmount(&mut lock_state(&self.state), &[]);
    }
}

fn lock_state(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unmount(state: &mut State, options: &[&str]) {
    let Some(top) = state.mounted.take() else {
        return;
    };
    // `remove_dir` only removes empty directories: harmless if still mounted.
    let target = top.to_string_lossy();
    let result = command::run("umount", &[options, &[&target]].concat())
        .and_then(|_| fs::remove_dir(&top).context("cannot remove the mount point"));
    if let Err(error) = result {
        ui::warn(format_args!(
            "warning: cannot clean up {}: {error:#}",
            top.display()
        ));
    }
}

/// Without this, a signal would end the program without unmounting.
fn handle_signals(state: Arc<Mutex<State>>) -> Result<()> {
    let mut signals =
        Signals::new([SIGINT, SIGTERM, SIGHUP]).context("cannot install the signal handlers")?;
    thread::Builder::new()
        .spawn(move || {
            for signal in signals.forever() {
                let mut state = lock_state(&state);
                if state.critical {
                    state.interrupted = true;
                    ui::warn("please wait, stopping now could damage the system");
                } else {
                    // Lazy, because the main thread may be reading a directory.
                    unmount(&mut state, &["--lazy"]);
                    process::exit(128 + signal);
                }
            }
        })
        .context("cannot start the signal thread")?;
    Ok(())
}

fn ensure_root() -> Result<()> {
    let status = fs::read_to_string("/proc/self/status").context("cannot read the user ID")?;
    ensure!(
        effective_uid(&status) == Some("0"),
        "this command must be run as root (sudo)"
    );
    Ok(())
}

/// The second number of "Uid: real effective saved fs".
fn effective_uid(status: &str) -> Option<&str> {
    let line = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    line.split_whitespace().nth(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_effective_uid() {
        let status = "Name:\tx\nUid:\t1000\t0\t1\t2\nGid:\t5\t5\t5\t5\n";
        assert_eq!(effective_uid(status), Some("0"));
        assert_eq!(effective_uid("Name:\tx\n"), None);
    }
}
