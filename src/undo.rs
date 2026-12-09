//! `undo`: goes back to the root that the last `restore` replaced. It also
//! recovers from a `restore` or an `undo` that stopped halfway.

use anyhow::{Context, Result, bail, ensure};

use crate::btrfs::Layout;
use crate::config::{Loaded, RestoreConfig};
use crate::kernels::{self, KernelEntry};
use crate::plan::{self, Action, exists};
use crate::restore::timestamp;
use crate::session::Session;
use crate::{Options, esp, ui};

struct Plan {
    actions: Vec<Action>,
    backup: String,
    entry: String,
    /// Whether there is a root to set aside.
    has_root: bool,
}

pub fn run(loaded: &Loaded, options: Options) -> Result<()> {
    let config = &loaded.config.restore;
    let session = Session::open_exclusive(&config.device, options.access())?;
    let layout = Layout::new(session.top(), config);
    let entries = kernels::entries(&esp::boot_root(&config.esp)?)?;
    let discarded = format!("{}-{}", config.discarded_prefix, timestamp()?);
    let plan = plan(&layout, config, &discarded, &entries)?;

    let root = &config.root_subvol;
    ui::info(format_args!("{} will become {root} again", plan.backup));
    if plan.has_root {
        ui::info(format_args!(
            "The current {root} will be kept as {discarded}"
        ));
    } else {
        ui::info(format_args!(
            "There is no {root}: recovering from an interrupted operation"
        ));
    }
    ui::info(format_args!("It will boot with: {}", plan.entry));
    if options.dry_run {
        plan::show(&plan.actions);
        return Ok(());
    }
    if !options.yes {
        ui::confirm("Undo the restore?", "yes")?;
    }

    let (result, _) = session.critical(|| plan::execute(&plan.actions));
    result.map_err(|failure| {
        failure.error.context(
            "the undo is incomplete, but nothing was deleted. \
             Before rebooting, fix the problem and run again: sudo sdboot-restore undo",
        )
    })?;
    ui::info("Done. Reboot now (sudo reboot). Then: sudo sdboot-restore finish");
    Ok(())
}

fn plan(
    layout: &Layout,
    config: &RestoreConfig,
    discarded: &str,
    entries: &[KernelEntry],
) -> Result<Plan> {
    let name = layout
        .backups(&config.broken_prefix)?
        .pop()
        .with_context(|| format!("there is no {}-* to go back to", config.broken_prefix))?;
    let root = layout.root();
    let backup = layout.path(&name);
    let discarded = layout.path(discarded);
    let entry = kernels::entry_for(&backup, entries)?
        .with_context(|| format!("no kernel of {name} is on the ESP, so it would not boot"))?;

    let mut actions = Vec::new();
    let in_root = layout.is_subvolume(&layout.snapshots(&root));
    let in_backup = layout.is_subvolume(&layout.snapshots(&backup));
    match (in_root, in_backup) {
        (true, false) => {
            ensure!(
                !exists(&layout.snapshots(&backup))?,
                "{} is in the way; check it by hand",
                layout.snapshots(&backup).display()
            );
            actions.push(Action::rename(
                layout.snapshots(&root),
                layout.snapshots(&backup),
            ));
        }
        // It was never moved, or a previous undo already moved it back.
        (false, true) => {}
        _ => bail!(
            "unexpected state: {} should be a subvolume of either {} or {name}; check it by hand",
            config.snap_dir,
            config.root_subvol
        ),
    }
    let has_root = exists(&root)?;
    if has_root {
        ensure!(
            !exists(&discarded)?,
            "{} already exists",
            discarded.display()
        );
        actions.push(Action::rename(&root, &discarded));
    }
    actions.push(Action::rename(&backup, &root));
    actions.push(Action::run("bootctl", &["set-oneshot", &entry.id]));
    Ok(Plan {
        actions,
        backup: name,
        entry: entry.id.clone(),
        has_root,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::testing::{subvolume, system, temp_dir};

    /// A root with kernel 1 and two backups with kernel 2; no `.snapshots`.
    fn fixture(name: &str) -> PathBuf {
        let top = temp_dir(name);
        for (root, kernel) in [
            ("@", "1"),
            ("@.broken-20261206-100000", "2"),
            ("@.broken-20261207-100000", "2"),
        ] {
            subvolume(&top.join(root));
            system(&top.join(root), kernel);
        }
        top
    }

    fn shown(top: &Path) -> Result<Vec<String>> {
        let config = RestoreConfig::default();
        let entries = ["1", "2"].map(|version| KernelEntry {
            id: format!("id-{version}.conf"),
            version: version.to_owned(),
            machine_id: None,
            complete: true,
        });
        let plan = plan(
            &Layout::fake(top, &config),
            &config,
            "@.discarded-20261208-100000",
            &entries,
        )?;
        let prefix = format!("{}/", top.display());
        Ok(plan
            .actions
            .iter()
            .map(|action| action.to_string().replace(&prefix, ""))
            .collect())
    }

    const TAIL: [&str; 3] = [
        "mv @ @.discarded-20261208-100000",
        "mv @.broken-20261207-100000 @",
        "bootctl set-oneshot id-2.conf",
    ];

    #[test]
    fn same_steps_as_the_bash_script() {
        let top = fixture("undo-parity");
        subvolume(&top.join("@/.snapshots"));
        let lines = shown(&top).unwrap();
        assert_eq!(
            lines[0],
            "mv @/.snapshots @.broken-20261207-100000/.snapshots"
        );
        assert_eq!(lines[1..], TAIL);
    }

    #[test]
    fn recovers_when_the_snapshots_are_still_in_the_backup() {
        let top = fixture("undo-partial");
        subvolume(&top.join("@.broken-20261207-100000/.snapshots"));
        assert_eq!(shown(&top).unwrap(), TAIL);
        // The empty directory that btrfs leaves in the new root.
        fs::create_dir(top.join("@/.snapshots")).unwrap();
        assert_eq!(shown(&top).unwrap(), TAIL);
    }

    #[test]
    fn recovers_when_there_is_no_root() {
        let top = fixture("undo-no-root");
        subvolume(&top.join("@.broken-20261207-100000/.snapshots"));
        fs::remove_dir_all(top.join("@")).unwrap();
        assert_eq!(shown(&top).unwrap(), TAIL[1..]);
    }

    #[test]
    fn refuses_ambiguous_states() {
        let top = fixture("undo-ambiguous");
        assert!(shown(&top).is_err());
        subvolume(&top.join("@/.snapshots"));
        subvolume(&top.join("@.broken-20261207-100000/.snapshots"));
        assert!(shown(&top).is_err());
    }
}
