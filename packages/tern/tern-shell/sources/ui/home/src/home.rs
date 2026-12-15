// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home as decisions, no drawing (docs/ui/design.md, "Home"): the tab shown, where the focus
//! is, what each key means there, what plays, and the messages. The front carries out what
//! it asks ([`Action`]); the view draws it (`crate::view`, `crate::layout`).
//!
//! Focus, remote first: the top bar (Search, Movies, TV, Explore; Settings, Power); on the
//! Movies and TV tabs the hero's two buttons, then three rows of tiles. Left and Right move
//! along, Up and Down between them, the focus keeping its column on screen from row to row
//! (each row remembers which of its tiles shows first); Up from the hero reaches the bar, Down
//! from the bar returns to where the focus was. Moving along the bar changes the tab. Back
//! goes one step out everywhere (a menu, Settings, the tab's content, playback), and from the
//! bar to the Movies tab. Settings has keys of its own (`crate::settings`). A tab whose share
//! couldn't be reached is asked again when it is moved onto and at OK on its bar item. Every
//! key a screen doesn't use does nothing.
//!
//! OK on a folder tile opens it in the folder browser (`crate::browser`), as does OK on a
//! place on the Explore tab (the places as tiles, until there is something to explore), so
//! every file is reached as in the text UI; Play on a folder tile plays its first video. A
//! file plays under the player's keys (`crate::player`); when it ends Home is back where it
//! was, the browser included.

use std::path::PathBuf;
use std::time::Duration;

use tern_api::browse::{Entry, EntryKind, ListError, ListErrorKind, Listing, Root, RootKind};
use tern_api::input::Key;
use tern_api::playback::{PlaybackEvent, PlaybackRequest, SessionId};
use tern_api::power::{PowerEvent, PowerRefusal, PowerRequest};
use tern_api::settings::{Detection, Refusal, Snapshot};

use crate::browser::{Browser, Step};
use crate::library::{Shelf, retries};
use crate::player::Player;
use crate::settings::{Ask, Nav, SettingsView};

/// The items of the top bar, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Search,
    Movies,
    Tv,
    Explore,
    Settings,
    Power,
}

impl Item {
    pub const ALL: [Item; 6] = [
        Item::Search,
        Item::Movies,
        Item::Tv,
        Item::Explore,
        Item::Settings,
        Item::Power,
    ];

    /// The word shown when it is focused.
    pub fn word(self) -> &'static str {
        match self {
            Item::Search => "Search",
            Item::Movies => "Movies",
            Item::Tv => "TV",
            Item::Explore => "Explore",
            Item::Settings => "Settings",
            Item::Power => "Power",
        }
    }

    /// The tab moving onto it shows (Settings and Power have none).
    pub fn tab(self) -> Option<Tab> {
        match self {
            Item::Search => Some(Tab::Search),
            Item::Movies => Some(Tab::Movies),
            Item::Tv => Some(Tab::Tv),
            Item::Explore => Some(Tab::Explore),
            Item::Settings | Item::Power => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Item::Search => 0,
            Item::Movies => 1,
            Item::Tv => 2,
            Item::Explore => 3,
            Item::Settings => 4,
            Item::Power => 5,
        }
    }

    /// Whether it sits in the right-hand group.
    pub fn right(self) -> bool {
        matches!(self, Item::Settings | Item::Power)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Search,
    Movies,
    Tv,
    Explore,
}

impl Tab {
    pub fn item(self) -> Item {
        match self {
            Tab::Search => Item::Search,
            Tab::Movies => Item::Movies,
            Tab::Tv => Item::Tv,
            Tab::Explore => Item::Explore,
        }
    }

    /// The shelf it shows (Movies 0, TV 1), for the tabs with rows.
    pub fn shelf(self) -> Option<usize> {
        match self {
            Tab::Movies => Some(0),
            Tab::Tv => Some(1),
            Tab::Search | Tab::Explore => None,
        }
    }

    /// The rows' titles (docs/ui/design.md).
    pub fn row_titles(self) -> [&'static str; ROWS] {
        match self {
            Tab::Tv => ["Continue", "Recently added", "Top of the last 12 months"],
            Tab::Movies | Tab::Search | Tab::Explore => {
                ["Resume", "Recently added", "Top of the last 12 months"]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeroButton {
    Play,
    Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Focus {
    Bar(Item),
    Hero(HeroButton),
    Row {
        row: usize,
        col: usize,
    },
    /// A place on the Explore tab.
    Place(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerItem {
    UpdateLibrary,
    Reboot,
    ShutDown,
}

impl PowerItem {
    pub const ALL: [PowerItem; 3] = [
        PowerItem::UpdateLibrary,
        PowerItem::Reboot,
        PowerItem::ShutDown,
    ];

    pub fn word(self) -> &'static str {
        match self {
            PowerItem::UpdateLibrary => "Update library",
            PowerItem::Reboot => "Reboot",
            PowerItem::ShutDown => "Shut down",
        }
    }

    /// What it asks of the core (Update library: nothing, it waits for the library).
    pub fn request(self) -> Option<PowerRequest> {
        match self {
            PowerItem::UpdateLibrary => None,
            PowerItem::Reboot => Some(PowerRequest::Reboot),
            PowerItem::ShutDown => Some(PowerRequest::ShutDown),
        }
    }

    /// The state shown once the core has taken it.
    pub fn going(self) -> &'static str {
        match self {
            PowerItem::UpdateLibrary => "Updating the library\u{2026}",
            PowerItem::Reboot => "Rebooting\u{2026}",
            PowerItem::ShutDown => "Shutting down\u{2026}",
        }
    }

    /// Update library waits for the library.
    pub fn enabled(self) -> bool {
        match self {
            PowerItem::UpdateLibrary => false,
            PowerItem::Reboot | PowerItem::ShutDown => true,
        }
    }
}

/// What lies over Home and takes the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Overlay {
    /// The Power menu, its focused item.
    Power(PowerItem),
    /// Settings, a view of its own: every setting the core has (`crate::settings`).
    Settings,
}

/// Rows a shelf shows, and tiles a row at most.
pub const ROWS: usize = 3;
pub const ROW_TILES: usize = 50;
/// Whole tiles a row shows at once: the focus moves across them before the row scrolls.
pub const VISIBLE: usize = 5;

/// A row of tiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub title: &'static str,
    pub entries: Vec<Entry>,
    /// The tile shown first (the row scrolls to it).
    pub first: usize,
    /// The tile the focus was on last.
    pub col: usize,
}

/// A tab's content: what the library gave, and its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub shelf: Shelf,
    pub rows: Vec<Row>,
}

/// A message at the bottom, for a few seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub until: Duration,
}

/// What Home asks of the front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A playback request, as it goes to the core.
    Playback(PlaybackRequest),
    /// List this folder and play its first video.
    PlayFolder { dir: PathBuf, title: String },
    /// A power request asked of the core (the Power menu's Reboot or Shut down).
    Power(PowerRequest),
    /// The glass's frost set in Settings, percent: asked of the core (`ui.glass_frost`).
    Frost(u8),
    /// Another change in Settings, asked of the core.
    Setting(Ask),
    /// A shelf's folder asked again now, if its listing failed in a way that may pass (the
    /// share not mounted yet, the server not reachable yet).
    Retry(usize),
    /// List this folder for the browser.
    Browse(PathBuf),
}

/// How long a message shows.
pub const TOAST_FOR: Duration = Duration::from_millis(3500);

pub struct Home {
    pub tab: Tab,
    pub focus: Focus,
    pub overlay: Option<Overlay>,
    pub content: [Content; 2],
    /// The places, for the Explore tab.
    pub places: Vec<Root>,
    /// The folder browser, when open: it takes the keys and shows instead of the tab.
    pub browser: Option<Browser>,
    pub playing: Option<Player>,
    pub toast: Option<Toast>,
    /// The glass's frost, percent (0 nearly clear, 100 the full look): `crate::frost`.
    pub frost_percent: u8,
    /// The frost is fixed by the box's configuration: the control shows it, unchangeable.
    pub frost_fixed: bool,
    /// Settings' view: the core's settings, its focus, the changes on their way.
    pub settings: SettingsView,
    /// The core took a reboot or a shutdown: Home says so and takes no more keys.
    pub going_down: Option<PowerItem>,
    /// Where the focus was in each shelf's content, for Down from the bar.
    last_content: [Option<Focus>; 2],
    next_session: u64,
}

impl Default for Home {
    fn default() -> Home {
        Home::new()
    }
}

/// The name to show for an entry: a video's without its extension.
pub fn title_of(e: &Entry) -> String {
    match e.kind {
        EntryKind::Folder => e.name.clone(),
        EntryKind::Video => match e.name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && ext.len() <= 5 => stem.to_string(),
            Some(_) | None => e.name.clone(),
        },
    }
}

/// The rows a shelf's entries make. A stand-in until the library: the entries in slices of
/// [`ROW_TILES`]; a folder with fewer shows all of them in each row, each row starting a third
/// further on, so the rows differ.
fn rows_of(tab: Tab, entries: &[Entry]) -> Vec<Row> {
    let titles = tab.row_titles();
    let n = entries.len();
    (0..ROWS)
        .map(|r| {
            let slice: Vec<Entry> = if n > ROW_TILES {
                entries
                    .iter()
                    .skip(r * ROW_TILES)
                    .take(ROW_TILES)
                    .cloned()
                    .collect()
            } else {
                let shift = r * n / ROWS;
                entries
                    .iter()
                    .cycle()
                    .skip(shift)
                    .take(n)
                    .cloned()
                    .collect()
            };
            Row {
                title: titles[r],
                entries: slice,
                first: 0,
                col: 0,
            }
        })
        .filter(|r| !r.entries.is_empty())
        .collect()
}

/// Why a folder can't be shown, in words.
pub fn list_error_text(kind: ListErrorKind) -> &'static str {
    match kind {
        ListErrorKind::NoShares => "No network share is set up",
        ListErrorKind::NotFound => "This place isn't there",
        ListErrorKind::NotMounted => "The share couldn't be connected",
        ListErrorKind::Unreachable { .. } => "The server can't be reached",
        ListErrorKind::Permission { .. } => "Tern isn't allowed to read this place",
        ListErrorKind::NotADirectory => "This place isn't a folder",
        ListErrorKind::Other { .. } => "This place can't be read",
        ListErrorKind::TimedOut { .. } | ListErrorKind::StillWaiting => {
            "This place is taking too long to answer"
        }
        ListErrorKind::Busy { .. } | ListErrorKind::NoThread { .. } | ListErrorKind::Backlog => {
            "Tern is busy: try again in a moment"
        }
    }
}

/// What a key means to Home: the keys it uses, the rest as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    PlayPause,
    Play,
    Pause,
    Stop,
    Forward,
    Rewind,
    Other,
}

impl Cmd {
    fn of(key: Key) -> Cmd {
        match key {
            Key::Up => Cmd::Up,
            Key::Down => Cmd::Down,
            Key::Left => Cmd::Left,
            Key::Right => Cmd::Right,
            Key::Select => Cmd::Ok,
            Key::Back | Key::Exit => Cmd::Back,
            Key::PlayPause => Cmd::PlayPause,
            Key::Play => Cmd::Play,
            Key::Pause => Cmd::Pause,
            Key::Stop => Cmd::Stop,
            Key::FastForward => Cmd::Forward,
            Key::Rewind => Cmd::Rewind,
            Key::SkipForward
            | Key::SkipBackward
            | Key::Number(_)
            | Key::Red
            | Key::Green
            | Key::Yellow
            | Key::Blue
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::PageUp
            | Key::PageDown
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => Cmd::Other,
        }
    }

    /// Whether a held key's repeats act (moving and seeking), or only its press.
    fn repeats(self) -> bool {
        match self {
            Cmd::Up | Cmd::Down | Cmd::Left | Cmd::Right | Cmd::Forward | Cmd::Rewind => true,
            Cmd::Ok
            | Cmd::Back
            | Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Other => false,
        }
    }
}

impl Home {
    /// Tern boots into Home with the Movies tab open, the focus on its hero.
    pub fn new() -> Home {
        Home::with_settings(Snapshot {
            settings: Vec::new(),
            groups: Vec::new(),
            detection: Detection::Nothing,
            ui_mode: None,
            ui_mode_outcome: None,
        })
    }

    /// Home with the core's settings as they are at the start.
    pub fn with_settings(settings: Snapshot) -> Home {
        let empty = || Content {
            shelf: Shelf::Looking,
            rows: Vec::new(),
        };
        Home {
            tab: Tab::Movies,
            focus: Focus::Bar(Item::Movies),
            overlay: None,
            content: [empty(), empty()],
            places: Vec::new(),
            browser: None,
            playing: None,
            toast: None,
            frost_percent: crate::frost::DEFAULT_PERCENT,
            frost_fixed: false,
            settings: SettingsView::new(settings),
            going_down: None,
            last_content: [None; 2],
            next_session: 1,
        }
    }

    /// The library's shelves changed: rows made again, the focus kept where it still fits.
    pub fn set_shelves(&mut self, shelves: &[Shelf]) {
        for (k, shelf) in shelves.iter().enumerate().take(2) {
            let tab = if k == 0 { Tab::Movies } else { Tab::Tv };
            if self.content[k].shelf == *shelf {
                continue;
            }
            let rows = match shelf {
                Shelf::Ready(entries) => rows_of(tab, entries),
                Shelf::Looking | Shelf::Empty | Shelf::Failed(_) => Vec::new(),
            };
            self.content[k] = Content {
                shelf: shelf.clone(),
                rows,
            };
            self.last_content[k] = None;
        }
        // the first content to arrive takes the focus at the start
        if self.focus == Focus::Bar(Item::Movies) && self.overlay.is_none() && self.has_hero() {
            self.focus = Focus::Hero(HeroButton::Play);
        }
        if !self.focus_valid(self.focus) {
            self.focus = Focus::Bar(self.tab.item());
        }
    }

    /// The glass's frost, 0.0 to 1.0.
    pub fn frost(&self) -> f32 {
        f32::from(self.frost_percent.min(100)) / 100.0
    }

    /// The frost as the core keeps it (at the start, a change made elsewhere, the answer to
    /// a change asked): whether it changed what Home shows.
    pub fn take_frost(&mut self, f: crate::frost::Frost) -> bool {
        let p = f.percent.min(100);
        let changed = (p, f.fixed) != (self.frost_percent, self.frost_fixed);
        self.frost_percent = p;
        self.frost_fixed = f.fixed;
        changed
    }

    /// A frost change the core refused: why, in words.
    pub fn frost_refused(&mut self, fixed: bool, now: Duration) {
        let text = if fixed {
            "The glass frost is set by this box's configuration"
        } else {
            "The glass frost couldn't be changed"
        };
        self.toast(text, now);
    }

    /// The frost as Home draws it, for Settings' control.
    pub fn frost_now(&self) -> crate::frost::Frost {
        crate::frost::Frost {
            percent: self.frost_percent,
            fixed: self.frost_fixed,
        }
    }

    /// The core's settings now, and whether they answer one of Settings' changes.
    pub fn follow_settings(
        &mut self,
        settings: Snapshot,
        by: Option<tern_api::settings::SettingsId>,
    ) {
        let live = self.frost_now();
        self.settings.follow(settings, by, live);
    }

    /// A change of Settings' the core refused: why, in words, for a moment.
    pub fn setting_refused(&mut self, refusal: &Refusal, now: Duration) {
        self.toast(&crate::settings::refused(refusal), now);
    }

    /// The content of the tab shown, for a tab with rows.
    pub fn shown(&self) -> Option<&Content> {
        self.content.get(self.tab.shelf()?)
    }

    fn shown_mut(&mut self) -> Option<&mut Content> {
        let k = self.tab.shelf()?;
        self.content.get_mut(k)
    }

    /// The entry the hero shows: the first row's first.
    pub fn hero(&self) -> Option<&Entry> {
        self.shown()?.rows.first()?.entries.first()
    }

    fn has_hero(&self) -> bool {
        self.hero().is_some()
    }

    fn focus_valid(&self, f: Focus) -> bool {
        match f {
            Focus::Bar(_) => true,
            Focus::Hero(_) => self.has_hero(),
            Focus::Row { row, col } => self
                .shown()
                .and_then(|c| c.rows.get(row))
                .is_some_and(|r| col < r.entries.len()),
            Focus::Place(i) => self.tab == Tab::Explore && i < self.places.len(),
        }
    }

    /// The places the core offers, for the Explore tab.
    pub fn set_places(&mut self, roots: &[Root]) {
        self.places = roots.to_vec();
        if !self.focus_valid(self.focus) {
            self.focus = Focus::Bar(self.tab.item());
        }
    }

    /// Whether anything shows over the video now (the player's overlay or its bar).
    pub fn player_shows(&self, now: Duration) -> bool {
        self.playing.as_ref().is_some_and(|p| p.shows(now))
    }

    fn toast(&mut self, text: &str, now: Duration) {
        self.toast = Some(Toast {
            text: text.to_string(),
            until: now + TOAST_FOR,
        });
    }

    /// The time moved on: a message, the player's overlay or bar that ran out goes (whether
    /// anything did), and the player's progress is asked for when due.
    pub fn tick(&mut self, now: Duration) -> (bool, Vec<Action>) {
        let mut changed = false;
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            self.toast = None;
            changed = true;
        }
        let mut out = Vec::new();
        if let Some(p) = self.playing.as_mut() {
            let (moved, asks) = p.tick(now);
            changed |= moved;
            out.extend(asks.into_iter().map(Action::Playback));
        }
        (changed, out)
    }

    /// When something next runs out (a message, the player's overlay or bar, its next
    /// progress), for the loop's wait.
    pub fn next_deadline(&self, now: Duration) -> Option<Duration> {
        let toast = self.toast.as_ref().map(|t| t.until);
        let player = self.playing.as_ref().and_then(|p| p.next_deadline(now));
        match (toast, player) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Plays `entry` (a video at once; a folder's first video once it is listed).
    fn play(&mut self, entry: &Entry, now: Duration) -> Vec<Action> {
        let title = title_of(entry);
        match entry.kind {
            EntryKind::Video => self.open(entry.path.clone(), title, now),
            EntryKind::Folder => vec![Action::PlayFolder {
                dir: entry.path.clone(),
                title,
            }],
        }
    }

    /// Opens a file as a new session: the player's overlay shows it opening.
    pub fn open(&mut self, path: PathBuf, title: String, now: Duration) -> Vec<Action> {
        let session = SessionId(self.next_session);
        self.next_session += 1;
        self.overlay = None;
        self.playing = Some(Player::open(session, path.clone(), title, now));
        vec![Action::Playback(PlaybackRequest::Open { session, path })]
    }

    /// Opens the folder browser on `dir`, from `from` (the breadcrumb's first word).
    fn browse(&mut self, from: &str, dir: PathBuf, name: String) -> Vec<Action> {
        let (b, step) = Browser::open(from, dir, name);
        self.browser = Some(b);
        self.browser_step(step, Duration::ZERO)
    }

    /// What a browser's key asked, carried out.
    fn browser_step(&mut self, step: Step, now: Duration) -> Vec<Action> {
        match step {
            Step::Nothing => Vec::new(),
            Step::List(dir) => vec![Action::Browse(dir)],
            Step::Play(e) => self.open(e.path.clone(), title_of(&e), now),
            Step::Close => {
                self.browser = None;
                Vec::new()
            }
        }
    }

    /// A listing for the browser came: it fills its folder if that is still open.
    pub fn browser_listed(&mut self, dir: &std::path::Path, listing: Result<Listing, ListError>) {
        if let Some(b) = self.browser.as_mut() {
            b.listed(dir, listing);
        }
    }

    /// A folder's listing to play from came back with no video in it.
    pub fn no_video_in(&mut self, title: &str, now: Duration) {
        self.toast(&format!("No video directly in {title}"), now);
    }

    /// The core's answer to a power request: taken (the box goes down: said, and no key
    /// acts any more), or refused (why, for a moment).
    pub fn on_power(&mut self, e: PowerEvent, now: Duration) {
        let item = match e.request() {
            PowerRequest::Reboot => PowerItem::Reboot,
            PowerRequest::ShutDown => PowerItem::ShutDown,
        };
        match e {
            PowerEvent::Accepted { .. } => {
                self.going_down = Some(item);
                self.overlay = None;
                self.toast = None;
            }
            PowerEvent::Refused { refusal, .. } => {
                let what = match item {
                    PowerItem::ShutDown => "shut down",
                    PowerItem::Reboot | PowerItem::UpdateLibrary => "reboot",
                };
                let text = match refusal {
                    PowerRefusal::Backlog => "Tern is busy: try again in a moment".to_string(),
                    PowerRefusal::Busy => "A reboot or shutdown is already on its way".to_string(),
                    PowerRefusal::Unavailable { .. } => format!("Tern can't {what} this box"),
                    PowerRefusal::Failed { .. } => {
                        format!("The box didn't {what}: try again")
                    }
                };
                self.toast(&text, now);
            }
        }
    }

    /// A key pressed (or repeated: `repeat`); what to ask of the front.
    pub fn key(&mut self, key: Key, repeat: bool, now: Duration) -> Vec<Action> {
        if self.going_down.is_some() {
            return Vec::new();
        }
        if let Some(p) = self.playing.as_mut() {
            let out = p.key(key, repeat, now);
            return self.player_out(out, now);
        }
        if let Some(b) = self.browser.as_mut() {
            let step = b.key(key, repeat);
            return self.browser_step(step, now);
        }
        let cmd = Cmd::of(key);
        // keys that act once: never on a held key's repeats
        if repeat && !cmd.repeats() {
            return Vec::new();
        }
        match self.overlay {
            Some(Overlay::Power(item)) => return self.key_power(cmd, item, now),
            Some(Overlay::Settings) => return self.key_settings(cmd, now),
            None => {}
        }
        match self.focus {
            Focus::Bar(item) => self.key_bar(cmd, item, now),
            Focus::Hero(b) => self.key_hero(cmd, b, now),
            Focus::Row { row, col } => self.key_row(cmd, row, col, now),
            Focus::Place(i) => self.key_place(cmd, i),
        }
    }

    /// A place's word, on its tile and in the breadcrumb.
    pub fn place_word(kind: RootKind) -> &'static str {
        match kind {
            RootKind::Shares => "Network shares",
            RootKind::Videos => "Videos",
            RootKind::Usb => "USB drives",
        }
    }

    fn key_place(&mut self, cmd: Cmd, i: usize) -> Vec<Action> {
        match cmd {
            Cmd::Left => {
                if i > 0 {
                    self.focus = Focus::Place(i - 1);
                }
            }
            Cmd::Right => {
                if i + 1 < self.places.len() {
                    self.focus = Focus::Place(i + 1);
                }
            }
            Cmd::Up | Cmd::Back => self.focus_bar(),
            Cmd::Ok => {
                if let Some(r) = self.places.get(i) {
                    let word = Home::place_word(r.kind);
                    return self.browse("Explore", r.path.clone(), word.to_string());
                }
            }
            Cmd::Down
            | Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => {}
        }
        Vec::new()
    }

    fn key_settings(&mut self, cmd: Cmd, now: Duration) -> Vec<Action> {
        let nav = match cmd {
            Cmd::Up => Nav::Up,
            Cmd::Down => Nav::Down,
            Cmd::Left => Nav::Left,
            Cmd::Right => Nav::Right,
            Cmd::Ok => Nav::Ok,
            Cmd::Back => Nav::Back,
            Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => return Vec::new(),
        };
        let live = self.frost_now();
        let out = self.settings.key(nav, live);
        if out.leave {
            self.overlay = None;
            self.focus = Focus::Bar(Item::Settings);
        }
        if let Some(t) = &out.toast {
            self.toast(t, now);
        }
        match out.ask {
            Some(Ask::Frost(p)) => {
                // drawn at once; the core keeps it (`crate::front`)
                self.frost_percent = p;
                vec![Action::Frost(p)]
            }
            Some(ask) => vec![Action::Setting(ask)],
            None => Vec::new(),
        }
    }

    fn key_power(&mut self, cmd: Cmd, item: PowerItem, now: Duration) -> Vec<Action> {
        let enabled: Vec<PowerItem> = PowerItem::ALL.into_iter().filter(|i| i.enabled()).collect();
        let at = enabled.iter().position(|i| *i == item).unwrap_or(0);
        match cmd {
            Cmd::Up => match at.checked_sub(1).and_then(|i| enabled.get(i)) {
                Some(prev) => self.overlay = Some(Overlay::Power(*prev)),
                None => self.close_power(),
            },
            Cmd::Down => {
                if let Some(next) = enabled.get(at + 1) {
                    self.overlay = Some(Overlay::Power(*next));
                }
            }
            Cmd::Back | Cmd::Left | Cmd::Right => self.close_power(),
            Cmd::Ok => {
                self.close_power();
                return match item.request() {
                    Some(r) => vec![Action::Power(r)],
                    None => {
                        self.toast(&format!("{} isn't available yet", item.word()), now);
                        Vec::new()
                    }
                };
            }
            Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => {}
        }
        Vec::new()
    }

    fn close_power(&mut self) {
        self.overlay = None;
        self.focus = Focus::Bar(Item::Power);
    }

    fn key_bar(&mut self, cmd: Cmd, item: Item, now: Duration) -> Vec<Action> {
        let i = item.index();
        match cmd {
            Cmd::Left | Cmd::Right => {
                let next = if cmd == Cmd::Left {
                    i.checked_sub(1)
                } else {
                    Some(i + 1)
                };
                if let Some(next) = next.and_then(|n| Item::ALL.get(n).copied()) {
                    self.focus = Focus::Bar(next);
                    if let Some(tab) = next.tab() {
                        self.tab = tab;
                        // moved onto a tab whose share wasn't reached: asked again now
                        if let Some(k) = self.failed_shelf() {
                            return vec![Action::Retry(k)];
                        }
                    }
                }
            }
            Cmd::Down => self.enter_content(),
            Cmd::Ok => match item {
                Item::Power => {
                    self.overlay = PowerItem::ALL
                        .into_iter()
                        .find(|i| i.enabled())
                        .map(Overlay::Power);
                }
                Item::Settings => {
                    self.settings.open();
                    self.overlay = Some(Overlay::Settings);
                }
                Item::Search => self.toast("Search comes in a later version", now),
                Item::Movies | Item::Tv => {
                    // a share not reached yet: OK asks again now
                    if let Some(k) = self.failed_shelf() {
                        return vec![Action::Retry(k)];
                    }
                    self.toast("The full library comes in a later version", now)
                }
                Item::Explore => self.enter_content(),
            },
            Cmd::Back => {
                self.focus = Focus::Bar(Item::Movies);
                self.tab = Tab::Movies;
            }
            Cmd::Up
            | Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => {}
        }
        Vec::new()
    }

    /// The shelf of the tab shown, when its listing failed in a way that may pass.
    fn failed_shelf(&self) -> Option<usize> {
        let k = self.tab.shelf()?;
        match self.content.get(k)?.shelf {
            Shelf::Failed(kind) if retries(kind) => Some(k),
            Shelf::Failed(_) | Shelf::Looking | Shelf::Empty | Shelf::Ready(_) => None,
        }
    }

    /// Down from the bar: where the focus was in the tab's content, else its hero, else its
    /// first row.
    fn enter_content(&mut self) {
        if self.tab == Tab::Explore && !self.places.is_empty() {
            self.focus = Focus::Place(0);
            return;
        }
        let Some(k) = self.tab.shelf() else {
            return;
        };
        let remembered = self.last_content[k].filter(|f| self.focus_valid(*f));
        let first_row = self
            .shown()
            .and_then(|c| c.rows.first())
            .map(|r| Focus::Row { row: 0, col: r.col });
        let target = remembered
            .or_else(|| self.has_hero().then_some(Focus::Hero(HeroButton::Play)))
            .or(first_row);
        if let Some(f) = target {
            self.set_content_focus(f);
        }
    }

    fn set_content_focus(&mut self, f: Focus) {
        self.focus = f;
        if let Some(k) = self.tab.shelf() {
            self.last_content[k] = Some(f);
        }
        if let Focus::Row { row, col } = f
            && let Some(r) = self.shown_mut().and_then(|c| c.rows.get_mut(row))
        {
            r.col = col;
            if col < r.first {
                r.first = col;
            } else if col >= r.first + VISIBLE {
                r.first = col + 1 - VISIBLE;
            }
        }
    }

    fn focus_bar(&mut self) {
        self.focus = Focus::Bar(self.tab.item());
    }

    fn key_hero(&mut self, cmd: Cmd, b: HeroButton, now: Duration) -> Vec<Action> {
        match cmd {
            Cmd::Left => self.set_content_focus(Focus::Hero(HeroButton::Play)),
            Cmd::Right => self.set_content_focus(Focus::Hero(HeroButton::Details)),
            Cmd::Up | Cmd::Back => self.focus_bar(),
            Cmd::Down => {
                // the row's own focus, where it was left
                let col = self.shown().and_then(|c| c.rows.first()).map(|r| r.col);
                if let Some(col) = col {
                    self.set_content_focus(Focus::Row { row: 0, col });
                }
            }
            Cmd::Ok if b == HeroButton::Details => self.toast("Details come with the library", now),
            Cmd::Ok | Cmd::Play | Cmd::PlayPause => {
                if let Some(e) = self.hero().cloned() {
                    return self.play(&e, now);
                }
            }
            Cmd::Pause | Cmd::Stop | Cmd::Forward | Cmd::Rewind | Cmd::Other => {}
        }
        Vec::new()
    }

    fn key_row(&mut self, cmd: Cmd, row: usize, col: usize, now: Duration) -> Vec<Action> {
        let Some(rows) = self.shown().map(|c| c.rows.clone()) else {
            return Vec::new();
        };
        let Some(r) = rows.get(row) else {
            return Vec::new();
        };
        // the column on screen, kept from row to row
        let on_screen = col.saturating_sub(r.first);
        let into = |to: &Row| (to.first + on_screen).min(to.entries.len().saturating_sub(1));
        match cmd {
            Cmd::Left => {
                if col > 0 {
                    self.set_content_focus(Focus::Row { row, col: col - 1 });
                }
            }
            Cmd::Right => {
                if col + 1 < r.entries.len() {
                    self.set_content_focus(Focus::Row { row, col: col + 1 });
                }
            }
            Cmd::Up => match row
                .checked_sub(1)
                .and_then(|up| rows.get(up).map(|to| (up, to)))
            {
                Some((up, to)) => self.set_content_focus(Focus::Row {
                    row: up,
                    col: into(to),
                }),
                None if self.has_hero() => self.set_content_focus(Focus::Hero(HeroButton::Play)),
                None => self.focus_bar(),
            },
            Cmd::Down => {
                if let Some(to) = rows.get(row + 1) {
                    self.set_content_focus(Focus::Row {
                        row: row + 1,
                        col: into(to),
                    });
                }
            }
            Cmd::Back => self.focus_bar(),
            // OK opens a folder in the browser; Play plays its first video
            Cmd::Ok => match r.entries.get(col) {
                Some(e) if e.kind == EntryKind::Folder => {
                    let from = self.tab.item().word();
                    return self.browse(from, e.path.clone(), e.name.clone());
                }
                Some(e) => return self.play(e, now),
                None => {}
            },
            Cmd::Play | Cmd::PlayPause => {
                if let Some(e) = r.entries.get(col) {
                    return self.play(e, now);
                }
            }
            Cmd::Pause | Cmd::Stop | Cmd::Forward | Cmd::Rewind | Cmd::Other => {}
        }
        Vec::new()
    }

    /// What the player asked: its requests sent, its message shown; at its end Home is
    /// back where it was.
    fn player_out(&mut self, out: crate::player::Out, now: Duration) -> Vec<Action> {
        if let Some(t) = &out.toast {
            self.toast(t, now);
        }
        if out.ended {
            self.playing = None;
        }
        out.requests.into_iter().map(Action::Playback).collect()
    }

    /// A playback event of the core's; what to ask next. Only the session playing is
    /// followed: an old one's end (after a Stop, Home is back already) is its own business.
    pub fn on_playback(&mut self, e: PlaybackEvent, now: Duration) -> Vec<Action> {
        let Some(p) = self.playing.as_mut() else {
            return Vec::new();
        };
        if e.session() != p.session {
            return Vec::new();
        }
        let out = p.on_event(e, now);
        self.player_out(out, now)
    }
}

#[cfg(test)]
mod tests;
