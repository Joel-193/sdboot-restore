//! `/etc/sdboot-restore.toml`: defaults, parsing and validation.

use std::fmt::Write;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::titles;

pub const DEFAULT_PATH: &str = "/etc/sdboot-restore.toml";
/// Enough for "dnf" followed by "...".
const MIN_LENGTH: usize = 6;

// The validators run while parsing, so their errors carry the line number.

#[derive(Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub titles: TitlesConfig,
    pub describe: DescribeConfig,
    pub restore: RestoreConfig,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TitlesConfig {
    #[serde(deserialize_with = "kernel_template")]
    pub kernel: String,
    #[serde(deserialize_with = "snapshot_template")]
    pub snapshot: String,
}

impl Default for TitlesConfig {
    fn default() -> Self {
        Self {
            kernel: "Fedora {fedora} - Kernel {kernel}".to_owned(),
            snapshot: "Snapshot {num} - {description}".to_owned(),
        }
    }
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DescribeConfig {
    /// Packages shown before "...".
    pub packages: usize,
    /// Whether to include options such as `-y`.
    pub options: bool,
    /// Maximum length in characters, "..." included.
    #[serde(deserialize_with = "max_length")]
    pub max_length: usize,
    /// Text for `dnf5 offline _execute`.
    #[serde(deserialize_with = "single_line")]
    pub offline: String,
}

impl Default for DescribeConfig {
    fn default() -> Self {
        Self {
            packages: 1,
            options: false,
            max_length: 40,
            offline: "dnf offline".to_owned(),
        }
    }
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RestoreConfig {
    #[serde(deserialize_with = "absolute_path")]
    pub device: String,
    #[serde(deserialize_with = "file_name")]
    pub root_subvol: String,
    #[serde(deserialize_with = "file_name")]
    pub snap_dir: String,
    #[serde(deserialize_with = "file_name")]
    pub broken_prefix: String,
    #[serde(deserialize_with = "file_name")]
    pub discarded_prefix: String,
    /// Empty: ask `bootctl --print-boot-path`.
    #[serde(deserialize_with = "optional_absolute_path")]
    pub esp: String,
}

impl Default for RestoreConfig {
    fn default() -> Self {
        Self {
            device: "/dev/mapper/root".to_owned(),
            root_subvol: "@".to_owned(),
            snap_dir: ".snapshots".to_owned(),
            broken_prefix: "@.broken".to_owned(),
            discarded_prefix: "@.discarded".to_owned(),
            esp: String::new(),
        }
    }
}

/// The effective configuration, plus what the file contained.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    path: PathBuf,
    /// `None` if the default file does not exist.
    raw: Option<toml::Table>,
}

/// Loads `path`, or the default file if `None`. Only the default may be missing.
pub fn load(path: Option<&Path>) -> Result<Loaded> {
    let file = path.unwrap_or(Path::new(DEFAULT_PATH));
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if path.is_none() && error.kind() == ErrorKind::NotFound => {
            return Ok(Loaded {
                config: Config::default(),
                path: file.to_owned(),
                raw: None,
            });
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", file.display()));
        }
    };
    let (config, raw) =
        parse(&text).with_context(|| format!("invalid configuration in {}", file.display()))?;
    Ok(Loaded {
        config,
        path: file.to_owned(),
        raw: Some(raw),
    })
}

fn parse(text: &str) -> Result<(Config, toml::Table)> {
    let config: Config = toml::from_str(text)?;
    ensure!(
        config.restore.broken_prefix != config.restore.discarded_prefix,
        "restore.broken_prefix and restore.discarded_prefix must be different"
    );
    Ok((config, toml::from_str(text)?))
}

impl Loaded {
    /// The file that was read, if any.
    pub fn file(&self) -> Option<&Path> {
        self.raw.is_some().then_some(self.path.as_path())
    }

    /// One line for `config check`.
    pub fn summary(&self) -> String {
        let path = self.path.display();
        if self.raw.is_some() {
            format!("{path}: OK\n")
        } else {
            format!("{path}: not found, using the defaults\n")
        }
    }

    /// The effective configuration as TOML, with the origin of each value.
    pub fn show(&self) -> Result<String> {
        let effective =
            toml::Table::try_from(&self.config).context("cannot serialize the configuration")?;
        let mut out = String::new();
        for (section, values) in &effective {
            let Some(values) = values.as_table() else {
                continue;
            };
            let in_file = self.raw.as_ref().and_then(|raw| raw.get(section));
            writeln!(out, "[{section}]")?;
            for (key, value) in values {
                if in_file.and_then(|table| table.get(key)).is_some() {
                    writeln!(out, "{key} = {value}  # {}", self.path.display())?;
                } else {
                    writeln!(out, "{key} = {value}  # default")?;
                }
            }
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
        Ok(out)
    }
}

/// Deserializes a string and applies `check` to it.
fn checked<'de, D: Deserializer<'de>>(
    deserializer: D,
    check: impl Fn(&str) -> Result<()>,
) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    check(&value).map_err(D::Error::custom)?;
    Ok(value)
}

fn kernel_template<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, |value| {
        check_single_line(value)?;
        titles::check_kernel_template(value)
    })
}

fn snapshot_template<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, |value| {
        check_single_line(value)?;
        titles::check_snapshot_template(value)
    })
}

fn single_line<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, check_single_line)
}

fn file_name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, check_file_name)
}

fn absolute_path<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, check_absolute_path)
}

fn optional_absolute_path<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked(d, |value| {
        if value.is_empty() {
            Ok(())
        } else {
            check_absolute_path(value)
        }
    })
}

fn max_length<'de, D: Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    let value = usize::deserialize(d)?;
    if value < MIN_LENGTH {
        return Err(D::Error::custom(format!("must be at least {MIN_LENGTH}")));
    }
    Ok(value)
}

fn check_single_line(value: &str) -> Result<()> {
    ensure!(!value.trim().is_empty(), "must not be empty");
    ensure!(
        !value.chars().any(char::is_control),
        "must not contain line breaks or control characters"
    );
    Ok(())
}

/// Subvolume names become paths that are renamed and deleted as root, so they
/// must not be able to point outside the mount point.
fn check_file_name(value: &str) -> Result<()> {
    check_single_line(value)?;
    ensure!(
        !value.contains('/') && value != "." && value != "..",
        "must be a plain name, not a path"
    );
    Ok(())
}

fn check_absolute_path(value: &str) -> Result<()> {
    check_single_line(value)?;
    ensure!(value.starts_with('/'), "must be an absolute path");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(text: &str) -> String {
        format!("{:#}", parse(text).unwrap_err())
    }

    #[test]
    fn missing_keys_use_the_defaults() {
        assert_eq!(parse("").unwrap().0, Config::default());
        let config = parse("[describe]\npackages = 3").unwrap().0;
        assert_eq!(config.describe.packages, 3);
        assert_eq!(config.describe.max_length, 40);
        assert_eq!(config.restore, RestoreConfig::default());
    }

    #[test]
    fn the_packaged_example_matches_the_defaults() {
        let (config, raw) = parse(include_str!("../packaging/sdboot-restore.toml")).unwrap();
        assert_eq!(config, Config::default());
        assert_eq!(raw, toml::Table::try_from(Config::default()).unwrap());
    }

    #[test]
    fn errors_point_to_the_line() {
        for (text, expected) in [
            ("[describe]\npackages = \"x\"", "invalid type"),
            ("[describe]\npackages = -1", "invalid value"),
            ("[describe]\nmax_length = 5", "at least 6"),
            ("[describe]\npakages = 1", "unknown field"),
            ("[titles]\nkernel = \"{num}\"", "unknown variable {num}"),
            ("[titles]\nkernel = \"{kernel\"", "without a matching"),
            ("[titles]\nsnapshot = \"num}\"", "without a matching"),
            ("[titles]\nsnapshot = \"a\\nb\"", "line breaks"),
            ("[restore]\nroot_subvol = \"../x\"", "plain name"),
            ("[restore]\nsnap_dir = \"..\"", "plain name"),
            ("[restore]\nbroken_prefix = \"\"", "must not be empty"),
            ("[restore]\ndevice = \"sda\"", "absolute path"),
        ] {
            let message = error(text);
            assert!(message.contains(expected), "{text:?}: {message}");
            assert!(message.contains("line 2"), "{text:?}: {message}");
        }
    }

    #[test]
    fn backup_prefixes_must_differ() {
        assert!(error("[restore]\nbroken_prefix = \"@.discarded\"").contains("must be different"));
    }

    #[test]
    fn show_tells_the_origin_of_each_value() {
        let (config, raw) = parse("[describe]\npackages = 1").unwrap();
        let loaded = Loaded {
            config,
            path: PathBuf::from("/etc/x.toml"),
            raw: Some(raw),
        };
        let shown = loaded.show().unwrap();
        assert!(shown.contains("packages = 1  # /etc/x.toml\n"), "{shown}");
        assert!(shown.contains("max_length = 40  # default\n"), "{shown}");
        assert_eq!(parse(&shown).unwrap().0, loaded.config);
    }
}
