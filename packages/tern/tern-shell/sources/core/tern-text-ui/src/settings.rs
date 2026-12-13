// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings screen's model: where it is (sections, a section's categories, a category's
//! view, a choice's options, the allowed modes), its focus, and what keys do there. The
//! values and their rules are `tern_core::prefs`'; the old settings' sections and categories
//! are its catalogue's.
//!
//! A category's view lists Tern's settings first under "Active" (an Auto group under its
//! heading, its members indented), then the catalogue's other rows under "Inactive", dimmed,
//! showing their default. Rows that can't be changed (Auto on, fixed by configuration,
//! information, inactive) take the focus all the same; the line under the list says why.
//!
//! Keys: Up and Down move; OK opens, toggles a switch or opens a choice's options; Left and
//! Right step a switch, choice or number (on the lists of sections and categories, Left goes
//! back and Right opens); Back goes up a level, and from the sections back to the file list.

use tern_api::input::Key;
use tern_core::prefs::catalogue::Catalogue;
use tern_core::prefs::{self, Control, Edit, Item, Lock, Prefs};

/// Rows the settings show at once (at 1080p, 56 px each), leaving a line for the note.
pub const SETTINGS_ROWS: usize = 13;

/// A place in the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Sections,
    Categories {
        section: String,
    },
    View {
        section: String,
        category: String,
    },
    /// A choice's options.
    Choice {
        key: String,
        label: String,
    },
    /// The allowed modes.
    Modes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub place: Place,
    pub focus: usize,
    pub top: usize,
}

/// How a row looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// "Active", "Inactive": not focusable.
    Heading,
    /// An Auto group's or an old group's heading: not focusable.
    Group,
    /// Can be changed or opened.
    Normal,
    /// Can't be changed now (Auto, fixed, information).
    Greyed,
    /// Nothing in Tern does it yet.
    Inactive,
}

/// What OK and Left/Right do on a row.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    None,
    Open(Place),
    /// One of Tern's settings.
    Setting(Item),
    /// A choice's option.
    Pick {
        key: String,
        value: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub value: String,
    pub style: Style,
    pub indent: bool,
    /// The line shown under the list while it has the focus.
    pub note: String,
    action: Action,
}

impl Row {
    fn focusable(&self) -> bool {
        !matches!(self.style, Style::Heading | Style::Group)
    }

    fn heading(label: &str, value: &str, style: Style) -> Row {
        Row {
            label: label.to_string(),
            value: value.to_string(),
            style,
            indent: false,
            note: String::new(),
            action: Action::None,
        }
    }
}

/// The sections: the catalogue's, in its order, and any of Tern's it lacks.
fn sections(c: &Catalogue) -> Vec<String> {
    let mut out: Vec<String> = c.sections().iter().map(|s| s.to_string()).collect();
    for (s, _) in Prefs::places() {
        if !out.iter().any(|x| x == s) {
            out.push(s.to_string());
        }
    }
    out
}

fn categories(c: &Catalogue, section: &str) -> Vec<String> {
    let mut out: Vec<String> = c
        .categories(section)
        .iter()
        .map(|s| s.to_string())
        .collect();
    for (s, cat) in Prefs::places() {
        if s == section && !out.iter().any(|x| x == cat) {
            out.push(cat.to_string());
        }
    }
    out
}

fn tern_count(section: &str, category: Option<&str>) -> usize {
    prefs::DEFS
        .iter()
        .filter(|d| d.section == section && category.is_none_or(|c| d.category == c))
        .count()
}

fn counts(active: usize, inactive: usize) -> String {
    match (active, inactive) {
        (0, n) => format!("{n} inactive"),
        (a, 0) => format!("{a} active"),
        (a, n) => format!("{a} active · {n} inactive"),
    }
}

fn setting_row(item: Item) -> Row {
    let style = match item.lock {
        Lock::Open => Style::Normal,
        Lock::Auto | Lock::Fixed(_) | Lock::Info => Style::Greyed,
    };
    // the allowed modes open even while Auto governs them, to be seen
    let style = if matches!(item.control, Control::Modes) {
        Style::Normal
    } else {
        style
    };
    Row {
        label: item.label.clone(),
        value: item.value.clone(),
        style,
        indent: item.member,
        note: item.note.clone(),
        action: Action::Setting(item),
    }
}

/// The rows of a place.
pub fn rows(place: &Place, p: &Prefs, c: &Catalogue) -> Vec<Row> {
    match place {
        Place::Sections => sections(c)
            .into_iter()
            .map(|s| {
                let inactive: usize = c
                    .categories(&s)
                    .iter()
                    .map(|cat| c.inactive(&s, cat).count())
                    .sum();
                Row {
                    value: counts(tern_count(&s, None), inactive),
                    label: s.clone(),
                    style: Style::Normal,
                    indent: false,
                    note: String::new(),
                    action: Action::Open(Place::Categories { section: s }),
                }
            })
            .collect(),
        Place::Categories { section } => categories(c, section)
            .into_iter()
            .map(|cat| Row {
                value: counts(
                    tern_count(section, Some(&cat)),
                    c.inactive(section, &cat).count(),
                ),
                label: cat.clone(),
                style: Style::Normal,
                indent: false,
                note: String::new(),
                action: Action::Open(Place::View {
                    section: section.clone(),
                    category: cat,
                }),
            })
            .collect(),
        Place::View { section, category } => {
            let mut out = Vec::new();
            let lines = p.lines(section, category);
            if !lines.is_empty() {
                out.push(Row::heading("Active", "", Style::Heading));
                for line in lines {
                    match line {
                        prefs::Line::Heading { label, detail } => {
                            out.push(Row::heading(&label, &detail, Style::Group));
                        }
                        prefs::Line::Item(item) => out.push(setting_row(item)),
                    }
                }
            }
            let whose = if section.starts_with("LibreELEC") {
                "LibreELEC's"
            } else {
                "Kodi's"
            };
            let mut group = None;
            for (i, r) in c.inactive(section, category).enumerate() {
                if i == 0 {
                    out.push(Row::heading("Inactive", "", Style::Heading));
                }
                if !r.group.is_empty() && group != Some(&r.group) {
                    out.push(Row::heading(&r.group, "", Style::Group));
                }
                group = Some(&r.group);
                out.push(Row {
                    label: r.label.clone(),
                    value: r.shown_default(),
                    style: Style::Inactive,
                    indent: r.sub,
                    note: format!("Not in Tern yet: shows {whose} default"),
                    action: Action::None,
                });
            }
            out
        }
        Place::Choice { key, .. } => match p.item_for(key).map(|i| i.control) {
            Some(Control::Choice { options, current }) => options
                .into_iter()
                .enumerate()
                .map(|(i, (value, label))| Row {
                    label,
                    value: if current == Some(i) {
                        "Current".into()
                    } else {
                        String::new()
                    },
                    style: Style::Normal,
                    indent: false,
                    note: String::new(),
                    action: Action::Pick {
                        key: key.clone(),
                        value,
                    },
                })
                .collect(),
            _ => Vec::new(),
        },
        Place::Modes => p.mode_items().into_iter().map(setting_row).collect(),
    }
}

/// The title of a place: where it is.
pub fn title(levels: &[Level]) -> String {
    let mut t = "Settings".to_string();
    for l in levels {
        match &l.place {
            Place::Sections => {}
            Place::Categories { section } => {
                t.push_str(" › ");
                t.push_str(section);
            }
            Place::View { category, .. } => {
                t.push_str(" › ");
                t.push_str(category);
            }
            Place::Choice { label, .. } => {
                t.push_str(" › ");
                t.push_str(label);
            }
            Place::Modes => t.push_str(" › Allowed modes"),
        }
    }
    t
}

/// The settings' navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nav {
    pub levels: Vec<Level>,
}

/// What a key did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Back from the sections: to the file list.
    pub leave: bool,
    /// The store changed: save it.
    pub save: bool,
}

impl Nav {
    pub fn new() -> Nav {
        Nav {
            levels: vec![Level {
                place: Place::Sections,
                focus: 0,
                top: 0,
            }],
        }
    }

    fn current(&self) -> Option<&Level> {
        self.levels.last()
    }

    /// The rows where it is, with the focus and the first row shown made valid for them.
    pub fn shown(&mut self, p: &Prefs, c: &Catalogue) -> Vec<Row> {
        let Some(level) = self.levels.last_mut() else {
            return Vec::new();
        };
        let rows = rows(&level.place, p, c);
        fit(level, &rows);
        rows
    }

    pub fn key(&mut self, key: Key, p: &mut Prefs, c: &Catalogue) -> Outcome {
        let mut out = Outcome::default();
        let rows = self.shown(p, c);
        let Some(level) = self.levels.last() else {
            out.leave = true;
            return out;
        };
        let focused = rows.get(level.focus).cloned();
        let is_list = matches!(level.place, Place::Sections | Place::Categories { .. });
        let page = SETTINGS_ROWS as isize - 1;
        match key {
            Key::Up => self.move_by(&rows, -1),
            Key::Down => self.move_by(&rows, 1),
            Key::PageUp | Key::ChannelUp => self.move_by(&rows, -page),
            Key::PageDown | Key::ChannelDown => self.move_by(&rows, page),
            Key::Back | Key::Exit => out.leave = self.up(),
            Key::Left if is_list => out.leave = self.up(),
            Key::Select | Key::Right if is_list => {
                if let Some(Row {
                    action: Action::Open(place),
                    ..
                }) = focused
                {
                    self.open(place, 0);
                }
            }
            Key::Select => match focused.map(|r| r.action) {
                Some(Action::Setting(item)) => match &item.control {
                    Control::Switch(_) => out.save = edit(p, &item.key, Edit::Toggle),
                    Control::Choice { options, current }
                        if item.lock == Lock::Open && !options.is_empty() =>
                    {
                        self.open(
                            Place::Choice {
                                key: item.key.clone(),
                                label: item.label.clone(),
                            },
                            current.unwrap_or(0),
                        );
                    }
                    Control::Modes => self.open(Place::Modes, 0),
                    _ => {}
                },
                Some(Action::Pick { key, value }) => {
                    out.save = edit(p, &key, Edit::Pick(value));
                    self.up();
                }
                _ => {}
            },
            Key::Left | Key::Right => {
                let by = if key == Key::Left { -1 } else { 1 };
                if let Some(Action::Setting(item)) = focused.map(|r| r.action)
                    && !matches!(item.control, Control::Modes | Control::Info)
                {
                    out.save = edit(p, &item.key, Edit::Step(by));
                }
            }
            // the play keys and the rest do nothing in the settings
            Key::Play
            | Key::Pause
            | Key::PlayPause
            | Key::Stop
            | Key::FastForward
            | Key::Rewind
            | Key::SkipForward
            | Key::SkipBackward
            | Key::Number(_)
            | Key::Red
            | Key::Green
            | Key::Yellow
            | Key::Blue
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
        out
    }

    fn move_by(&mut self, rows: &[Row], by: isize) {
        if let Some(level) = self.levels.last_mut() {
            move_focus(level, rows, by);
        }
    }

    fn open(&mut self, place: Place, focus: usize) {
        self.levels.push(Level {
            place,
            focus,
            top: 0,
        });
    }

    /// Up a level; true when it leaves the settings.
    fn up(&mut self) -> bool {
        if self.levels.len() <= 1 {
            return true;
        }
        self.levels.pop();
        false
    }

    /// The focused row's note.
    pub fn note(&self, rows: &[Row]) -> String {
        self.current()
            .and_then(|l| rows.get(l.focus))
            .map(|r| r.note.clone())
            .unwrap_or_default()
    }
}

impl Default for Nav {
    fn default() -> Self {
        Nav::new()
    }
}

fn edit(p: &mut Prefs, key: &str, edit: Edit) -> bool {
    // a refusal is what the row's note already says
    p.edit(key, edit).unwrap_or(false)
}

/// Keeps the focus on a focusable row and in view, the headings above the first row shown.
fn fit(level: &mut Level, rows: &[Row]) {
    if rows.is_empty() {
        level.focus = 0;
        level.top = 0;
        return;
    }
    level.focus = level.focus.min(rows.len() - 1);
    if !rows[level.focus].focusable() {
        level.focus = (level.focus..rows.len())
            .chain((0..level.focus).rev())
            .find(|&i| rows[i].focusable())
            .unwrap_or(0);
    }
    scroll(level, rows);
}

fn scroll(level: &mut Level, rows: &[Row]) {
    let first = rows.iter().position(Row::focusable).unwrap_or(0);
    // the headings above the first focusable row show with it
    let focus_top = if level.focus == first { 0 } else { level.focus };
    if focus_top < level.top {
        level.top = focus_top;
    } else if level.focus >= level.top + SETTINGS_ROWS {
        level.top = level.focus + 1 - SETTINGS_ROWS;
    }
    // a heading just above the focus comes into view with it
    if level.top > 0 && level.top == level.focus && !rows[level.top - 1].focusable() {
        level.top -= 1;
        if level.focus >= level.top + SETTINGS_ROWS {
            level.top = level.focus + 1 - SETTINGS_ROWS;
        }
    }
    level.top = level.top.min(rows.len().saturating_sub(SETTINGS_ROWS));
}

fn move_focus(level: &mut Level, rows: &[Row], by: isize) {
    if rows.is_empty() {
        return;
    }
    let step = by.signum();
    let mut left = by.unsigned_abs();
    let mut at = level.focus as isize;
    let mut last_good = level.focus;
    while left > 0 {
        at += step;
        if at < 0 || at >= rows.len() as isize {
            break;
        }
        if rows[at as usize].focusable() {
            last_good = at as usize;
            left -= 1;
        }
    }
    level.focus = last_good;
    scroll(level, rows);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::prefs::{AUDIO_AUTO, Detected, VIDEO_AUTO};

    fn press(nav: &mut Nav, p: &mut Prefs, keys: &[Key]) -> Outcome {
        let c = Catalogue::builtin();
        let mut last = Outcome::default();
        for k in keys {
            last = nav.key(*k, p, c);
        }
        last
    }

    fn focused(nav: &mut Nav, p: &Prefs) -> Row {
        let rows = nav.shown(p, Catalogue::builtin());
        let l = nav.levels.last().expect("a level");
        rows[l.focus].clone()
    }

    /// Down to the row labelled `label` in the current list.
    fn go_to(nav: &mut Nav, p: &mut Prefs, label: &str) {
        nav.levels.last_mut().expect("a level").focus = 0;
        for _ in 0..600 {
            if focused(nav, p).label == label {
                return;
            }
            press(nav, p, &[Key::Down]);
        }
        panic!("no row {label}");
    }

    #[test]
    fn every_place_is_reached_and_left_by_back() {
        let c = Catalogue::builtin();
        let mut p = Prefs::defaults();
        let mut nav = Nav::new();
        let sections = sections(c);
        assert_eq!(sections.len(), 12);
        for (si, s) in sections.iter().enumerate() {
            nav.levels[0].focus = si;
            press(&mut nav, &mut p, &[Key::Select]);
            assert_eq!(title(&nav.levels), format!("Settings › {s}"));
            let cats = categories(c, s);
            for (ci, cat) in cats.iter().enumerate() {
                nav.levels.last_mut().expect("level").focus = ci;
                press(&mut nav, &mut p, &[Key::Right]);
                let rows = nav.shown(&p, c);
                assert!(!rows.is_empty(), "{s} › {cat}");
                assert!(rows.iter().any(Row::focusable));
                // every row can be reached with Down, and the view scrolls to it
                for _ in 0..rows.len() {
                    press(&mut nav, &mut p, &[Key::Down]);
                    let l = nav.levels.last().expect("level");
                    assert!(l.focus >= l.top && l.focus < l.top + SETTINGS_ROWS);
                }
                let last = rows.iter().rposition(Row::focusable).expect("a row");
                assert_eq!(nav.levels.last().expect("level").focus, last);
                assert!(!press(&mut nav, &mut p, &[Key::Back]).leave);
            }
            assert!(!press(&mut nav, &mut p, &[Key::Back]).leave);
        }
        assert!(
            press(&mut nav, &mut p, &[Key::Back]).leave,
            "out to the list"
        );
    }

    #[test]
    fn a_view_lists_active_then_inactive() {
        let c = Catalogue::builtin();
        let p = Prefs::defaults();
        let rows = rows(
            &Place::View {
                section: "System".into(),
                category: "Audio".into(),
            },
            &p,
            c,
        );
        assert_eq!(rows[0].label, "Active");
        assert_eq!(rows[1].label, "Audio");
        assert_eq!(rows[1].style, Style::Group);
        let inactive_at = rows
            .iter()
            .position(|r| r.label == "Inactive")
            .expect("an inactive part");
        assert!(
            rows[..inactive_at]
                .iter()
                .all(|r| r.style != Style::Inactive)
        );
        assert!(
            rows[inactive_at + 1..]
                .iter()
                .all(|r| matches!(r.style, Style::Inactive | Style::Group))
        );
        // Tern's settings once: Kodi's passthrough rows aren't among the inactive
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert!(!labels.contains(&"Allow passthrough"));
        assert!(!labels.contains(&"DTS capable receiver"));
        assert!(labels.contains(&"Use DTS Core"));
        assert!(labels.contains(&"Passthrough"));
        let dts = rows.iter().find(|r| r.label == "DTS").expect("DTS");
        assert_eq!(dts.style, Style::Greyed, "Auto is on");
        assert!(dts.indent);
    }

    #[test]
    fn switches_choices_and_the_auto_switch() {
        let mut p = Prefs::defaults();
        p.sink_detected(Detected {
            sink: "Test TV".into(),
            modes: vec![tern_core::mode::ModeKey::parse("1920x1080@60").expect("key")],
            preferred: None,
            pq: true,
            hlg: false,
            formats: tern_core::prefs::Formats {
                ac3: true,
                ..Default::default()
            },
            channels: 6,
        });
        let mut nav = Nav::new();
        go_to(&mut nav, &mut p, "System");
        press(&mut nav, &mut p, &[Key::Select]);
        go_to(&mut nav, &mut p, "Audio");
        press(&mut nav, &mut p, &[Key::Select]);
        // the Auto switch is the first row the focus takes
        assert_eq!(
            focused(&mut nav, &p).label,
            "Auto (from the TV or sound system)"
        );
        go_to(&mut nav, &mut p, "DTS");
        assert_eq!(focused(&mut nav, &p).value, "Off");
        assert!(!press(&mut nav, &mut p, &[Key::Select]).save, "greyed");
        assert_eq!(focused(&mut nav, &p).note, "Set by Auto from Test TV");
        go_to(&mut nav, &mut p, "Auto (from the TV or sound system)");
        assert!(press(&mut nav, &mut p, &[Key::Select]).save);
        assert!(!p.auto(tern_core::prefs::Group::Audio));
        go_to(&mut nav, &mut p, "DTS");
        assert!(press(&mut nav, &mut p, &[Key::Right]).save);
        assert_eq!(focused(&mut nav, &p).value, "On");
        assert_eq!(p.store().get(AUDIO_AUTO), Some("off"));
        // a choice opens its options; OK picks one and comes back
        press(&mut nav, &mut p, &[Key::Back, Key::Back]);
        go_to(&mut nav, &mut p, "Player");
        press(&mut nav, &mut p, &[Key::Select]);
        go_to(&mut nav, &mut p, "Language");
        press(&mut nav, &mut p, &[Key::Select]);
        go_to(&mut nav, &mut p, "Preferred audio language");
        press(&mut nav, &mut p, &[Key::Select]);
        assert_eq!(
            title(&nav.levels),
            "Settings › Player › Language › Preferred audio language"
        );
        assert_eq!(focused(&mut nav, &p).value, "Current");
        assert!(press(&mut nav, &mut p, &[Key::Down, Key::Down, Key::Select]).save);
        assert_eq!(title(&nav.levels), "Settings › Player › Language");
        assert_eq!(focused(&mut nav, &p).value, "Bulgarian");
        assert_eq!(p.settings().audio_languages, ["bul"]);
        // the allowed modes open from the Video group, greyed while Auto is on
        press(&mut nav, &mut p, &[Key::Back, Key::Back]);
        go_to(&mut nav, &mut p, "System");
        press(&mut nav, &mut p, &[Key::Select]);
        go_to(&mut nav, &mut p, "Display");
        press(&mut nav, &mut p, &[Key::Select]);
        go_to(&mut nav, &mut p, "Allowed modes");
        press(&mut nav, &mut p, &[Key::Select]);
        assert_eq!(
            title(&nav.levels),
            "Settings › System › Display › Allowed modes"
        );
        let row = focused(&mut nav, &p);
        assert_eq!(
            (row.label.as_str(), row.style),
            ("1920×1080 @ 60 Hz", Style::Greyed)
        );
        assert!(!press(&mut nav, &mut p, &[Key::Select]).save);
        press(&mut nav, &mut p, &[Key::Back]);
        go_to(&mut nav, &mut p, "Auto (from the TV)");
        assert!(press(&mut nav, &mut p, &[Key::Select]).save);
        assert_eq!(p.store().get(VIDEO_AUTO), Some("off"));
        go_to(&mut nav, &mut p, "Allowed modes");
        press(&mut nav, &mut p, &[Key::Select]);
        assert!(press(&mut nav, &mut p, &[Key::Select]).save);
        assert_eq!(focused(&mut nav, &p).value, "Off");
        assert_eq!(p.settings().modes_off.len(), 1);
    }
}
