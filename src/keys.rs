//! Secure Boot keys of sbctl, which live inside the root subvolume.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::btrfs::resolve_in;

/// Where sbctl keeps its keys and its database.
pub const SBCTL_DIR: &str = "var/lib/sbctl";

/// Whether `backup` has keys that `current` does not have, or has different.
pub fn only_in_backup(backup: &Path, current: &Path) -> Result<bool> {
    let keys = read_keys(backup)?;
    Ok(!keys.is_empty() && keys != read_keys(current)?)
}

/// The files under `keys`, by relative path.
fn read_keys(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>> {
    let dir = root.join(resolve_in(root, SBCTL_DIR)?).join("keys");
    let mut files = BTreeMap::new();
    collect(&dir, &dir, &mut files)?;
    Ok(files)
}

fn collect(base: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) -> Result<()> {
    let context = || format!("cannot read {}", dir.display());
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(context),
    };
    for entry in entries {
        let entry = entry.with_context(context)?;
        let path = entry.path();
        let kind = entry.file_type().with_context(context)?;
        if kind.is_dir() {
            collect(base, &path, files)?;
        } else if kind.is_file() {
            let bytes =
                fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
            let relative = path.strip_prefix(base).unwrap_or(&path).to_owned();
            files.insert(relative, bytes);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{temp_dir, write};

    #[test]
    fn detects_unique_keys() {
        let dir = temp_dir("keys");
        let (backup, current) = (dir.join("backup"), dir.join("current"));
        assert!(!only_in_backup(&backup, &current).unwrap());
        write(&backup.join("var/lib/sbctl/keys/db/db.key"), "1");
        assert!(only_in_backup(&backup, &current).unwrap());
        write(&current.join("var/lib/sbctl/keys/db/db.key"), "2");
        assert!(only_in_backup(&backup, &current).unwrap());
        write(&current.join("var/lib/sbctl/keys/db/db.key"), "1");
        assert!(!only_in_backup(&backup, &current).unwrap());
    }
}
