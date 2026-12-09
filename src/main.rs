//! Command line entry point: parses the arguments and calls the right module.

mod btrfs;
mod command;
mod config;
mod describe;
mod esp;
mod finish;
mod kernels;
mod keys;
mod plan;
mod restore;
mod session;
mod snapper;
#[cfg(test)]
mod testing;
mod titles;
mod ui;
mod undo;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};

use crate::btrfs::Layout;
use crate::session::Session;

/// Snapshot rollback and short boot menu titles for systemd-boot and snapper.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Configuration file [default: /etc/sdboot-restore.toml]
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

/// Flags of the commands that change the system.
#[derive(Args, Clone, Copy)]
struct Options {
    /// Show what would be done without changing anything
    #[arg(long)]
    dry_run: bool,

    /// Do not ask for confirmation
    #[arg(long)]
    yes: bool,
}

#[derive(Subcommand)]
enum Command {
    /// List the snapshots, even from a system booted from one
    List,
    /// Replace the root subvolume with a snapshot, keeping the current one
    Restore {
        /// Number of the snapshot
        #[arg(value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
        number: u32,

        #[command(flatten)]
        options: Options,
    },
    /// Go back to the system that the last restore replaced
    Undo(Options),
    /// Delete the backups and the orphan kernels once everything works
    Finish(Options),
    /// Print a short snapshot description for a dnf5 transaction
    Describe {
        // A string, not a number: a bad PID must still print a description.
        /// PID of the running dnf process
        #[arg(required_unless_present = "test", conflicts_with = "test")]
        pid: Option<String>,

        /// Describe this command line instead of a running process
        #[arg(long, value_name = "CMDLINE")]
        test: Option<String>,
    },
    /// Shorten the titles of the systemd-boot menu
    Titles {
        /// Show the changes without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Inspect the configuration
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Validate the configuration file
    Check,
    /// Show the effective configuration and where each value comes from
    Show,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            ui::warn(format_args!("error: {error:#}"));
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let path = cli.config.as_deref();
    match cli.command {
        Command::List => {
            let config = config::load(path)?.config.restore;
            let session = Session::open_shared(&config.device)?;
            ui::print(&snapper::list(&Layout::new(session.top(), &config))?)
        }
        Command::Restore { number, options } => restore::run(&config::load(path)?, number, options),
        Command::Undo(options) => undo::run(&config::load(path)?, options),
        Command::Finish(options) => finish::run(&config::load(path)?, options),
        Command::Describe { pid, test } => describe(path, pid.as_deref(), test.as_deref()),
        Command::Titles { dry_run } => titles(path, dry_run),
        Command::Config { command } => {
            let loaded = config::load(path)?;
            ui::print(&match command {
                ConfigCommand::Check => loaded.summary(),
                ConfigCommand::Show => loaded.show()?,
            })
        }
    }
}

/// dnf depends on this output, so every problem is only a warning.
fn describe(path: Option<&Path>, pid: Option<&str>, test: Option<&str>) -> Result<()> {
    let config = config_or_defaults(path);
    let words = match test {
        Some(cmdline) => cmdline.split_whitespace().map(str::to_owned).collect(),
        None => describe::process_args(pid.unwrap_or_default()).unwrap_or_else(|error| {
            ui::warn(format_args!("warning: {error:#}"));
            Vec::new()
        }),
    };
    let description = describe::describe(&words, &config.describe);
    ui::print(&format!("tmp.snapper_descr={description}\n"))
}

fn titles(path: Option<&Path>, dry_run: bool) -> Result<()> {
    let config = config_or_defaults(path);
    let boot_root = esp::boot_root(&config.restore.esp)?;
    let titles::Plan {
        changes,
        skipped,
        mut errors,
    } = titles::plan(&boot_root, &config.titles)?;
    for path in &skipped {
        ui::warn(format_args!(
            "warning: skipping {}: not UTF-8",
            path.display()
        ));
    }
    for change in &changes {
        if dry_run {
            ui::print(&change.preview())?;
        } else if let Err(error) = change.apply() {
            errors.push(error);
        }
    }
    for error in &errors {
        ui::warn(format_args!("warning: {error:#}"));
    }
    ensure!(errors.is_empty(), "{} entries failed", errors.len());
    Ok(())
}

/// For the commands run by dnf, kernel-install and systemd, which must not fail
/// because of a typo in the configuration.
fn config_or_defaults(path: Option<&Path>) -> config::Config {
    match config::load(path) {
        Ok(loaded) => loaded.config,
        Err(error) => {
            ui::warn(format_args!("warning: {error:#}; using the defaults"));
            config::Config::default()
        }
    }
}
