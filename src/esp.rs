//! Boot Loader Specification entries (`loader/entries/*.conf`) on the ESP.

use std::env;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process;

use anyhow::{Context, Result, ensure};

use crate::command;

/// Entries written by snapper-sdboot start with this.
pub const SNAPSHOT_PREFIX: &str = "snapper-sdboot-";

/// Where the boot entries live: what kernel-install says, the configured path
/// or, if both are empty, what bootctl says.
pub fn boot_root(configured: &str) -> Result<PathBuf> {
    let root = match env::var_os("KERNEL_INSTALL_BOOT_ROOT") {
        Some(root) if !root.is_empty() => PathBuf::from(root),
        _ if !configured.is_empty() => PathBuf::from(configured),
        _ => ask_bootctl()?,
    };
    ensure!(
        root.is_absolute() && root.is_dir(),
        "the boot partition {} is not an accessible directory",
        root.display()
    );
    Ok(root)
}

fn ask_bootctl() -> Result<PathBuf> {
    let output = command::run("bootctl", &["--print-boot-path"])
        .context("cannot find the boot partition")?;
    Ok(PathBuf::from(output.stdout))
}

/// The entry files, sorted by name. None if there is no `loader/entries`, as
/// happens with other kernel-install layouts.
pub fn entry_files(boot_root: &Path) -> Result<Vec<PathBuf>> {
    let dir = boot_root.join("loader/entries");
    let context = || format!("cannot list {}", dir.display());
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(context),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.with_context(context)?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "conf")
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// The first value of `key` in an entry.
pub fn value<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    find(entry, key).map(|(_, value)| value)
}

/// Returns the entry with the first line of `key` replaced and every other byte
/// intact, or `None` if it has no such line.
pub fn with_value(entry: &str, key: &str, value: &str) -> Option<String> {
    let (line, _) = find(entry, key)?;
    let (before, after) = (&entry[..line.start], &entry[line.end..]);
    Some(format!("{before}{key} {value}{after}"))
}

/// Position of the first line of `key`, without its line break, and its value.
fn find<'a>(entry: &'a str, key: &str) -> Option<(Range<usize>, &'a str)> {
    let mut start = 0;
    for full_line in entry.split_inclusive('\n') {
        let line = full_line.trim_end_matches(['\n', '\r']);
        if let Some(rest) = line.strip_prefix(key)
            && rest.starts_with([' ', '\t'])
        {
            return Some((start..start + line.len(), rest.trim()));
        }
        start += full_line.len();
    }
    None
}

/// Replaces a file atomically: after a power cut there is either the old
/// content or the new one, never half an entry.
pub fn write_atomic(path: &Path, content: &str) -> Result<()> {
    // The PID keeps apart two instances started by kernel-install and systemd.
    // systemd-boot ignores the file because it does not end in ".conf".
    let temporary = path.with_file_name(format!(".sdboot-restore-{}.tmp", process::id()));
    let result = write_synced(&temporary, content).and_then(|()| {
        fs::rename(&temporary, path).with_context(|| format!("cannot replace {}", path.display()))
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_synced(path: &Path, content: &str) -> Result<()> {
    let write = || {
        let mut file = File::create(path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()
    };
    write().with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "# title no\ntitles no\ntitle \t Old one \nversion 1\ntitle second\n";

    #[test]
    fn reads_the_first_value() {
        assert_eq!(value(ENTRY, "title"), Some("Old one"));
        assert_eq!(value(ENTRY, "version"), Some("1"));
        assert_eq!(value(ENTRY, "linux"), None);
    }

    #[test]
    fn replaces_only_one_line() {
        assert_eq!(
            with_value(ENTRY, "title", r"a & b | \1").unwrap(),
            "# title no\ntitles no\ntitle a & b | \\1\nversion 1\ntitle second\n"
        );
        assert_eq!(
            with_value("title a\r\nx", "title", "b").unwrap(),
            "title b\r\nx"
        );
        assert_eq!(with_value("title a", "title", "b").unwrap(), "title b");
        assert_eq!(with_value("version 1\n", "title", "b"), None);
    }
}
