//! Short snapshot descriptions built from the dnf command line.

use std::fs;

use anyhow::{Context, Result};

use crate::config::DescribeConfig;

/// Used when nothing better is known: the description must never be empty.
const FALLBACK: &str = "dnf";
const ELLIPSIS: &str = "...";

/// Reads the arguments of a running process from `/proc/PID/cmdline`.
pub fn process_args(pid: &str) -> Result<Vec<String>> {
    // Parsing as a number also guarantees that the path stays inside /proc.
    let pid: u32 = pid
        .parse()
        .with_context(|| format!("invalid PID {pid:?}"))?;
    let path = format!("/proc/{pid}/cmdline");
    let raw = fs::read(&path).with_context(|| format!("cannot read {path}"))?;
    Ok(split_cmdline(&raw))
}

/// The kernel separates the arguments with NUL bytes.
fn split_cmdline(raw: &[u8]) -> Vec<String> {
    raw.split(|&byte| byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

/// Turns `["dnf", "install", "-y", "tree", "fish"]` into `dnf install tree...`.
pub fn describe(words: &[String], config: &DescribeConfig) -> String {
    let text = if words.windows(2).any(|pair| pair == ["offline", "_execute"]) {
        config.offline.clone()
    } else {
        summarize(words.get(1..).unwrap_or_default(), config)
    };
    let text = sanitize(&text);
    let text = text.trim();
    if text.is_empty() {
        return FALLBACK.to_owned();
    }
    truncate(text, config.max_length)
}

/// Summarizes the arguments that follow the program name.
fn summarize(args: &[String], config: &DescribeConfig) -> String {
    let mut shown = vec!["dnf"];
    let mut subcommand = None;
    let mut packages = 0;
    for arg in args {
        if arg.starts_with('-') {
            if config.options {
                shown.push(arg);
            }
        } else if subcommand.is_none() {
            subcommand = Some(arg.as_str());
            shown.push(arg);
        } else {
            packages += 1;
            if packages <= config.packages {
                shown.push(arg);
            }
        }
    }
    // "dnf remove --oldinstallonly" has no package: the option says what it does.
    if packages == 0
        && !config.options
        && matches!(subcommand, Some("install" | "remove"))
        && let Some(option) = args.iter().find(|arg| is_meaningful_option(arg))
    {
        shown.push(option);
    }
    let mut text = shown.join(" ");
    if packages > config.packages {
        text.push_str(ELLIPSIS);
    }
    text
}

/// False for options that do not tell what the transaction does.
fn is_meaningful_option(arg: &str) -> bool {
    arg.starts_with('-')
        && !matches!(arg, "-y" | "--assumeyes" | "--setopt")
        && !arg.starts_with("--setopt=")
}

/// Replaces the characters that could escape from the quotes in
/// `snapper.actions`, where the description ends up in a root `sh -c`, and the
/// control characters that could add lines to our output.
fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\'' | '"' | '`' | '$' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

/// Cuts by characters, not bytes, so it never splits a UTF-8 sequence.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let keep = max.saturating_sub(ELLIPSIS.len());
    let mut short: String = text.chars().take(keep).collect();
    short.push_str(ELLIPSIS);
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(cmdline: &str, config: &DescribeConfig) -> String {
        let words: Vec<String> = cmdline.split_whitespace().map(str::to_owned).collect();
        describe(&words, config)
    }

    #[test]
    fn matches_the_bash_script() {
        let config = DescribeConfig::default();
        for (cmdline, expected) in [
            ("dnf install -y tree", "dnf install tree"),
            ("dnf install -y tree fish", "dnf install tree..."),
            (
                "dnf remove --setopt=x= grub2* shim*",
                "dnf remove grub2*...",
            ),
            ("dnf upgrade --refresh", "dnf upgrade"),
            ("/usr/bin/dnf5 offline _execute", "dnf offline"),
            ("dnf -y", "dnf"),
            ("dnf", "dnf"),
            ("", "dnf"),
            (
                "dnf install a-package-with-a-really-long-name-indeed",
                "dnf install a-package-with-a-really-l...",
            ),
        ] {
            assert_eq!(with(cmdline, &config), expected, "{cmdline:?}");
        }
    }

    #[test]
    fn shows_an_option_when_there_is_no_package() {
        let config = DescribeConfig::default();
        for (cmdline, expected) in [
            (
                "dnf remove -y --setopt=a=b --oldinstallonly",
                "dnf remove --oldinstallonly",
            ),
            ("dnf remove --setopt=a=b", "dnf remove"),
            ("dnf remove --oldinstallonly tree", "dnf remove tree"),
        ] {
            assert_eq!(with(cmdline, &config), expected, "{cmdline:?}");
        }
    }

    #[test]
    fn follows_the_configuration() {
        let config = DescribeConfig {
            packages: 2,
            options: true,
            max_length: 25,
            offline: "offline update".to_owned(),
        };
        for (cmdline, expected) in [
            ("dnf install -y a b", "dnf install -y a b"),
            ("dnf install -y a b c", "dnf install -y a b..."),
            ("dnf install -y aaaaaa bbbbbb", "dnf install -y aaaaaa ..."),
            ("dnf remove --oldinstallonly", "dnf remove --oldinstal..."),
            ("dnf5 offline _execute", "offline update"),
        ] {
            assert_eq!(with(cmdline, &config), expected, "{cmdline:?}");
        }
    }

    #[test]
    fn neutralizes_shell_and_control_characters() {
        let words = ["dnf", "install", "a';$(id)`\"\\\nx=y"].map(str::to_owned);
        let text = describe(&words, &DescribeConfig::default());
        assert_eq!(text, "dnf install a_;_(id)____x=y");
    }

    #[test]
    fn truncates_by_characters() {
        assert_eq!(truncate("ñññññ", 5), "ñññññ");
        assert_eq!(truncate("ññññññ", 5), "ññ...");
    }

    #[test]
    fn splits_proc_cmdline() {
        assert_eq!(
            split_cmdline(b"dnf\0install\0a b\0"),
            ["dnf", "install", "a b"]
        );
        assert_eq!(split_cmdline(b""), Vec::<String>::new());
    }

    #[test]
    fn rejects_pids_that_are_not_numbers() {
        assert!(process_args("../1").is_err());
        assert!(process_args("").is_err());
    }
}
