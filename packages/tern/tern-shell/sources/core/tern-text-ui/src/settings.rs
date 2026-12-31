// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings screen's model: where it is (sections, a section's categories, a category's
//! view, a choice's options, a list's switches), its focus, and what keys do there. The
//! settings are the core's (`tern_api::settings`: keys, kinds, values, locks, the Auto
//! groups); the screen learns of them from the core's snapshots and changes them by requests
//! only. Their words are [`page`]'s, the old settings' sections, categories and inactive rows
//! the [`catalogue`]'s: both are this UI's own.
//!
//! A category's view lists Tern's settings first under "Active" (an Auto group under its
//! heading, its switch first and its members indented), then the catalogue's other rows under
//! "Inactive", dimmed, showing their default. Rows that can't be changed (Auto on, fixed by
//! configuration, information, inactive) take the focus all the same; the line under the list
//! says why, and no request is made for them.
//!
//! Keys: Up and Down move; OK opens, toggles a switch or opens a choice's options; Left and
//! Right step a switch, choice or number (on the lists of sections and categories, Left goes
//! back and Right opens); Back goes up a level, and from the sections back to the file list.

pub mod catalogue;
pub mod page;

use tern_api::input::Key;
use tern_api::settings::{
    AutoGroup, Kind, ListItem, Lock, Setting, SettingKey, SettingsId, SettingsRequest, Snapshot,
    Value,
};

pub use catalogue::Catalogue;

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
    /// A list's items, a switch each: the allowed modes, the skips' steps.
    Items {
        key: String,
        label: String,
    },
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
    /// One of the core's settings, by key.
    Setting(String),
    /// An Auto group's switch.
    Auto(AutoGroup),
    /// A choice's option.
    Pick {
        key: String,
        value: String,
    },
    /// One of a list's items.
    Item {
        key: String,
        item: String,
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

/// The places Tern's settings show in, in their order.
fn places(s: &Snapshot) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for setting in &s.settings {
        let place = page::place(setting.key.as_str());
        if !out.contains(&place) {
            out.push(place);
        }
    }
    out
}

/// The start of LibreELEC's sections' names: they hold inactive settings only (the user,
/// 2026-12-22).
const LIBREELEC: &str = "LibreELEC: ";

/// The sections: the catalogue's, in its order, and any of Tern's it lacks, before
/// LibreELEC's.
fn sections(c: &Catalogue, s: &Snapshot) -> Vec<String> {
    let mut out: Vec<String> = c.sections().iter().map(|s| s.to_string()).collect();
    let mut at = out
        .iter()
        .position(|x| x.starts_with(LIBREELEC))
        .unwrap_or(out.len());
    for (section, _) in places(s) {
        if !out.iter().any(|x| x == section) {
            out.insert(at, section.to_string());
            at += 1;
        }
    }
    out
}

fn categories(c: &Catalogue, s: &Snapshot, section: &str) -> Vec<String> {
    let mut out: Vec<String> = c
        .categories(section)
        .iter()
        .map(|s| s.to_string())
        .collect();
    for (sec, cat) in places(s) {
        if sec == section && !out.iter().any(|x| x == cat) {
            out.push(cat.to_string());
        }
    }
    out
}

/// Tern's rows in a place (an Auto group's switch among them).
fn tern_count(s: &Snapshot, section: &str, category: Option<&str>) -> usize {
    places(s)
        .into_iter()
        .filter(|(sec, cat)| *sec == section && category.is_none_or(|c| c == *cat))
        .map(|(sec, cat)| {
            tern_rows(s, sec, cat)
                .iter()
                .filter(|r| r.focusable())
                .count()
        })
        .sum()
}

fn counts(active: usize, inactive: usize) -> String {
    match (active, inactive) {
        (0, n) => format!("{n} inactive"),
        (a, 0) => format!("{a} active"),
        (a, n) => format!("{a} active · {n} inactive"),
    }
}

/// The style of a row that can or can't be changed now.
fn style_of(lock: &Lock) -> Style {
    match lock {
        Lock::Open => Style::Normal,
        Lock::Auto | Lock::Fixed { .. } | Lock::ReadOnly => Style::Greyed,
    }
}

fn setting_row(s: &Setting, snap: &Snapshot) -> Row {
    let style = match &s.kind {
        // a list opens even while Auto governs it (the allowed modes), to be seen
        Kind::List { .. } => Style::Normal,
        Kind::Switch
        | Kind::Choice { .. }
        | Kind::Number { .. }
        | Kind::Text { .. }
        | Kind::Info
        | Kind::Secret => style_of(&s.lock),
    };
    Row {
        label: page::label(s.key.as_str()),
        value: page::value(s, snap),
        style,
        indent: s.group.is_some(),
        note: page::note(s, snap),
        action: Action::Setting(s.key.as_str().to_string()),
    }
}

/// Tern's settings in a place: each Auto group under its heading, its switch first.
fn tern_rows(snap: &Snapshot, section: &str, category: &str) -> Vec<Row> {
    let mut out = Vec::new();
    let mut group = None;
    for s in snap
        .settings
        .iter()
        .filter(|s| page::place(s.key.as_str()) == (section, category))
    {
        if s.group != group {
            if let Some(g) = s.group {
                out.push(Row::heading(
                    page::group_label(g),
                    &page::heading_detail(&snap.detection),
                    Style::Group,
                ));
                let on = snap.auto(g);
                out.push(Row {
                    label: page::auto_label(g).to_string(),
                    value: page::on_off(on),
                    style: Style::Normal,
                    indent: false,
                    note: page::auto_note(on).to_string(),
                    action: Action::Auto(g),
                });
            }
            group = s.group;
        }
        out.push(setting_row(s, snap));
    }
    out
}

/// A choice's options, or a text's suggestions, with the one it holds.
fn options(s: &Setting) -> Option<(Vec<String>, Option<usize>)> {
    let (options, value) = match (&s.kind, &s.value) {
        (Kind::Choice { options }, Value::Choice(v)) => (options, v),
        (Kind::Text { suggestions, .. }, Value::Text(v)) => (suggestions, v),
        _ => return None,
    };
    let at = options.iter().position(|o| o == value);
    Some((options.clone(), at))
}

/// The rows of a place.
pub fn rows(place: &Place, snap: &Snapshot, c: &Catalogue) -> Vec<Row> {
    match place {
        Place::Sections => sections(c, snap)
            .into_iter()
            .map(|s| {
                let inactive: usize = c
                    .categories(&s)
                    .iter()
                    .map(|cat| c.inactive(&s, cat).count())
                    .sum();
                Row {
                    value: counts(tern_count(snap, &s, None), inactive),
                    label: s.clone(),
                    style: Style::Normal,
                    indent: false,
                    note: String::new(),
                    action: Action::Open(Place::Categories { section: s }),
                }
            })
            .collect(),
        Place::Categories { section } => categories(c, snap, section)
            .into_iter()
            .map(|cat| Row {
                value: counts(
                    tern_count(snap, section, Some(&cat)),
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
            let tern = tern_rows(snap, section, category);
            if !tern.is_empty() {
                out.push(Row::heading("Active", "", Style::Heading));
                out.extend(tern);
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
        Place::Choice { key, .. } => match snap.get(key).and_then(options) {
            Some((options, current)) => options
                .into_iter()
                .enumerate()
                .map(|(i, value)| Row {
                    label: page::option_label(key, &value),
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
            None => Vec::new(),
        },
        Place::Items { key, .. } => match snap.get(key) {
            Some(
                s @ Setting {
                    value: Value::List(items),
                    ..
                },
            ) => items
                .iter()
                .map(|i| Row {
                    label: page::item_label(key, &i.item),
                    value: page::on_off(i.on),
                    style: style_of(&s.lock),
                    indent: true,
                    note: page::note(s, snap),
                    action: Action::Item {
                        key: key.clone(),
                        item: i.item.clone(),
                    },
                })
                .collect(),
            Some(_) | None => Vec::new(),
        },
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
            Place::Choice { label, .. } | Place::Items { label, .. } => {
                t.push_str(" › ");
                t.push_str(label);
            }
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
    /// A change to ask of the core (under the id the key was given).
    pub request: Option<SettingsRequest>,
}

/// A change asked for the setting under `key`.
fn set(id: SettingsId, key: &str, value: Value) -> Option<SettingsRequest> {
    Some(SettingsRequest::Set {
        id,
        key: SettingKey::new(key),
        value,
    })
}

/// Left or Right (`by`) on a setting that can be changed: a switch toggles, a choice or a
/// text's suggestions step (from the first when it holds none of them), a number steps
/// within its range. None for the rest, or a choice with nothing to choose.
fn step(s: &Setting, by: i64, id: SettingsId) -> Option<SettingsRequest> {
    if s.lock != Lock::Open {
        return None;
    }
    let key = s.key.as_str();
    match (&s.kind, &s.value) {
        (Kind::Switch, Value::Switch(on)) => set(id, key, Value::Switch(!on)),
        (Kind::Number { min, max, step, .. }, Value::Number(v)) => {
            set(id, key, Value::Number((v + by * step).clamp(*min, *max)))
        }
        (Kind::Choice { .. } | Kind::Text { .. }, _) => {
            let (options, at) = options(s)?;
            let last = options.len().checked_sub(1)?;
            let at = at.map_or(0, |i| (i as i64 + by).clamp(0, last as i64) as usize);
            let option = options.get(at)?.clone();
            match s.kind {
                Kind::Text { .. } => set(id, key, Value::Text(option)),
                Kind::Choice { .. }
                | Kind::Switch
                | Kind::Number { .. }
                | Kind::List { .. }
                | Kind::Info
                | Kind::Secret => set(id, key, Value::Choice(option)),
            }
        }
        // a key isn't stepped: it is typed
        (Kind::List { .. } | Kind::Info | Kind::Switch | Kind::Number { .. } | Kind::Secret, _) => {
            None
        }
    }
}

/// One of a list's items switched (when the list can be changed).
fn toggle_item(snap: &Snapshot, key: &str, item: &str, id: SettingsId) -> Option<SettingsRequest> {
    let s = snap.get(key).filter(|s| s.lock == Lock::Open)?;
    let Value::List(items) = &s.value else {
        return None;
    };
    let on = items.iter().find(|i| i.item == item)?.on;
    set(
        id,
        key,
        Value::List(vec![ListItem {
            item: item.to_string(),
            on: !on,
        }]),
    )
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
    pub fn shown(&mut self, snap: &Snapshot, c: &Catalogue) -> Vec<Row> {
        let Some(level) = self.levels.last_mut() else {
            return Vec::new();
        };
        let rows = rows(&level.place, snap, c);
        fit(level, &rows);
        rows
    }

    /// A key; a change it asks for carries `id`.
    pub fn key(&mut self, key: Key, snap: &Snapshot, c: &Catalogue, id: SettingsId) -> Outcome {
        let mut out = Outcome::default();
        let rows = self.shown(snap, c);
        let Some(level) = self.levels.last() else {
            out.leave = true;
            return out;
        };
        let focused = rows.get(level.focus).map(|r| r.action.clone());
        let is_list = matches!(level.place, Place::Sections | Place::Categories { .. });
        let page = SETTINGS_ROWS as isize - 1;
        let setting = |k: &str| snap.get(k);
        match key {
            Key::Up => self.move_by(&rows, -1),
            Key::Down => self.move_by(&rows, 1),
            Key::PageUp | Key::ChannelUp => self.move_by(&rows, -page),
            Key::PageDown | Key::ChannelDown => self.move_by(&rows, page),
            Key::Back | Key::Exit => out.leave = self.up(),
            Key::Left if is_list => out.leave = self.up(),
            Key::Select | Key::Right if is_list => {
                if let Some(Action::Open(place)) = focused {
                    self.open(place, 0);
                }
            }
            Key::Select => match focused {
                Some(Action::Setting(k)) => match setting(&k) {
                    Some(s) if s.kind == Kind::Switch => out.request = step(s, 1, id),
                    Some(
                        s @ Setting {
                            kind: Kind::Choice { .. } | Kind::Text { .. },
                            lock: Lock::Open,
                            ..
                        },
                    ) => {
                        if let Some((options, at)) = options(s)
                            && !options.is_empty()
                        {
                            self.open(
                                Place::Choice {
                                    key: k.clone(),
                                    label: page::label(&k),
                                },
                                at.unwrap_or(0),
                            );
                        }
                    }
                    Some(Setting {
                        kind: Kind::List { .. },
                        ..
                    }) => self.open(
                        Place::Items {
                            key: k.clone(),
                            label: page::label(&k),
                        },
                        0,
                    ),
                    Some(_) | None => {}
                },
                Some(Action::Auto(g)) => {
                    out.request = Some(SettingsRequest::Auto {
                        id,
                        group: g,
                        on: !snap.auto(g),
                    });
                }
                Some(Action::Pick { key, value }) => {
                    out.request = match setting(&key) {
                        Some(s) if s.lock == Lock::Open => match s.kind {
                            Kind::Text { .. } => set(id, &key, Value::Text(value)),
                            Kind::Choice { .. }
                            | Kind::Switch
                            | Kind::Number { .. }
                            | Kind::List { .. }
                            | Kind::Info
                            | Kind::Secret => set(id, &key, Value::Choice(value)),
                        },
                        Some(_) | None => None,
                    };
                    self.up();
                }
                Some(Action::Item { key, item }) => {
                    out.request = toggle_item(snap, &key, &item, id);
                }
                Some(Action::None | Action::Open(_)) | None => {}
            },
            Key::Left | Key::Right => {
                let by = if key == Key::Left { -1 } else { 1 };
                out.request = match focused {
                    Some(Action::Setting(k)) => setting(&k).and_then(|s| step(s, by, id)),
                    Some(Action::Auto(g)) => Some(SettingsRequest::Auto {
                        id,
                        group: g,
                        on: !snap.auto(g),
                    }),
                    Some(Action::Item { key, item }) => toggle_item(snap, &key, &item, id),
                    Some(Action::None | Action::Open(_) | Action::Pick { .. }) | None => None,
                };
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
mod tests;
