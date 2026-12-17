// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings Kodi and LibreELEC showed (`data/settings-catalogue.txt`, embedded): Settings
//! shows them under their old sections and categories, dimmed under "Inactive", beside the
//! core's settings, so everything is found where it used to be. The file's `[tern]` part names
//! the rows the core's settings stand for (by key); those show once, as the core's. Home's own
//! content (ADR-0011, point 3): the core knows nothing of these rows, and the text UI keeps its
//! own copy.
//!
//! A line it can't read is reported by [`Catalogue::parse`] and skipped; the tests read the
//! embedded file whole.

use std::sync::OnceLock;

const TEXT: &str = include_str!("../../data/settings-catalogue.txt");

const KINDS: [&str; 7] = [
    "switch", "choice", "number", "text", "action", "list", "info",
];

/// One old setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub section: String,
    pub category: String,
    /// Its group's heading; empty for none.
    pub group: String,
    /// Without the "- " of a row that belongs to the one above it.
    pub label: String,
    /// Belongs to the row above (shown indented).
    pub sub: bool,
    pub kind: String,
    pub default: String,
    /// The core's setting this row stands for, if any.
    pub tern: Option<String>,
}

impl Row {
    /// Its default as Settings shows it: a switch's as On or Off, an action's as nothing.
    pub fn shown_default(&self) -> String {
        let d = self.default.trim();
        if self.kind == "action" || d == "-" {
            return String::new();
        }
        if self.kind == "switch" {
            for (word, shown) in [("on", "On"), ("off", "Off")] {
                if d == word {
                    return shown.to_string();
                }
                if let Some(rest) = d.strip_prefix(word).filter(|r| r.starts_with(' ')) {
                    return format!("{shown}{rest}");
                }
            }
        }
        d.to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalogue {
    pub rows: Vec<Row>,
}

impl Catalogue {
    /// The embedded catalogue, parsed once.
    pub fn builtin() -> &'static Catalogue {
        static ONCE: OnceLock<Catalogue> = OnceLock::new();
        ONCE.get_or_init(|| Catalogue::parse(TEXT).0)
    }

    /// The catalogue in `text`, and the lines skipped ("line N: why").
    pub fn parse(text: &str) -> (Catalogue, Vec<String>) {
        let mut rows: Vec<Row> = Vec::new();
        let mut problems = Vec::new();
        // 0: before any part, 1: [rows], 2: [tern]
        let mut part = 0;
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            let at = n + 1;
            match line {
                "" => continue,
                _ if line.starts_with('#') => continue,
                "[rows]" => {
                    part = 1;
                    continue;
                }
                "[tern]" => {
                    part = 2;
                    continue;
                }
                _ => {}
            }
            let f: Vec<&str> = line.split('|').map(str::trim).collect();
            match (part, f.as_slice()) {
                (1, [section, category, group, label, kind, default, _options]) => {
                    if section.is_empty()
                        || category.is_empty()
                        || label.is_empty()
                        || !KINDS.contains(kind)
                    {
                        problems.push(format!("line {at}: an empty name or an unknown kind"));
                        continue;
                    }
                    let (sub, label) = match label.strip_prefix("- ") {
                        Some(rest) => (true, rest.trim()),
                        None => (false, *label),
                    };
                    let group = if group.starts_with('#') || *group == "-" {
                        ""
                    } else {
                        group
                    };
                    rows.push(Row {
                        section: section.to_string(),
                        category: category.to_string(),
                        group: group.to_string(),
                        label: label.to_string(),
                        sub,
                        kind: kind.to_string(),
                        default: default.to_string(),
                        tern: None,
                    });
                }
                (1, _) => problems.push(format!("line {at}: not 7 fields")),
                (2, [section, category, rest]) => {
                    let Some((label, key)) = rest.rsplit_once("->") else {
                        problems.push(format!("line {at}: no -> key"));
                        continue;
                    };
                    let (label, key) = (label.trim(), key.trim());
                    let found = rows.iter_mut().find(|r| {
                        r.section == *section && r.category == *category && r.label == label
                    });
                    match found {
                        Some(r) if r.tern.is_none() => r.tern = Some(key.to_string()),
                        Some(_) => problems.push(format!("line {at}: the row is taken twice")),
                        None => problems.push(format!("line {at}: no such row")),
                    }
                }
                (2, _) => {
                    problems.push(format!("line {at}: not SECTION | CATEGORY | LABEL -> key"))
                }
                _ => problems.push(format!("line {at}: before [rows]")),
            }
        }
        (Catalogue { rows }, problems)
    }

    /// The sections, in order.
    pub fn sections(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for r in &self.rows {
            if !out.contains(&r.section.as_str()) {
                out.push(&r.section);
            }
        }
        out
    }

    /// A section's categories, in order.
    pub fn categories(&self, section: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for r in self.rows.iter().filter(|r| r.section == section) {
            if !out.contains(&r.category.as_str()) {
                out.push(&r.category);
            }
        }
        out
    }

    /// A category's rows the core has nothing for, in order.
    pub fn inactive<'a>(
        &'a self,
        section: &'a str,
        category: &'a str,
    ) -> impl Iterator<Item = &'a Row> + 'a {
        self.rows
            .iter()
            .filter(move |r| r.section == section && r.category == category && r.tern.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_catalogue_parses_with_its_counts() {
        let (c, problems) = Catalogue::parse(TEXT);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(c.rows.len(), 430);
        assert_eq!(c.sections().len(), 12);
        assert_eq!(c.sections()[0], "Player");
        assert_eq!(c.rows.iter().filter(|r| r.tern.is_some()).count(), 18);
        assert_eq!(Catalogue::builtin().rows.len(), 430);
        assert_eq!(
            c.categories("Interface"),
            ["Skin", "Regional", "Screensaver", "Master lock", "Startup"]
        );
    }

    #[test]
    fn rows_read_as_shown_and_bad_lines_are_named() {
        let (c, problems) = Catalogue::parse(
            "stray\n[rows]\nA | B | C\nS | C | G | - Sub | switch | off (here: on) | \n\
             S | C | #2 | Do it | action | - | \nS | C | - | L | gizmo | x | y\n\
             [tern]\nS | C | Sub -> k\nS | C | Nope -> k\nS | C | Sub -> k\nS | C | L\n",
        );
        assert_eq!(c.rows.len(), 2);
        assert!(c.rows[0].sub && c.rows[0].label == "Sub" && c.rows[0].group == "G");
        assert_eq!(c.rows[0].shown_default(), "Off (here: on)");
        assert_eq!(c.rows[0].tern.as_deref(), Some("k"));
        assert_eq!(
            (c.rows[1].group.as_str(), c.rows[1].shown_default()),
            ("", String::new())
        );
        assert_eq!(c.inactive("S", "C").count(), 1);
        assert_eq!(problems.len(), 6, "{problems:?}");
    }
}
