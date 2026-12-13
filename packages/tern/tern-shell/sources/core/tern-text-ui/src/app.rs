// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The barebones UI's model and update: three screens, the file list, playback and the
//! settings (their model is [`crate::settings`]), and their focus. Keys and the player's status go in; commands (for the player, and directory
//! listings) come out. No pixels, no devices, no clock of its own (the caller passes `now`),
//! so all of it is tested without a buffer.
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

use tern_core::browse::{Entry, ListError, Listing, Root};
use tern_core::chapters::ChapterStep;
use tern_core::event::Event;
use tern_core::key::{Key, KeyState};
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

/// What the UI asks of the player and the lister.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open(PathBuf),
    Play,
    Pause,
    Seek {
        seconds: f64,
        relative: bool,
    },
    /// To the next chapter, or the current or previous one (the player seeks 60 s in a file
    /// without chapters).
    Chapter(ChapterStep),
    /// The next subtitle choice: off, forced only, each track.
    CycleSubtitles,
    /// The next audio track.
    CycleAudio,
    Stop,
    /// List this directory and hand the result to [`App::listed`].
    List(PathBuf),
    /// The settings for the next file (given to the player before its `Open`).
    Configure(Box<Settings>),
    /// The settings store changed: write this text to it (the caller's writer does).
    SaveSettings(String),
    /// The UI mode the settings ask for changed (none: the TV's preferred): the display
    /// takes it at once (the caller hands it to the screen's thread).
    UiMode(Option<ModeKey>),
}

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
    /// The place it is in (the root's label).
    pub place: String,
    pub entries: Vec<Entry>,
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
        }
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    /// A TV was found (at each connection): the Auto groups follow it. A save when the
    /// store's cache of it changed.
    pub fn sink_detected(&mut self, d: Detected) -> Vec<Command> {
        let mut commands = if self.prefs.sink_detected(d) {
            vec![Command::SaveSettings(self.prefs.store_text())]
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

    /// A [`Command::UiMode`] when the settings' UI mode differs from the one last given.
    fn ui_mode_changed(&mut self) -> Option<Command> {
        let now = self.prefs.ui_mode();
        (now != self.ui_mode_given).then(|| {
            self.ui_mode_given = now;
            Command::UiMode(now)
        })
    }

    /// The TV went: the settings show the last detection as such.
    pub fn sink_lost(&mut self) {
        self.prefs.sink_lost();
    }

    /// The settings for a new player (it replaced the stand-in): the current ones.
    pub fn reconfigure(&mut self) -> Vec<Command> {
        self.configured = self.prefs.settings();
        vec![Command::Configure(Box::new(self.configured.clone()))]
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

    /// An input event. Only keys matter to the screens; the TV's Standby pauses playback at
    /// once (ADR-0007); the sleep that follows is the power side's.
    pub fn handle_event(
        &mut self,
        event: &Event,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Command> {
        match *event {
            Event::Key { key, state } => self.handle_key(key, state, status, now),
            Event::TvStandby => {
                if status.state == PlayerState::Playing {
                    vec![Command::Pause]
                } else {
                    Vec::new()
                }
            }
            Event::TvOn | Event::SourceSelected | Event::SourceLost => Vec::new(),
        }
    }

    fn handle_key(
        &mut self,
        key: Key,
        state: KeyState,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Command> {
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
    ) -> Vec<Command> {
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
            Key::Stop if pressed && !is_stopped(&status.state) => return vec![Command::Stop],
            _ => {}
        }
        Vec::new()
    }

    // --- the settings ---

    fn settings_key(&mut self, key: Key) -> Vec<Command> {
        let outcome = self
            .settings
            .key(key, &mut self.prefs, Catalogue::builtin());
        if outcome.leave {
            self.screen = Screen::Files;
            self.settings = Nav::new();
        }
        let mut commands = if outcome.save {
            vec![Command::SaveSettings(self.prefs.store_text())]
        } else {
            Vec::new()
        };
        commands.extend(self.ui_mode_changed());
        commands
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
    ) -> Vec<Command> {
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
        let path = level.dir.join(&entry.name);
        if entry.is_dir {
            let place = level.place.clone();
            self.push_level(path, place)
        } else if may_play {
            self.play(path, status, now)
        } else {
            Vec::new()
        }
    }

    fn play_focused(&mut self, status: &PlayerStatus, now: Duration) -> Vec<Command> {
        let Some(level) = self.levels.last() else {
            return Vec::new();
        };
        match level.entries.get(level.focus) {
            Some(entry) if !entry.is_dir => {
                let path = level.dir.join(&entry.name);
                self.play(path, status, now)
            }
            _ => Vec::new(),
        }
    }

    fn push_level(&mut self, dir: PathBuf, place: String) -> Vec<Command> {
        self.levels.push(Level {
            dir: dir.clone(),
            place,
            entries: Vec::new(),
            loading: Loading::Pending,
            focus: 0,
            top: 0,
        });
        vec![Command::List(dir)]
    }

    /// A listing arrived. One for a folder no longer open is dropped.
    pub fn listed(&mut self, dir: &Path, listing: Listing) {
        let Some(level) = self
            .levels
            .iter_mut()
            .rev()
            .find(|l| l.dir == dir && l.loading == Loading::Pending)
        else {
            return;
        };
        match listing {
            Ok(entries) => {
                level.entries = entries;
                level.loading = Loading::Ready;
            }
            Err(reason) => {
                level.entries.clear();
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

    fn play(&mut self, path: PathBuf, status: &PlayerStatus, now: Duration) -> Vec<Command> {
        self.screen = Screen::Playback;
        self.playing = Some(path.clone());
        self.opened_before = status.opened;
        self.seen_this_file = false;
        self.last_state = PlayerState::Opening;
        self.overlay_open = true;
        self.overlay_focus = 2;
        self.last_key = now;
        self.sampled = None;
        let mut commands = Vec::new();
        let settings = self.prefs.settings();
        if settings != self.configured {
            self.configured = settings.clone();
            commands.push(Command::Configure(Box::new(settings)));
        }
        commands.push(Command::Open(path));
        commands.push(Command::Play);
        commands
    }

    fn playback_key(
        &mut self,
        key: Key,
        state: KeyState,
        status: &PlayerStatus,
        now: Duration,
    ) -> Vec<Command> {
        let pressed = state == KeyState::Pressed;
        // show what the key did at once
        self.resample = true;
        let visible = self.overlay_visible(status, now);
        let mut show = true;
        let commands = match key {
            Key::Play => vec![Command::Play],
            Key::Pause => vec![Command::Pause],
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
            Key::Subtitle | Key::Yellow if pressed => vec![Command::CycleSubtitles],
            Key::Audio | Key::Green if pressed => vec![Command::CycleAudio],
            Key::Info | Key::Menu if pressed && visible => {
                self.overlay_open = false;
                show = false;
                Vec::new()
            }
            _ if pressed => Vec::new(),
            // a held key that does nothing
            _ => {
                show = visible;
                Vec::new()
            }
        };
        if show {
            self.overlay_open = true;
            self.last_key = now;
        }
        commands
    }

    fn seek(&mut self, seconds: f64, state: KeyState, now: Duration) -> Vec<Command> {
        if !self.seek_allowed(state, now) {
            return Vec::new();
        }
        vec![Command::Seek {
            seconds,
            relative: true,
        }]
    }

    fn chapter(&mut self, step: ChapterStep, state: KeyState, now: Duration) -> Vec<Command> {
        if !self.seek_allowed(state, now) {
            return Vec::new();
        }
        vec![Command::Chapter(step)]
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

    fn leave_playback(&mut self) -> Vec<Command> {
        self.screen = Screen::Files;
        self.overlay_open = false;
        vec![Command::Stop]
    }

    /// Playback has to stop for a reason of the box's (the TV no longer takes the file's
    /// mode): back to the list at the same entry, saying `why` there. Nothing when no file
    /// plays.
    pub fn stop_playback(&mut self, why: &str, now: Duration) -> Vec<Command> {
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

fn toggle(state: &PlayerState) -> Command {
    if *state == PlayerState::Playing {
        Command::Pause
    } else {
        Command::Play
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
    use tern_core::browse::{ListErrorKind, Place, default_roots};
    use tern_core::status::PlayerControl;

    fn entries(names: &[(&str, bool)]) -> Vec<Entry> {
        names
            .iter()
            .map(|(n, d)| Entry {
                name: n.to_string(),
                is_dir: *d,
            })
            .collect()
    }

    /// A UI and a fake player wired as the main loop wires them, with a clock.
    struct Rig {
        app: App,
        player: FakePlayer,
        now: Duration,
        lists: Vec<PathBuf>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig {
                app: App::new(default_roots()),
                player: FakePlayer::new(),
                now: Duration::from_secs(100),
                lists: Vec::new(),
            }
        }

        fn event(&mut self, event: Event) -> Vec<Command> {
            let status = self.player.status();
            let commands = self.app.handle_event(&event, &status, self.now);
            self.lists
                .extend(crate::apply(commands.clone(), &mut self.player));
            self.app.update(&self.player.status(), self.now);
            commands
        }

        fn key(&mut self, key: Key) -> Vec<Command> {
            self.event(Event::Key {
                key,
                state: KeyState::Pressed,
            })
        }

        fn held(&mut self, key: Key) -> Vec<Command> {
            self.event(Event::Key {
                key,
                state: KeyState::Repeated,
            })
        }

        fn wait(&mut self, dt: Duration) {
            self.now += dt;
            self.player.advance(dt);
            self.app.update(&self.player.status(), self.now);
        }

        fn answer(&mut self, listing: Listing) {
            let dir = self.lists.pop().expect("a listing was asked for");
            self.app.listed(&dir, listing);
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
            rig.key(Key::Select),
            vec![Command::List(PathBuf::from("/storage/videos"))]
        );
        rig.answer(Ok(entries(&[("Films", true), ("clip.mkv", false)])));
        rig.key(Key::Select);
        rig.answer(Ok(entries(&[("Film 2160p HDR.mkv", false)])));
        let commands = rig.key(Key::Select);
        assert_eq!(
            commands,
            vec![
                Command::Open(PathBuf::from("/storage/videos/Films/Film 2160p HDR.mkv")),
                Command::Play
            ]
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
        assert_eq!(rig.key(Key::Back), vec![Command::Stop]);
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
        let saved = rig.key(Key::Select); // Auto off
        assert!(
            matches!(saved.as_slice(), [Command::SaveSettings(t)] if t.contains("audio.auto=off"))
        );
        rig.key(Key::Down); // Passthrough
        let saved = rig.key(Key::Select); // off
        assert!(
            matches!(saved.as_slice(), [Command::SaveSettings(t)] if t.contains("audio.passthrough=off"))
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
        rig.answer(Ok(entries(&[("clip.mkv", false)])));
        let commands = rig.key(Key::Select);
        assert!(
            matches!(&commands[0], Command::Configure(s) if s.passthrough.is_empty()),
            "{commands:?}"
        );
        assert!(matches!(&commands[1], Command::Open(_)));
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
            matches!(again.as_slice(), [Command::Open(_), Command::Play]),
            "{again:?}"
        );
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
                .all(|c| !matches!(c, Command::UiMode(_))),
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
        let off = rig.key(Key::Select); // the Video group's Auto off
        assert!(
            matches!(off.as_slice(), [Command::SaveSettings(_), Command::UiMode(Some(k))] if *k == uhd),
            "{off:?}"
        );
        rig.key(Key::Down); // Resolution
        let hd = ModeKey::parse("1920x1080@60").expect("a key");
        let step = rig.key(Key::Right);
        assert!(
            matches!(step.as_slice(), [Command::SaveSettings(_), Command::UiMode(Some(k))] if *k == hd),
            "{step:?}"
        );
        // the display's refusal changes nothing to give
        rig.app.ui_mode_applied(UiModeOutcome::Refused {
            wanted: hd,
            kept: Some(uhd),
        });
        assert!(rig.key(Key::Down).is_empty());
        // the same TV again: nothing new
        assert!(
            rig.app
                .sink_detected(crate::samples::sample_tv())
                .iter()
                .all(|c| !matches!(c, Command::UiMode(_)))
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
        let many: Vec<(String, bool)> = (1..=40)
            .map(|i| (format!("Episode {i}.mkv"), false))
            .collect();
        let many: Vec<(&str, bool)> = many.iter().map(|(n, d)| (n.as_str(), *d)).collect();
        rig.answer(Ok(entries(&many)));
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
        let dir = rig.lists.pop().expect("asked");
        rig.app.listed(&dir, Ok(entries(&[("x.mkv", false)])));
        assert!(rig.app.levels.is_empty());
        // a folder that can't be read
        rig.key(Key::Select);
        let denied = ListError {
            place: Place::Shares,
            kind: ListErrorKind::Permission { errno: 13 },
        };
        rig.answer(Err(denied));
        let level = rig.app.levels.last().expect("a level");
        assert_eq!(level.loading, Loading::Failed(denied));
        // OK on nothing does nothing; Back still leaves
        assert!(rig.key(Key::Select).is_empty());
        rig.key(Key::Back);
        assert!(rig.app.levels.is_empty());
    }

    #[test]
    fn right_opens_folders_but_only_ok_and_play_start_files() {
        let mut rig = Rig::new();
        rig.key(Key::Right);
        rig.answer(Ok(entries(&[("Show", true), ("a.mkv", false)])));
        rig.key(Key::Down);
        assert!(
            rig.key(Key::Right).is_empty(),
            "Right on a file does nothing"
        );
        assert_eq!(rig.app.screen(), Screen::Files);
        rig.key(Key::Left);
        assert!(rig.app.levels.is_empty(), "Left goes up like Back");
        rig.key(Key::Select);
        rig.answer(Ok(entries(&[("Show", true), ("a.mkv", false)])));
        rig.key(Key::Down);
        let c = rig.key(Key::Play);
        assert_eq!(
            c,
            vec![
                Command::Open(PathBuf::from("/storage/network/a.mkv")),
                Command::Play
            ]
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
        assert_eq!(rig.key(Key::Select), vec![Command::Pause]);
        assert!(rig.overlay());
        assert_eq!(rig.app.overlay_button(), Button::PlayPause);
        rig.wait(Duration::from_secs(60));
        assert!(rig.overlay(), "paused: it stays");
        assert_eq!(rig.key(Key::Select), vec![Command::Play]);
        rig.wait(Duration::from_secs(5));
        assert!(!rig.overlay());
        // Left and Right seek 10 s, Up and Down move by chapters
        assert_eq!(
            rig.key(Key::Right),
            vec![Command::Seek {
                seconds: 10.0,
                relative: true
            }]
        );
        rig.wait(Duration::from_secs(6));
        assert_eq!(
            rig.key(Key::Left),
            vec![Command::Seek {
                seconds: -10.0,
                relative: true
            }]
        );
        assert_eq!(rig.key(Key::Up), vec![Command::Chapter(ChapterStep::Next)]);
        assert_eq!(
            rig.key(Key::Down),
            vec![Command::Chapter(ChapterStep::Previous)]
        );
        // the subtitle and audio keys (or yellow and green) step the tracks
        assert_eq!(rig.key(Key::Subtitle), vec![Command::CycleSubtitles]);
        assert_eq!(rig.key(Key::Yellow), vec![Command::CycleSubtitles]);
        assert_eq!(rig.key(Key::Audio), vec![Command::CycleAudio]);
        assert_eq!(rig.key(Key::Green), vec![Command::CycleAudio]);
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
        let seek = |s: f64| {
            vec![Command::Seek {
                seconds: s,
                relative: true,
            }]
        };
        rig.key(Key::Left);
        assert_eq!(rig.app.overlay_button(), Button::Back10);
        assert_eq!(rig.key(Key::Select), seek(-10.0));
        rig.key(Key::Left);
        rig.key(Key::Left);
        assert_eq!(
            rig.app.overlay_button(),
            Button::Back60,
            "stops at the first"
        );
        assert_eq!(rig.key(Key::Select), seek(-60.0));
        for _ in 0..3 {
            rig.key(Key::Right);
        }
        assert_eq!(rig.app.overlay_button(), Button::Forward10);
        assert_eq!(rig.key(Key::Select), seek(10.0));
        rig.key(Key::Right);
        assert_eq!(rig.key(Key::Select), seek(60.0));
        rig.key(Key::Right);
        rig.key(Key::Right);
        assert_eq!(rig.app.overlay_button(), Button::Stop, "stops at the last");
        assert_eq!(rig.key(Key::Select), vec![Command::Stop]);
        assert_eq!(rig.app.screen(), Screen::Files);
    }

    #[test]
    fn play_keys_act_at_once() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(30));
        assert_eq!(rig.key(Key::Pause), vec![Command::Pause]);
        assert_eq!(rig.key(Key::Play), vec![Command::Play]);
        assert_eq!(rig.key(Key::PlayPause), vec![Command::Pause]);
        assert_eq!(rig.key(Key::PlayPause), vec![Command::Play]);
        assert_eq!(
            rig.key(Key::FastForward),
            vec![Command::Seek {
                seconds: 10.0,
                relative: true
            }]
        );
        assert_eq!(
            rig.key(Key::SkipBackward),
            vec![Command::Seek {
                seconds: -60.0,
                relative: true
            }]
        );
        assert_eq!(rig.key(Key::Stop), vec![Command::Stop]);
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
            rig.event(Event::Key {
                key: Key::FastForward,
                state: KeyState::Released
            })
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
        rig.answer(Ok(entries(&[("fail.mkv", false)])));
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

    #[test]
    fn an_old_end_is_not_taken_for_the_new_file() {
        let mut app = App::new(default_roots());
        app.levels.push(Level {
            dir: PathBuf::from("/storage/videos"),
            place: "Videos".into(),
            entries: entries(&[("a.mkv", false)]),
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
        let key = Event::Key {
            key: Key::Select,
            state: KeyState::Pressed,
        };
        app.handle_event(&key, &ended, now);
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
        assert_eq!(rig.event(Event::TvStandby), vec![Command::Pause]);
        assert_eq!(rig.status().state, PlayerState::Paused);
        assert!(rig.overlay(), "pausing opens the overlay");
        rig.wait(Duration::from_secs(600));
        assert!(rig.overlay(), "and it stays while paused");
        assert!(rig.event(Event::TvStandby).is_empty(), "already paused");
        assert!(rig.event(Event::TvOn).is_empty());
        assert!(rig.event(Event::SourceLost).is_empty());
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
