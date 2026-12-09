//! `restore`: replaces the root subvolume with a snapshot.

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};

use crate::btrfs::{Layout, resolve_in};
use crate::config::{self, Loaded};
use crate::kernels::{self, KernelEntry};
use crate::keys::SBCTL_DIR;
use crate::plan::{self, Action, Failure, exists};
use crate::session::{Access, Session};
use crate::snapper::Info;
use crate::{Options, command, esp, ui};

/// Where the package installs the program.
pub const PACKAGED_PROGRAM: &str = "usr/bin/sdboot-restore";
/// Where `restore` leaves a copy if the snapshot does not have the package. Not
/// in `/usr/bin`, where it would be a file unknown to rpm.
pub const TEMPORARY_PROGRAM: &str = "usr/local/sbin/sdboot-restore";

/// Actions that can be reverted by just renaming the backup again.
const REVERSIBLE: usize = 1;

struct Plan {
    actions: Vec<Action>,
    entry: String,
    /// Nested subvolumes that stay in the backup, relative to the root.
    left_behind: Vec<PathBuf>,
    predates_package: bool,
    predates_sbctl: bool,
}

/// Files of the running system to keep available after the restore.
struct Tools {
    program: PathBuf,
    config: Option<PathBuf>,
}

pub fn run(loaded: &Loaded, number: u32, options: Options) -> Result<()> {
    let config = &loaded.config.restore;
    let session = Session::open_exclusive(&config.device, options.access())?;
    let layout = Layout::new(session.top(), config);
    let entries = kernels::entries(&esp::boot_root(&config.esp)?)?;
    let backup = format!("{}-{}", config.broken_prefix, timestamp()?);
    let tools = Tools {
        program: env::current_exe().context("cannot find this program")?,
        config: loaded.file().map(Path::to_owned),
    };
    let plan = plan(&layout, number, &backup, &entries, &tools)?;

    let root = &config.root_subvol;
    let info = Info::read(&layout.snapshots(&layout.root()).join(number.to_string()));
    ui::info(format_args!(
        "Snapshot {number}: {} ({})",
        info.description,
        info.local_date()
    ));
    ui::info(format_args!("It will boot with: {}", plan.entry));
    ui::info(format_args!(
        "The current {root} will be kept as {backup} (nothing is deleted)"
    ));
    if !plan.left_behind.is_empty() {
        ui::info(
            "Nested subvolumes that stay in the backup (systemd creates its own again, empty):",
        );
        for path in &plan.left_behind {
            ui::progress(format_args!("    /{}", path.display()));
        }
    }
    if plan.predates_sbctl {
        ui::warn(
            "warning: this snapshot does not have sbctl: new kernels will not be signed \
             for Secure Boot until you install it again",
        );
    }
    if options.dry_run {
        plan::show(&plan.actions);
        return Ok(());
    }
    if !options.yes {
        ui::confirm(&format!("Restore {root} to snapshot {number}?"), "yes")?;
    }

    let (result, _) = session.critical(|| execute(&plan.actions, &layout, &backup));
    result?;
    ui::info("Done. Reboot now (sudo reboot), and do not use dnf before rebooting.");
    ui::info("If everything works:  sudo sdboot-restore finish");
    ui::info("To go back:           sudo sdboot-restore undo");
    if plan.predates_package {
        ui::info(
            "This snapshot predates the sdboot-restore package; after finish, run: \
             sudo dnf install sdboot-restore",
        );
    }
    Ok(())
}

/// Local time for the name of a backup.
pub fn timestamp() -> Result<String> {
    Ok(command::run("date", &["+%Y%m%d-%H%M%S"])?.stdout)
}

fn plan(
    layout: &Layout,
    number: u32,
    backup: &str,
    entries: &[KernelEntry],
    tools: &Tools,
) -> Result<Plan> {
    layout.ensure_complete()?;
    let root = layout.root();
    let backup = layout.path(backup);
    let snapshot = layout.snapshot(&root, number);
    ensure!(
        layout.is_subvolume(&snapshot),
        "snapshot {number} does not exist"
    );
    let entry = kernels::entry_for(&snapshot, entries)?.with_context(|| {
        format!("no kernel of snapshot {number} is on the ESP, so it would not boot")
    })?;
    ensure!(!exists(&backup)?, "{} already exists", backup.display());

    let mut actions = vec![
        // The running system does not notice the rename.
        Action::rename(&root, &backup),
        // The snapshot is now inside the backup.
        Action::run(
            "btrfs",
            &[
                "subvolume",
                "snapshot",
                utf8(&layout.snapshot(&backup, number))?,
                utf8(&root)?,
            ],
        ),
    ];
    // btrfs leaves an empty directory in place of a nested subvolume.
    if exists(&layout.snapshots(&snapshot))? {
        actions.push(Action::RemoveEmptyDir(layout.snapshots(&root)));
    }
    actions.push(Action::rename(
        layout.snapshots(&backup),
        layout.snapshots(&root),
    ));
    actions.extend(carry_keys(&root, &backup, &snapshot)?);

    let predates_package = !exists(&snapshot.join(resolve_in(&snapshot, PACKAGED_PROGRAM)?))?;
    if predates_package {
        let target = resolve_in(&snapshot, TEMPORARY_PROGRAM)?;
        actions.push(install("755", &tools.program, &root.join(target))?);
    }
    if let Some(config) = &tools.config {
        let target = resolve_in(&snapshot, config::DEFAULT_PATH)?;
        if !exists(&snapshot.join(&target))? {
            actions.push(install("644", config, &root.join(target))?);
        }
    }
    // Only for the next boot: newer kernels stay on the ESP until `finish`.
    actions.push(Action::run("bootctl", &["set-oneshot", &entry.id]));

    let has_sbctl = |system: &Path| -> Result<bool> {
        exists(&system.join(resolve_in(system, "usr/bin/sbctl")?))
    };
    Ok(Plan {
        actions,
        entry: entry.id.clone(),
        left_behind: layout
            .nested(&root)?
            .iter()
            .filter_map(|path| path.strip_prefix(&root).ok())
            .map(Path::to_owned)
            .collect(),
        predates_package,
        predates_sbctl: has_sbctl(&root)? && !has_sbctl(&snapshot)?,
    })
}

/// Copies the Secure Boot keys of the current root to the new one, so they
/// always match the ones enrolled in the firmware. They are not moved: `undo`
/// needs them in the backup.
fn carry_keys(root: &Path, backup: &Path, snapshot: &Path) -> Result<Vec<Action>> {
    let source = resolve_in(root, SBCTL_DIR)?;
    if !root.join(&source).is_dir() {
        return Ok(Vec::new());
    }
    let target = resolve_in(snapshot, SBCTL_DIR)?;
    ensure!(
        snapshot.join(&target).parent().is_some_and(Path::is_dir),
        "the snapshot has no directory for /{}",
        target.display()
    );
    let beside = |suffix: &str| PathBuf::from(format!("{}.{suffix}", target.display()));
    let (new, old) = (beside("sdboot-restore-new"), beside("sdboot-restore-old"));

    let mut actions = Vec::new();
    for leftover in [&new, &old] {
        if exists(&snapshot.join(leftover))? {
            actions.push(Action::RemoveTree(root.join(leftover)));
        }
    }
    // -a keeps the owner, the mode and the SELinux label.
    actions.push(Action::run(
        "cp",
        &["-aT", utf8(&backup.join(&source))?, utf8(&root.join(&new))?],
    ));
    let replaces = exists(&snapshot.join(&target))?;
    if replaces {
        actions.push(Action::rename(root.join(&target), root.join(&old)));
    }
    actions.push(Action::rename(root.join(&new), root.join(&target)));
    if replaces {
        actions.push(Action::RemoveTree(root.join(&old)));
    }
    Ok(actions)
}

fn install(mode: &str, from: &Path, to: &Path) -> Result<Action> {
    Ok(Action::run(
        "install",
        &["-D", "-m", mode, utf8(from)?, utf8(to)?],
    ))
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("{} is not valid UTF-8", path.display()))
}

fn execute(actions: &[Action], layout: &Layout, backup: &str) -> Result<()> {
    let Err(Failure { done, error }) = plan::execute(actions) else {
        return Ok(());
    };
    if done < REVERSIBLE {
        return Err(error.context("nothing was changed"));
    }
    if done == REVERSIBLE {
        let revert = [Action::rename(layout.path(backup), layout.root())];
        return Err(match plan::execute(&revert) {
            Ok(()) => error.context("nothing was changed"),
            Err(failure) => anyhow!(
                "{error:#}; and it could not be reverted: {:#}. \
                 Do NOT reboot: run sudo sdboot-restore undo",
                failure.error
            ),
        });
    }
    Err(error.context(format!(
        "the restore is incomplete, but the previous system is safe in {backup}. \
         Before rebooting, run: sudo sdboot-restore undo"
    )))
}

impl Options {
    pub fn access(self) -> Access {
        if self.dry_run {
            Access::ReadOnly
        } else {
            Access::ReadWrite
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::config::RestoreConfig;
    use crate::testing::{subvolume, system, temp_dir, write};

    const BACKUP: &str = "@.broken-20261207-100000";

    fn entry(version: &str) -> KernelEntry {
        KernelEntry {
            id: format!("id-{version}.conf"),
            version: version.to_owned(),
            machine_id: None,
            complete: true,
        }
    }

    /// `@` with kernel 2 and snapshot 5 with kernel 1.
    fn fixture(name: &str) -> PathBuf {
        let top = temp_dir(name);
        let snapshot = top.join("@/.snapshots/5/snapshot");
        for path in [&top.join("@"), &top.join("@/.snapshots"), &snapshot] {
            subvolume(path);
        }
        system(&top.join("@"), "2");
        system(&snapshot, "1");
        fs::create_dir(snapshot.join(".snapshots")).unwrap();
        top
    }

    fn shown(top: &Path, number: u32, entries: &[KernelEntry]) -> Result<(Vec<String>, Plan)> {
        let config = RestoreConfig::default();
        let tools = Tools {
            program: PathBuf::from("/bin/me"),
            config: Some(PathBuf::from("/my.toml")),
        };
        let plan = plan(&Layout::fake(top, &config), number, BACKUP, entries, &tools)?;
        let prefix = format!("{}/", top.display());
        let lines = plan
            .actions
            .iter()
            .map(|action| action.to_string().replace(&prefix, ""))
            .collect();
        Ok((lines, plan))
    }

    #[test]
    fn same_steps_as_the_bash_script() {
        let top = fixture("restore-parity");
        let snapshot = top.join("@/.snapshots/5/snapshot");
        write(&snapshot.join(PACKAGED_PROGRAM), "");
        write(&snapshot.join("etc/sdboot-restore.toml"), "");
        subvolume(&top.join("@/var/lib/portables"));
        let (lines, plan) = shown(&top, 5, &[entry("1"), entry("2")]).unwrap();
        assert_eq!(
            lines,
            [
                "mv @ @.broken-20261207-100000",
                "btrfs subvolume snapshot @.broken-20261207-100000/.snapshots/5/snapshot @",
                "rmdir @/.snapshots",
                "mv @.broken-20261207-100000/.snapshots @/.snapshots",
                "bootctl set-oneshot id-1.conf",
            ]
        );
        assert_eq!(plan.left_behind, [Path::new("var/lib/portables")]);
        assert!(!plan.predates_package && !plan.predates_sbctl);
    }

    #[test]
    fn carries_the_keys_and_the_program() {
        let top = fixture("restore-tools");
        let snapshot = top.join("@/.snapshots/5/snapshot");
        write(&top.join("@/var/lib/sbctl/keys/db.key"), "current");
        write(&top.join("@/usr/bin/sbctl"), "");
        write(&snapshot.join("var/lib/sbctl/keys/db.key"), "old");
        // As in Fedora, where sbin is a link to bin.
        fs::create_dir_all(snapshot.join("usr/local/bin")).unwrap();
        symlink("bin", snapshot.join("usr/local/sbin")).unwrap();
        let (lines, plan) = shown(&top, 5, &[entry("1")]).unwrap();
        assert_eq!(
            lines[4..],
            [
                "cp -aT @.broken-20261207-100000/var/lib/sbctl @/var/lib/sbctl.sdboot-restore-new",
                "mv @/var/lib/sbctl @/var/lib/sbctl.sdboot-restore-old",
                "mv @/var/lib/sbctl.sdboot-restore-new @/var/lib/sbctl",
                "rm -r @/var/lib/sbctl.sdboot-restore-old",
                "install -D -m 755 /bin/me @/usr/local/bin/sdboot-restore",
                "install -D -m 644 /my.toml @/etc/sdboot-restore.toml",
                "bootctl set-oneshot id-1.conf",
            ]
        );
        assert!(plan.predates_package && plan.predates_sbctl);
    }

    #[test]
    fn keeps_the_keys_of_the_snapshot_if_there_are_no_others() {
        let top = fixture("restore-no-keys");
        write(
            &top.join("@/.snapshots/5/snapshot/var/lib/sbctl/keys/db.key"),
            "old",
        );
        let (lines, _) = shown(&top, 5, &[entry("1")]).unwrap();
        assert!(
            !lines.iter().any(|line| line.contains("sbctl")),
            "{lines:?}"
        );
    }

    #[test]
    fn refuses_what_would_not_work() {
        let top = fixture("restore-refuse");
        let error = |number, entries: &[KernelEntry]| {
            format!("{:#}", shown(&top, number, entries).err().unwrap())
        };
        assert!(error(6, &[entry("1")]).contains("snapshot 6 does not exist"));
        assert!(error(5, &[entry("2")]).contains("would not boot"));
        fs::create_dir(top.join(BACKUP)).unwrap();
        assert!(error(5, &[entry("1")]).contains("already exists"));
    }
}
