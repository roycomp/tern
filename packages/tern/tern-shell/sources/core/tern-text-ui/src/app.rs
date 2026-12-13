// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The barebones UI's model and update: three screens, the file list, playback and the
//! settings (their model is [`crate::settings`]), and their focus. The core's events (keys,
//! the TV, listings, the display: `tern_api::CoreEvent`) and the player's status go in;
//! requests to the core (`tern_api::Request`: the player, listings) come out. The settings,
//! which the model holds until ADR-0011's step 6, give their commands to the host apart
//! ([`SettingsCommand`], [`App::take_settings`]). No pixels, no devices, no clock of its own
//! (the caller passes `now`), so all of it is tested without a buffer.
//!
//! Keys, remote first (docs/ui/design.md, "Playback", the keymap Tern had on `master`):
//! - File list: Up and Down move (Page and Channel keys by a page), OK or Right opens a folder
//!   or plays a file, Back or Left goes up a folder, up to the three places; below them,
//!   "Settings" opens the settings, whose Back at the top returns here.
//! - Playback with the overlay closed: OK pauses or resumes and opens the overlay, Back stops
//!   and returns to the list, Left and Right seek 10 s, Up goes to the next chapter and Down
//!   to the start of this one (or the one before, in its first 5 s), 60 s each way in a file
//!   without chapters; any other key opens the overlay.
//! - Playback with the overlay open: Left and Right move along its buttons (−60 s, −10 s,
//!   play/pause, +10 s, +60 s, stop), OK presses the focused one, Back closes it, Up and Down
//!   still move by chapters. It closes after 5 s without a key while playing; pausing opens it and
//!   it stays while paused (milestone 0 has no pause screen, which design.md shows after
//!   10 s), until Back closes it.
//! - Everywhere: the play keys act at once (play, pause, play/pause, stop; fast forward and
//!   rewind seek 10 s, skip forward and back 60 s).

use std::path::{Path, PathBuf};
use std::time::Duration;

use tern_api::browse::{
    BrowseEvent, BrowseRequest, Entry, EntryKind, ListError, ListId, Listing, Root,
};
use tern_api::display::DisplayEvent;
use tern_api::input::{InputEvent, Key, KeyState};
use tern_api::playback::{ChapterStep, PlaybackRequest};
use tern_api::tv::TvEvent;
use tern_api::{CoreEvent, Request};
use tern_core::mode::{ModeKey, UiModeOutcome};
use tern_core::prefs::catalogue::Catalogue;
use tern_core::prefs::{Detected, Prefs};
use tern_core::settings::Settings;
use tern_core::status::{PlayerState, PlayerStatus};

use crate::media;
use crate::settings::Nav;

/// The top list's last row, below the places.
pub const SETTINGS_LABEL: &str = "Settings";

/// Rows the file list shows at once (at 1080p, 56 px each).
pub const ROWS_VISIBLE: usize = 14;
pub const OVERLAY_TIMEOUT_PLAYING: Duration = Duration::from_secs(5);
pub const MESSAGE_TIMEOUT: Duration = Duration::from_secs(10);
pub const SEEK_SMALL: f64 = 10.0;
pub const SEEK_BIG: f64 = 60.0;
/// A held seek key seeks at most this often, so the player isn't flooded.
pub const SEEK_REPEAT_INTERVAL: Duration = Duration::from_millis(300);
/// The overlay shows the status as sampled this often (and at once after a key or a change of
/// state): its clock moves by seconds, and the frame counters, which change with every
/// video frame, don't cause a redraw per frame.
pub const STATUS_SAMPLE: Duration = Duration::from_secs(1);
/// While waiting for the player to take a file, the loop looks again this often.
pub const LIVE_REFRESH: Duration = Duration::from_millis(250);

/// The state shown for a file the player hasn't taken yet.
const OPENING: PlayerState = PlayerState::Opening;

/// What the settings ask of the host while the text UI holds them: until ADR-0011's step 6,
/// which gives the settings to the core (and these become requests, or the core's own doing).
/// Not part of the API: the host takes them with [`App::take_settings`], before the requests
/// that came with them, so a file's settings reach the player before its open.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsCommand {
    /// The settings for the next file (given to the player before its open).
    Configure(Box<Settings>),
    /// The settings store changed: write this text to it (the host's writer does).
    Save(String),
    /// The UI mode the settings ask for changed (none: the TV's preferred): the display
    /// takes it at once (the host hands it to the screen's thread).
    UiMode(Option<ModeKey>),
}

/// The words for a file stopped because the TV no longer takes its mode.
const MODE_GONE: &str = "the TV no longer takes its mode";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Files,
    Playback,
    Settings,
}

/// The overlay's buttons, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Back60,
    Back10,
    PlayPause,
    Forward10,
    Forward60,
    Stop,
}

pub const BUTTONS: [Button; 6] = [
    Button::Back60,
    Button::Back10,
    Button::PlayPause,
    Button::Forward10,
    Button::Forward60,
    Button::Stop,
];

/// Where a folder's listing stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loading {
    Pending,
    Ready,
    /// Why it can't be listed, as the core says it (the view words it: `media`).
    Failed(ListError),
}

/// One opened folder.
#[derive(Clone, Debug)]
pub struct Level {
    pub dir: PathBuf,
    /// The id its listing was asked under: an answer is taken by it, not by the folder.
    pub list_id: ListId,
    /// The place it is in (the root's label).
    pub place: String,
    pub entries: Vec<Entry>,
    /// The folder held more than the core's listing carries (`tern_api::browse::MAX_ENTRIES`).
    pub truncated: bool,
    pub loading: Loading,
    pub focus: usize,
    pub top: usize,
}

#[derive(Clone, Debug)]
pub struct App {
    pub(crate) screen: Screen,
    pub(crate) roots: Vec<Root>,
    pub(crate) root_focus: usize,
    /// Opened folders, the deepest last; empty at the three places.
    pub(crate) levels: Vec<Level>,
    pub(crate) overlay_open: bool,
    pub(crate) overlay_focus: usize,
    pub(crate) last_key: Duration,
    pub(crate) message: Option<(String, Duration)>,
    pub(crate) last_seek: Option<Duration>,
    /// The file being played (the overlay's title).
    pub(crate) playing: Option<PathBuf>,
    /// The player's count of opens before this file's, and whether the player has since been
    /// seen with this file (a higher count, this name): until then an old "ended" or
    /// "failed", even one in the same words, isn't this file's.
    opened_before: u64,
    seen_this_file: bool,
    /// The state last seen for this file: pausing opens the overlay.
    last_state: PlayerState,
    /// The status the overlay shows, and when it was taken.
    sampled: Option<(PlayerStatus, Duration)>,
    resample: bool,
    /// The settings and the settings screen's place.
    pub(crate) prefs: Prefs,
    pub(crate) settings: Nav,
    /// The settings the player was last given (it was made with the first).
    configured: Settings,
    /// The UI mode last asked of the display (at start, the settings' as loaded).
    ui_mode_given: Option<ModeKey>,
    /// The settings' commands not yet taken by the host ([`App::take_settings`]).
    settings_out: Vec<SettingsCommand>,
    /// The last listing id minted ([`ListId`]: a new one for each request).
    last_list: u64,
}

impl App {
    /// With the built-in settings and nothing detected (tests, the demo).
    pub fn new(roots: Vec<Root>) -> App {
        App::with_prefs(roots, Prefs::defaults())
    }

    /// With the settings as loaded; the player is made with `prefs.settings()`.
    pub fn with_prefs(roots: Vec<Root>, prefs: Prefs) -> App {
        App {
            screen: Screen::Files,
            roots,
            root_focus: 0,
            levels: Vec::new(),
            overlay_open: false,
            overlay_focus: 2,
            last_key: Duration::ZERO,
            message: None,
            last_seek: None,
            playing: None,
            opened_before: 0,
            seen_this_file: false,
            last_state: PlayerState::Idle,
            sampled: None,
            resample: false,
            configured: prefs.settings(),
            ui_mode_given: prefs.ui_mode(),
            prefs,
            settings: Nav::new(),
            settings_out: Vec::new(),
            last_list: 0,
        }
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    /// A TV was found (at each connection): the Auto groups follow it. A save when the
    /// store's cache of it changed.
    pub fn sink_detected(&mut self, d: Detected) -> Vec<SettingsCommand> {
        let mut commands = if self.prefs.sink_detected(d) {
            vec![SettingsCommand::Save(self.prefs.store_text())]
        } else {
            Vec::new()
        };
        commands.extend(self.ui_mode_changed());
        commands
    }

    /// The UI mode as the settings ask for it now, for the display at start.
    pub fn ui_mode(&self) -> Option<ModeKey> {
        self.ui_mode_given
    }

    /// The display's answer about the UI mode: the settings screen shows it.
    pub fn ui_mode_applied(&mut self, outcome: UiModeOutcome) {
        self.prefs.ui_mode_applied(outcome);
    }

    /// A [`SettingsCommand::UiMode`] when the settings' UI mode differs from the one last
    /// given.
    fn ui_mode_changed(&mut self) -> Option<SettingsCommand> {
        let now = self.prefs.ui_mode();
        (now != self.ui_mode_given).then(|| {
            self.ui_mode_given = now;
            SettingsCommand::UiMode(now)
        })
    }

    /// The TV went: the settings show the last detection as such.
    pub fn sink_lost(&mut self) {
        self.prefs.sink_lost();
    }

    /// The settings for a new player (it replaced the stand-in): the current ones.
    pub fn reconfigure(&mut self) -> Vec<SettingsCommand> {
        self.configured = self.prefs.settings();
        vec![SettingsCommand::Configure(Box::new(
            self.configured.clone(),
        ))]
    }

    /// The settings' commands since the last call, in order: the host carries them out before
    /// the requests that came with them (see [`SettingsCommand`]). Taken after every
    /// [`App::handle_event`], or a save is lost (in a debug build the next event says so).
    #[must_use]
    pub fn take_settings(&mut self) -> Vec<SettingsCommand> {
        std::mem::take(&mut self.settings_out)
    }

    /// The top list's rows: the places, then the settings.
    pub(crate) fn top_rows(&self) -> usize {
        self.roots.len() + 1
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    /// The focused overlay button.
    pub fn overlay_button(&self) -> Button {
        BUTTONS[self.overlay_focus.min(BUTTONS.len() - 1)]
    }

    /// Whether the overlay shows at `now`: opened by a key in the last 5 s, or by pausing
    /// (it stays while paused).
    pub fn overlay_visible(&self, status: &PlayerStatus, now: Duration) -> bool {
        self.screen == Screen::Playback
            && self.overlay_open
            && (*self.state_of(status) == PlayerState::Paused
                || now.saturating_sub(self.last_key) < OVERLAY_TIMEOUT_PLAYING)
    }

    /// Whether `status` is about the file this screen plays (and not the one before).
    fn is_this_file(&self, status: &PlayerStatus) -> bool {
        self.seen_this_file
            || (status.opened > self.opened_before
                && (status.name.is_empty() || status.name == self.playing_name()))
    }

    /// The state of this file: "opening" until the player has taken it.
    fn state_of<'a>(&self, status: &'a PlayerStatus) -> &'a PlayerState {
        if self.is_this_file(status) {
            &status.state
        } else {
            &OPENING
        }
    }

    /// An event from the core: keys drive the screens; the TV's Standby pauses playback at
    /// once (ADR-0007; the sleep that follows is the power side's); a listing fills its
    /// folder; a file whose mode the TV no longer takes stops. Returns what to ask of the
    /// core, in order.
    pub fn handle_event(
        &mut self,
        event: CoreEvent,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Request> {
        debug_assert!(
            self.settings_out.is_empty(),
            "the settings' commands of the last event weren't taken: {:?}",
            self.settings_out
        );
        match event {
            CoreEvent::Input(InputEvent::Key(k)) => self.handle_key(k.key, k.state, status, now),
            CoreEvent::Tv(TvEvent::Standby) => {
                if status.state == PlayerState::Playing {
                    vec![PlaybackRequest::Pause.into()]
                } else {
                    Vec::new()
                }
            }
            CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                self.listed(id, listing);
                Vec::new()
            }
            CoreEvent::Display(DisplayEvent::PlayingModeGone) => self.stop_playback(MODE_GONE, now),
            // the TV coming on or its source changing asks nothing of the screens
            CoreEvent::Tv(TvEvent::On | TvEvent::SourceSelected | TvEvent::SourceLost) => {
                Vec::new()
            }
            // the settings are the text UI's own until the core holds them (ADR-0011, step 6)
            CoreEvent::Settings(_) => Vec::new(),
        }
    }

    fn handle_key(
        &mut self,
        key: Key,
        state: KeyState,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Request> {
        if !state.is_down() {
            return Vec::new();
        }
        // any key dismisses a message
        self.message = None;
        match self.screen {
            Screen::Files => self.files_key(key, state, status, now),
            Screen::Playback => self.playback_key(key, state, status, now),
            Screen::Settings => self.settings_key(key),
        }
    }

    // --- the file list ---

    fn files_key(
        &mut self,
        key: Key,
        state: KeyState,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Request> {
        let pressed = state == KeyState::Pressed;
        match key {
            Key::Up => self.move_focus(-1),
            Key::Down => self.move_focus(1),
            Key::PageUp | Key::ChannelUp => self.move_focus(-(ROWS_VISIBLE as isize - 1)),
            Key::PageDown | Key::ChannelDown => self.move_focus(ROWS_VISIBLE as isize - 1),
            Key::Select | Key::Right if pressed => {
                return self.open_focused(key == Key::Select, status, now);
            }
            Key::Play | Key::PlayPause if pressed => return self.play_focused(status, now),
            Key::Back | Key::Left | Key::Exit if pressed => {
                self.levels.pop();
            }
            Key::Stop if pressed && !is_stopped(&status.state) => {
                return vec![PlaybackRequest::Stop.into()];
            }
            // the rest do nothing in the list, nor the keys above when held or released
            Key::Select
            | Key::Right
            | Key::Play
            | Key::PlayPause
            | Key::Back
            | Key::Left
            | Key::Exit
            | Key::Stop
            | Key::Pause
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
        Vec::new()
    }

    // --- the settings ---

    /// The settings page asks nothing of the core yet: its commands wait for the host.
    fn settings_key(&mut self, key: Key) -> Vec<Request> {
        let outcome = self
            .settings
            .key(key, &mut self.prefs, Catalogue::builtin());
        if outcome.leave {
            self.screen = Screen::Files;
            self.settings = Nav::new();
        }
        if outcome.save {
            let text = self.prefs.store_text();
            self.settings_out.push(SettingsCommand::Save(text));
        }
        if let Some(c) = self.ui_mode_changed() {
            self.settings_out.push(c);
        }
        Vec::new()
    }

    fn move_focus(&mut self, by: isize) {
        let (count, focus) = match self.levels.last() {
            Some(level) => (level.entries.len(), level.focus),
            None => (self.top_rows(), self.root_focus),
        };
        if count == 0 {
            return;
        }
        let new = (focus as isize + by).clamp(0, count as isize - 1) as usize;
        match self.levels.last_mut() {
            Some(level) => {
                level.focus = new;
                level.top = scroll_top(level.top, new, count);
            }
            None => self.root_focus = new,
        }
    }

    /// OK (or Right) on the focused row: a place or folder opens; OK on a video plays it.
    fn open_focused(
        &mut self,
        may_play: bool,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Request> {
        let Some(level) = self.levels.last() else {
            let Some(root) = self.roots.get(self.root_focus) else {
                if self.root_focus == self.roots.len() {
                    self.screen = Screen::Settings;
                    self.settings = Nav::new();
                }
                return Vec::new();
            };
            let (dir, place) = (root.path.clone(), media::place_label(root.kind).to_string());
            return self.push_level(dir, place);
        };
        let Some(entry) = level.entries.get(level.focus) else {
            return Vec::new();
        };
        // the entry's path, as the core gave it: its name's bytes kept
        let path = entry.path.clone();
        match entry.kind {
            EntryKind::Folder => {
                let place = level.place.clone();
                self.push_level(path, place)
            }
            EntryKind::Video if may_play => self.play(path, status, now),
            EntryKind::Video => Vec::new(),
        }
    }

    fn play_focused(&mut self, status: &PlayerStatus, now: Duration) -> Vec<Request> {
        let Some(level) = self.levels.last() else {
            return Vec::new();
        };
        let Some(entry) = level.entries.get(level.focus) else {
            return Vec::new();
        };
        match entry.kind {
            EntryKind::Video => {
                let path = entry.path.clone();
                self.play(path, status, now)
            }
            EntryKind::Folder => Vec::new(),
        }
    }

    fn push_level(&mut self, dir: PathBuf, place: String) -> Vec<Request> {
        self.last_list += 1;
        let id = ListId(self.last_list);
        self.levels.push(Level {
            dir: dir.clone(),
            list_id: id,
            place,
            entries: Vec::new(),
            truncated: false,
            loading: Loading::Pending,
            focus: 0,
            top: 0,
        });
        vec![BrowseRequest::List { id, dir }.into()]
    }

    /// An answer to the listing asked under `id`. One for a folder no longer open, or one
    /// after the folder's first answer (a timed-out listing's late result), is dropped: the
    /// folder already shows that answer.
    fn listed(&mut self, id: ListId, listing: Result<Listing, ListError>) {
        let Some(level) = self
            .levels
            .iter_mut()
            .find(|l| l.list_id == id && l.loading == Loading::Pending)
        else {
            return;
        };
        match listing {
            Ok(listing) => {
                (level.entries, level.truncated) = listing.into_parts();
                level.loading = Loading::Ready;
            }
            Err(reason) => {
                level.entries.clear();
                level.truncated = false;
                level.loading = Loading::Failed(reason);
            }
        }
        level.focus = level.focus.min(level.entries.len().saturating_sub(1));
        level.top = scroll_top(level.top, level.focus, level.entries.len());
    }

    /// The folder to list again (the lister was busy), if one is waiting.
    pub fn pending_listing(&self) -> Option<&Path> {
        self.levels
            .iter()
            .rev()
            .find(|l| l.loading == Loading::Pending)
            .map(|l| l.dir.as_path())
    }

    // --- playback ---

    fn play(&mut self, path: PathBuf, status: &PlayerStatus, now: Duration) -> Vec<Request> {
        self.screen = Screen::Playback;
        self.playing = Some(path.clone());
        self.opened_before = status.opened;
        self.seen_this_file = false;
        self.last_state = PlayerState::Opening;
        self.overlay_open = true;
        self.overlay_focus = 2;
        self.last_key = now;
        self.sampled = None;
        let settings = self.prefs.settings();
        if settings != self.configured {
            self.configured = settings.clone();
            self.settings_out
                .push(SettingsCommand::Configure(Box::new(settings)));
        }
        vec![
            PlaybackRequest::Open { path }.into(),
            PlaybackRequest::Play.into(),
        ]
    }

    fn playback_key(
        &mut self,
        key: Key,
        state: KeyState,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Request> {
        let pressed = state == KeyState::Pressed;
        // show what the key did at once
        self.resample = true;
        let visible = self.overlay_visible(status, now);
        let mut show = true;
        let commands = match key {
            Key::Play => vec![PlaybackRequest::Play.into()],
            Key::Pause => vec![PlaybackRequest::Pause.into()],
            Key::PlayPause => vec![toggle(self.state_of(status))],
            Key::Stop if pressed => return self.leave_playback(),
            Key::FastForward => self.seek(SEEK_SMALL, state, now),
            Key::Rewind => self.seek(-SEEK_SMALL, state, now),
            Key::SkipForward => self.seek(SEEK_BIG, state, now),
            Key::SkipBackward => self.seek(-SEEK_BIG, state, now),
            Key::Up => self.chapter(ChapterStep::Next, state, now),
            Key::Down => self.chapter(ChapterStep::Previous, state, now),
            Key::Left | Key::Right if visible => {
                let by: isize = if key == Key::Left { -1 } else { 1 };
                self.overlay_focus = (self.overlay_focus as isize + by)
                    .clamp(0, BUTTONS.len() as isize - 1)
                    as usize;
                Vec::new()
            }
            Key::Left => self.seek(-SEEK_SMALL, state, now),
            Key::Right => self.seek(SEEK_SMALL, state, now),
            Key::Select if pressed => {
                if visible {
                    match self.overlay_button() {
                        Button::Back60 => self.seek(-SEEK_BIG, state, now),
                        Button::Back10 => self.seek(-SEEK_SMALL, state, now),
                        Button::PlayPause => vec![toggle(self.state_of(status))],
                        Button::Forward10 => self.seek(SEEK_SMALL, state, now),
                        Button::Forward60 => self.seek(SEEK_BIG, state, now),
                        Button::Stop => return self.leave_playback(),
                    }
                } else {
                    self.overlay_focus = 2;
                    vec![toggle(self.state_of(status))]
                }
            }
            Key::Back | Key::Exit if pressed => {
                if visible {
                    self.overlay_open = false;
                    show = false;
                    Vec::new()
                } else {
                    return self.leave_playback();
                }
            }
            // the remote's subtitle key or yellow, its language key or green; the overlay
            // opens to show what was chosen
            Key::Subtitle | Key::Yellow if pressed => vec![PlaybackRequest::CycleSubtitles.into()],
            Key::Audio | Key::Green if pressed => vec![PlaybackRequest::CycleAudio.into()],
            Key::Info | Key::Menu if pressed && visible => {
                self.overlay_open = false;
                show = false;
                Vec::new()
            }
            // the rest do nothing here, nor the keys above when held or released (a held key
            // that does nothing leaves the overlay as it is)
            Key::Stop
            | Key::Select
            | Key::Back
            | Key::Exit
            | Key::Subtitle
            | Key::Yellow
            | Key::Audio
            | Key::Green
            | Key::Info
            | Key::Menu
            | Key::Number(_)
            | Key::Red
            | Key::Blue
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::PageUp
            | Key::PageDown
            | Key::Power => {
                if !pressed {
                    show = visible;
                }
                Vec::new()
            }
        };
        if show {
            self.overlay_open = true;
            self.last_key = now;
        }
        commands
    }

    fn seek(&mut self, seconds: f64, state: KeyState, now: Duration) -> Vec<Request> {
        if !self.seek_allowed(state, now) {
            return Vec::new();
        }
        let millis = (seconds * 1000.0).round() as i64;
        vec![PlaybackRequest::SeekBy { millis }.into()]
    }

    fn chapter(&mut self, step: ChapterStep, state: KeyState, now: Duration) -> Vec<Request> {
        if !self.seek_allowed(state, now) {
            return Vec::new();
        }
        vec![PlaybackRequest::Chapter(step).into()]
    }

    /// A held key seeks at most every [`SEEK_REPEAT_INTERVAL`].
    fn seek_allowed(&mut self, state: KeyState, now: Duration) -> bool {
        if state == KeyState::Repeated
            && self
                .last_seek
                .is_some_and(|t| now.saturating_sub(t) < SEEK_REPEAT_INTERVAL)
        {
            return false;
        }
        self.last_seek = Some(now);
        true
    }

    fn leave_playback(&mut self) -> Vec<Request> {
        self.screen = Screen::Files;
        self.overlay_open = false;
        vec![PlaybackRequest::Stop.into()]
    }

    /// Playback has to stop for a reason of the box's (the TV no longer takes the file's
    /// mode): back to the list at the same entry, saying `why` there. Nothing when no file
    /// plays.
    fn stop_playback(&mut self, why: &str, now: Duration) -> Vec<Request> {
        if self.screen != Screen::Playback {
            return Vec::new();
        }
        let name = self.playing_name();
        self.message = Some((format!("Stopped {name}: {why}"), now + MESSAGE_TIMEOUT));
        self.leave_playback()
    }

    /// The player's status and the time: the overlay and messages time out, and playback
    /// that ended or failed returns to the list.
    pub fn update(&mut self, status: &PlayerStatus, now: Duration) {
        if self
            .message
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.message = None;
        }
        if self.screen != Screen::Playback {
            self.sampled = None;
            return;
        }
        if !self.seen_this_file && self.is_this_file(status) {
            self.seen_this_file = true;
        }
        // until the player has the file, the overlay shows it opening (not the last file)
        let placeholder;
        let current = if self.seen_this_file {
            status
        } else {
            placeholder = PlayerStatus {
                state: PlayerState::Opening,
                name: self.playing_name(),
                ..PlayerStatus::default()
            };
            &placeholder
        };
        let stale = match &self.sampled {
            Some((shown, at)) => {
                self.resample
                    || shown.state != current.state
                    || now >= *at + STATUS_SAMPLE
                    || now < *at
            }
            None => true,
        };
        if stale {
            self.sampled = Some((current.clone(), now));
            self.resample = false;
        }
        if current.state != self.last_state {
            if current.state == PlayerState::Paused {
                // pausing (a key, the TV's standby) opens the overlay
                self.overlay_open = true;
            }
            self.last_state = current.state.clone();
        }
        if self.overlay_open && !self.overlay_visible(status, now) {
            self.overlay_open = false;
        }
        if !self.seen_this_file {
            return;
        }
        match &status.state {
            PlayerState::Failed(reason) => {
                let name = self.playing_name();
                self.message = Some((
                    format!("Could not play {name}: {reason}"),
                    now + MESSAGE_TIMEOUT,
                ));
                self.screen = Screen::Files;
                self.overlay_open = false;
            }
            PlayerState::Ended | PlayerState::Idle => {
                self.screen = Screen::Files;
                self.overlay_open = false;
            }
            PlayerState::Opening | PlayerState::Playing | PlayerState::Paused => {}
        }
    }

    /// The status as the overlay shows it: sampled once a second, after keys and on changes
    /// of state (see [`STATUS_SAMPLE`]).
    pub fn shown_status(&self) -> Option<&PlayerStatus> {
        self.sampled.as_ref().map(|(s, _)| s)
    }

    /// The file's name, for titles and messages.
    pub fn playing_name(&self) -> String {
        self.playing
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// When the caller should look again (call `update` and redraw if the view changed),
    /// though no input comes: an overlay or message timing out, the overlay's clock, a
    /// listing on its way.
    pub fn next_deadline(&self, status: &PlayerStatus, now: Duration) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        let mut consider = |t: Duration| next = Some(next.map_or(t, |n: Duration| n.min(t)));
        if let Some((_, until)) = &self.message {
            consider(*until);
        }
        if self.screen == Screen::Playback {
            let state = self.state_of(status);
            if self.overlay_visible(status, now) {
                if *state != PlayerState::Paused {
                    consider(self.last_key + OVERLAY_TIMEOUT_PLAYING);
                }
                if matches!(state, PlayerState::Playing | PlayerState::Opening) {
                    let at = self
                        .sampled
                        .as_ref()
                        .map_or(now, |(_, at)| *at + STATUS_SAMPLE);
                    consider(at.max(now));
                }
            }
            if !self.is_this_file(status) {
                // waiting for the player to take the file
                consider(now + LIVE_REFRESH);
            }
        }
        // a listing on its way wakes the loop itself (the core's lister)
        next
    }
}

fn toggle(state: &PlayerState) -> Request {
    if *state == PlayerState::Playing {
        PlaybackRequest::Pause.into()
    } else {
        PlaybackRequest::Play.into()
    }
}

fn is_stopped(state: &PlayerState) -> bool {
    matches!(
        state,
        PlayerState::Idle | PlayerState::Ended | PlayerState::Failed(_)
    )
}

/// The first visible row, moved only as far as needed to keep `focus` in view.
pub fn scroll_top(top: usize, focus: usize, count: usize) -> usize {
    let max_top = count.saturating_sub(ROWS_VISIBLE);
    let top = if focus < top {
        focus
    } else if focus >= top + ROWS_VISIBLE {
        focus + 1 - ROWS_VISIBLE
    } else {
        top
    };
    top.min(max_top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakePlayer, OPEN_TIME};
    use std::ffi::OsStr;
    use tern_api::browse::{ListErrorKind, Place};
    use tern_api::fake::FakeCore;
    use tern_core::status::PlayerControl;

    const DIR: EntryKind = EntryKind::Folder;
    const VIDEO: EntryKind = EntryKind::Video;

    fn key_event(key: Key, state: KeyState) -> CoreEvent {
        InputEvent::key(key, state).into()
    }

    /// The folders `requests` ask to list (their ids are the model's own: see
    /// `listings_are_matched_by_id`).
    fn lists(requests: &[Request]) -> Vec<PathBuf> {
        requests
            .iter()
            .filter_map(|r| match r {
                Request::Browse(BrowseRequest::List { dir, .. }) => Some(dir.clone()),
                Request::Playback(_) | Request::Settings(_) => None,
            })
            .collect()
    }

    fn open(path: &str) -> Request {
        PlaybackRequest::Open {
            path: PathBuf::from(path),
        }
        .into()
    }

    fn play() -> Request {
        PlaybackRequest::Play.into()
    }

    fn pause() -> Request {
        PlaybackRequest::Pause.into()
    }

    fn stop() -> Request {
        PlaybackRequest::Stop.into()
    }

    fn seek(millis: i64) -> Vec<Request> {
        vec![PlaybackRequest::SeekBy { millis }.into()]
    }

    fn chapter(step: ChapterStep) -> Vec<Request> {
        vec![PlaybackRequest::Chapter(step).into()]
    }

    /// A UI, the fake core and a fake player wired as the host wires them, with a clock.
    struct Rig {
        app: App,
        core: FakeCore,
        player: FakePlayer,
        now: Duration,
        /// The settings' commands the model gave, in order (a file's settings also went to
        /// the player).
        settings: Vec<SettingsCommand>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                app: App::new(FakeCore::roots()),
                core: FakeCore::new(),
                player: FakePlayer::new(),
                now: Duration::from_secs(100),
                settings: Vec::new(),
            }
        }

        /// An event to the model; as the host does, its settings' commands are carried out
        /// first, then its requests.
        fn event(&mut self, event: CoreEvent) -> Vec<Request> {
            let status = self.player.status();
            let requests = self.app.handle_event(event, &status, self.now);
            for c in self.app.take_settings() {
                if let SettingsCommand::Configure(s) = &c {
                    self.player.configure(s);
                }
                self.settings.push(c);
            }
            for r in &requests {
                self.player.request(r);
                self.core.send(r.clone());
            }
            self.app.update(&self.player.status(), self.now);
            requests
        }

        fn key(&mut self, key: Key) -> Vec<Request> {
            self.event(key_event(key, KeyState::Pressed))
        }

        fn held(&mut self, key: Key) -> Vec<Request> {
            self.event(key_event(key, KeyState::Repeated))
        }

        fn wait(&mut self, dt: Duration) {
            self.now += dt;
            self.player.advance(dt);
            self.app.update(&self.player.status(), self.now);
        }

        /// The core answers the folder asked for last with these entries.
        fn answer<N: AsRef<OsStr>>(&mut self, entries: &[(N, EntryKind)]) {
            let answers = self.core.answer(entries);
            assert!(!answers.is_empty(), "a listing was asked for");
            for listed in answers {
                self.listed(listed);
            }
        }

        /// The core answers the folder asked for last with a failure.
        fn fail(&mut self, error: ListError) {
            let answers = self.core.fail(error);
            assert!(!answers.is_empty(), "a listing was asked for");
            for listed in answers {
                self.listed(listed);
            }
        }

        fn listed(&mut self, listed: CoreEvent) {
            let status = self.player.status();
            let asked = self.app.handle_event(listed, &status, self.now);
            assert!(asked.is_empty(), "a listing asks nothing: {asked:?}");
        }

        fn take_settings(&mut self) -> Vec<SettingsCommand> {
            std::mem::take(&mut self.settings)
        }

        fn status(&self) -> PlayerStatus {
            self.player.status()
        }

        fn overlay(&self) -> bool {
            self.app.overlay_visible(&self.status(), self.now)
        }

        fn focus(&self) -> usize {
            self.app
                .levels
                .last()
                .map_or(self.app.root_focus, |l| l.focus)
        }
    }

    /// Videos → Films → a film: three Backs from playback lead home.
    fn into_a_film(rig: &mut Rig) {
        rig.key(Key::Down); // Videos
        assert_eq!(
            lists(&rig.key(Key::Select)),
            ["/storage/videos"].map(PathBuf::from)
        );
        rig.answer(&[("Films", DIR), ("clip.mkv", VIDEO)]);
        rig.key(Key::Select);
        rig.answer(&[("Film 2160p HDR.mkv", VIDEO)]);
        let requests = rig.key(Key::Select);
        assert_eq!(
            requests,
            vec![open("/storage/videos/Films/Film 2160p HDR.mkv"), play()]
        );
    }

    #[test]
    fn every_screen_is_reached_and_left_by_back() {
        let mut rig = Rig::new();
        assert_eq!(rig.app.screen(), Screen::Files);
        into_a_film(&mut rig);
        assert_eq!(rig.app.screen(), Screen::Playback);
        assert!(rig.overlay(), "the overlay shows as playback starts");
        rig.wait(OPEN_TIME);
        assert_eq!(rig.status().state, PlayerState::Playing);
        // Back closes the overlay, Back again stops
        assert!(rig.key(Key::Back).is_empty());
        assert!(!rig.overlay());
        assert_eq!(rig.key(Key::Back), vec![stop()]);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.status().state, PlayerState::Idle);
        // the list is where it was; Back climbs to the three places
        assert_eq!(rig.app.levels.len(), 2);
        rig.key(Key::Back);
        rig.key(Key::Back);
        assert!(rig.app.levels.is_empty());
        assert_eq!(rig.focus(), 1, "Videos still focused");
        // Back at the top stays there
        assert!(rig.key(Key::Back).is_empty());
        assert_eq!(rig.app.screen(), Screen::Files);
    }

    #[test]
    fn settings_open_from_the_top_list_and_back_returns_there() {
        let mut rig = Rig::new();
        for _ in 0..3 {
            rig.key(Key::Down);
        }
        assert_eq!(rig.key(Key::Select), Vec::new());
        assert_eq!(rig.app.screen(), Screen::Settings);
        // into System › Audio, the Auto switch off: a save, and the next file gets them
        rig.key(Key::Down);
        rig.key(Key::Down);
        rig.key(Key::Down);
        rig.key(Key::Down); // System, the fifth section
        rig.key(Key::Select);
        rig.key(Key::Down); // Audio
        rig.key(Key::Select);
        assert!(rig.take_settings().is_empty());
        // the settings ask nothing of the core: their commands go to the host apart
        assert!(rig.key(Key::Select).is_empty()); // Auto off
        let saved = rig.take_settings();
        assert!(
            matches!(saved.as_slice(), [SettingsCommand::Save(t)] if t.contains("audio.auto=off"))
        );
        rig.key(Key::Down); // Passthrough
        assert!(rig.key(Key::Select).is_empty()); // off
        let saved = rig.take_settings();
        assert!(
            matches!(saved.as_slice(), [SettingsCommand::Save(t)] if t.contains("audio.passthrough=off"))
        );
        rig.key(Key::Back);
        rig.key(Key::Back);
        assert_eq!(rig.app.screen(), Screen::Settings);
        rig.key(Key::Back);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.focus(), 3, "on Settings again");
        // a file: the new settings go to the player before it opens
        rig.key(Key::Up);
        rig.key(Key::Up);
        rig.key(Key::Select);
        rig.answer(&[("clip.mkv", VIDEO)]);
        let requests = rig.key(Key::Select);
        let settings = rig.take_settings();
        assert!(
            matches!(settings.as_slice(), [SettingsCommand::Configure(s)] if s.passthrough.is_empty()),
            "{settings:?}"
        );
        assert_eq!(requests, vec![open("/storage/videos/clip.mkv"), play()]);
        assert!(
            rig.player
                .configured()
                .is_some_and(|s| s.passthrough.is_empty())
        );
        // the same settings for the next file: not given again
        rig.key(Key::Stop);
        assert_eq!(rig.app.screen(), Screen::Files);
        let again = rig.key(Key::Select);
        assert!(
            matches!(
                again.as_slice(),
                [
                    Request::Playback(PlaybackRequest::Open { .. }),
                    Request::Playback(PlaybackRequest::Play)
                ]
            ),
            "{again:?}"
        );
        assert!(rig.take_settings().is_empty());
    }

    /// The UI mode goes to the display when the settings' choice changes, and only then.
    #[test]
    fn the_ui_mode_is_given_when_the_choice_changes() {
        use tern_core::mode::{ModeKey, UiModeOutcome};
        let mut rig = Rig::new();
        assert_eq!(rig.app.ui_mode(), None);
        assert!(
            rig.app
                .sink_detected(crate::samples::sample_tv())
                .iter()
                .all(|c| !matches!(c, SettingsCommand::UiMode(_))),
            "Auto: no wish"
        );
        for _ in 0..3 {
            rig.key(Key::Down);
        }
        rig.key(Key::Select); // Settings
        for _ in 0..4 {
            rig.key(Key::Down); // System
        }
        rig.key(Key::Select);
        rig.key(Key::Select); // Display
        let uhd = ModeKey::parse("3840x2160@60").expect("a key");
        rig.key(Key::Select); // the Video group's Auto off
        let off = rig.take_settings();
        assert!(
            matches!(off.as_slice(), [SettingsCommand::Save(_), SettingsCommand::UiMode(Some(k))] if *k == uhd),
            "{off:?}"
        );
        rig.key(Key::Down); // Resolution
        let hd = ModeKey::parse("1920x1080@60").expect("a key");
        rig.key(Key::Right);
        let step = rig.take_settings();
        assert!(
            matches!(step.as_slice(), [SettingsCommand::Save(_), SettingsCommand::UiMode(Some(k))] if *k == hd),
            "{step:?}"
        );
        // the display's refusal changes nothing to give
        rig.app.ui_mode_applied(UiModeOutcome::Refused {
            wanted: hd,
            kept: Some(uhd),
        });
        assert!(rig.key(Key::Down).is_empty());
        assert!(rig.take_settings().is_empty());
        // the same TV again: nothing new
        assert!(
            rig.app
                .sink_detected(crate::samples::sample_tv())
                .iter()
                .all(|c| !matches!(c, SettingsCommand::UiMode(_)))
        );
        assert_eq!(rig.app.ui_mode(), Some(hd));
    }

    #[test]
    fn moving_and_scrolling_a_long_list() {
        let mut rig = Rig::new();
        rig.key(Key::Up);
        assert_eq!(rig.focus(), 0, "stops at the top");
        for _ in 0..4 {
            rig.key(Key::Down);
        }
        assert_eq!(
            rig.focus(),
            3,
            "stops at the bottom (three places, then Settings)"
        );
        rig.key(Key::Up);
        rig.key(Key::Select);
        let many: Vec<String> = (1..=40).map(|i| format!("Episode {i}.mkv")).collect();
        let many: Vec<(&str, EntryKind)> = many.iter().map(|n| (n.as_str(), VIDEO)).collect();
        rig.answer(&many);
        for _ in 0..20 {
            rig.held(Key::Down);
        }
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(level.focus, 20);
        assert_eq!(level.top, 20 + 1 - ROWS_VISIBLE);
        rig.key(Key::PageDown);
        rig.key(Key::PageDown);
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(level.focus, 39, "the last one");
        assert_eq!(level.top, 40 - ROWS_VISIBLE);
        rig.key(Key::ChannelUp);
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(level.focus, 39 - (ROWS_VISIBLE - 1));
        assert_eq!(level.top, level.focus, "scrolled up to it");
    }

    #[test]
    fn listings_arrive_late_fail_or_are_stale() {
        let mut rig = Rig::new();
        rig.key(Key::Select);
        assert_eq!(
            rig.app.pending_listing(),
            Some(Path::new("/storage/network"))
        );
        assert_eq!(
            rig.app.next_deadline(&rig.status(), rig.now),
            None,
            "the lister wakes the loop: no polling"
        );
        // Back before the answer: the answer is dropped
        rig.key(Key::Back);
        rig.answer(&[("x.mkv", VIDEO)]);
        assert!(rig.app.levels.is_empty());
        // a folder that can't be read
        rig.key(Key::Select);
        let denied = ListError {
            place: Place::Shares,
            kind: ListErrorKind::Permission { errno: 13 },
        };
        rig.fail(denied);
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(level.loading, Loading::Failed(denied));
        // OK on nothing does nothing; Back still leaves
        assert!(rig.key(Key::Select).is_empty());
        rig.key(Key::Back);
        assert!(rig.app.levels.is_empty());
    }

    /// Answers are taken by the id the folder was asked under, by the core's contract
    /// (`tern_api::browse`): shared by a folder asked again, a late result after a timeout.
    #[test]
    fn listings_are_matched_by_id() {
        let mut rig = Rig::new();
        rig.key(Key::Down); // Videos
        let first = rig.key(Key::Select);
        // left and entered again before the answer: a new id, the folder listed once
        rig.key(Key::Back);
        let again = rig.key(Key::Select);
        let ids: Vec<ListId> = [&first, &again]
            .iter()
            .filter_map(|r| match r.as_slice() {
                [Request::Browse(BrowseRequest::List { id, .. })] => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1], "a new id each time");
        assert_eq!(rig.core.waiting().len(), 1);
        assert_eq!(rig.app.levels.last().map(|l| l.list_id), Some(ids[1]));
        // the one answer goes to both ids: the open folder takes its own
        rig.answer(&[("clip.mkv", VIDEO)]);
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(
            (level.loading.clone(), level.entries.len()),
            (Loading::Ready, 1)
        );
        // a folder past the deadline shows it; its late result is not taken
        rig.key(Key::Back);
        rig.key(Key::Select);
        let after = Duration::from_secs(10);
        for e in rig.core.time_out(after) {
            rig.listed(e);
        }
        let timed_out = Loading::Failed(ListError {
            place: Place::Local,
            kind: ListErrorKind::TimedOut { after },
        });
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(level.loading, timed_out);
        rig.answer(&[("late.mkv", VIDEO)]);
        let level = rig.app.levels.last().expect("a level");
        assert_eq!((level.loading.clone(), level.entries.len()), (timed_out, 0));
        // an answer under an id no level has is dropped
        rig.key(Key::Back);
        rig.listed(
            BrowseEvent::Listed {
                id: ListId(999),
                dir: PathBuf::from("/storage/videos"),
                listing: Ok(Listing::default()),
            }
            .into(),
        );
        assert!(rig.app.levels.is_empty());
    }

    #[test]
    fn right_opens_folders_but_only_ok_and_play_start_files() {
        let mut rig = Rig::new();
        rig.key(Key::Right);
        rig.answer(&[("Show", DIR), ("a.mkv", VIDEO)]);
        rig.key(Key::Down);
        assert!(
            rig.key(Key::Right).is_empty(),
            "Right on a file does nothing"
        );
        assert_eq!(rig.app.screen(), Screen::Files);
        rig.key(Key::Left);
        assert!(rig.app.levels.is_empty(), "Left goes up like Back");
        rig.key(Key::Select);
        rig.answer(&[("Show", DIR), ("a.mkv", VIDEO)]);
        rig.key(Key::Down);
        let c = rig.key(Key::Play);
        assert_eq!(c, vec![open("/storage/network/a.mkv"), play()]);
    }

    /// A file or folder is opened by the path the core gave its entry, whose bytes may not be
    /// the shown name's (a name that isn't UTF-8).
    #[test]
    fn an_entry_is_opened_by_its_path_not_its_name() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut rig = Rig::new();
        rig.key(Key::Down); // Videos
        rig.key(Key::Select);
        let folder = std::ffi::OsString::from_vec(b"S\xe9ries".to_vec());
        let film = std::ffi::OsString::from_vec(b"caf\xe9.mkv".to_vec());
        rig.answer(&[(folder, DIR), (film, VIDEO)]);
        rig.key(Key::Down);
        let Some(Request::Playback(PlaybackRequest::Open { path })) =
            rig.key(Key::Select).first().cloned()
        else {
            panic!("the film opens")
        };
        assert_eq!(path.as_os_str().as_bytes(), b"/storage/videos/caf\xe9.mkv");
        rig.key(Key::Stop);
        rig.key(Key::Up);
        let asked = rig.key(Key::Select);
        let [Request::Browse(BrowseRequest::List { dir: listed, .. })] = asked.as_slice() else {
            panic!("the folder lists: {asked:?}")
        };
        assert_eq!(
            listed.as_os_str(),
            OsStr::from_bytes(b"/storage/videos/S\xe9ries")
        );
    }

    #[test]
    fn overlay_closed_keys() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(120));
        assert!(!rig.overlay(), "closed after 5 s while playing");
        // OK pauses and shows the overlay with play/pause focused
        assert_eq!(rig.key(Key::Select), vec![pause()]);
        assert!(rig.overlay());
        assert_eq!(rig.app.overlay_button(), Button::PlayPause);
        rig.wait(Duration::from_secs(60));
        assert!(rig.overlay(), "paused: it stays");
        assert_eq!(rig.key(Key::Select), vec![play()]);
        rig.wait(Duration::from_secs(5));
        assert!(!rig.overlay());
        // Left and Right seek 10 s, Up and Down move by chapters
        assert_eq!(rig.key(Key::Right), seek(10_000));
        rig.wait(Duration::from_secs(6));
        assert_eq!(rig.key(Key::Left), seek(-10_000));
        assert_eq!(rig.key(Key::Up), chapter(ChapterStep::Next));
        assert_eq!(rig.key(Key::Down), chapter(ChapterStep::Previous));
        // the subtitle and audio keys (or yellow and green) step the tracks
        let subtitles: Vec<Request> = vec![PlaybackRequest::CycleSubtitles.into()];
        let audio: Vec<Request> = vec![PlaybackRequest::CycleAudio.into()];
        assert_eq!(rig.key(Key::Subtitle), subtitles);
        assert_eq!(rig.key(Key::Yellow), subtitles);
        assert_eq!(rig.key(Key::Audio), audio);
        assert_eq!(rig.key(Key::Green), audio);
        // with the overlay open too, and held keys go at most every 300 ms
        assert!(rig.overlay());
        let mut steps = 0;
        for _ in 0..10 {
            rig.now += Duration::from_millis(100);
            steps += rig.held(Key::Up).len();
        }
        assert_eq!(steps, 3);
    }

    #[test]
    fn overlay_buttons() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.key(Key::Left);
        assert_eq!(rig.app.overlay_button(), Button::Back10);
        assert_eq!(rig.key(Key::Select), seek(-10_000));
        rig.key(Key::Left);
        rig.key(Key::Left);
        assert_eq!(
            rig.app.overlay_button(),
            Button::Back60,
            "stops at the first"
        );
        assert_eq!(rig.key(Key::Select), seek(-60_000));
        for _ in 0..3 {
            rig.key(Key::Right);
        }
        assert_eq!(rig.app.overlay_button(), Button::Forward10);
        assert_eq!(rig.key(Key::Select), seek(10_000));
        rig.key(Key::Right);
        assert_eq!(rig.key(Key::Select), seek(60_000));
        rig.key(Key::Right);
        rig.key(Key::Right);
        assert_eq!(rig.app.overlay_button(), Button::Stop, "stops at the last");
        assert_eq!(rig.key(Key::Select), vec![stop()]);
        assert_eq!(rig.app.screen(), Screen::Files);
    }

    #[test]
    fn play_keys_act_at_once() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(30));
        assert_eq!(rig.key(Key::Pause), vec![pause()]);
        assert_eq!(rig.key(Key::Play), vec![play()]);
        assert_eq!(rig.key(Key::PlayPause), vec![pause()]);
        assert_eq!(rig.key(Key::PlayPause), vec![play()]);
        assert_eq!(rig.key(Key::FastForward), seek(10_000));
        assert_eq!(rig.key(Key::SkipBackward), seek(-60_000));
        assert_eq!(rig.key(Key::Stop), vec![stop()]);
        assert_eq!(rig.app.screen(), Screen::Files);
    }

    #[test]
    fn held_seek_keys_are_rate_limited() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(10));
        assert_eq!(rig.key(Key::FastForward).len(), 1);
        let mut seeks = 0;
        for _ in 0..10 {
            rig.now += Duration::from_millis(100);
            seeks += rig.held(Key::FastForward).len();
        }
        // a second of repeats at 100 ms: one seek per 300 ms
        assert_eq!(seeks, 3);
        // releases do nothing
        assert!(
            rig.event(key_event(Key::FastForward, KeyState::Released))
                .is_empty()
        );
    }

    #[test]
    fn playback_ends_or_fails_back_to_the_list() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(crate::fake::DEFAULT_DURATION);
        assert_eq!(rig.status().state, PlayerState::Ended);
        assert_eq!(rig.app.screen(), Screen::Files);
        // a file that fails: back to the list with a message, any key dismisses it
        rig.key(Key::Back);
        rig.key(Key::Select); // Films again
        rig.answer(&[("fail.mkv", VIDEO)]);
        rig.key(Key::Select);
        assert_eq!(rig.app.screen(), Screen::Playback);
        rig.wait(OPEN_TIME);
        assert_eq!(rig.app.screen(), Screen::Files);
        let message = rig.app.message.as_ref().map(|(m, _)| m.clone());
        assert_eq!(
            message.as_deref(),
            Some("Could not play fail.mkv: no decoder for this stream")
        );
        rig.key(Key::Down);
        assert!(rig.app.message.is_none());
        // the same file again fails in the same words: the message shows again
        rig.key(Key::Up);
        rig.key(Key::Select);
        assert_eq!(rig.app.screen(), Screen::Playback);
        rig.wait(OPEN_TIME);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert!(rig.app.message.is_some(), "failed again, said again");
    }

    /// The display can't keep the file's mode (a new TV): the file stops, the list says why,
    /// and the same news on the list asks nothing.
    #[test]
    fn a_mode_the_tv_no_longer_takes_stops_the_file() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        let gone: CoreEvent = DisplayEvent::PlayingModeGone.into();
        assert_eq!(rig.event(gone.clone()), vec![stop()]);
        assert_eq!(rig.app.screen(), Screen::Files);
        let message = rig.app.message.as_ref().map(|(m, _)| m.clone());
        assert_eq!(
            message.as_deref(),
            Some("Stopped Film 2160p HDR.mkv: the TV no longer takes its mode")
        );
        assert!(rig.event(gone).is_empty(), "nothing plays");
    }

    #[test]
    fn an_old_end_is_not_taken_for_the_new_file() {
        let mut app = App::new(FakeCore::roots());
        let dir = PathBuf::from("/storage/videos");
        app.levels.push(Level {
            entries: vec![Entry::new(&dir, OsStr::new("a.mkv"), VIDEO)],
            dir,
            list_id: ListId(1),
            place: "Videos".into(),
            truncated: false,
            loading: Loading::Ready,
            focus: 0,
            top: 0,
        });
        // the last file, a.mkv too, ended
        let ended = PlayerStatus {
            state: PlayerState::Ended,
            name: "a.mkv".into(),
            opened: 4,
            ..Default::default()
        };
        let now = Duration::from_secs(1);
        app.handle_event(key_event(Key::Select, KeyState::Pressed), &ended, now);
        // a player that hasn't taken the file yet still says Ended
        app.update(&ended, now);
        assert_eq!(app.screen(), Screen::Playback);
        assert!(app.next_deadline(&ended, now).is_some(), "keeps looking");
        let shown = app.shown_status().expect("the overlay's status");
        assert_eq!(shown.state, PlayerState::Opening, "not the old end");
        assert_eq!(shown.name, "a.mkv");
        // it took the file and ended at once (the loop missed the opening)
        let ended_now = PlayerStatus {
            opened: 5,
            ..ended.clone()
        };
        app.update(&ended_now, now);
        assert_eq!(app.screen(), Screen::Files, "now the end is this file's");
    }

    #[test]
    fn the_tv_going_to_standby_pauses() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(30));
        assert!(!rig.overlay(), "closed while playing");
        assert_eq!(rig.event(TvEvent::Standby.into()), vec![pause()]);
        assert_eq!(rig.status().state, PlayerState::Paused);
        assert!(rig.overlay(), "pausing opens the overlay");
        rig.wait(Duration::from_secs(600));
        assert!(rig.overlay(), "and it stays while paused");
        assert!(
            rig.event(TvEvent::Standby.into()).is_empty(),
            "already paused"
        );
        assert!(rig.event(TvEvent::On.into()).is_empty());
        assert!(rig.event(TvEvent::SourceLost.into()).is_empty());
    }

    #[test]
    fn deadlines() {
        let mut rig = Rig::new();
        assert_eq!(
            rig.app.next_deadline(&rig.status(), rig.now),
            None,
            "a still list needs nothing"
        );
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        let d = rig
            .app
            .next_deadline(&rig.status(), rig.now)
            .expect("a running clock");
        assert_eq!(d, rig.now + STATUS_SAMPLE);
        rig.key(Key::Select); // pause
        assert_eq!(
            rig.app.next_deadline(&rig.status(), rig.now),
            None,
            "paused: the overlay stays and nothing moves"
        );
        rig.key(Key::Back);
        assert!(!rig.overlay(), "Back closes it while paused");
        assert_eq!(rig.app.next_deadline(&rig.status(), rig.now), None);
        rig.key(Key::Select); // play
        assert_eq!(
            rig.app.next_deadline(&rig.status(), rig.now),
            Some(rig.now + STATUS_SAMPLE)
        );
        rig.wait(OVERLAY_TIMEOUT_PLAYING);
        assert!(!rig.overlay());
    }

    #[test]
    fn scroll_top_keeps_focus_in_view() {
        assert_eq!(scroll_top(0, 0, 3), 0);
        assert_eq!(scroll_top(0, ROWS_VISIBLE, 40), 1);
        assert_eq!(scroll_top(10, 5, 40), 5);
        assert_eq!(scroll_top(30, 39, 40), 40 - ROWS_VISIBLE);
        assert_eq!(scroll_top(30, 2, 3), 0, "a list that shrank");
    }
}
