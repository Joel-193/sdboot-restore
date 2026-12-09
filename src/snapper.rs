//! Snapper snapshots, read from btrfs. Does not need `/.snapshots`, so it also
//! works in a system booted from a snapshot.

use std::fmt::Write;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::btrfs::Layout;
use crate::command;

/// The fields of `info.xml` that are shown. Empty if they are missing.
#[derive(Debug, Default, PartialEq)]
pub struct Info {
    pub kind: String,
    /// In UTC, as snapper stores it.
    pub date: String,
    pub description: String,
}

impl Info {
    /// A damaged `info.xml` must not prevent restoring the snapshot.
    pub fn read(snapshot_dir: &Path) -> Self {
        fs::read_to_string(snapshot_dir.join("info.xml"))
            .ok()
            .and_then(|xml| Self::parse(&xml))
            .unwrap_or_default()
    }

    fn parse(xml: &str) -> Option<Self> {
        let document = roxmltree::Document::parse(xml).ok()?;
        let field = |name: &str| {
            document
                .root_element()
                .children()
                .find(|node| node.has_tag_name(name))
                .and_then(|node| node.text())
                .unwrap_or_default()
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        Some(Self {
            kind: field("type"),
            date: field("date"),
            description: field("description"),
        })
    }

    /// The date in the local time zone, as `snapper list` shows it. If it cannot
    /// be converted, the original one, marked as UTC.
    pub fn local_date(&self) -> String {
        if self.date.is_empty() {
            return String::new();
        }
        let utc = format!("{} UTC", self.date);
        // `date` also accepts texts such as "tomorrow".
        if !is_date(&self.date) {
            return utc;
        }
        command::run("date", &[&format!("--date={utc}"), "+%Y-%m-%d %H:%M:%S"])
            .map_or(utc, |output| output.stdout)
    }
}

/// `YYYY-mm-dd HH:MM:SS`
fn is_date(text: &str) -> bool {
    let pattern = b"0000-00-00 00:00:00";
    text.len() == pattern.len()
        && text.bytes().zip(pattern).all(|(byte, expected)| {
            if *expected == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == *expected
            }
        })
}

/// The table printed by `list`.
pub fn list(layout: &Layout) -> Result<String> {
    layout.ensure_complete()?;
    let dir = layout.snapshots(&layout.root());
    let context = || format!("cannot list {}", dir.display());
    let mut numbers = Vec::new();
    for entry in fs::read_dir(&dir).with_context(context)? {
        let name = entry.with_context(context)?.file_name();
        if let Some(number) = name.to_str().and_then(parse_number)
            && layout.is_subvolume(&layout.snapshot(&layout.root(), number))
        {
            numbers.push(number);
        }
    }
    numbers.sort_unstable();

    let mut out = String::new();
    let mut row = |number: &str, kind: &str, date: &str, description: &str| {
        let line = format!("{number:>5}  {kind:<6}  {date:<19}  {description}");
        writeln!(out, "{}", line.trim_end())
    };
    row("#", "type", "date", "description")?;
    for number in numbers {
        let info = Info::read(&dir.join(number.to_string()));
        row(
            &number.to_string(),
            &info.kind,
            &info.local_date(),
            &info.description,
        )?;
    }
    Ok(out)
}

/// Only the canonical form: "7", but not "07" or "+7".
fn parse_number(name: &str) -> Option<u32> {
    name.parse()
        .ok()
        .filter(|number: &u32| *number > 0 && number.to_string() == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RestoreConfig;
    use crate::testing::{subvolume, temp_dir, write};

    const XML: &str = "<?xml version=\"1.0\"?>\n<snapshot>\n  <type>pre</type>\n  <num>9</num>\n  \
                       <date>2026-12-06 19:43:10</date>\n  \
                       <description>dnf install a&amp;b</description>\n  \
                       <cleanup>number</cleanup>\n</snapshot>\n";

    #[test]
    fn lists_by_number() {
        let top = temp_dir("list");
        let config = RestoreConfig::default();
        let layout = Layout::fake(&top, &config);
        assert!(list(&layout).is_err());
        subvolume(&top.join("@"));
        subvolume(&top.join("@/.snapshots"));
        for name in ["10", "9", "07", "x"] {
            subvolume(&top.join("@/.snapshots").join(name).join("snapshot"));
        }
        write(&top.join("@/.snapshots/9/info.xml"), XML);
        write(&top.join("@/.snapshots/10/info.xml"), "<broken");
        write(&top.join("@/.snapshots/11/info.xml"), XML);
        // tests/btrfs.sh checks the conversion with a fixed time zone.
        let date = Info::parse(XML).unwrap().local_date();
        assert_eq!(
            list(&layout).unwrap(),
            format!(
                "    #  type    date                 description\n    \
                     9  pre     {date}  dnf install a&b\n   \
                    10\n"
            )
        );
    }

    #[test]
    fn keeps_the_dates_it_cannot_convert() {
        for (date, shown) in [
            ("", ""),
            ("tomorrow", "tomorrow UTC"),
            ("2026-13-41 19:43:10", "2026-13-41 19:43:10 UTC"),
        ] {
            let info = Info {
                date: date.to_owned(),
                ..Info::default()
            };
            assert_eq!(info.local_date(), shown);
        }
    }
}
