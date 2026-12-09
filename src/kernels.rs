//! Kernels installed in a root and their entries on the ESP.

use std::cmp::Ordering;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};

use crate::esp;

/// A boot entry written by kernel-install.
pub struct KernelEntry {
    /// Identifier for `bootctl set-oneshot`.
    pub id: String,
    pub version: String,
    pub machine_id: Option<String>,
    /// Whether its kernel and initrd are on the ESP.
    pub complete: bool,
}

/// The kernel entries, without the ones for snapshots.
pub fn entries(boot_root: &Path) -> Result<Vec<KernelEntry>> {
    let mut entries = Vec::new();
    for path in esp::entry_files(boot_root)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with(esp::SNAPSHOT_PREFIX) {
            continue;
        }
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            // Not UTF-8: it belongs to another system.
            Err(error) if error.kind() == ErrorKind::InvalidData => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        let Some(version) = esp::value(&text, "version") else {
            continue;
        };
        entries.push(KernelEntry {
            id: entry_id(&name),
            version: version.to_owned(),
            machine_id: esp::value(&text, "machine-id").map(str::to_owned),
            complete: ["linux", "initrd"].iter().all(|key| {
                esp::value(&text, key)
                    .is_none_or(|file| boot_root.join(file.trim_start_matches('/')).is_file())
            }),
        });
    }
    Ok(entries)
}

/// The file name without the boot counter: `a+3-1.conf` is the entry `a.conf`.
fn entry_id(name: &str) -> String {
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if let Some((base, counter)) = name
        .strip_suffix(".conf")
        .and_then(|stem| stem.rsplit_once('+'))
        && counter.splitn(2, '-').all(is_number)
    {
        return format!("{base}.conf");
    }
    name.to_owned()
}

/// Versions with modules and a kernel inside `root`, newest first.
pub fn installed(root: &Path) -> Result<Vec<String>> {
    let dir = root.join("usr/lib/modules");
    let context = || format!("cannot list {}", dir.display());
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(context),
    };
    let mut versions = Vec::new();
    for entry in entries {
        let entry = entry.with_context(context)?;
        if entry.path().join("vmlinuz").is_file()
            && let Ok(version) = entry.file_name().into_string()
        {
            versions.push(version);
        }
    }
    versions.sort_by(|a, b| compare_versions(b, a));
    Ok(versions)
}

/// The entry with the newest kernel that is both in `root` and on the ESP.
pub fn entry_for<'a>(root: &Path, entries: &'a [KernelEntry]) -> Result<Option<&'a KernelEntry>> {
    Ok(installed(root)?.iter().find_map(|version| {
        entries
            .iter()
            .find(|entry| entry.complete && entry.version == *version)
    }))
}

/// Compares the numbers by value, so 7.10 is newer than 7.9.
fn compare_versions(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    while !a.is_empty() && !b.is_empty() {
        let (part_a, rest_a) = split_part(a);
        let (part_b, rest_b) = split_part(b);
        let order = if starts_with_digit(part_a) && starts_with_digit(part_b) {
            let (number_a, number_b) = (
                part_a.trim_start_matches('0'),
                part_b.trim_start_matches('0'),
            );
            // Without leading zeros, the longer number is the greater one.
            (number_a.len(), number_a).cmp(&(number_b.len(), number_b))
        } else {
            part_a.cmp(part_b)
        };
        if order != Ordering::Equal {
            return order;
        }
        (a, b) = (rest_a, rest_b);
    }
    a.len().cmp(&b.len())
}

fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// Splits off the leading run of digits or of other characters.
fn split_part(text: &str) -> (&str, &str) {
    let digits = starts_with_digit(text);
    let end = text
        .find(|c: char| c.is_ascii_digit() != digits)
        .unwrap_or(text.len());
    text.split_at(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{temp_dir, write};

    #[test]
    fn sorts_versions_like_sort_v() {
        let mut versions = [
            "7.10.1-200.fc45.x86_64",
            "7.9.12-200.fc45.x86_64",
            "7.3.7-300.fc45.x86_64",
            "7.3.7-200.fc44.x86_64",
            "7.11.0-0.rc1.fc46.x86_64",
            "7.11.0-300.fc46.x86_64",
        ];
        versions.sort_by(|a, b| compare_versions(b, a));
        assert_eq!(
            versions,
            [
                "7.11.0-300.fc46.x86_64",
                "7.11.0-0.rc1.fc46.x86_64",
                "7.10.1-200.fc45.x86_64",
                "7.9.12-200.fc45.x86_64",
                "7.3.7-300.fc45.x86_64",
                "7.3.7-200.fc44.x86_64",
            ]
        );
    }

    #[test]
    fn removes_the_boot_counter() {
        for (name, id) in [
            ("a.conf", "a.conf"),
            ("a+3.conf", "a.conf"),
            ("a+2-1.conf", "a.conf"),
            ("a+debug.conf", "a+debug.conf"),
        ] {
            assert_eq!(entry_id(name), id);
        }
    }

    #[test]
    fn picks_the_newest_kernel_present_on_both_sides() {
        let dir = temp_dir("kernels");
        let (root, esp) = (dir.join("root"), dir.join("esp"));
        for version in ["7.9.1", "7.10.1", "7.11.1", "7.12.1"] {
            write(&root.join(format!("usr/lib/modules/{version}/vmlinuz")), "");
        }
        write(&root.join("usr/lib/modules/7.13.1/modules.dep"), "");
        for version in ["7.9.1", "7.10.1", "7.11.1", "7.13.1"] {
            write(
                &esp.join(format!("loader/entries/id-{version}.conf")),
                &format!("version {version}\nlinux /id/{version}/linux\n"),
            );
            write(&esp.join(format!("id/{version}/linux")), "");
        }
        write(
            &esp.join("loader/entries/snapper-sdboot-000001.conf"),
            "version 7.12.1\n",
        );
        // An entry without its kernel would not boot.
        fs::remove_file(esp.join("id/7.11.1/linux")).unwrap();

        let entries = entries(&esp).unwrap();
        let entry = entry_for(&root, &entries).unwrap().unwrap();
        assert_eq!(entry.id, "id-7.10.1.conf");
        assert!(entry_for(&dir, &entries).unwrap().is_none());
    }
}
