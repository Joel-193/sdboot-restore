//! Runs the real binary, without root.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sdboot-restore"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn config_file(name: &str, content: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::write(&path, content).unwrap();
    path
}

#[test]
fn version_comes_from_cargo_toml() {
    let expected = concat!("sdboot-restore ", env!("CARGO_PKG_VERSION"), "\n");
    for flag in ["--version", "-V"] {
        let output = run(&[flag]);
        assert!(output.status.success());
        assert_eq!(stdout(&output), expected);
    }
}

#[test]
fn the_spec_has_the_same_version() {
    let spec = fs::read_to_string("packaging/sdboot-restore.spec").unwrap();
    let version = spec.lines().find_map(|line| line.strip_prefix("Version:"));
    assert_eq!(version.unwrap().trim(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn describe_reads_a_real_process() {
    // A process that calls itself "dnf"; "/dev/null" takes the subcommand place.
    let mut child = {
        use std::os::unix::process::CommandExt;
        Command::new("tail")
            .arg0("dnf")
            .args(["-f", "/dev/null"])
            .stdin(Stdio::null())
            .spawn()
            .unwrap()
    };
    let output = run(&["describe", &child.id().to_string()]);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(stdout(&output), "tmp.snapper_descr=dnf /dev/null\n");
}

#[test]
fn describe_never_fails_nor_prints_an_empty_description() {
    for pid in ["", "abc", "4294967295"] {
        let output = run(&["describe", pid]);
        assert!(output.status.success(), "{pid:?}");
        assert_eq!(stdout(&output), "tmp.snapper_descr=dnf\n", "{pid:?}");
        assert!(stderr(&output).contains("warning"), "{pid:?}");
    }
}

#[test]
fn describe_survives_a_broken_configuration() {
    let file = config_file("broken-describe.toml", "[describe\n");
    let file = file.to_str().unwrap();
    for config in [file, "/nonexistent.toml"] {
        let output = run(&["describe", "--config", config, "--test", "dnf install tree"]);
        assert!(output.status.success());
        assert_eq!(stdout(&output), "tmp.snapper_descr=dnf install tree\n");
        assert!(stderr(&output).contains("using the defaults"));
    }
}

#[test]
fn describe_uses_the_configuration() {
    let file = config_file("packages.toml", "[describe]\npackages = 2\n");
    let file = file.to_str().unwrap();
    let output = run(&["--config", file, "describe", "--test", "dnf install a b c"]);
    assert_eq!(stdout(&output), "tmp.snapper_descr=dnf install a b...\n");
}

#[test]
fn config_check_reports_the_line() {
    let file = config_file("broken-check.toml", "[describe]\n\npackages = true\n");
    let output = run(&["config", "check", "--config", file.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("line 3"), "{}", stderr(&output));
}

const KERNEL: &str = "title      Fedora Linux 45 (Forty Five)\nversion    7.3.7-300.fc45.x86_64\n\
                      options    root=UUID=x quiet\nlinux      /id/linux\n";
const SNAPSHOT: &str = "# managed\ntitle Snapshot 15 (pre, 2026-12-06 19:43 UTC) dnf install a&b\n\
                        version 7.3.7-300.fc45.x86_64\n";
const WINDOWS: &str = "title Windows 11\nefi /EFI/Microsoft/Boot/bootmgfw.efi\n";

/// A new fake ESP with one entry of each kind.
fn fake_esp(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    let entries = root.join("loader/entries");
    fs::create_dir_all(&entries).unwrap();
    fs::write(entries.join("kernel.conf"), KERNEL).unwrap();
    fs::write(entries.join("snapper-sdboot-000015.conf"), SNAPSHOT).unwrap();
    fs::write(entries.join("windows.conf"), WINDOWS).unwrap();
    root
}

fn entry(root: &Path, name: &str) -> String {
    fs::read_to_string(root.join("loader/entries").join(name)).unwrap()
}

fn titles(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sdboot-restore"))
        .arg("titles")
        .args(args)
        .env("KERNEL_INSTALL_BOOT_ROOT", root)
        .output()
        .unwrap()
}

#[test]
fn titles_rewrites_only_the_title_line() {
    let root = fake_esp("esp-write");
    for _ in 0..2 {
        let output = titles(&root, &[]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(stdout(&output), "");
        assert_eq!(
            entry(&root, "kernel.conf"),
            KERNEL.replace(
                "title      Fedora Linux 45 (Forty Five)",
                "title Fedora 45 - Kernel 7.3.7"
            )
        );
        assert_eq!(
            entry(&root, "snapper-sdboot-000015.conf"),
            SNAPSHOT.replace(" (pre, 2026-12-06 19:43 UTC)", " -")
        );
        assert_eq!(entry(&root, "windows.conf"), WINDOWS);
        assert_eq!(
            fs::read_dir(root.join("loader/entries")).unwrap().count(),
            3
        );
    }
    assert_eq!(stdout(&titles(&root, &["--dry-run"])), "");
}

#[test]
fn titles_dry_run_writes_nothing() {
    let root = fake_esp("esp-dry-run");
    let output = titles(&root, &["--dry-run"]);
    assert!(output.status.success());
    assert_eq!(
        stdout(&output),
        "kernel.conf\n  before: Fedora Linux 45 (Forty Five)\n  after:  Fedora 45 - Kernel 7.3.7\n\
         snapper-sdboot-000015.conf\n  \
         before: Snapshot 15 (pre, 2026-12-06 19:43 UTC) dnf install a&b\n  \
         after:  Snapshot 15 - dnf install a&b\n"
    );
    assert_eq!(entry(&root, "kernel.conf"), KERNEL);
    assert_eq!(entry(&root, "snapper-sdboot-000015.conf"), SNAPSHOT);
}

#[test]
fn titles_continues_after_an_unreadable_entry() {
    let root = fake_esp("esp-unreadable");
    // Reading a directory fails even for root.
    fs::create_dir(root.join("loader/entries/bad.conf")).unwrap();
    let output = titles(&root, &[]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("bad.conf"), "{}", stderr(&output));
    assert!(entry(&root, "kernel.conf").starts_with("title Fedora 45 - Kernel"));
}

#[test]
fn titles_skips_foreign_entries_that_are_not_utf8() {
    let root = fake_esp("esp-latin1");
    let foreign = root.join("loader/entries/foreign.conf");
    fs::write(&foreign, b"title Espa\xf1ol\n").unwrap();
    let output = titles(&root, &[]);
    assert!(output.status.success());
    assert!(stderr(&output).contains("foreign.conf"));
    assert_eq!(fs::read(&foreign).unwrap(), b"title Espa\xf1ol\n");
    assert!(entry(&root, "kernel.conf").starts_with("title Fedora 45 - Kernel"));
}

#[test]
fn titles_accepts_a_boot_partition_without_entries() {
    let root = fake_esp("esp-empty");
    fs::remove_dir_all(root.join("loader")).unwrap();
    assert!(titles(&root, &[]).status.success());
    assert!(!titles(&root.join("missing"), &[]).status.success());
}

#[test]
fn titles_finds_the_boot_partition() {
    // `install` sets the mode and closes the script before anyone runs it.
    let bin = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bin");
    let installed = Command::new("install")
        .args(["-D", "-m", "755", "tests/fake-bin/bootctl"])
        .arg(bin.join("bootctl"))
        .status()
        .unwrap();
    assert!(installed.success());

    let root = fake_esp("esp-bootctl");
    let run = |config: &Path, boot_path: &Path| {
        Command::new(env!("CARGO_BIN_EXE_sdboot-restore"))
            .args(["titles", "--dry-run", "--config"])
            .arg(config)
            .env_remove("KERNEL_INSTALL_BOOT_ROOT")
            .env("PATH", &bin)
            .env("FAKE_BOOT_PATH", boot_path)
            .output()
            .unwrap()
    };
    let defaults = config_file("no-esp.toml", "");
    let output = run(&defaults, &root);
    assert!(
        stdout(&output).contains("kernel.conf"),
        "{}",
        stderr(&output)
    );

    let output = run(&defaults, Path::new(""));
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no ESP found"),
        "{}",
        stderr(&output)
    );

    let with_esp = config_file("esp.toml", &format!("[restore]\nesp = {root:?}\n"));
    let output = run(&with_esp, Path::new(""));
    assert!(
        stdout(&output).contains("kernel.conf"),
        "{}",
        stderr(&output)
    );
}
