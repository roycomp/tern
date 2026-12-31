// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The catalogue of the settings Kodi and LibreELEC showed (`data/settings-catalogue.txt`,
//! embedded): the settings screen shows them under their old sections and categories, as
//! inactive rows, beside Tern's own settings ([`super`]). Its `[tern]` part names the rows
//! Tern's settings stand for (by the core's keys); those show once, as Tern's. The rows are
//! the text UI's own content (ADR-0011): the core knows nothing of them.
//!
//! The parser is this file's own: a line a row, fields split at `|`. A line it can't read is
//! reported by [`Catalogue::parse`] and skipped; the tests read the embedded file whole.

use std::sync::OnceLock;

/// The embedded catalogue's text.
pub const TEXT: &str = include_str!("../../data/settings-catalogue.txt");

/// One row of the catalogue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub section: String,
    pub category: String,
    /// The group heading; empty for a group without one.
    pub group: String,
    /// Without the "- " of a sub-setting.
    pub label: String,
    /// Belongs to the row above it (shown indented).
    pub sub: bool,
    /// switch, choice, number, text, action, list or info.
    pub kind: String,
    pub default: String,
    pub options: String,
    /// The Tern setting this row stands for, if any.
    pub tern: Option<String>,
}

impl Row {
    /// The default as the screen shows it: switches as On or Off, an action as nothing.
    pub fn shown_default(&self) -> String {
        let d = self.default.trim();
        match (self.kind.as_str(), d) {
            ("action", _) => String::new(),
            ("switch", "on") => "On".into(),
            ("switch", "off") => "Off".into(),
            ("switch", other) if other.starts_with("on ") => format!("On{}", &other[2..]),
            ("switch", other) if other.starts_with("off ") => format!("Off{}", &other[3..]),
            (_, "-") => String::new(),
            _ => d.to_string(),
        }
    }
}

/// The catalogue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalogue {
    pub rows: Vec<Row>,
}

const KINDS: [&str; 7] = [
    "switch", "choice", "number", "text", "action", "list", "info",
];

impl Catalogue {
    /// The embedded catalogue, parsed once.
    pub fn builtin() -> &'static Catalogue {
        static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
        CATALOGUE.get_or_init(|| Catalogue::parse(TEXT).0)
    }

    /// Parses the catalogue's text; returns the lines it skipped, as "line N: why".
    pub fn parse(text: &str) -> (Catalogue, Vec<String>) {
        #[derive(PartialEq)]
        enum Part {
            None,
            Rows,
            Tern,
        }
        let mut part = Part::None;
        let mut rows: Vec<Row> = Vec::new();
        let mut problems = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line {
                "[rows]" => {
                    part = Part::Rows;
                    continue;
                }
                "[tern]" => {
                    part = Part::Tern;
                    continue;
                }
                _ => {}
            }
            let fields: Vec<&str> = line.split('|').map(str::trim).collect();
            match part {
                Part::Rows => {
                    let [section, category, group, label, kind, default, options] =
                        fields.as_slice()
                    else {
                        problems.push(format!("line {}: not 7 fields", n + 1));
                        continue;
                    };
                    if section.is_empty()
                        || category.is_empty()
                        || label.is_empty()
                        || !KINDS.contains(kind)
                    {
                        problems.push(format!("line {}: an empty name or unknown kind", n + 1));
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
                        options: options.to_string(),
                        tern: None,
                    });
                }
                Part::Tern => {
                    let [section, category, rest] = fields.as_slice() else {
                        problems.push(format!(
                            "line {}: not SECTION | CATEGORY | LABEL -> key",
                            n + 1
                        ));
                        continue;
                    };
                    let Some((label, key)) = rest.rsplit_once("->") else {
                        problems.push(format!("line {}: no -> key", n + 1));
                        continue;
                    };
                    let (label, key) = (label.trim(), key.trim());
                    match rows.iter_mut().find(|r| {
                        r.section == *section && r.category == *category && r.label == label
                    }) {
                        Some(r) if r.tern.is_none() => r.tern = Some(key.to_string()),
                        Some(_) => problems.push(format!("line {}: the row is taken twice", n + 1)),
                        None => problems.push(format!("line {}: no such row", n + 1)),
                    }
                }
                Part::None => problems.push(format!("line {}: before [rows]", n + 1)),
            }
        }
        (Catalogue { rows }, problems)
    }

    /// The sections, in the catalogue's order.
    pub fn sections(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for r in &self.rows {
            if !out.contains(&r.section.as_str()) {
                out.push(&r.section);
            }
        }
        out
    }

    /// A section's categories, in the catalogue's order.
    pub fn categories(&self, section: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for r in self.rows.iter().filter(|r| r.section == section) {
            if !out.contains(&r.category.as_str()) {
                out.push(&r.category);
            }
        }
        out
    }

    /// A category's rows that Tern has nothing for, in order.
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
    fn the_whole_catalogue_parses_and_counts_match() {
        let (c, problems) = Catalogue::parse(TEXT);
        assert!(problems.is_empty(), "{problems:?}");
        // the inventory's counts (docs/logs/2026-12-12-settings-inventory.md, "Counts": 430),
        // less the 66 of discs, music and pictures (the user, 2026-12-31)
        assert_eq!(c.rows.len(), 364);
        let count = |s: &str| c.rows.iter().filter(|r| r.section == s).count();
        let kodi: usize = ["Player", "Media", "Services", "Interface", "System"]
            .iter()
            .map(|s| count(s))
            .sum();
        assert_eq!(kodi, 273);
        assert_eq!(
            (
                count("Player"),
                count("Media"),
                count("Services"),
                count("Interface"),
                count("System")
            ),
            (58, 65, 33, 27, 90)
        );
        let libreelec: usize = c
            .rows
            .iter()
            .filter(|r| r.section.starts_with("LibreELEC: "))
            .count();
        assert_eq!(libreelec, 91);
        assert_eq!(c.sections().len(), 12);
        assert_eq!(c.sections()[0], "Player");
        assert_eq!(
            c.categories("System"),
            [
                "Display",
                "Audio",
                "Input",
                "Internet access",
                "Power saving",
                "Add-ons",
                "Logging"
            ]
        );
        // the rows Tern's settings stand for
        let covered: Vec<&str> = c.rows.iter().filter_map(|r| r.tern.as_deref()).collect();
        assert_eq!(covered.len(), 20);
        let inactive: usize = c
            .sections()
            .iter()
            .flat_map(|s| c.categories(s).into_iter().map(move |cat| (*s, cat)))
            .map(|(s, cat)| c.inactive(s, cat).count())
            .sum();
        assert_eq!(inactive, 364 - 20);
        assert_eq!(Catalogue::builtin().rows.len(), 364);
    }

    /// Tern plays videos from files: no row of optical discs, music or pictures (the user,
    /// 2026-12-31), in its place, its name or what it offers. The sound a video has keeps its
    /// rows, Bluetooth's and the interface's sounds among them.
    #[test]
    fn nothing_of_discs_music_or_pictures_is_left() {
        let c = Catalogue::builtin();
        for r in &c.rows {
            let whole = [&r.category, &r.group, &r.label, &r.options].map(|s| s.to_lowercase());
            for gone in [
                "music",
                "song",
                "album",
                "airplay",
                "dvd",
                "blu-ray",
                "audio cd",
                "picture",
                "slideshow",
                "playing audio",
            ] {
                assert!(!whole.iter().any(|s| s.contains(gone)), "{gone}: {r:?}");
            }
        }
        let has = |section: &str, category: &str| c.categories(section).contains(&category);
        assert!(has("System", "Audio") && has("LibreELEC: Services", "Bluetooth"));
        assert!(c.rows.iter().any(|r| r.group == "GUI Sounds"));
    }

    #[test]
    fn rows_read_as_shown() {
        let (c, problems) = Catalogue::parse(
            "[rows]\nSystem | Audio | Audio Passthrough | - Use DTS Core | switch | on | \n\
             System | Display | #2 | Video calibration | action | - | \n\
             [tern]\nSystem | Audio | Use DTS Core -> audio.dts\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert!(c.rows[0].sub && c.rows[0].label == "Use DTS Core");
        assert_eq!(c.rows[0].shown_default(), "On");
        assert_eq!(c.rows[0].tern.as_deref(), Some("audio.dts"));
        assert_eq!(c.rows[1].group, "");
        assert_eq!(c.rows[1].shown_default(), "");
        assert_eq!(c.inactive("System", "Audio").count(), 0);
    }

    #[test]
    fn bad_lines_are_skipped_and_named() {
        let (c, problems) = Catalogue::parse(
            "stray\n[rows]\nA | B | C\nA | B | - | L | gizmo | x | y\nA | B | - | L | switch | on | \n\
             [tern]\nA | B | Nope -> k\nA | B | L\n",
        );
        assert_eq!(c.rows.len(), 1);
        assert_eq!(problems.len(), 5, "{problems:?}");
    }
}
