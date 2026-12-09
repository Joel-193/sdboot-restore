//! Short titles for the systemd-boot menu.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Error, Result, bail, ensure};

use crate::config::TitlesConfig;
use crate::esp;

const KERNEL_VARS: &[&str] = &["fedora", "kernel", "kernel_full"];
const SNAPSHOT_VARS: &[&str] = &["num", "type", "date", "description"];

/// What has to change, computed without writing anything.
pub struct Plan {
    pub changes: Vec<Change>,
    /// Entries of other systems, left alone because they are not UTF-8.
    pub skipped: Vec<PathBuf>,
    /// Entries that could not be read; they do not stop the others.
    pub errors: Vec<Error>,
}

/// A new title for one entry.
pub struct Change {
    path: PathBuf,
    before: String,
    after: String,
    content: String,
}

impl Change {
    pub fn apply(&self) -> Result<()> {
        esp::write_atomic(&self.path, &self.content)
    }

    /// Text for `--dry-run`.
    pub fn preview(&self) -> String {
        format!(
            "{}\n  before: {}\n  after:  {}\n",
            file_name(&self.path),
            self.before,
            self.after
        )
    }
}

pub fn plan(boot_root: &Path, config: &TitlesConfig) -> Result<Plan> {
    let mut plan = Plan {
        changes: Vec::new(),
        skipped: Vec::new(),
        errors: Vec::new(),
    };
    for path in esp::entry_files(boot_root)? {
        match fs::read_to_string(&path) {
            Ok(entry) => plan.changes.extend(change(path, &entry, config)),
            // Not UTF-8, so neither kernel-install nor snapper-sdboot wrote it.
            Err(error) if error.kind() == ErrorKind::InvalidData => plan.skipped.push(path),
            Err(error) => plan.errors.push(
                Error::new(error).context(format!("cannot read the entry {}", path.display())),
            ),
        }
    }
    Ok(plan)
}

/// `None` if the entry is not recognized or already has the right title.
fn change(path: PathBuf, entry: &str, config: &TitlesConfig) -> Option<Change> {
    let before = esp::value(entry, "title")?;
    let after = if file_name(&path).starts_with(esp::SNAPSHOT_PREFIX) {
        SnapshotTitle::parse(before)?.render(&config.snapshot)
    } else {
        kernel_title(esp::value(entry, "version")?, &config.kernel)?
    };
    if after.is_empty() || after == before {
        return None;
    }
    Some(Change {
        content: esp::with_value(entry, "title", &after)?,
        before: before.to_owned(),
        after,
        path,
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Title for a version such as `7.3.7-300.fc45.x86_64`; `None` if it is not a
/// Fedora kernel.
fn kernel_title(version: &str, template: &str) -> Option<String> {
    let fedora = version.split(".fc").skip(1).find_map(|rest| {
        let (number, _) = rest.split_once('.')?;
        is_number(number).then_some(number)
    })?;
    let kernel = version.split('-').next()?;
    let values = [
        ("fedora", fedora),
        ("kernel", kernel),
        ("kernel_full", version),
    ];
    Some(render(template, &values).trim().to_owned())
}

/// The parts of `Snapshot 15 (pre, 2026-12-06 19:43 UTC) dnf install btop`,
/// the title that snapper-sdboot writes.
struct SnapshotTitle<'a> {
    num: &'a str,
    kind: &'a str,
    date: &'a str,
    description: &'a str,
}

impl<'a> SnapshotTitle<'a> {
    /// `None` for any other title, including the ones already shortened.
    fn parse(title: &'a str) -> Option<Self> {
        let (num, rest) = title.strip_prefix("Snapshot ")?.split_once(" (")?;
        let (details, description) = rest.split_once(')')?;
        let (kind, date) = details.split_once(", ")?;
        is_number(num).then_some(Self {
            num,
            kind,
            date,
            description: description.trim(),
        })
    }

    fn render(&self, template: &str) -> String {
        let values = [
            ("num", self.num),
            ("type", self.kind),
            ("date", self.date),
            ("description", self.description),
        ];
        let title = render(template, &values);
        if self.description.is_empty() && template.contains("{description}") {
            // "Snapshot 15 - " -> "Snapshot 15"
            return title.trim_matches([' ', '-', ':', '|']).to_owned();
        }
        title.trim().to_owned()
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Replaces each `{variable}` in a single pass, so braces inside the values are
/// never interpreted. The templates were already checked with the configuration.
fn render(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((literal, after)) = rest.split_once('{') {
        let (name, tail) = after.split_once('}').unwrap_or((after, ""));
        out.push_str(literal);
        if let Some((_, value)) = values.iter().find(|(key, _)| *key == name) {
            out.push_str(value);
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

pub fn check_kernel_template(template: &str) -> Result<()> {
    check_variables(template, KERNEL_VARS)
}

pub fn check_snapshot_template(template: &str) -> Result<()> {
    check_variables(template, SNAPSHOT_VARS)?;
    // A result that still looks like an original title would be parsed again on
    // the next run, and could grow every time.
    let sample = SnapshotTitle {
        num: "15",
        kind: "pre",
        date: "2026-12-06 19:43 UTC",
        description: "dnf install btop",
    };
    let once = sample.render(template);
    let twice = SnapshotTitle::parse(&once).map(|title| title.render(template));
    ensure!(
        twice.is_none_or(|twice| twice == once),
        "the result looks like an original title and would change on every run; \
         start it with something other than \"Snapshot {{num}} (\""
    );
    Ok(())
}

/// Checks that every `{variable}` is known and every brace is closed.
fn check_variables(template: &str, known: &[&str]) -> Result<()> {
    let mut rest = template;
    while let Some(start) = rest.find(['{', '}']) {
        let Some(after) = rest[start..].strip_prefix('{') else {
            bail!("'}}' without a matching '{{'");
        };
        let (name, tail) = after
            .split_once('}')
            .context("'{' without a matching '}'")?;
        ensure!(
            known.contains(&name),
            "unknown variable {{{name}}}; available: {{{}}}",
            known.join("}, {")
        );
        rest = tail;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(title: &str, template: &str) -> Option<String> {
        SnapshotTitle::parse(title).map(|title| title.render(template))
    }

    #[test]
    fn kernel_titles() {
        let template = TitlesConfig::default().kernel;
        for (version, expected) in [
            ("7.3.7-300.fc45.x86_64", Some("Fedora 45 - Kernel 7.3.7")),
            (
                "7.4.0-0.rc1.fcx.fc46.x86_64",
                Some("Fedora 46 - Kernel 7.4.0"),
            ),
            ("7.3.5-2-cachyos", None),
            ("7.3.7-300.fc45", None),
            ("7.3.7-300.fc.x86_64", None),
            ("", None),
        ] {
            assert_eq!(
                kernel_title(version, &template).as_deref(),
                expected,
                "{version}"
            );
        }
        assert_eq!(
            kernel_title("7.3.7-300.fc45.x86_64", "{kernel_full}!").unwrap(),
            "7.3.7-300.fc45.x86_64!"
        );
    }

    #[test]
    fn snapshot_titles() {
        let template = TitlesConfig::default().snapshot;
        for (title, expected) in [
            (
                "Snapshot 15 (pre, 2026-12-06 19:43 UTC) dnf install btop",
                Some("Snapshot 15 - dnf install btop"),
            ),
            (
                "Snapshot 15 (pre, 2026-12-06 19:43 UTC)",
                Some("Snapshot 15"),
            ),
            (
                r"Snapshot 2 (single, x UTC) a & b | \1 (c) {num}",
                Some(r"Snapshot 2 - a & b | \1 (c) {num}"),
            ),
            ("Snapshot 15 - dnf install btop", None),
            ("Snapshot 15", None),
            ("Snapshot x (pre, y) z", None),
            ("Other 1 (pre, y) z", None),
        ] {
            assert_eq!(snapshot(title, &template).as_deref(), expected, "{title}");
        }
        assert_eq!(
            snapshot(
                "Snapshot 3 (pre, D UTC) x",
                "{date} {type} #{num}: {description}"
            )
            .unwrap(),
            "D UTC pre #3: x"
        );
    }

    #[test]
    fn rejects_snapshot_templates_that_never_settle() {
        for template in [
            "Snapshot {num} - {description}",
            "Snapshot {num} ({type}, {date}) {description}",
            "Snapshot {num} ({date}) {description}",
            "{description}",
        ] {
            assert!(check_snapshot_template(template).is_ok(), "{template}");
        }
        assert!(
            check_snapshot_template("Snapshot {num} ({type}, {date}) + {description}").is_err()
        );
    }
}
