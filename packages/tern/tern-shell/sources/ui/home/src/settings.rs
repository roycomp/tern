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
//! Left or Back return to the column and Right does nothing but go onto the rows' scroll bar
//! (`crate::scrollbar`): neither changes a setting (the user, 2026-12-15). OK changes: a switch
//! (an Auto switch too) toggles; a choice, a text's suggestions, the allowed modes and the
//! skips' steps open their list; a number (the glass frost too) starts adjusting, where Left and Right step it
//! live, OK or Back end it, and Up or Down end it and move. In a list: Up and Down move, OK
//! picks (a mode, a step: switches it), Back or Left closes it. The time zone's list has two steps:
//! Automatic, the zones of no region (UTC) and the regions first; OK on a region lists its
//! zones (Right too, where the regions have no scroll bar), Back or Left return to the regions.
//! A service's key (a secret) and a text with nothing to suggest open the on-screen keyboard
//! ([`crate::keyboard`]): Back or its Cancel leave it without a change, its Done asks for the
//! text; a key is typed masked, and Done with nothing typed keeps the key set. Explore's
//! country opens its suggestions with "Another country…" last, which opens the keyboard (the
//! core keeps the two letters in upper case).
//!
//! Media, Library ends with "Reset artwork and download it again", an action, not a
//! setting: OK asks for OK again (any other key lets it be), the second OK asks the core
//! (`Outcome::reset_artwork`); the row says "Resetting…" and is inactive until the core
//! answers ([`SettingsView::reset_done`]) or refuses ([`SettingsView::reset_refused`]: why,
//! in the line under the rows). After it, the last: the check and the repair of the library's
//! database ([`crate::store`]).
//!
//! System, Backup, after the wizard's button, has the backups ([`crate::backup`]): "Back up
//! now", where OK asks for one at once, and "Restore a backup", where OK opens the list of those
//! kept ([`PopupOf::Backups`], a list of no setting); OK on one of them puts its parts and
//! "Restore" in the rows' place, Left or Back return to "Restore a backup".
//!
//! A change asked shows at once while its answer is on its way (so a held key steps on), and
//! the snapshot governs again once the core has answered; a refusal goes back and says why.
//!
//! The section Media sources is the network shares' ([`crate::sources`]): a row per source
//! with its state, then "Add a source"; OK on either opens the source's editor over the
//! rows, which takes the keys until Back closes it.
//!
//! The section Radarr and Sonarr (after Media sources) holds the core's settings for the
//! user's Radarr and Sonarr, a status row under each address ([`crate::requests`]: the
//! instances asked while the section shows); an address is typed on its own layout, `http://`
//! to start. While an instance is connected its group ends with Tern's entry's row
//! ("Tell Tern about new and deleted files"); OK on it opens its dialog over the rows
//! ([`requests::HookDialog`]), which takes the keys until it closes. OK on an instance's
//! quality profile or root folder opens a pick list of the instance's own ([`requests::Pick`]),
//! fetched as it opens: Up and Down move over what can be picked, OK picks (its default empties
//! the setting; "Type it instead", offered when the instance can't answer, opens the keyboard).
//!
//! The section Network (before Interface) holds what Tern has for the network: WireGuard's
//! rows ([`crate::wireguard`]: its switch with the state in words, why it isn't connected under
//! it, a config from a phone or computer (the setup page's screen alone), the server, what of
//! the config isn't used, and Remove, OK twice), then SSH's ([`crate::ssh`]: its switch, the
//! warning, the password), then the core's wait for the network. LibreELEC's old sections hold
//! inactive rows only: nothing that works has its place there (a test holds it).

pub mod catalogue;
pub mod words;

use std::borrow::Cow;
use std::time::Duration;

use tern_api::backup::{BackupEvent, BackupRequest, Part};
use tern_api::library::LibraryRequest;
use tern_api::settings::{
    AutoGroup, Kind, Lock, Refusal, Setting, SettingKey, SettingsId, Snapshot, TextRule, Value,
};

use tern_api::setup::{
    SetupId, SshError, SshStatus, WireGuardConfig, WireGuardError, WireGuardStatus,
};
use tern_api::sources::{SourceName, SourcesEvent, SourcesRequest};

use crate::backup::{self, BackupView};
use crate::frost::{self, Frost};
use crate::keyboard::{self, Keyboard, Press, Step};
use crate::player::steps::STEPS_KEY;
use crate::requests::{self, Arr, ArrPoll, HookAsk, HookDialog, Pick, PickItem, PickOf};
use crate::sources::{self as media, Dot, SourcesView};
use crate::ssh::{self, Change, PasswordEntry, SshAsk, SshView, Typed};
use crate::store::StoreCheck;
use crate::wireguard::{self, WireGuardView};
use crate::wizard::TvPart;
pub use catalogue::Catalogue;

/// Settings › System's own category: the wizard's button.
pub const SETUP_PLACE: (&str, &str) = ("System", "Setup");
pub const SETUP_LABEL: &str = "Setup wizard";
pub const SETUP_NOTE: &str = "Runs the first-start setup again: from your phone or on the TV";
/// The line under the rows while an SSH password is typed.
pub const PASSWORD_NOTE: &str = "OK types the key focused, digits type themselves; Done takes \
                                 the password, Back leaves it as it was";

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
    /// A warning line, in the warm red (SSH on with the image's password).
    Warn,
    /// A line of information, quiet (the lines of a config Tern doesn't use).
    Info,
}

/// What a row shows at its right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    None,
    /// A switch, on or off.
    Switch(bool),
    /// A number along its range (0 to 1), with its value in words.
    Slider(f32),
    /// The picture cache's size: a line `at` its place along the track (0 to 1), with the value
    /// in words after it, and how `full` the cache is, 1 at the line (none: not known yet), with
    /// what it holds in words (the row's detail) before it.
    Level {
        at: f32,
        full: Option<f32>,
    },
    /// The value in words.
    Text,
    /// The value in words; OK opens a list.
    Opens,
    /// A media source's state: the value in words after a dot of its colour.
    State(Dot),
    /// A switch with the value in words before it (in the warm red when it says a failure).
    SwitchState {
        on: bool,
        warn: bool,
    },
    /// OK was pressed once and asks for OK again: the label in the warm red.
    Sure,
}

/// Which row it is, kept across snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowId {
    Heading(String),
    Setting(String),
    Auto(AutoGroup),
    /// An old setting, by its place in the catalogue.
    Old(usize),
    /// A media source, by its name.
    Source(String),
    /// Media sources' "Add a source".
    AddSource,
    /// Settings › Library's "Reset artwork and download it again".
    ResetArtwork,
    /// Settings › Library's check of the library's database, its repair once damaged.
    Store,
    /// An instance's status, under its address.
    ArrState(Arr),
    /// Tern's entry on an instance, ending its group while it is connected.
    Hook(Arr),
    /// Settings › System's "Setup wizard": the wizard again.
    SetupWizard,
    /// System › Backup's "Back up now".
    BackUpNow,
    /// "Restore a backup": OK opens the list of those kept.
    Backups,
    /// A part of the backup opened, chosen or not.
    BackupPart(Part),
    /// The chosen parts restored (OK twice).
    BackupRestore,
    /// SSH on or off (Network › SSH).
    Ssh,
    /// "Change SSH password".
    SshPassword,
    /// WireGuard on or off (Network › WireGuard).
    WireGuard,
    /// A WireGuard config from a phone or computer: the first, or one in its place.
    WireGuardAdd,
    /// The VPN's server: nothing to change.
    WireGuardServer,
    /// WireGuard's config removed (OK twice).
    WireGuardRemove,
    /// A wizard's part on the TV: its Skip or Next, last.
    WizardNext,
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
            RowKind::Heading
            | RowKind::Category
            | RowKind::Group
            | RowKind::Warn
            | RowKind::Info => false,
        }
    }

    pub fn heading(kind: RowKind, label: &str, detail: String) -> Row {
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

/// What a list over the rows is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopupOf {
    /// One of the core's settings, by its key.
    Setting(String),
    /// The backups kept, one to restore: no setting (`crate::backup`).
    Backups,
}

/// A list open over the rows: a choice's options, a text's suggestions, the allowed modes, the
/// skips' steps, the backups kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Popup {
    pub of: PopupOf,
    pub focus: usize,
    /// The time zone's list: the region whose zones show; none for the first step.
    pub region: Option<String>,
}

impl Popup {
    /// The list of the setting under `key`.
    fn setting(key: &str, focus: usize) -> Popup {
        Popup {
            of: PopupOf::Setting(key.to_string()),
            focus,
            region: None,
        }
    }

    /// The setting it is of, if it is of one.
    fn key(&self) -> Option<&str> {
        match &self.of {
            PopupOf::Setting(key) => Some(key),
            PopupOf::Backups => None,
        }
    }
}

/// The on-screen keyboard open for a setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub kb: Keyboard,
}

/// A list as it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupList {
    pub title: String,
    pub items: Vec<PopupItem>,
    pub focus: usize,
    /// Each item a switch (the allowed modes, the skips' steps), not one choice among them.
    pub switches: bool,
    /// Can't be changed now (seen only).
    pub dim: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupItem {
    pub label: String,
    /// The choice held, or a mode or a step switched on.
    pub on: bool,
    pub kind: ItemKind,
}

/// What a list's item is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ItemKind {
    /// Picked by OK.
    #[default]
    Choice,
    /// A line of words in the list, not picked ("Loading…"): dimmed.
    Note,
    /// Why the list has nothing to pick: the warm red.
    Warn,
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
    /// A character from a key that carries one (a digit key): typed while the keyboard is
    /// open, nothing otherwise.
    Char(char),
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
    /// A media sources' request (a source's editor saved or removed it).
    pub sources: Option<SourcesRequest>,
    /// Open the folder browser on this media source.
    pub browse: Option<SourceName>,
    /// Reset the artwork (`LibraryRequest::ResetArtwork`): OK twice on its row.
    pub reset_artwork: bool,
    /// The library's database checked, or repaired (OK twice): the request, as it goes to the
    /// core.
    pub store: Option<LibraryRequest>,
    /// A backup now, or parts of one restored (OK twice): the request, as it goes to the core.
    pub backup: Option<BackupRequest>,
    /// Tern's entry on an instance: its preview, or the user's Add, Update or Remove.
    pub hook: Option<(Arr, HookAsk)>,
    /// An SSH request (`crate::ssh`): its id is Home's to mint.
    pub setup: Option<SshAsk>,
    /// A WireGuard row's request, or the phone's screen for a config (`crate::wireguard`).
    pub wireguard: Option<wireguard::Ask>,
    /// "Setup wizard": the wizard again.
    pub wizard: bool,
    /// A wizard's part on the TV ended by its Skip or Next.
    pub next: bool,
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
/// The line under the rows while a key is typed, and while a text is.
pub const KEY_NOTE: &str = "OK types the key focused, digits type themselves; Done sets the key, \
                            Back leaves it as it was";
pub const TEXT_NOTE: &str = "OK types the key focused; Done keeps the text, Back leaves it as it \
                             was";
/// Done on a key's keyboard with nothing typed, and on a password's.
pub const NOTHING_TYPED: &str = "Nothing typed: the key set is kept. Type one, or Cancel";
pub const NO_PASSWORD_TYPED: &str = "Nothing typed: the password set is kept. Type one, or Cancel";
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
    /// a setting (the user, 2026-12-15): Left goes back to the column, Right at most onto the
    /// rows' scroll bar.
    pub adjust: bool,
    /// The on-screen keyboard, open over the rows for a key or a text.
    pub keyboard: Option<Entry>,
    /// The section Media sources: the list, its editor (`crate::sources`).
    pub sources: SourcesView,
    /// The reset of the artwork, as its row shows it.
    pub reset: Reset,
    /// The bytes the picture cache holds, as the core last said; none before.
    pub cached: Option<u64>,
    /// The check and the repair of the library's database, as their row shows them.
    pub store: StoreCheck,
    /// The backups, the one opened, a restore under way (System › Backup).
    pub backup: BackupView,
    /// Radarr's and Sonarr's states, as their status rows show them, asked while the section
    /// shows.
    pub arr: ArrPoll,
    /// Tern's entry's dialog, open over the rows.
    pub hook: Option<HookDialog>,
    /// The pick list of an instance's profile or folder, while it is open (its choices as
    /// fetched).
    pub pick: Option<requests::Pick>,
    /// SSH as the core last said it, a change on its way (Network › SSH).
    pub ssh: SshView,
    /// A new SSH password typed twice, over the rows.
    pub ssh_entry: Option<PasswordEntry>,
    /// WireGuard as the core last said it, a change on its way (Network › WireGuard).
    pub wireguard: WireGuardView,
    /// The wizard's part on the TV shown: only its rows, Skip or Next at their end.
    pub scope: Option<Scope>,
    pending: Vec<Pending>,
}

/// Settings shown for a wizard's part on the TV (`crate::wizard`): that section's rows only
/// (a few of its settings, for the keys), no Inactive, its Skip or Next last; Back goes back
/// a step of the wizard. The section chosen before is chosen again after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub part: TvPart,
    was: usize,
}

/// The keyboard open, wherever (a setting's, a media source's editor's), as it shows: the
/// keyboard, its title, what its empty field says.
pub struct Typing<'a> {
    pub kb: &'a Keyboard,
    pub title: String,
    pub empty: &'static str,
    /// The title says what was wrong (the warm red).
    pub warn: bool,
}

/// Where the reset of the artwork stands (its row in Media, Library).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Reset {
    #[default]
    Idle,
    /// OK once: OK again resets (any other key, and it is Idle again).
    Sure,
    /// Asked of the core, not answered yet: the row is inactive.
    Running,
    /// The core refused it: why, in words, for the line under the rows.
    Refused(String),
}

/// The picture cache's size, whose row says how full it is too ([`Control::Level`]).
pub const CACHE_KEY: &str = "library.picture_cache_mb";

/// The reset's row, its place: after the core's settings of Media, Library.
pub const RESET_PLACE: (&str, &str) = ("Media", "Library");
pub const RESET_LABEL: &str = "Reset artwork and download it again";
pub const RESET_SURE: &str = "Press OK again to reset the artwork";
pub const RESETTING: &str = "Resetting\u{2026}";
pub const RESET_NOTE: &str = "Forgets the artwork you chose, empties the picture cache and \
                              fetches every picture again; this takes a while";
pub const RESETTING_NOTE: &str = "The artwork is being reset: the pictures come again as they \
                                  are fetched";

/// The line under the rows while Tern's entry's dialog is open.
pub const HOOK_NOTE: &str = "Nothing is sent to the instance unless you choose Add, Update or \
                             Remove; Back closes";

/// The line under the rows while a source's editor is open.
pub const EDITOR_NOTE: &str = "Back closes the source without saving";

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

/// A text setting's value (empty for any other).
fn text_of(s: &Setting) -> String {
    match &s.value {
        Value::Text(t) => t.clone(),
        Value::Switch(_)
        | Value::Choice(_)
        | Value::Number(_)
        | Value::List(_)
        | Value::Info(_)
        | Value::Secret { .. } => String::new(),
    }
}

/// A pick list's item as the list shows it (the value set held).
fn pick_item(i: &PickItem, value: &str) -> PopupItem {
    let choice = |label: String, on: bool| PopupItem {
        label,
        on,
        kind: ItemKind::Choice,
    };
    match i {
        PickItem::Note(t) => PopupItem {
            label: t.clone(),
            on: false,
            kind: ItemKind::Note,
        },
        PickItem::Warn(t) => PopupItem {
            label: t.clone(),
            on: false,
            kind: ItemKind::Warn,
        },
        PickItem::Default => choice(requests::PICK_DEFAULT.to_string(), value.is_empty()),
        PickItem::Value { value: v, label } => choice(label.clone(), v == value),
        PickItem::Type => choice(requests::PICK_TYPE.to_string(), false),
    }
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

/// Whether `s` is the time zone (its list has two steps).
fn is_zone(s: &Setting) -> bool {
    matches!(
        s.kind,
        Kind::Text {
            rule: TextRule::TimeZone,
            ..
        }
    )
}

/// Whether `s` is Explore's country (its list ends with the keyboard).
fn is_region(s: &Setting) -> bool {
    matches!(
        s.kind,
        Kind::Text {
            rule: TextRule::Region,
            ..
        }
    )
}

/// What an item of the time zone's list picks.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ZonePick {
    Zone(String),
    Region(String),
}

/// The time zone's list: the first step (`region` none) Automatic, the zones of no region,
/// then the regions (the first part of the zones' names, in the suggestions' order); a
/// region's step its zones. Each with its words and whether it holds `value`.
fn zone_items(
    suggestions: &[String],
    region: Option<&str>,
    value: &str,
) -> Vec<(String, ZonePick, bool)> {
    let mut out = Vec::new();
    match region {
        None => {
            let mut regions: Vec<&str> = Vec::new();
            for z in suggestions {
                match z.split_once('/') {
                    Some((r, _)) => {
                        if !regions.contains(&r) {
                            regions.push(r);
                        }
                    }
                    None => out.push((words::zone(z), ZonePick::Zone(z.clone()), z == value)),
                }
            }
            for r in regions {
                let on = value
                    .strip_prefix(r)
                    .is_some_and(|rest| rest.starts_with('/'));
                out.push((words::zone(r), ZonePick::Region(r.to_string()), on));
            }
        }
        Some(r) => {
            for z in suggestions {
                if let Some(rest) = z.strip_prefix(r).and_then(|x| x.strip_prefix('/')) {
                    out.push((words::zone(rest), ZonePick::Zone(z.clone()), z == value));
                }
            }
        }
    }
    out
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
            keyboard: None,
            sources: SourcesView::new(),
            cached: None,
            reset: Reset::Idle,
            store: StoreCheck::default(),
            backup: BackupView::default(),
            arr: ArrPoll::default(),
            hook: None,
            pick: None,
            ssh: SshView::default(),
            ssh_entry: None,
            wireguard: WireGuardView::default(),
            scope: None,
            pending: Vec::new(),
        }
    }

    /// Opened from Home: in the column, on the section last chosen.
    pub fn open(&mut self) {
        self.pane = Pane::Sections;
        self.popup = None;
        self.adjust = false;
        self.keyboard = None;
        self.sources.close();
        self.hook = None;
        self.pick = None;
        self.ssh_entry = None;
        self.backup.close();
        self.let_be();
    }

    /// Closed, Home behind it: what the check of the library's database found is forgotten,
    /// and what was chosen of a backup.
    pub fn closed(&mut self) {
        self.store.closed();
        self.backup.close();
    }

    /// Whether the section shown is the backups' (System), not a wizard's part.
    pub fn on_backups(&self) -> bool {
        self.scope.is_none() && self.section_name() == Some(backup::PLACE.0)
    }

    /// Whether the section shown is Media sources.
    pub fn on_sources(&self) -> bool {
        self.section_name() == Some(media::SECTION)
    }

    /// Whether the section shown is Radarr and Sonarr's.
    pub fn on_requests(&self) -> bool {
        self.section_name() == Some(requests::SECTION)
    }

    /// Whether the section shown is SSH's (Network), not a wizard's part.
    pub fn on_ssh(&self) -> bool {
        self.scope.is_none() && self.section_name() == Some(ssh::SECTION)
    }

    /// Whether the section shown is WireGuard's (Network), not a wizard's part.
    pub fn on_wireguard(&self) -> bool {
        self.scope.is_none() && self.section_name() == Some(wireguard::SECTION)
    }

    /// Shows the wizard's `part`: its rows entered, on the first.
    pub fn enter_scope(&mut self, part: TvPart, live: Frost) {
        let was = self.scope.map_or(self.section, |s| s.was);
        self.open();
        self.scope = Some(Scope { part, was });
        self.section = 0;
        self.pane = Pane::Rows;
        self.row = Self::first_row(&self.rows(live));
    }

    /// The wizard's parts done: Settings as it was, in its column.
    pub fn leave_scope(&mut self) {
        if let Some(s) = self.scope.take() {
            self.open();
            self.section = s.was;
            self.row = 0;
        }
    }

    /// The sections: the catalogue's, in its order (Media sources, then Radarr and Sonarr when the
    /// core has its settings, before Media), then any of the core's it lacks.
    pub fn sections(&self) -> Vec<Section> {
        if let Some(scope) = self.scope {
            let live = Frost {
                percent: 0,
                fixed: false,
            };
            return vec![Section {
                name: scope.part.section().to_string(),
                active: self
                    .scoped_rows(scope.part, live)
                    .iter()
                    .filter(|r| r.focusable())
                    .count(),
                inactive: 0,
            }];
        }
        let c = Catalogue::builtin();
        self.section_names()
            .into_iter()
            .map(|name| {
                if name == media::SECTION {
                    return Section {
                        active: self.sources.sources().len(),
                        inactive: 0,
                        name: name.to_string(),
                    };
                }
                let own: usize = self
                    .own_rows(name)
                    .iter()
                    .map(|(_, rows)| rows.iter().filter(|r| r.focusable()).count())
                    .sum();
                let active = places(&self.snap)
                    .into_iter()
                    .filter(|(s, _)| *s == name)
                    .map(|(s, cat)| {
                        self.core_rows(s, cat, None)
                            .iter()
                            .filter(|r| r.focusable())
                            .count()
                    })
                    .sum::<usize>()
                    + own;
                let inactive = c
                    .categories(name)
                    .iter()
                    .map(|cat| c.inactive(name, cat).count())
                    .sum();
                Section {
                    name: name.to_string(),
                    active,
                    inactive,
                }
            })
            .collect()
    }

    /// The sections' names alone, in [`Self::sections`]' order (what asks which section
    /// shows, or how many there are, needs no count of their rows).
    pub fn section_names(&self) -> Vec<&'static str> {
        if let Some(scope) = self.scope {
            return vec![scope.part.section()];
        }
        let mut names = Catalogue::builtin().sections();
        let at = names.iter().position(|n| *n == "Media").unwrap_or(0);
        names.insert(at, media::SECTION);
        let places = places(&self.snap);
        if places.iter().any(|(s, _)| *s == requests::SECTION) {
            names.insert(at + 1, requests::SECTION);
        }
        // Tern's own, there without a setting of the core's too
        let at = names
            .iter()
            .position(|n| *n == "Interface")
            .unwrap_or(names.len());
        names.insert(at, words::NETWORK);
        for (section, _) in places {
            if !names.contains(&section) {
                names.push(section);
            }
        }
        names
    }

    /// The name of the section shown.
    fn section_name(&self) -> Option<&'static str> {
        self.section_names().get(self.section).copied()
    }

    /// The setting under `key` as shown: with the last change asked for it, while it is on
    /// its way.
    pub fn shown(&self, key: &str) -> Option<Setting> {
        Some(self.shown_of(self.snap.get(key)?).into_owned())
    }

    /// The snapshot's setting `s` as shown ([`Self::shown`]): itself where no change is on
    /// its way (a row is built from it without a copy of it and its choices).
    fn shown_of<'a>(&self, s: &'a Setting) -> Cow<'a, Setting> {
        let pending = self.pending.iter().rev().find(|p| p.key == s.key.as_str());
        match pending {
            Some(p) => {
                let mut s = s.clone();
                s.value = p.value.clone();
                Cow::Owned(s)
            }
            None => Cow::Borrowed(s),
        }
    }

    /// What the picture cache holds now: whether its row's words changed.
    pub fn cache_used(&mut self, bytes: u64) -> bool {
        let was = self.cached.replace(bytes);
        was.map(words::cached) != Some(words::cached(bytes))
    }

    fn setting_row(&self, s: &Setting, live: Option<Frost>) -> Row {
        let key = s.key.as_str();
        let mut detail = String::new();
        let glass = key == frost::KEY;
        let mut value = words::value(s, &self.snap);
        let mut dim = s.lock != Lock::Open;
        let mut note = words::note(s, &self.snap);
        let control = match (&s.kind, &s.value) {
            // (one for something this box can't do says so instead)
            (Kind::Switch, Value::Switch(on)) if s.lock != Lock::ReadOnly => Control::Switch(*on),
            (Kind::Number { max, .. }, Value::Number(n)) if key == CACHE_KEY => {
                detail = self.cached.map(words::cached).unwrap_or_default();
                let given = (*n).max(1) as f64;
                Control::Level {
                    // by its square root: most sizes in use are a small part of the largest,
                    // and how full it is has to be seen left of them
                    at: (given / (*max).max(1) as f64).sqrt().min(1.0) as f32,
                    full: (self.cached).map(|b| (b as f64 / (given * 1_048_576.0)) as f32),
                }
            }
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
            // a key opens the keyboard
            (Kind::Secret, _) if !dim => Control::Opens,
            (Kind::Switch | Kind::Number { .. } | Kind::Info | Kind::Secret, _) => Control::Text,
        };
        Row {
            id: RowId::Setting(key.to_string()),
            kind: RowKind::Setting,
            label: words::label(key),
            value,
            detail,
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
        let here: Vec<&Setting> = self
            .snap
            .settings
            .iter()
            .filter(|s| words::place(s.key.as_str()) == (section, category))
            .collect();
        for (i, s) in here.iter().copied().enumerate() {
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
            out.push(self.setting_row(&self.shown_of(s), live));
            // an instance's status under its address
            if let Some(arr) = Arr::ALL.into_iter().find(|a| a.url_key() == s.key.as_str()) {
                out.push(self.arr_row(arr));
            }
            // Tern's entry after an instance's last setting, while it is connected
            if let Some(arr) = Arr::of_key(s.key.as_str())
                && here
                    .get(i + 1)
                    .is_none_or(|n| Arr::of_key(n.key.as_str()) != Some(arr))
                && let Some(row) = self.hook_row(arr)
            {
                out.push(row);
            }
        }
        if (section, category) == RESET_PLACE && !out.is_empty() {
            out.push(self.reset_row());
            out.push(self.store_row());
        }
        out
    }

    /// "Reset artwork and download it again": OK twice resets; inactive while it runs.
    fn reset_row(&self) -> Row {
        let (label, note) = match &self.reset {
            Reset::Idle => (RESET_LABEL, RESET_NOTE.to_string()),
            Reset::Sure => (RESET_SURE, RESET_NOTE.to_string()),
            Reset::Running => (RESETTING, RESETTING_NOTE.to_string()),
            Reset::Refused(why) => (RESET_LABEL, format!("The artwork couldn't be reset: {why}")),
        };
        Row {
            id: RowId::ResetArtwork,
            kind: RowKind::Setting,
            label: label.to_string(),
            value: String::new(),
            detail: String::new(),
            control: Control::None,
            dim: self.reset == Reset::Running,
            indent: false,
            note,
        }
    }

    /// The library's database checked, repaired once damaged; inactive while the core is at it.
    fn store_row(&self) -> Row {
        let (label, note) = self.store.row();
        Row {
            id: RowId::Store,
            kind: RowKind::Setting,
            label: label.to_string(),
            value: String::new(),
            detail: String::new(),
            control: Control::None,
            dim: self.store.runs(),
            indent: false,
            note,
        }
    }

    /// An instance's status: whether it answers with the URL and key set.
    fn arr_row(&self, arr: Arr) -> Row {
        let (dot, value, note) = requests::status(arr, self.arr.state(arr));
        Row {
            id: RowId::ArrState(arr),
            kind: RowKind::Setting,
            label: "Status".to_string(),
            value,
            detail: String::new(),
            control: dot.map_or(Control::Text, Control::State),
            dim: false,
            indent: false,
            note,
        }
    }

    /// Tern's entry on `arr`: shown while the instance is connected and says how its entry
    /// stands.
    fn hook_row(&self, arr: Arr) -> Option<Row> {
        if !matches!(
            self.arr.state(arr),
            Some(tern_api::library::ArrState::Connected { .. })
        ) {
            return None;
        }
        let state = self.arr.hook(arr)?;
        let (value, note, opens) = requests::hook_row(arr, state);
        Some(Row {
            id: RowId::Hook(arr),
            kind: RowKind::Setting,
            label: requests::HOOK_LABEL.to_string(),
            value,
            detail: String::new(),
            control: if opens { Control::Opens } else { Control::Text },
            dim: !opens,
            indent: false,
            note,
        })
    }

    /// OK on Tern's entry's row: its dialog (none for an instance too old: why, for a moment).
    fn open_hook(&mut self, arr: Arr, row: &Row) -> Outcome {
        let mut out = Outcome::default();
        let Some(state) = self.arr.hook(arr) else {
            return out;
        };
        let url = match self.snap.get(arr.url_key()).map(|s| &s.value) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        };
        match HookDialog::open(arr, state, &url) {
            Some((d, ask)) => {
                self.hook = Some(d);
                out.hook = ask.map(|a| (arr, a));
            }
            None => out.toast = Some(row.note.clone()),
        }
        out
    }

    /// The core answered the reset (`LibraryEvent::ArtworkReset`): the row is as before.
    pub fn reset_done(&mut self) {
        self.reset = Reset::Idle;
    }

    /// The core refused the reset: why, under the rows.
    pub fn reset_refused(&mut self, why: &str) {
        self.reset = Reset::Refused(why.to_string());
    }

    /// The rows of the section shown.
    pub fn rows(&self, live: Frost) -> Vec<Row> {
        let Some(section) = self.section_name() else {
            return Vec::new();
        };
        self.rows_of(section, live)
    }

    /// Media sources' rows: a row per source, "Add a source" under them.
    fn source_rows(&self) -> Vec<Row> {
        let v = &self.sources;
        let mut out = Vec::new();
        for s in v.sources() {
            let (dot, word) = media::state_word(&s.state);
            out.push(Row {
                id: RowId::Source(s.name.as_str().to_string()),
                kind: RowKind::Setting,
                label: media::label(s),
                value: word.to_string(),
                detail: if s.from_image {
                    "from the image".to_string()
                } else {
                    String::new()
                },
                control: Control::State(dot),
                dim: false,
                indent: false,
                note: media::note(s),
            });
        }
        let empty = match (&v.list, &v.failed) {
            (_, Some(why)) => Some(format!("The media sources couldn't be read: {why}")),
            (None, None) => Some(media::LOOKING.to_string()),
            (Some(l), None) if l.is_empty() => Some(media::NONE_YET.to_string()),
            (Some(_), None) => None,
        };
        if let Some(e) = empty {
            out.push(Row::heading(RowKind::Group, &e, String::new()));
        }
        out.push(Row {
            id: RowId::AddSource,
            kind: RowKind::Setting,
            label: "Add a source".to_string(),
            value: String::new(),
            detail: String::new(),
            control: Control::Opens,
            dim: false,
            indent: false,
            note: media::ADD_NOTE.to_string(),
        });
        out
    }

    /// Rows of Home's own in `section`, not the core's settings, by category, before the
    /// core's: System's "Setup wizard" and backups; WireGuard's and SSH's in Network.
    fn own_rows(&self, section: &str) -> Vec<(&'static str, Vec<Row>)> {
        if section == SETUP_PLACE.0 {
            let wizard = Row {
                id: RowId::SetupWizard,
                kind: RowKind::Setting,
                label: SETUP_LABEL.to_string(),
                value: String::new(),
                detail: String::new(),
                control: Control::Opens,
                dim: false,
                indent: false,
                note: SETUP_NOTE.to_string(),
            };
            return vec![
                (SETUP_PLACE.1, vec![wizard]),
                (backup::PLACE.1, self.backup.rows()),
            ];
        }
        if section == words::NETWORK {
            return vec![
                (wireguard::CATEGORY, self.wireguard_rows()),
                (ssh::CATEGORY, self.ssh_rows()),
            ];
        }
        Vec::new()
    }

    /// WireGuard's rows: its switch with the state in words, why it isn't connected and what
    /// that means, the config from the phone, the server, the config's lines not used, and
    /// Remove. Before the core's first answer the switch's alone.
    fn wireguard_rows(&self) -> Vec<Row> {
        let v = &self.wireguard;
        let changing = v.changing().is_some();
        let (value, warn) = v.state();
        let row = |id: RowId, label: &str, control: Control, note: String| Row {
            id,
            kind: RowKind::Setting,
            label: label.to_string(),
            value: String::new(),
            detail: String::new(),
            control,
            dim: changing,
            indent: false,
            note,
        };
        let line = |id: String, kind: RowKind, label: String| Row {
            id: RowId::Heading(id),
            ..Row::heading(kind, &label, String::new())
        };
        let control = match &v.status {
            Some(s) if !changing => Control::SwitchState {
                on: s.enabled,
                warn,
            },
            Some(_) | None => Control::Text,
        };
        let mut out = vec![Row {
            value: value.to_string(),
            ..row(RowId::WireGuard, wireguard::CATEGORY, control, v.note())
        }];
        let Some(status) = &v.status else {
            return out;
        };
        for (i, w) in v.warnings().into_iter().enumerate() {
            out.push(line(format!("wireguard-warn-{i}"), RowKind::Warn, w));
        }
        out.push(row(
            RowId::WireGuardAdd,
            if v.has_config() {
                wireguard::REPLACE
            } else {
                wireguard::ADD
            },
            Control::Opens,
            wireguard::ADD_NOTE.to_string(),
        ));
        if let Some(server) = &status.endpoint {
            out.push(Row {
                value: server.clone(),
                ..row(
                    RowId::WireGuardServer,
                    "Server",
                    Control::Text,
                    wireguard::SERVER_NOTE.to_string(),
                )
            });
        }
        if let Some(names) = v.ignored() {
            out.push(line("wireguard-ignored".to_string(), RowKind::Info, names));
        }
        if v.has_config() {
            let (label, control) = if v.sure {
                (media::SURE, Control::Sure)
            } else {
                (wireguard::REMOVE, Control::None)
            };
            out.push(row(
                RowId::WireGuardRemove,
                label,
                control,
                wireguard::REMOVE_NOTE.to_string(),
            ));
        }
        out
    }

    /// The core's answer to a WireGuard request: whether what shows changed, and a line to
    /// say. Rows that came or went leave the focus on its row, or on the switch when its own
    /// went (the config removed).
    pub fn wireguard_answered(
        &mut self,
        id: SetupId,
        status: &Result<WireGuardStatus, WireGuardError>,
        now: Duration,
        live: Frost,
    ) -> (bool, Option<String>) {
        let shows = self.on_wireguard();
        let before = shows.then(|| self.rows(live));
        let said = self.wireguard.answered(id, status, now);
        let Some(before) = before else {
            return (said.is_some(), said);
        };
        let changed = self.keep_focus(&before, &RowId::WireGuard, live);
        (changed || said.is_some(), said)
    }

    /// The core's news of the backups, at `now`: whether what shows changed, and a message to
    /// say. Rows that came or went leave the focus on its row, or on "Restore a backup" when its
    /// own went (the backup opened no longer kept). The list open keeps its focus on its backup,
    /// or on the one next to it when that went; with none left it closes.
    pub fn backup_answered(
        &mut self,
        e: &BackupEvent,
        now: Duration,
        live: Frost,
    ) -> (bool, Option<String>) {
        let before = self.on_backups().then(|| self.rows(live));
        let list = self.popup_list();
        let choosing = self
            .popup
            .as_ref()
            .filter(|p| p.of == PopupOf::Backups)
            .and_then(|p| self.backup.nth(p.focus));
        let said = self.backup.answered(e, now);
        if let (Some(at), Some(p)) = (choosing, self.popup.as_mut()) {
            p.focus = self.backup.place(at);
        }
        let mut changed = before.is_some_and(|b| self.keep_focus(&b, &RowId::Backups, live));
        let now_listed = self.popup_list();
        if choosing.is_some() && now_listed.is_none() {
            self.popup = None;
        }
        changed |= now_listed != list;
        (changed || said.is_some(), said)
    }

    /// The parts of the backup opened closed: the section's rows, the focus on "Restore a
    /// backup".
    fn close_backup(&mut self, live: Frost) {
        self.backup.close();
        let rows = self.rows(live);
        self.row = rows
            .iter()
            .position(|r| r.id == RowId::Backups)
            .unwrap_or_else(|| Self::first_row(&rows));
    }

    /// The core's answer to an SSH request (the wizard's too): a line to say. The warning
    /// that came or went leaves the focus on its row.
    pub fn ssh_answered(
        &mut self,
        id: SetupId,
        status: &Result<SshStatus, SshError>,
        live: Frost,
    ) -> Option<String> {
        let before = self.on_ssh().then(|| self.rows(live));
        let said = self.ssh.answered(id, status);
        if let Some(before) = before {
            self.keep_focus(&before, &RowId::Ssh, live);
        }
        said
    }

    /// The rows were `before` and an answer came: the focus stays on its row, or goes to `or`
    /// when its own went. Whether the rows changed.
    fn keep_focus(&mut self, before: &[Row], or: &RowId, live: Frost) -> bool {
        let rows = self.rows(live);
        if rows == before {
            return false;
        }
        let at = before.get(self.row).and_then(|f| {
            rows.iter()
                .position(|r| r.id == f.id)
                .or_else(|| rows.iter().position(|r| r.id == *or))
        });
        if let Some(i) = at {
            self.row = i;
        }
        self.fit(&rows);
        true
    }

    /// SSH's rows: its switch, the warning while something opens with the image's password or
    /// the shared folders wait for one, the password's change.
    fn ssh_rows(&self) -> Vec<Row> {
        let v = &self.ssh;
        let pending = v.pending.map(|(_, c)| c);
        let (value, control) = match (pending, v.status) {
            (Some(Change::Switch(true)), _) => ("Turning on\u{2026}".to_string(), Control::Text),
            (Some(Change::Switch(false)), _) => ("Turning off\u{2026}".to_string(), Control::Text),
            (_, Some(s)) => (words::on_off(s.on).to_string(), Control::Switch(s.on)),
            (_, None) => (ssh::state_word(None).to_string(), Control::Text),
        };
        let mut out = vec![Row {
            id: RowId::Ssh,
            kind: RowKind::Setting,
            label: "SSH".to_string(),
            value,
            detail: String::new(),
            control,
            dim: pending.is_some(),
            indent: false,
            note: v.failed.clone().unwrap_or_else(|| ssh::ABOUT.to_string()),
        }];
        let warnings = [
            ("ssh-warn", v.warn(), ssh::WARN),
            ("ssh-sharing", v.sharing_closed(), ssh::SHARING_CLOSED),
        ];
        for (id, _, line) in warnings.into_iter().filter(|(_, shows, _)| *shows) {
            out.push(Row {
                id: RowId::Heading(id.to_string()),
                ..Row::heading(RowKind::Warn, line, String::new())
            });
        }
        out.push(Row {
            id: RowId::SshPassword,
            kind: RowKind::Setting,
            label: "Change SSH password".to_string(),
            value: match (pending, v.status) {
                (Some(Change::Password), _) => "Changing\u{2026}".to_string(),
                (_, Some(s)) => ssh::password_word(s.password).to_string(),
                (_, None) => String::new(),
            },
            detail: String::new(),
            control: Control::Opens,
            dim: pending.is_some(),
            indent: false,
            note: (v.failed.clone()).unwrap_or_else(|| ssh::PASSWORD_NOTE.to_string()),
        });
        out
    }

    /// Whether the wizard's `part` has something set (its last row says Next, not Skip).
    fn part_filled(&self, part: TvPart) -> bool {
        let text = |key: &str| matches!(self.snap.get(key).map(|s| &s.value), Some(Value::Text(t)) if !t.is_empty());
        match part {
            TvPart::Sources => !self.sources.sources().is_empty(),
            TvPart::Keys => matches!(
                self.snap.get("library.tmdb_key").map(|s| &s.value),
                Some(Value::Secret { set: true, .. })
            ),
            TvPart::Arr => text("radarr.url") || text("sonarr.url"),
        }
    }

    /// A wizard's part's rows: its section's (the keys' alone for the keys), no Inactive,
    /// then Skip or Next.
    fn scoped_rows(&self, part: TvPart, live: Frost) -> Vec<Row> {
        let mut out = Vec::new();
        if part.section() == media::SECTION {
            out = self.source_rows();
        } else {
            for (s, cat) in places(&self.snap)
                .into_iter()
                .filter(|(s, _)| *s == part.section())
            {
                let rows: Vec<Row> = self
                    .core_rows(s, cat, Some(live))
                    .into_iter()
                    .filter(|r| match (&r.id, part.keys()) {
                        (RowId::ResetArtwork | RowId::Store, _) => false,
                        (RowId::Setting(k), Some(keys)) => keys.contains(&k.as_str()),
                        (_, Some(_)) => false,
                        (_, None) => true,
                    })
                    .collect();
                if !rows.is_empty() {
                    out.push(Row::heading(RowKind::Category, cat, String::new()));
                    out.extend(rows);
                }
            }
        }
        let filled = self.part_filled(part);
        let then = TvPart::ALL
            .get(part.index() + 1)
            .map_or("SSH", |p| p.name());
        out.push(Row {
            id: RowId::WizardNext,
            kind: RowKind::Setting,
            label: if filled { "Next" } else { "Skip" }.to_string(),
            value: format!("Then: {then}"),
            detail: String::new(),
            control: Control::Text,
            dim: false,
            indent: false,
            note: if filled {
                "On to the next part of the setup".to_string()
            } else {
                "Skips this part: it can be set later in Settings".to_string()
            },
        });
        out
    }

    fn rows_of(&self, section: &str, live: Frost) -> Vec<Row> {
        if let Some(scope) = self.scope {
            return self.scoped_rows(scope.part, live);
        }
        if section == media::SECTION {
            return self.source_rows();
        }
        if section == backup::PLACE.0
            && let Some(rows) = self.backup.part_rows()
        {
            return rows;
        }
        let c = Catalogue::builtin();
        let mut out = Vec::new();
        // Home's own first: the wizard's button and the backups in System, WireGuard and SSH
        // in Network
        let mut active: Vec<(&str, Vec<Row>)> = self.own_rows(section);
        active.extend(
            places(&self.snap)
                .into_iter()
                .filter(|(s, _)| *s == section)
                .map(|(s, cat)| (cat, self.core_rows(s, cat, Some(live))))
                .filter(|(_, rows)| !rows.is_empty()),
        );
        if !active.is_empty() {
            out.push(Row::heading(RowKind::Heading, "Active", String::new()));
            for (cat, rows) in active {
                out.push(Row::heading(RowKind::Category, cat, String::new()));
                out.extend(rows);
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
        let key = match &p.of {
            PopupOf::Setting(key) => key,
            PopupOf::Backups => return self.backup.list(p.focus),
        };
        let s = self.shown(key)?;
        if let Some(pick) = self.pick_open() {
            let items = pick.items(&text_of(&s));
            return Some(PopupList {
                title: pick.title(),
                items: items.iter().map(|i| pick_item(i, &text_of(&s))).collect(),
                focus: p.focus,
                switches: false,
                dim: s.lock != Lock::Open,
            });
        }
        let title = words::label(key);
        let dim = s.lock != Lock::Open;
        match (&s.kind, &s.value) {
            (Kind::List { .. }, Value::List(items)) => Some(PopupList {
                title,
                items: items
                    .iter()
                    .map(|i| PopupItem {
                        label: words::list_item(key, &i.item),
                        on: i.on,
                        kind: ItemKind::Choice,
                    })
                    .collect(),
                focus: p.focus,
                switches: true,
                dim,
            }),
            (
                Kind::Text {
                    rule: TextRule::TimeZone,
                    suggestions,
                },
                Value::Text(v),
            ) => {
                let items = zone_items(suggestions, p.region.as_deref(), v);
                Some(PopupList {
                    title: match &p.region {
                        Some(r) => format!("{title}: {}", words::zone(r)),
                        None => title,
                    },
                    items: items
                        .into_iter()
                        .map(|(label, _, on)| PopupItem {
                            label,
                            on,
                            kind: ItemKind::Choice,
                        })
                        .collect(),
                    focus: p.focus,
                    switches: false,
                    dim,
                })
            }
            _ => {
                let (options, at) = options(&s)?;
                // a country not suggested is typed: the list's last item opens the keyboard
                let another = is_region(&s).then(|| PopupItem {
                    label: words::ANOTHER_COUNTRY.to_string(),
                    on: false,
                    kind: ItemKind::Choice,
                });
                Some(PopupList {
                    title,
                    items: options
                        .iter()
                        .enumerate()
                        .map(|(i, o)| PopupItem {
                            label: words::option(key, o),
                            on: at == Some(i),
                            kind: ItemKind::Choice,
                        })
                        .chain(another)
                        .collect(),
                    focus: p.focus,
                    switches: false,
                    dim,
                })
            }
        }
    }

    /// The list open, as the springs know it: its setting and, for the time zone, its step
    /// (a new one snaps the list's lens and scroll); the backups', which ones they are.
    pub fn popup_id(&self) -> Option<String> {
        let p = self.popup.as_ref()?;
        Some(match (&p.of, &p.region) {
            (PopupOf::Setting(key), Some(r)) => format!("{key}/{r}"),
            (PopupOf::Setting(key), None) => key.clone(),
            (PopupOf::Backups, _) => self.backup.list_id(),
        })
    }

    /// The time moved on: whether what shows changed (a key's last character turned a dot).
    pub fn tick(&mut self, now: Duration) -> bool {
        let key = self.keyboard.as_mut().is_some_and(|e| e.kb.tick(now));
        self.sources.tick(now) || key
    }

    /// When what shows next changes by itself.
    pub fn deadline(&self) -> Option<Duration> {
        self.keyboard
            .as_ref()
            .and_then(|e| e.kb.deadline())
            .or_else(|| self.sources.keyboard().and_then(Keyboard::deadline))
    }

    /// The keyboard open, a setting's or a media source's.
    pub fn typing(&self) -> Option<Typing<'_>> {
        if let Some(e) = &self.ssh_entry {
            return Some(Typing {
                kb: &e.kb,
                title: e.title(),
                empty: e.empty(),
                warn: e.problem.is_some(),
            });
        }
        if let Some(e) = &self.keyboard {
            let label = words::label(&e.key);
            return Some(Typing {
                kb: &e.kb,
                // which instance's, on the keyboard alone
                title: Arr::of_key(&e.key)
                    .map_or_else(|| label.clone(), |a| format!("{} {label}", a.name())),
                empty: if e.kb.mask { "Type the key" } else { "" },
                warn: false,
            });
        }
        let ed = self.sources.editor.as_ref()?;
        let (_, kb) = ed.entry.as_ref()?;
        Some(Typing {
            kb,
            title: ed.entry_title().unwrap_or_default(),
            empty: if kb.mask { "Type the password" } else { "" },
            warn: false,
        })
    }

    /// The media sources' answer or news: a line to say, if any; the focus kept on its row.
    pub fn sources_event(&mut self, e: SourcesEvent, now: Duration, live: Frost) -> Option<String> {
        let focused = self.rows(live).get(self.row).map(|r| r.id.clone());
        let said = self.sources.on_event(e, now);
        let rows = self.rows(live);
        if self.pane == Pane::Sections {
            // the rows not entered yet: Right enters on the first
            self.row = Self::first_row(&rows);
        } else if let Some(id) = focused
            && let Some(i) = rows.iter().position(|r| r.id == id)
        {
            self.row = i;
        }
        self.fit(&rows);
        said
    }

    /// The focus made valid for `rows`: on a focusable row, else back in the column.
    fn fit(&mut self, rows: &[Row]) {
        if self.sources.editor.is_some() && (self.pane != Pane::Rows || !self.on_sources()) {
            self.sources.close();
        }
        if self.hook.is_some() && (self.pane != Pane::Rows || !self.on_requests()) {
            self.hook = None;
        }
        if self.ssh_entry.is_some() && (self.pane != Pane::Rows || !self.on_ssh()) {
            self.ssh_entry = None;
        }
        if self.pane != Pane::Rows || !self.on_backups() {
            self.backup.close();
            self.popup.take_if(|p| p.of == PopupOf::Backups);
        }
        if self.pane != Pane::Rows
            || self
                .keyboard
                .as_ref()
                .is_some_and(|e| self.snap.get(&e.key).is_none())
        {
            self.keyboard = None;
        }
        if rows.is_empty() || !rows.iter().any(Row::focusable) {
            self.row = 0;
            self.pane = Pane::Sections;
            self.popup = None;
            self.adjust = false;
            self.keyboard = None;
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
            || self.keyboard.is_some()
            || rows.get(self.row).is_none_or(|r| !self.is_number(r))
        {
            self.adjust = false;
        }
    }

    /// What a row asked about once (the reset of the artwork, the database's repair,
    /// a backup's Restore, WireGuard's Remove) let be: the focus went elsewhere.
    pub fn let_be(&mut self) {
        if self.reset == Reset::Sure {
            self.reset = Reset::Idle;
        }
        self.store.let_be();
        self.backup.let_be();
        self.wireguard.sure = false;
    }

    fn first_row(rows: &[Row]) -> usize {
        rows.iter().position(Row::focusable).unwrap_or(0)
    }

    /// A key (with no clock: a key's last character typed shows in the clear from time 0).
    #[cfg(test)]
    pub fn key(&mut self, nav: Nav, live: Frost) -> Outcome {
        self.key_at(nav, live, Duration::ZERO)
    }

    /// A key at `now`.
    pub fn key_at(&mut self, nav: Nav, live: Frost, now: Duration) -> Outcome {
        let rows = self.rows(live);
        self.fit(&rows);
        if self.ssh_entry.is_some() {
            return self.key_password(nav, now);
        }
        if self.keyboard.is_some() {
            return self.key_keyboard(nav, now);
        }
        if let Some(d) = self.hook.as_mut() {
            let o = d.key(nav);
            let arr = d.arr;
            if o.close {
                self.hook = None;
            }
            return Outcome {
                hook: o.ask.map(|a| (arr, a)),
                ..Outcome::default()
            };
        }
        if self.sources.editor.is_some() {
            let o = self.sources.key(nav, now);
            return Outcome {
                toast: o.toast,
                sources: o.ask,
                browse: o.browse,
                ..Outcome::default()
            };
        }
        if self.popup.is_some() {
            return self.key_popup(nav, live);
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
                    Nav::Char(_) => {}
                }
            }
            Pane::Rows => {
                let Some(row) = rows.get(self.row) else {
                    return out;
                };
                // the reset asked once: any key but OK on it again lets it be
                let sure = self.reset == Reset::Sure;
                if sure {
                    self.reset = Reset::Idle;
                }
                // and the database's repair, a backup's Restore and WireGuard's Remove the same
                let repair = self.store.let_be();
                let restore = self.backup.let_be();
                let remove = std::mem::take(&mut self.wireguard.sure);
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
                    // a wizard's part: Back is the wizard's, Left goes nowhere
                    Nav::Back if self.scope.is_some() => out.leave = true,
                    Nav::Left if self.scope.is_some() => {}
                    // a backup's parts: back to the section's rows, on it
                    Nav::Left | Nav::Back if self.backup.opened().is_some() => {
                        self.close_backup(live);
                    }
                    Nav::Left | Nav::Back => self.pane = Pane::Sections,
                    Nav::Right | Nav::Char(_) => {}
                    Nav::Ok if self.is_number(row) => match self.number_locked(row, live) {
                        Some(why) => out.toast = Some(why),
                        None => self.adjust = true,
                    },
                    Nav::Ok if row.id == RowId::ResetArtwork => out = self.act_reset(sure),
                    Nav::Ok if row.id == RowId::Store => out.store = self.store.ok(repair),
                    Nav::Ok if row.id == RowId::BackupRestore => {
                        out.backup = self.backup.restore(restore);
                    }
                    Nav::Ok if row.id == RowId::WireGuardRemove => {
                        if remove {
                            out.wireguard = Some(wireguard::Ask::Remove);
                        } else {
                            // not while a change is on its way
                            self.wireguard.sure = self.wireguard.pending.is_none();
                        }
                    }
                    Nav::Ok => out = self.act(row),
                }
            }
        }
        out
    }

    /// OK on the reset's row: the first asks for OK again, the second resets; nothing while
    /// one runs.
    fn act_reset(&mut self, sure: bool) -> Outcome {
        let mut out = Outcome::default();
        match (&self.reset, sure) {
            (Reset::Running, _) => {}
            (_, true) => {
                self.reset = Reset::Running;
                out.reset_artwork = true;
            }
            (_, false) => self.reset = Reset::Sure,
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
            RowId::Auto(_)
            | RowId::Old(_)
            | RowId::Heading(_)
            | RowId::Source(_)
            | RowId::AddSource
            | RowId::ResetArtwork
            | RowId::Store
            | RowId::ArrState(_)
            | RowId::Hook(_)
            | RowId::SetupWizard
            | RowId::BackUpNow
            | RowId::Backups
            | RowId::BackupPart(_)
            | RowId::BackupRestore
            | RowId::Ssh
            | RowId::SshPassword
            | RowId::WireGuard
            | RowId::WireGuardAdd
            | RowId::WireGuardServer
            | RowId::WireGuardRemove
            | RowId::WizardNext => false,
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
            Nav::Ok | Nav::Up | Nav::Down | Nav::Back | Nav::Char(_) => return out,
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
                    // the allowed modes open even while Auto governs them, to be seen; the
                    // skips' steps on the first that is on
                    Kind::List { .. } => {
                        let mut focus = 0;
                        if key == STEPS_KEY
                            && let Value::List(items) = &s.value
                        {
                            focus = items.iter().position(|i| i.on).unwrap_or(0);
                        }
                        self.popup = Some(Popup::setting(key, focus));
                        return out;
                    }
                    Kind::Info => return out,
                    Kind::Secret => {
                        if let Some(why) = words::locked(&s, &self.snap) {
                            out.toast = Some(why);
                        } else {
                            // typed afresh: the key set is never shown
                            self.keyboard = Some(Entry {
                                key: key.clone(),
                                kb: secret_keyboard(key),
                            });
                        }
                        return out;
                    }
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
                    (_, Value::Text(v)) if is_zone(&s) => {
                        let focus = match &s.kind {
                            Kind::Text { suggestions, .. } => zone_items(suggestions, None, v)
                                .iter()
                                .position(|(_, _, on)| *on)
                                .unwrap_or(0),
                            Kind::Switch
                            | Kind::Choice { .. }
                            | Kind::Number { .. }
                            | Kind::List { .. }
                            | Kind::Info
                            | Kind::Secret => 0,
                        };
                        self.popup = Some(Popup::setting(key, focus));
                    }
                    // an instance's profile or folder: its choices, fetched now
                    (Kind::Text { .. }, Value::Text(v)) if PickOf::of_key(key).is_some() => {
                        if let Some((arr, of)) = PickOf::of_key(key) {
                            let pick = Pick::open(arr, of);
                            let focus = Pick::start(&pick.items(v), v);
                            self.pick = Some(pick);
                            self.popup = Some(Popup::setting(key, focus));
                        }
                    }
                    (Kind::Choice { .. } | Kind::Text { .. }, _) => match options(&s) {
                        Some((options, at)) if !options.is_empty() => {
                            self.popup = Some(Popup::setting(key, at.unwrap_or(0)));
                        }
                        // a text with nothing to suggest is typed
                        _ => {
                            if let (Kind::Text { rule, .. }, Value::Text(v)) = (&s.kind, &s.value) {
                                self.keyboard = Some(Entry {
                                    key: key.clone(),
                                    kb: text_keyboard(*rule, v),
                                });
                            }
                        }
                    },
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
            RowId::Source(name) => self.sources.edit(Some(name.as_str())),
            RowId::AddSource => self.sources.edit(None),
            RowId::Hook(arr) => return self.open_hook(*arr, row),
            RowId::SetupWizard => out.wizard = true,
            RowId::BackUpNow => out.backup = self.backup.make(),
            // (nothing opens with none kept)
            RowId::Backups => {
                self.popup = self.backup.nth(0).map(|_| Popup {
                    of: PopupOf::Backups,
                    focus: 0,
                    region: None,
                });
            }
            RowId::BackupPart(part) => self.backup.toggle(*part),
            RowId::WizardNext => out.next = true,
            RowId::Ssh => match (self.ssh.pending, self.ssh.status) {
                (Some(_), _) => {}
                (None, Some(s)) => out.setup = Some(SshAsk::Switch(!s.on)),
                (None, None) => {
                    out.toast = Some("SSH's state isn't known yet: a moment".to_string())
                }
            },
            RowId::SshPassword => {
                if self.ssh.pending.is_none() {
                    self.ssh_entry = Some(PasswordEntry::new());
                }
            }
            RowId::WireGuard => match (self.wireguard.pending, &self.wireguard.status) {
                (Some(_), _) => {}
                (None, None) => {
                    let why = self.wireguard.unread.clone();
                    out.toast = Some(why.unwrap_or_else(|| wireguard::NOT_KNOWN.to_string()));
                }
                // nothing to switch on yet: a config first
                (None, Some(s)) if s.config == WireGuardConfig::None => {
                    out.wireguard = Some(wireguard::Ask::Phone);
                }
                (None, Some(s)) => out.wireguard = Some(wireguard::Ask::Switch(!s.enabled)),
            },
            RowId::WireGuardAdd => {
                if self.wireguard.pending.is_none() {
                    out.wireguard = Some(wireguard::Ask::Phone);
                }
            }
            // the old settings, the headings, a status and a server: nothing to change; the
            // reset is `act_reset`'s, the database's, a backup's Restore and WireGuard's Remove
            // `key_at`'s
            RowId::Old(_)
            | RowId::Heading(_)
            | RowId::ResetArtwork
            | RowId::Store
            | RowId::BackupRestore
            | RowId::ArrState(_)
            | RowId::WireGuardServer
            | RowId::WireGuardRemove => {}
        }
        out
    }

    fn key_popup(&mut self, nav: Nav, live: Frost) -> Outcome {
        let mut out = Outcome::default();
        let Some(list) = self.popup_list() else {
            self.popup = None;
            return out;
        };
        if self.shown_zone() {
            return self.key_zone(nav, list.items.len());
        }
        if self.pick_open().is_some() {
            return self.key_pick(nav);
        }
        let Some(p) = self.popup.as_mut() else {
            return out;
        };
        match nav {
            Nav::Up => p.focus = p.focus.saturating_sub(1),
            Nav::Down => p.focus = (p.focus + 1).min(list.items.len().saturating_sub(1)),
            Nav::Back | Nav::Left => self.popup = None,
            Nav::Right | Nav::Char(_) => {}
            Nav::Ok => {
                let focus = p.focus;
                let key = match &p.of {
                    PopupOf::Setting(key) => key.clone(),
                    // a backup: its parts in the rows' place
                    PopupOf::Backups => {
                        self.popup = None;
                        if let Some(at) = self.backup.nth(focus) {
                            self.backup.open(at);
                            self.row = Self::first_row(&self.rows(live));
                        }
                        return out;
                    }
                };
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
                    (Value::Text(v), false)
                        if is_region(&s) && options(&s).is_some_and(|(o, _)| focus >= o.len()) =>
                    {
                        // another country: typed (the core keeps it in upper case)
                        self.popup = None;
                        self.keyboard = Some(Entry {
                            key,
                            kb: Keyboard::new(keyboard::TEXT, false, v),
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

    /// The pick list open (an instance's profile or folder), if it is.
    fn pick_open(&self) -> Option<&Pick> {
        let p = self.popup.as_ref()?;
        let pick = self.pick.as_ref()?;
        (PickOf::of_key(p.key()?) == Some((pick.arr, pick.of))).then_some(pick)
    }

    /// A key in a pick list: Up and Down move over what OK acts on, OK picks (the default
    /// empties the setting; Type opens the keyboard), Back or Left close it.
    fn key_pick(&mut self, nav: Nav) -> Outcome {
        let mut out = Outcome::default();
        let (Some(p), Some(pick)) = (self.popup.as_ref(), self.pick.as_ref()) else {
            return out;
        };
        let Some(key) = p.key().map(str::to_string) else {
            return out;
        };
        let Some(s) = self.shown(&key) else {
            self.close_popup();
            return out;
        };
        let value = text_of(&s);
        let items = pick.items(&value);
        let focus = p.focus.min(items.len().saturating_sub(1));
        let pickable: Vec<usize> = (0..items.len()).filter(|&i| items[i].pickable()).collect();
        match nav {
            Nav::Up | Nav::Down => {
                let to = if nav == Nav::Up {
                    pickable.iter().rev().find(|&&i| i < focus)
                } else {
                    pickable.iter().find(|&&i| i > focus)
                };
                if let (Some(&to), Some(p)) = (to, self.popup.as_mut()) {
                    p.focus = to;
                }
            }
            Nav::Back | Nav::Left => self.close_popup(),
            Nav::Right | Nav::Char(_) => {}
            Nav::Ok => {
                if let Some(why) = words::locked(&s, &self.snap) {
                    out.toast = Some(why);
                    self.close_popup();
                    return out;
                }
                match items.get(focus) {
                    Some(PickItem::Default) => {
                        out.ask = set(&s, Value::Text(String::new()));
                        self.close_popup();
                    }
                    Some(PickItem::Value { value: v, .. }) => {
                        out.ask = set(&s, Value::Text(v.clone()));
                        self.close_popup();
                    }
                    // typed instead, as before the lists
                    Some(PickItem::Type) => {
                        self.close_popup();
                        if let Kind::Text { rule, .. } = &s.kind {
                            self.keyboard = Some(Entry {
                                key,
                                kb: text_keyboard(*rule, &value),
                            });
                        }
                    }
                    Some(PickItem::Note(_) | PickItem::Warn(_)) | None => {}
                }
            }
        }
        out
    }

    /// The time moved on: the instance to ask a pick list's choices of now (none once the
    /// list closed: its fetch is forgotten).
    pub fn pick_poll(&mut self, now: Duration) -> Option<Arr> {
        if self.pick_open().is_none() {
            self.pick = None;
            return None;
        }
        let pick = self.pick.as_mut()?;
        pick.poll(now).then_some(pick.arr)
    }

    /// When a pick list's choices are asked (again), while it is open.
    pub fn pick_deadline(&self) -> Option<Duration> {
        self.pick_open().and_then(Pick::deadline)
    }

    /// A list closes (a pick list's fetch forgotten: a late answer is dropped).
    fn close_popup(&mut self) {
        self.popup = None;
        self.pick = None;
    }

    /// An instance's profiles and folders (a busy core: asked again shortly): whether the
    /// pick list open shows them, its focus then on the value set.
    pub fn choices_answered(
        &mut self,
        app: tern_api::library::ArrApp,
        choices: Result<tern_api::library::InstanceChoices, tern_api::library::RequestError>,
        now: Duration,
    ) -> bool {
        let Some(pick) = self.pick.as_mut() else {
            return false;
        };
        if !pick.answered(app, choices, now) {
            return false;
        }
        let Some(key) = self.popup.as_ref().and_then(Popup::key) else {
            return false;
        };
        let value = self.shown(key).map(|s| text_of(&s)).unwrap_or_default();
        if let (Some(pick), Some(p)) = (self.pick.as_ref(), self.popup.as_mut()) {
            p.focus = Pick::start(&pick.items(&value), &value);
        }
        true
    }

    /// Whether the list open is the time zone's.
    fn shown_zone(&self) -> bool {
        self.popup
            .as_ref()
            .and_then(|p| self.snap.get(p.key()?))
            .is_some_and(is_zone)
    }

    /// A key in the time zone's list (`n` items): a region opens its zones, a zone is picked.
    fn key_zone(&mut self, nav: Nav, n: usize) -> Outcome {
        let mut out = Outcome::default();
        let Some(p) = self.popup.clone() else {
            return out;
        };
        let Some(s) = p.key().and_then(|key| self.shown(key)) else {
            self.popup = None;
            return out;
        };
        let (Kind::Text { suggestions, .. }, Value::Text(v)) = (&s.kind, &s.value) else {
            self.popup = None;
            return out;
        };
        let items = zone_items(suggestions, p.region.as_deref(), v);
        let pick = items.get(p.focus).map(|(_, pick, _)| pick.clone());
        let mut to = p.clone();
        match nav {
            Nav::Up => to.focus = p.focus.saturating_sub(1),
            Nav::Down => to.focus = (p.focus + 1).min(n.saturating_sub(1)),
            Nav::Back | Nav::Left => match &p.region {
                // back to the regions, on the one left
                Some(r) => {
                    to.focus = zone_items(suggestions, None, v)
                        .iter()
                        .position(|(_, pick, _)| *pick == ZonePick::Region(r.clone()))
                        .unwrap_or(0);
                    to.region = None;
                }
                None => {
                    self.popup = None;
                    return out;
                }
            },
            Nav::Char(_) => {}
            Nav::Ok | Nav::Right => match pick {
                Some(ZonePick::Region(r)) => {
                    to.focus = zone_items(suggestions, Some(&r), v)
                        .iter()
                        .position(|(_, _, on)| *on)
                        .unwrap_or(0);
                    to.region = Some(r);
                }
                Some(ZonePick::Zone(z)) if nav == Nav::Ok => {
                    self.popup = None;
                    if let Some(why) = words::locked(&s, &self.snap) {
                        out.toast = Some(why);
                    } else {
                        out.ask = set(&s, Value::Text(z));
                    }
                    return out;
                }
                Some(ZonePick::Zone(_)) | None => {}
            },
        }
        self.popup = Some(to);
        out
    }

    /// A key while a new SSH password is typed: Done the second time (the same) asks for it.
    fn key_password(&mut self, nav: Nav, now: Duration) -> Outcome {
        let mut out = Outcome::default();
        let Some(e) = self.ssh_entry.as_mut() else {
            return out;
        };
        match e.press(press_of(nav), now) {
            Typed::Stay => {}
            Typed::Cancel => self.ssh_entry = None,
            Typed::Done(password) => {
                self.ssh_entry = None;
                out.setup = Some(SshAsk::Password(password));
            }
        }
        out
    }

    /// A key while the keyboard is open: typed, moved over, or the keyboard left; Done asks
    /// for the text.
    fn key_keyboard(&mut self, nav: Nav, now: Duration) -> Outcome {
        let mut out = Outcome::default();
        let press = press_of(nav);
        let Some(e) = self.keyboard.as_mut() else {
            return out;
        };
        let text = match e.kb.press(press, now) {
            Step::Stay => return out,
            Step::Cancel => {
                self.keyboard = None;
                return out;
            }
            Step::Done(text) => text,
        };
        let key = e.key.clone();
        let Some(s) = self.shown(&key) else {
            self.keyboard = None;
            return out;
        };
        if let Some(why) = words::locked(&s, &self.snap) {
            out.toast = Some(why);
            self.keyboard = None;
            return out;
        }
        match s.kind {
            Kind::Secret => {
                let text = text.trim();
                if text.is_empty() {
                    // a stray Done never drops a working key: the keyboard stays
                    let why = if key == words::SUBS_PASSWORD {
                        NO_PASSWORD_TYPED
                    } else {
                        NOTHING_TYPED
                    };
                    out.toast = Some(why.to_string());
                    return out;
                }
                out.ask = Some(Ask::Set {
                    key: s.key.clone(),
                    value: Value::Text(text.to_string()),
                });
            }
            Kind::Text { .. } => out.ask = set(&s, Value::Text(text)),
            Kind::Switch
            | Kind::Choice { .. }
            | Kind::Number { .. }
            | Kind::List { .. }
            | Kind::Info => {}
        }
        self.keyboard = None;
        out
    }

    /// A change asked under `id`: shown until it is answered (a key as set, never its text).
    pub fn asked(&mut self, id: SettingsId, ask: &Ask) {
        if let Ask::Set { key, value } = ask {
            let secret = self
                .snap
                .get(key.as_str())
                .is_some_and(|s| matches!(s.kind, Kind::Secret));
            let value = if secret {
                Value::Secret {
                    set: true,
                    last4: String::new(),
                }
            } else {
                value.clone()
            };
            self.pending.push(Pending {
                id,
                key: key.as_str().to_string(),
                value,
            });
        }
    }

    /// Whether `id` is a change of Settings' own (it is answered now).
    pub fn answered(&mut self, id: SettingsId) -> bool {
        let before = self.pending.len();
        self.pending.retain(|p| p.id != id);
        self.pending.len() != before
    }

    /// Radarr's and Sonarr's states (none: not asked now): whether they changed; a row that
    /// came or went (Tern's entry's) leaves the focus on its row.
    pub fn arr_answered(&mut self, states: Option<requests::Statuses>, live: Frost) -> bool {
        let focused = self.rows(live).get(self.row).map(|r| r.id.clone());
        if !self.arr.answered(states) {
            return false;
        }
        let rows = self.rows(live);
        if let Some(id) = focused
            && let Some(i) = rows.iter().position(|r| r.id == id)
        {
            self.row = i;
        }
        self.fit(&rows);
        true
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
        if self.sources.editor.is_some() {
            return EDITOR_NOTE.to_string();
        }
        if self.hook.is_some() {
            return HOOK_NOTE.to_string();
        }
        match self.pane {
            Pane::Rows
                if self.ssh_entry.is_some()
                    || self
                        .keyboard
                        .as_ref()
                        .is_some_and(|e| e.key == words::SUBS_PASSWORD) =>
            {
                PASSWORD_NOTE.to_string()
            }
            Pane::Rows if self.keyboard.as_ref().is_some_and(|e| e.kb.mask) => KEY_NOTE.to_string(),
            Pane::Rows if self.keyboard.is_some() => TEXT_NOTE.to_string(),
            Pane::Rows if self.adjust => ADJUSTING.to_string(),
            Pane::Rows => rows
                .get(self.row)
                .map(|r| r.note.clone())
                .unwrap_or_default(),
            Pane::Sections => String::new(),
        }
    }
}

/// Settings' key as the keyboard's.
pub fn press_of(nav: Nav) -> Press {
    match nav {
        Nav::Up => Press::Up,
        Nav::Down => Press::Down,
        Nav::Left => Press::Left,
        Nav::Right => Press::Right,
        Nav::Ok => Press::Ok,
        Nav::Back => Press::Back,
        Nav::Char(c) => Press::Char(c),
    }
}

/// The keyboard for a secret: a service's key as they are written; a password with the
/// characters one may have, not even its last one shown.
fn secret_keyboard(key: &str) -> Keyboard {
    if key == words::SUBS_PASSWORD {
        Keyboard::new(keyboard::SOURCE, true, "").unrevealed()
    } else {
        Keyboard::new(keyboard::KEY, true, "")
    }
}

/// The keyboard for a text of `rule`, `v` typed already: a Radarr's or a Sonarr's URL with
/// the characters a URL takes (`http://` to start an empty one), a profile's name or a
/// folder's path with a space and `/`, any other text the plain one.
fn text_keyboard(rule: TextRule, v: &str) -> Keyboard {
    match rule {
        TextRule::ArrUrl if v.is_empty() => {
            Keyboard::new(keyboard::URL, false, requests::URL_START)
        }
        TextRule::ArrUrl => Keyboard::new(keyboard::URL, false, v),
        TextRule::Plain => Keyboard::new(keyboard::SOURCE, false, v),
        TextRule::Languages | TextRule::Locale | TextRule::TimeZone | TextRule::Region => {
            Keyboard::new(keyboard::TEXT, false, v)
        }
    }
}

/// A refusal, in words.
pub fn refused(r: &Refusal) -> String {
    words::refusal(r)
}

#[cfg(test)]
mod tests;
