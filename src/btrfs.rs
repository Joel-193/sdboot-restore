//! Subvolumes as seen from the top level of the file system.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::config::RestoreConfig;
use crate::plan::exists;

/// The root of every btrfs subvolume has this inode number.
const SUBVOLUME_INODE: u64 = 256;

pub struct Layout<'a> {
    top: &'a Path,
    config: &'a RestoreConfig,
    /// Replaced in the unit tests, which do not run on btrfs.
    subvolume_check: fn(&Path) -> bool,
}

impl<'a> Layout<'a> {
    pub fn new(top: &'a Path, config: &'a RestoreConfig) -> Self {
        Self {
            top,
            config,
            subvolume_check: |path| {
                fs::symlink_metadata(path)
                    .is_ok_and(|data| data.is_dir() && data.ino() == SUBVOLUME_INODE)
            },
        }
    }

    #[cfg(test)]
    pub fn fake(top: &'a Path, config: &'a RestoreConfig) -> Self {
        Self {
            top,
            config,
            subvolume_check: |path| path.join(".subvolume").exists(),
        }
    }

    pub fn is_subvolume(&self, path: &Path) -> bool {
        (self.subvolume_check)(path)
    }

    /// The path of a top-level subvolume.
    pub fn path(&self, name: &str) -> PathBuf {
        self.top.join(name)
    }

    /// The current root, `@`.
    pub fn root(&self) -> PathBuf {
        self.path(&self.config.root_subvol)
    }

    /// `.snapshots` inside a root.
    pub fn snapshots(&self, root: &Path) -> PathBuf {
        root.join(&self.config.snap_dir)
    }

    pub fn snapshot(&self, root: &Path, number: u32) -> PathBuf {
        self.snapshots(root)
            .join(number.to_string())
            .join("snapshot")
    }

    /// Checks that `@` and its `.snapshots` are where they should be.
    pub fn ensure_complete(&self) -> Result<()> {
        let root = &self.config.root_subvol;
        ensure!(
            self.is_subvolume(&self.root()),
            "there is no subvolume {root}"
        );
        ensure!(
            self.is_subvolume(&self.snapshots(&self.root())),
            "{root}/{} is not a subvolume; if a restore failed, run: sudo sdboot-restore undo",
            self.config.snap_dir
        );
        Ok(())
    }

    /// Names of the subvolumes called `PREFIX-YYYYmmdd-HHMMSS`, oldest first.
    pub fn backups(&self, prefix: &str) -> Result<Vec<String>> {
        let context = || format!("cannot list {}", self.top.display());
        let mut names = Vec::new();
        for entry in fs::read_dir(self.top).with_context(context)? {
            let entry = entry.with_context(context)?;
            if let Ok(name) = entry.file_name().into_string()
                && name
                    .strip_prefix(prefix)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(is_timestamp)
                && self.is_subvolume(&entry.path())
            {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Subvolumes inside a root, the deepest first, without `.snapshots`.
    pub fn nested(&self, root: &Path) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        self.collect_nested(root, &self.snapshots(root), &mut found)?;
        Ok(found)
    }

    fn collect_nested(&self, dir: &Path, skip: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
        let context = || format!("cannot list {}", dir.display());
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            // The running system may delete directories meanwhile.
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).with_context(context),
        };
        for entry in entries {
            let entry = entry.with_context(context)?;
            let path = entry.path();
            if path == skip || !entry.file_type().with_context(context)?.is_dir() {
                continue;
            }
            self.collect_nested(&path, skip, found)?;
            if self.is_subvolume(&path) {
                found.push(path);
            }
        }
        Ok(())
    }
}

/// `YYYYmmdd-HHMMSS`
fn is_timestamp(text: &str) -> bool {
    text.len() == 15
        && text.bytes().enumerate().all(|(index, byte)| {
            if index == 8 {
                byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
}

/// Resolves the links of `path` as a system booted from `root` would do, so the
/// result never leaves `root`. Returns it relative to `root`; it may not exist.
pub fn resolve_in(root: &Path, path: &str) -> Result<PathBuf> {
    let mut resolved = PathBuf::new();
    let mut pending: Vec<PathBuf> = components(Path::new(path));
    let mut links = 0;
    while let Some(component) = pending.pop() {
        if component == Path::new("/") {
            resolved.clear();
        } else if component == Path::new("..") {
            resolved.pop();
        } else {
            let next = resolved.join(&component);
            let full = root.join(&next);
            if exists(&full)? && full.is_symlink() {
                links += 1;
                if links > 40 {
                    bail!("too many links in {}", root.join(path).display());
                }
                let target = fs::read_link(&full)
                    .with_context(|| format!("cannot read the link {}", full.display()))?;
                pending.extend(components(&target));
            } else {
                resolved = next;
            }
        }
    }
    Ok(resolved)
}

/// The components in reverse order, to be used as a stack.
fn components(path: &Path) -> Vec<PathBuf> {
    path.components()
        .rev()
        .filter(|component| *component != Component::CurDir)
        .map(|component| PathBuf::from(component.as_os_str()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::testing::{subvolume, temp_dir};

    #[test]
    fn links_never_leave_the_root() {
        let root = temp_dir("resolve");
        fs::create_dir_all(root.join("usr/local/bin")).unwrap();
        symlink("bin", root.join("usr/local/sbin")).unwrap();
        symlink("/usr/local", root.join("absolute")).unwrap();
        symlink("../../../../etc", root.join("escape")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        for (path, expected) in [
            ("usr/local/sbin/x", "usr/local/bin/x"),
            ("absolute/sbin/x", "usr/local/bin/x"),
            ("escape/passwd", "etc/passwd"),
            ("missing/dir", "missing/dir"),
        ] {
            assert_eq!(resolve_in(&root, path).unwrap(), Path::new(expected));
        }
        assert!(resolve_in(&root, "loop").is_err());
    }

    #[test]
    fn finds_backups_and_nested_subvolumes() {
        let top = temp_dir("layout");
        let config = RestoreConfig::default();
        let layout = Layout::fake(&top, &config);
        for name in [
            "@",
            "@/.snapshots",
            "@/.snapshots/1/snapshot",
            "@/var/lib/portables",
            "@/var/lib/portables/a/b",
            "@home",
            "@.broken-20261207-100000",
            "@.broken-20261206-230000",
            "@.broken-mine",
            "@.brokenx-20261206-230000",
        ] {
            subvolume(&top.join(name));
        }
        fs::create_dir(top.join("@.broken-20261208-100000")).unwrap();
        assert_eq!(
            layout.backups("@.broken").unwrap(),
            ["@.broken-20261206-230000", "@.broken-20261207-100000"]
        );
        assert_eq!(
            layout.nested(&layout.root()).unwrap(),
            [
                top.join("@/var/lib/portables/a/b"),
                top.join("@/var/lib/portables")
            ]
        );
    }
}
