//! `finish`: deletes the backups and the kernels that nobody uses any more.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

use crate::btrfs::Layout;
use crate::config::{Loaded, RestoreConfig};
use crate::kernels::{self, KernelEntry};
use crate::plan::{self, Action};
use crate::restore::{PACKAGED_PROGRAM, TEMPORARY_PROGRAM};
use crate::session::Session;
use crate::{Options, esp, keys, ui};

/// Something to delete after its own confirmation.
struct Item {
    name: String,
    question: String,
    /// Deleting it would lose Secure Boot keys.
    unique_keys: bool,
    actions: Vec<Action>,
}

pub fn run(loaded: &Loaded, options: Options) -> Result<()> {
    let config = &loaded.config.restore;
    let session = Session::open_exclusive(&config.device, options.access())?;
    let layout = Layout::new(session.top(), config);
    layout.ensure_complete()?;

    let running = Path::new("/");
    ensure!(
        same_directory(running, &layout.root())?,
        "boot the normal system ({}) first, not a snapshot; if you have just \
         restored or undone, reboot",
        config.root_subvol
    );
    let installed = kernels::installed(running)?;
    let release = fs::read_to_string("/proc/sys/kernel/osrelease")
        .context("cannot read the version of the running kernel")?;
    let release = release.trim();
    ensure!(
        installed.iter().any(|version| version == release),
        "the running kernel ({release}) is not installed in this system; \
         reboot with one that is"
    );
    let machine_id =
        fs::read_to_string("/etc/machine-id").context("cannot read /etc/machine-id")?;
    let entries = kernels::entries(&esp::boot_root(&config.esp)?)?;

    let mut items = backups(&layout, config)?;
    items.extend(orphan_kernels(&entries, &installed, machine_id.trim()));
    for item in &items {
        if item.unique_keys {
            ui::warn(format_args!(
                "warning: {} has Secure Boot keys (/{}) that the current system does not \
                 have. If they are the enrolled ones, you need them to sign new kernels",
                item.name,
                keys::SBCTL_DIR
            ));
        }
        if options.dry_run {
            plan::show(&item.actions);
            continue;
        }
        if !options.yes {
            ui::confirm(&item.question, "yes")?;
        }
        // Asked even with --yes: there is no way back.
        if item.unique_keys {
            ui::confirm(
                "These keys cannot be recovered. Delete them?",
                "delete keys",
            )?;
        }
        let (result, interrupted) = session.critical(|| plan::execute(&item.actions));
        result.map_err(|failure| failure.error)?;
        if interrupted {
            bail!("interrupted; run finish again to continue");
        }
    }
    if items.is_empty() {
        ui::info("There is nothing to clean up.");
    } else if !options.dry_run {
        ui::info("Finished.");
    }
    if !options.dry_run
        && let Some(advice) = temporary_copy_advice(running)
    {
        ui::info(advice);
    }
    Ok(())
}

/// What to do with the copy of the program that `restore` leaves, which hides
/// the packaged one in `PATH`. Never suggests deleting the only one.
fn temporary_copy_advice(root: &Path) -> Option<String> {
    if !root.join(TEMPORARY_PROGRAM).exists() {
        return None;
    }
    Some(if root.join(PACKAGED_PROGRAM).exists() {
        format!(
            "A temporary copy hides the sdboot-restore package. Remove it: \
             sudo rm /{TEMPORARY_PROGRAM}"
        )
    } else {
        format!(
            "This is a temporary copy. To replace it with the package: \
             sudo dnf install sdboot-restore && sudo rm /{TEMPORARY_PROGRAM}"
        )
    })
}

/// The device number is different for each btrfs subvolume, so this also tells
/// apart other subvolumes, other disks and the overlay of a booted snapshot.
fn same_directory(a: &Path, b: &Path) -> Result<bool> {
    let id = |path: &Path| {
        fs::metadata(path)
            .map(|data| (data.dev(), data.ino()))
            .with_context(|| format!("cannot check {}", path.display()))
    };
    Ok(id(a)? == id(b)?)
}

fn backups(layout: &Layout, config: &RestoreConfig) -> Result<Vec<Item>> {
    let mut names = layout.backups(&config.broken_prefix)?;
    names.extend(layout.backups(&config.discarded_prefix)?);
    let mut items = Vec::new();
    for name in names {
        let path = layout.path(&name);
        // After a failed restore, this would delete every snapshot.
        ensure!(
            !layout.is_subvolume(&layout.snapshots(&path)),
            "{name} contains {}; check it by hand",
            config.snap_dir
        );
        // btrfs does not delete a subvolume that contains others.
        let mut subvolumes = layout.nested(&path)?;
        subvolumes.push(path.clone());
        let mut actions = Vec::new();
        for subvolume in &subvolumes {
            let subvolume = subvolume
                .to_str()
                .with_context(|| format!("{} is not valid UTF-8", subvolume.display()))?;
            actions.push(Action::run("btrfs", &["subvolume", "delete", subvolume]));
        }
        items.push(Item {
            question: format!("Delete the subvolume {name} and the ones inside it?"),
            unique_keys: keys::only_in_backup(&path, &layout.root())?,
            actions,
            name,
        });
    }
    Ok(items)
}

/// Kernels of this system on the ESP that are no longer installed.
fn orphan_kernels(entries: &[KernelEntry], installed: &[String], machine_id: &str) -> Vec<Item> {
    let mut versions: Vec<&str> = entries
        .iter()
        .filter(|entry| {
            // Another system can share the ESP.
            entry
                .machine_id
                .as_deref()
                .is_none_or(|id| id == machine_id)
                && is_safe_version(&entry.version)
                && !installed.contains(&entry.version)
        })
        .map(|entry| entry.version.as_str())
        .collect();
    versions.sort_unstable();
    versions.dedup();
    versions
        .into_iter()
        .map(|version| Item {
            name: version.to_owned(),
            question: format!("Remove the orphan kernel {version} from the ESP?"),
            unique_keys: false,
            actions: vec![Action::run("kernel-install", &["remove", version])],
        })
        .collect()
}

/// kernel-install deletes a directory with this name: it must not be an option
/// nor a path.
fn is_safe_version(version: &str) -> bool {
    version.starts_with(|c: char| c.is_ascii_alphanumeric())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+~-".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{subvolume, temp_dir, write};

    #[test]
    fn deletes_nested_subvolumes_first() {
        let top = temp_dir("finish-backups");
        let config = RestoreConfig::default();
        let layout = Layout::fake(&top, &config);
        for name in [
            "@",
            "@home",
            "@.broken-20261207-100000",
            "@.broken-20261207-100000/var/lib/portables",
            "@.discarded-20261207-110000",
        ] {
            subvolume(&top.join(name));
        }
        write(
            &top.join("@.discarded-20261207-110000/var/lib/sbctl/keys/db.key"),
            "x",
        );
        let items = backups(&layout, &config).unwrap();
        let prefix = format!("{}/", top.display());
        let lines: Vec<Vec<String>> = items
            .iter()
            .map(|item| {
                item.actions
                    .iter()
                    .map(|action| action.to_string().replace(&prefix, ""))
                    .collect()
            })
            .collect();
        assert_eq!(
            lines,
            [
                vec![
                    "btrfs subvolume delete @.broken-20261207-100000/var/lib/portables",
                    "btrfs subvolume delete @.broken-20261207-100000",
                ],
                vec!["btrfs subvolume delete @.discarded-20261207-110000"],
            ]
        );
        assert!(!items[0].unique_keys && items[1].unique_keys);

        subvolume(&top.join("@.broken-20261207-100000/.snapshots"));
        assert!(backups(&layout, &config).is_err());
    }

    #[test]
    fn never_suggests_deleting_the_only_program() {
        let root = temp_dir("finish-advice");
        assert_eq!(temporary_copy_advice(&root), None);
        write(&root.join(TEMPORARY_PROGRAM), "");
        let advice = temporary_copy_advice(&root).unwrap();
        assert!(advice.contains("dnf install sdboot-restore && sudo rm /usr/local/sbin/"));
        write(&root.join(PACKAGED_PROGRAM), "");
        let advice = temporary_copy_advice(&root).unwrap();
        assert!(advice.contains("sudo rm /usr/local/sbin/") && !advice.contains("dnf"));
    }

    #[test]
    fn removes_only_orphan_kernels_of_this_system() {
        let entry = |version: &str, machine_id: Option<&str>| KernelEntry {
            id: String::new(),
            version: version.to_owned(),
            machine_id: machine_id.map(str::to_owned),
            complete: true,
        };
        let entries = [
            entry("7.3.7-300.fc45.x86_64", Some("me")),
            entry("7.4.1-300.fc45.x86_64", Some("me")),
            entry("7.4.1-300.fc45.x86_64", Some("me")),
            entry("7.5.0", None),
            entry("7.3.5-2-cachyos", Some("other")),
            entry("../../EFI", Some("me")),
            entry("--help", Some("me")),
        ];
        let installed = ["7.3.7-300.fc45.x86_64".to_owned()];
        let lines: Vec<String> = orphan_kernels(&entries, &installed, "me")
            .iter()
            .flat_map(|item| item.actions.iter().map(ToString::to_string))
            .collect();
        assert_eq!(
            lines,
            [
                "kernel-install remove 7.4.1-300.fc45.x86_64",
                "kernel-install remove 7.5.0"
            ]
        );
    }
}
