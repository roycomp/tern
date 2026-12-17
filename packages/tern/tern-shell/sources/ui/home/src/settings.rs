// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings as decisions, no drawing (docs/ui/design.md, "Settings"): the core's settings
//! (`tern_api::settings`: keys, kinds, values, locks, the Auto groups), shown under the old
//! settings' sections beside the old settings Tern has nothing for yet ([`catalogue`]), in
//! Home's words ([`words`]). The view learns of the settings from the core's snapshots only
//! and changes them by requests only.
//!
//! The sections are a column on the left; the selected one's rows on the right: its active
//! settings first under "Active" (by category; an Auto group under its heading, its switch
//! first and its members indented), then the old settings under "Inactive", dimmed, showing
//! their default. Rows that can't be changed now (Auto on, fixed by the configuration, read
//! from the TV, inactive) take the focus all the same, so every row can be read; the line under
//! the list says why, and no request is made for them.
//!
//! Keys, remote first. In the column: Up and Down choose a section (its rows show at once),
//! Right or OK go into its rows, Back or Left leave Settings. In the rows: Up and Down move;
//! Left or Back return to the column and Right does nothing: neither changes a setting (the
//! user, 2026-12-15). OK changes: a switch (an Auto switch too) toggles; a choice, a text's
//! suggestions and the allowed modes open their list; a number (the glass frost too) starts
//! adjusting, where Left and Right step it live, OK or Back end it, and Up or Down end it and
//! move. In a list: Up and Down move, OK picks (a mode: switches it), Back or Left closes it.
//!
//! A change asked shows at once while its answer is on its way (so a held key steps on), and
//! the snapshot governs again once the core has answered; a refusal goes back and says why.

pub mod catalogue;
pub mod words;

use tern_api::settings::{
    AutoGroup, Kind, Lock, Refusal, Setting, SettingKey, SettingsId, Snapshot, Value,
};

use crate::frost::{self, Frost};
pub use catalogue::Catalogue;

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// "Active", "Inactive".
    Heading,
    /// A category's name.
    Category,
    /// An Auto group's or an old group's heading.
    Group,
    /// One of the core's settings.
    Setting,
    /// An Auto group's switch.
    Auto,
    /// An old setting Tern has nothing for yet.
    Old,
    /// A line of words under a category's rows (TMDB's notice under the library's).
    Notice,
}

/// What a row shows at its right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    None,
    /// A switch, on or off.
    Switch(bool),
    /// A number along its range (0 to 1), with its value in words.
    Slider(f32),
    /// The value in words.
    Text,
    /// The value in words; OK opens a list.
    Opens,
}

/// Which row it is, kept across snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowId {
    Heading(String),
    Setting(String),
    Auto(AutoGroup),
    /// An old setting, by its place in the catalogue.
    Old(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: RowId,
    pub kind: RowKind,
    pub label: String,
    pub value: String,
    /// Beside a heading: where an Auto group's values come from.
    pub detail: String,
    pub control: Control,
    /// Can't be changed now.
    pub dim: bool,
    pub indent: bool,
    /// The line under the list while it has the focus.
    pub note: String,
}

impl Row {
    pub fn focusable(&self) -> bool {
        match self.kind {
            RowKind::Setting | RowKind::Auto | RowKind::Old => true,
            RowKind::Heading | RowKind::Category | RowKind::Group | RowKind::Notice => false,
        }
    }

    fn heading(kind: RowKind, label: &str, detail: String) -> Row {
        Row {
            id: RowId::Heading(label.to_string()),
            kind,
            label: label.to_string(),
            value: String::new(),
            detail,
            control: Control::None,
            dim: false,
            indent: false,
            note: String::new(),
        }
    }
}

/// A section in the column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    /// The rows that are the core's settings (an Auto group's switch among them).
    pub active: usize,
    pub inactive: usize,
}

/// Where the keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Sections,
    Rows,
}

/// A list open over the rows: a choice's options, a text's suggestions, the allowed modes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popup {
    pub key: String,
    pub focus: usize,
}

/// A list as it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupList {
    pub title: String,
    pub items: Vec<PopupItem>,
    pub focus: usize,
    /// Each item a switch (the allowed modes), not one choice among them.
    pub switches: bool,
    /// Can't be changed now (seen only).
    pub dim: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupItem {
    pub label: String,
    /// The choice held, or a mode switched on.
    pub on: bool,
}

/// The keys Settings uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
}

/// A change to ask of the core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Set {
        key: SettingKey,
        value: Value,
    },
    Auto {
        group: AutoGroup,
        on: bool,
    },
    /// The glass's frost, percent: Home's own path (`crate::frost`), drawn at once.
    Frost(u8),
}

/// What a key did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Back from the column: Settings closes.
    pub leave: bool,
    pub ask: Option<Ask>,
    /// A line for a moment: why nothing changed.
    pub toast: Option<String>,
}

/// A change asked and not answered yet.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    id: SettingsId,
    key: String,
    value: Value,
}

/// The line under the rows while a number is adjusted.
pub const ADJUSTING: &str = "Left and Right change it; OK or Back when done";
/// Why the glass frost can't be changed.
const FROST_FIXED: &str = "The glass frost is set by this box's configuration";

/// Settings: the core's last snapshot, where the focus is, the changes on their way.
#[derive(Clone, Debug)]
pub struct SettingsView {
    pub snap: Snapshot,
    pub section: usize,
    pub pane: Pane,
    /// The focused row of the section's rows.
    pub row: usize,
    pub popup: Option<Popup>,
    /// The focused row, a number, is being adjusted: OK on it began this, and until OK, Back,
    /// Up or Down ends it Left and Right step the value. Otherwise Left and Right never change
    /// a setting (the user, 2026-12-15): Left goes back to the column, Right does nothing.
    pub adjust: bool,
    pending: Vec<Pending>,
}

/// The places the core's settings show in, in the snapshot's order.
fn places(s: &Snapshot) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for setting in &s.settings {
        let p = words::place(setting.key.as_str());
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// A choice's options or a text's suggestions, and where the value is among them.
fn options(s: &Setting) -> Option<(Vec<String>, Option<usize>)> {
    let (options, value) = match (&s.kind, &s.value) {
        (Kind::Choice { options }, Value::Choice(v)) => (options, v),
        (Kind::Text { suggestions, .. }, Value::Text(v)) => (suggestions, v),
        (
            Kind::Choice { .. }
            | Kind::Text { .. }
            | Kind::Switch
            | Kind::Number { .. }
            | Kind::List { .. }
            | Kind::Info
            | Kind::Secret,
            _,
        ) => return None,
    };
    let at = options.iter().position(|o| o == value);
    Some((options.clone(), at))
}

/// A choice's or a text's value of `option`.
fn option_value(s: &Setting, option: String) -> Value {
    match s.kind {
        Kind::Text { .. } => Value::Text(option),
        Kind::Choice { .. }
        | Kind::Switch
        | Kind::Number { .. }
        | Kind::List { .. }
        | Kind::Info
        | Kind::Secret => Value::Choice(option),
    }
}

fn set(s: &Setting, value: Value) -> Option<Ask> {
    (value != s.value).then(|| Ask::Set {
        key: s.key.clone(),
        value,
    })
}

impl SettingsView {
    pub fn new(snap: Snapshot) -> SettingsView {
        SettingsView {
            snap: snap.pages(),
            section: 0,
            pane: Pane::Sections,
            row: 0,
            popup: None,
            adjust: false,
            pending: Vec::new(),
        }
    }

    /// Opened from Home: in the column, on the section last chosen.
    pub fn open(&mut self) {
        self.pane = Pane::Sections;
        self.popup = None;
        self.adjust = false;
    }

    /// The sections: the catalogue's, in its order, then any of the core's it lacks.
    pub fn sections(&self) -> Vec<Section> {
        let c = Catalogue::builtin();
        let mut names: Vec<String> = c.sections().iter().map(|s| s.to_string()).collect();
        for (section, _) in places(&self.snap) {
            if !names.iter().any(|n| n == section) {
                names.push(section.to_string());
            }
        }
        names
            .into_iter()
            .map(|name| {
                let active = places(&self.snap)
                    .into_iter()
                    .filter(|(s, _)| *s == name)
                    .map(|(s, cat)| {
                        self.core_rows(s, cat, None)
                            .iter()
                            .filter(|r| r.focusable())
                            .count()
                    })
                    .sum();
                let inactive = c
                    .categories(&name)
                    .iter()
                    .map(|cat| c.inactive(&name, cat).count())
                    .sum();
                Section {
                    name,
                    active,
                    inactive,
                }
            })
            .collect()
    }

    /// The setting under `key` as shown: with the last change asked for it, while it is on
    /// its way.
    pub fn shown(&self, key: &str) -> Option<Setting> {
        let mut s = self.snap.get(key)?.clone();
        if let Some(p) = self.pending.iter().rev().find(|p| p.key == key) {
            s.value = p.value.clone();
        }
        Some(s)
    }

    fn setting_row(&self, s: &Setting, live: Option<Frost>) -> Row {
        let key = s.key.as_str();
        let glass = key == frost::KEY;
        let mut value = words::value(s, &self.snap);
        let mut dim = s.lock != Lock::Open;
        let mut note = words::note(s, &self.snap);
        let control = match (&s.kind, &s.value) {
            (Kind::Switch, Value::Switch(on)) => Control::Switch(*on),
            (Kind::Number { min, max, .. }, Value::Number(n)) => {
                let mut n = *n;
                if glass && let Some(f) = live {
                    // the frost as Home draws it, at once
                    n = i64::from(f.percent);
                    value = words::number(s, n);
                    if f.fixed && !dim {
                        dim = true;
                        note = "Set by this box's configuration".to_string();
                    }
                }
                let span = (max - min).max(1) as f32;
                Control::Slider(((n - min) as f32 / span).clamp(0.0, 1.0))
            }
            (Kind::Choice { .. } | Kind::Text { .. }, _) => {
                if dim {
                    Control::Text
                } else {
                    Control::Opens
                }
            }
            // the allowed modes open even while Auto governs them, to be seen
            (Kind::List { .. }, _) => Control::Opens,
            (Kind::Switch | Kind::Number { .. } | Kind::Info | Kind::Secret, _) => Control::Text,
        };
        Row {
            id: RowId::Setting(key.to_string()),
            kind: RowKind::Setting,
            label: words::label(key),
            value,
            detail: String::new(),
            control,
            dim,
            indent: s.group.is_some(),
            note,
        }
    }

    /// The core's settings in a place: each Auto group under its heading, its switch first.
    fn core_rows(&self, section: &str, category: &str, live: Option<Frost>) -> Vec<Row> {
        let mut out = Vec::new();
        let mut group = None;
        for s in self
            .snap
            .settings
            .iter()
            .filter(|s| words::place(s.key.as_str()) == (section, category))
        {
            if s.group != group {
                if let Some(g) = s.group {
                    out.push(Row::heading(
                        RowKind::Group,
                        words::group_label(g),
                        words::detection(&self.snap.detection),
                    ));
                    let on = self.snap.auto(g);
                    out.push(Row {
                        id: RowId::Auto(g),
                        kind: RowKind::Auto,
                        label: words::auto_label(g).to_string(),
                        value: words::on_off(on).to_string(),
                        detail: String::new(),
                        control: Control::Switch(on),
                        dim: false,
                        indent: false,
                        note: words::auto_note(on).to_string(),
                    });
                }
                group = s.group;
            }
            let shown = self.shown(s.key.as_str()).unwrap_or_else(|| s.clone());
            out.push(self.setting_row(&shown, live));
        }
        out
    }

    /// The rows of the section shown.
    pub fn rows(&self, live: Frost) -> Vec<Row> {
        let sections = self.sections();
        let Some(section) = sections.get(self.section) else {
            return Vec::new();
        };
        self.rows_of(&section.name, live)
    }

    fn rows_of(&self, section: &str, live: Frost) -> Vec<Row> {
        let c = Catalogue::builtin();
        let mut out = Vec::new();
        let active: Vec<(&str, Vec<Row>)> = places(&self.snap)
            .into_iter()
            .filter(|(s, _)| *s == section)
            .map(|(s, cat)| (cat, self.core_rows(s, cat, Some(live))))
            .filter(|(_, rows)| !rows.is_empty())
            .collect();
        if !active.is_empty() {
            out.push(Row::heading(RowKind::Heading, "Active", String::new()));
            for (cat, rows) in active {
                out.push(Row::heading(RowKind::Category, cat, String::new()));
                let library = rows
                    .iter()
                    .any(|r| matches!(&r.id, RowId::Setting(k) if k.starts_with("library.")));
                out.extend(rows);
                if library {
                    // the notices TMDB's and MDBList's terms ask for where their data is used
                    for notice in [
                        tern_api::library::TMDB_NOTICE,
                        tern_api::library::MDBLIST_NOTICE,
                    ] {
                        out.push(Row::heading(RowKind::Notice, notice, String::new()));
                    }
                }
            }
        }
        let mut first = true;
        for cat in c.categories(section) {
            let mut group: Option<&str> = None;
            let old = c
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r.section == section && r.category == cat && r.tern.is_none());
            for (index, r) in old {
                if first {
                    out.push(Row::heading(RowKind::Heading, "Inactive", String::new()));
                    first = false;
                }
                if group.is_none() {
                    out.push(Row::heading(RowKind::Category, cat, String::new()));
                }
                if !r.group.is_empty() && group != Some(r.group.as_str()) {
                    out.push(Row::heading(RowKind::Group, &r.group, String::new()));
                }
                group = Some(&r.group);
                out.push(Row {
                    id: RowId::Old(index),
                    kind: RowKind::Old,
                    label: r.label.clone(),
                    value: r.shown_default(),
                    detail: String::new(),
                    control: Control::Text,
                    dim: true,
                    indent: r.sub,
                    note: words::inactive_note(section).to_string(),
                });
            }
        }
        out
    }

    /// The list open, as it shows.
    pub fn popup_list(&self) -> Option<PopupList> {
        let p = self.popup.as_ref()?;
        let s = self.shown(&p.key)?;
        let title = words::label(&p.key);
        let dim = s.lock != Lock::Open;
        match (&s.kind, &s.value) {
            (Kind::List { .. }, Value::List(items)) => Some(PopupList {
                title,
                items: items
                    .iter()
                    .map(|i| PopupItem {
                        label: words::mode_item(&i.item),
                        on: i.on,
                    })
                    .collect(),
                focus: p.focus,
                switches: true,
                dim,
            }),
            _ => {
                let (options, at) = options(&s)?;
                Some(PopupList {
                    title,
                    items: options
                        .iter()
                        .enumerate()
                        .map(|(i, o)| PopupItem {
                            label: words::option(&p.key, o),
                            on: at == Some(i),
                        })
                        .collect(),
                    focus: p.focus,
                    switches: false,
                    dim,
                })
            }
        }
    }

    /// The focus made valid for `rows`: on a focusable row, else back in the column.
    fn fit(&mut self, rows: &[Row]) {
        if rows.is_empty() || !rows.iter().any(Row::focusable) {
            self.row = 0;
            self.pane = Pane::Sections;
            self.popup = None;
            self.adjust = false;
            return;
        }
        self.row = self.row.min(rows.len() - 1);
        if !rows[self.row].focusable() {
            self.row = (self.row..rows.len())
                .chain((0..self.row).rev())
                .find(|&i| rows[i].focusable())
                .unwrap_or(0);
        }
        if let Some(list) = self.popup_list() {
            if let Some(p) = self.popup.as_mut() {
                p.focus = p.focus.min(list.items.len().saturating_sub(1));
            }
        } else {
            self.popup = None;
        }
        // adjusting lasts while its number has the focus; a lock that came meanwhile is said
        // by the next step
        if self.pane != Pane::Rows
            || self.popup.is_some()
            || rows.get(self.row).is_none_or(|r| !self.is_number(r))
        {
            self.adjust = false;
        }
    }

    fn first_row(rows: &[Row]) -> usize {
        rows.iter().position(Row::focusable).unwrap_or(0)
    }

    /// A key.
    pub fn key(&mut self, nav: Nav, live: Frost) -> Outcome {
        let rows = self.rows(live);
        self.fit(&rows);
        if self.popup.is_some() {
            return self.key_popup(nav);
        }
        let mut out = Outcome::default();
        match self.pane {
            Pane::Sections => {
                let n = self.sections().len();
                match nav {
                    Nav::Up | Nav::Down => {
                        let to = if nav == Nav::Up {
                            self.section.checked_sub(1)
                        } else {
                            Some(self.section + 1).filter(|s| *s < n)
                        };
                        if let Some(to) = to {
                            self.section = to;
                            self.row = Self::first_row(&self.rows(live));
                        }
                    }
                    Nav::Right | Nav::Ok => {
                        if rows.iter().any(Row::focusable) {
                            self.pane = Pane::Rows;
                        }
                    }
                    Nav::Left | Nav::Back => out.leave = true,
                }
            }
            Pane::Rows => {
                let Some(row) = rows.get(self.row) else {
                    return out;
                };
                match nav {
                    Nav::Up => {
                        self.adjust = false;
                        if let Some(i) = (0..self.row).rev().find(|&i| rows[i].focusable()) {
                            self.row = i;
                        }
                    }
                    Nav::Down => {
                        self.adjust = false;
                        if let Some(i) = (self.row + 1..rows.len()).find(|&i| rows[i].focusable()) {
                            self.row = i;
                        }
                    }
                    Nav::Left | Nav::Right if self.adjust => out = self.step(row, nav, live),
                    Nav::Ok | Nav::Back if self.adjust => self.adjust = false,
                    Nav::Left | Nav::Back => self.pane = Pane::Sections,
                    Nav::Right => {}
                    Nav::Ok if self.is_number(row) => match self.number_locked(row, live) {
                        Some(why) => out.toast = Some(why),
                        None => self.adjust = true,
                    },
                    Nav::Ok => out = self.act(row),
                }
            }
        }
        out
    }

    /// Whether `row` holds a number, which OK adjusts (the glass frost among them).
    fn is_number(&self, row: &Row) -> bool {
        match &row.id {
            RowId::Setting(key) => {
                key == frost::KEY
                    || self
                        .shown(key)
                        .is_some_and(|s| matches!(s.kind, Kind::Number { .. }))
            }
            RowId::Auto(_) | RowId::Old(_) | RowId::Heading(_) => false,
        }
    }

    /// Why the number on `row` can't be changed now (fixed by the configuration, set by
    /// Auto); none when it can.
    fn number_locked(&self, row: &Row, live: Frost) -> Option<String> {
        let RowId::Setting(key) = &row.id else {
            return None;
        };
        if key == frost::KEY {
            return live.fixed.then(|| FROST_FIXED.to_string());
        }
        words::locked(&self.shown(key)?, &self.snap)
    }

    /// Left or Right while a number is adjusted: one step, within its range.
    fn step(&self, row: &Row, nav: Nav, live: Frost) -> Outcome {
        let mut out = Outcome::default();
        if let Some(why) = self.number_locked(row, live) {
            out.toast = Some(why);
            return out;
        }
        let RowId::Setting(key) = &row.id else {
            return out;
        };
        if key == frost::KEY {
            return Self::step_frost(nav, live);
        }
        let Some(s) = self.shown(key) else {
            return out;
        };
        if let (Kind::Number { min, max, step, .. }, Value::Number(v)) = (&s.kind, &s.value) {
            let by = if nav == Nav::Left { -step } else { *step };
            out.ask = set(&s, Value::Number((v + by).clamp(*min, *max)));
        }
        out
    }

    /// The glass's frost one step less or more, drawn at once (`crate::frost`).
    fn step_frost(nav: Nav, live: Frost) -> Outcome {
        let mut out = Outcome::default();
        let p = match nav {
            Nav::Left => frost::less(live.percent),
            Nav::Right => frost::more(live.percent),
            Nav::Ok | Nav::Up | Nav::Down | Nav::Back => return out,
        };
        if p != live.percent {
            out.ask = Some(Ask::Frost(p));
        }
        out
    }

    /// OK on a row that isn't a number: a switch toggles, a list opens.
    fn act(&mut self, row: &Row) -> Outcome {
        let mut out = Outcome::default();
        match &row.id {
            RowId::Auto(g) => {
                let on = self.snap.auto(*g);
                out.ask = Some(Ask::Auto { group: *g, on: !on });
            }
            RowId::Setting(key) => {
                let Some(s) = self.shown(key) else {
                    return out;
                };
                match s.kind {
                    // the allowed modes open even while Auto governs them, to be seen
                    Kind::List { .. } => {
                        self.popup = Some(Popup {
                            key: key.clone(),
                            focus: 0,
                        });
                        return out;
                    }
                    // a key isn't typed here
                    Kind::Info | Kind::Secret => return out,
                    Kind::Switch
                    | Kind::Number { .. }
                    | Kind::Choice { .. }
                    | Kind::Text { .. } => {}
                }
                if let Some(why) = words::locked(&s, &self.snap) {
                    out.toast = Some(why);
                    return out;
                }
                match (&s.kind, &s.value) {
                    (Kind::Switch, Value::Switch(on)) => out.ask = set(&s, Value::Switch(!on)),
                    (Kind::Choice { .. } | Kind::Text { .. }, _) => {
                        if let Some((options, at)) = options(&s)
                            && !options.is_empty()
                        {
                            self.popup = Some(Popup {
                                key: key.clone(),
                                focus: at.unwrap_or(0),
                            });
                        }
                    }
                    // a number is adjusted instead (`key`)
                    (
                        Kind::Switch
                        | Kind::Number { .. }
                        | Kind::List { .. }
                        | Kind::Info
                        | Kind::Secret,
                        _,
                    ) => {}
                }
            }
            // the old settings and the headings: nothing to change
            RowId::Old(_) | RowId::Heading(_) => {}
        }
        out
    }

    fn key_popup(&mut self, nav: Nav) -> Outcome {
        let mut out = Outcome::default();
        let Some(list) = self.popup_list() else {
            self.popup = None;
            return out;
        };
        let Some(p) = self.popup.as_mut() else {
            return out;
        };
        match nav {
            Nav::Up => p.focus = p.focus.saturating_sub(1),
            Nav::Down => p.focus = (p.focus + 1).min(list.items.len().saturating_sub(1)),
            Nav::Back | Nav::Left => self.popup = None,
            Nav::Right => {}
            Nav::Ok => {
                let (key, focus) = (p.key.clone(), p.focus);
                let Some(s) = self.shown(&key) else {
                    self.popup = None;
                    return out;
                };
                if let Some(why) = words::locked(&s, &self.snap) {
                    out.toast = Some(why);
                    if !list.switches {
                        self.popup = None;
                    }
                    return out;
                }
                match (&s.value, list.switches) {
                    (Value::List(items), true) => {
                        out.ask = items.get(focus).and_then(|i| {
                            let mut all = items.clone();
                            if let Some(x) = all.get_mut(focus) {
                                x.on = !i.on;
                            }
                            set(&s, Value::List(all))
                        });
                    }
                    _ => {
                        out.ask = options(&s)
                            .and_then(|(options, _)| options.get(focus).cloned())
                            .and_then(|o| set(&s, option_value(&s, o)));
                        self.popup = None;
                    }
                }
            }
        }
        out
    }

    /// A change asked under `id`: shown until it is answered.
    pub fn asked(&mut self, id: SettingsId, ask: &Ask) {
        if let Ask::Set { key, value } = ask {
            self.pending.push(Pending {
                id,
                key: key.as_str().to_string(),
                value: value.clone(),
            });
        }
    }

    /// Whether `id` is a change of Settings' own (it is answered now).
    pub fn answered(&mut self, id: SettingsId) -> bool {
        let before = self.pending.len();
        self.pending.retain(|p| p.id != id);
        self.pending.len() != before
    }

    /// The core's settings now (at the start, after a change of anyone's): the focus kept on
    /// its row where it still is; the answer to `by`, if it was Settings', taken.
    pub fn follow(&mut self, snap: Snapshot, by: Option<SettingsId>, live: Frost) {
        let focused = self.rows(live).get(self.row).map(|r| r.id.clone());
        let section = self.sections().get(self.section).map(|s| s.name.clone());
        self.snap = snap.pages();
        if let Some(id) = by {
            self.answered(id);
        }
        if let Some(name) = section
            && let Some(i) = self.sections().iter().position(|s| s.name == name)
        {
            self.section = i;
        }
        let rows = self.rows(live);
        if let Some(id) = focused
            && let Some(i) = rows.iter().position(|r| r.id == id)
        {
            self.row = i;
        }
        self.fit(&rows);
    }

    /// The line under the rows: while a number is adjusted, how; else the focused row's note.
    pub fn note(&self, rows: &[Row]) -> String {
        match self.pane {
            Pane::Rows if self.adjust => ADJUSTING.to_string(),
            Pane::Rows => rows
                .get(self.row)
                .map(|r| r.note.clone())
                .unwrap_or_default(),
            Pane::Sections => String::new(),
        }
    }
}

/// A refusal, in words.
pub fn refused(r: &Refusal) -> String {
    words::refusal(r)
}

#[cfg(test)]
mod tests;
