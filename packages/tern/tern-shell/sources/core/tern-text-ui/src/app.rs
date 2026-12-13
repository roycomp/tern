// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The barebones UI's model and update: three screens, the file list, playback and the
//! settings (their screen's model is [`crate::settings`]), and their focus. The core's events
//! (keys, the TV, listings, the display, the settings, a playback session's:
//! `tern_api::CoreEvent`) go in; requests to the core
//! (`tern_api::Request`: the player, listings, a setting's change) come out. The settings are
//! the core's: the model keeps the last snapshot the core sent and asks for every change.
//! Playback is a session the model opens under an id of its own: it holds that id and what the
//! session's events said (opening, started, paused, ended and why; what the file is and how it
//! plays), and asks for its progress while the overlay's clock runs (see [`STATUS_SAMPLE`]).
//! No pixels, no devices, no clock of its own (the caller
//! passes `now`), so all of it is tested without a buffer.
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
use tern_api::input::{InputEvent, Key, KeyState};
use tern_api::playback::status::{Decoding, Media, Output, POSITION_GRAIN, Progress};
use tern_api::playback::tracks::{AudioState, SubtitleState};
use tern_api::playback::{ChapterStep, End, PlaybackEvent, PlaybackRequest, SessionId};
use tern_api::settings::{SettingsEvent, SettingsId, Snapshot};
use tern_api::tv::TvEvent;
use tern_api::{CoreEvent, Request};

use crate::media;
use crate::settings::{Catalogue, Nav};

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
/// The overlay shows the session's progress as asked for this often (and at once after a key or
/// a session's event): its clock moves by seconds, and the frame counters, which change with
/// every video frame, don't cause a redraw per frame. The core doesn't send the progress; the
/// model asks for it ([`App::update`]) while the overlay shows the file playing and its last
/// answer is older than this.
pub const STATUS_SAMPLE: Duration = Duration::from_secs(1);
/// After a session's event that moves the clock (started, resumed, paused, seeked), the
/// progress is asked for once more this much later: the answer right after the event may
/// predate it by up to the player's grain ([`POSITION_GRAIN`]), the position before a seek,
/// which a paused overlay would otherwise keep until a key.
pub const STATUS_SETTLE: Duration = POSITION_GRAIN.saturating_add(Duration::from_millis(50));

/// The words for a file the core stopped because the TV no longer takes its mode.
const MODE_GONE: &str = "the TV no longer takes its mode";
/// The words for a file the core stopped by its TV policies (not their defaults: the TV's
/// standby pauses, another source goes on).
const TV_STANDBY: &str = "the TV went to standby";
const SOURCE_LOST: &str = "the TV switched to another input";

/// What a session's events said of its file (ADR-0011's step 9): what it is, how it is
/// decoded, the display set for it, the audio and the subtitles, each the last told.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub media: Option<Box<Media>>,
    pub decoding: Option<Decoding>,
    pub output: Option<Box<Output>>,
    pub audio: Option<AudioState>,
    pub subtitles: Option<SubtitleState>,
}

/// Where the session the playback screen shows stands, as its events said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Asked for, not started yet: the overlay shows it opening, not the player's last file.
    Opening,
    Playing,
    Paused,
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
    /// The session the model opened last, until its end: only its events are taken.
    session: Option<SessionId>,
    /// What its events said.
    phase: Phase,
    /// What the session's events said of its file: what it is and how it plays.
    pub(crate) facts: Facts,
    /// The last session id minted ([`SessionId`]: a new one at each open).
    last_session: u64,
    /// The progress the overlay shows, and when it came.
    sampled: Option<(Progress, Duration)>,
    resample: bool,
    /// When to ask once more after an event that moved the clock ([`STATUS_SETTLE`]).
    settle: Option<Duration>,
    /// The settings as the core last sent them, and the settings screen's place.
    pub(crate) values: Snapshot,
    pub(crate) settings: Nav,
    /// The last listing id minted ([`ListId`]: a new one for each request).
    last_list: u64,
    /// The last settings request id minted ([`SettingsId`]).
    last_settings: u64,
}

impl App {
    /// The three places (or whatever the core offers) and the settings as the core has them
    /// at start; from then on the core's events keep them current.
    pub fn new(roots: Vec<Root>, settings: Snapshot) -> App {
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
            session: None,
            phase: Phase::Opening,
            facts: Facts::default(),
            last_session: 0,
            sampled: None,
            resample: false,
            settle: None,
            values: settings,
            settings: Nav::new(),
            last_list: 0,
            last_settings: 0,
        }
    }

    /// The settings as the core last sent them.
    pub fn settings(&self) -> &Snapshot {
        &self.values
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
    pub fn overlay_visible(&self, now: Duration) -> bool {
        self.screen == Screen::Playback
            && self.overlay_open
            && (self.phase == Phase::Paused
                || now.saturating_sub(self.last_key) < OVERLAY_TIMEOUT_PLAYING)
    }

    /// An event from the core: keys drive the screens; a listing fills its folder; the
    /// settings' changes replace the snapshot shown; the playback session's events move the
    /// playback screen (pausing opens the overlay; the end returns to the list, saying why
    /// when it wasn't asked for). The core applies its own policies: the TV's standby pauses a
    /// playing file (ADR-0007), a file whose mode the TV no longer takes stops; the model
    /// learns of both from the session's events. Returns what to ask of the core, in order.
    pub fn handle_event(&mut self, event: CoreEvent, now: Duration) -> Vec<Request> {
        match event {
            CoreEvent::Input(InputEvent::Key(k)) => self.handle_key(k.key, k.state, now),
            CoreEvent::Playback(e) => {
                self.session_event(e, now);
                Vec::new()
            }
            CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                self.listed(id, listing);
                Vec::new()
            }
            CoreEvent::Settings(SettingsEvent::Changed { settings, .. }) => {
                self.values = settings;
                Vec::new()
            }
            // nothing new; a refusal is what the row's note already says (the screen asks
            // nothing of a row that can't be changed), or, one the link refused (`Backlog`:
            // more asked at once than a key press asks), the value shown stays as it is
            CoreEvent::Settings(
                SettingsEvent::Unchanged { .. } | SettingsEvent::Refused { .. },
            ) => Vec::new(),
            // what the TV does asks nothing of the screens: the core's policies act on a
            // playing file, and its session's events say what they did
            CoreEvent::Tv(
                TvEvent::Standby | TvEvent::On | TvEvent::SourceSelected | TvEvent::SourceLost,
            ) => Vec::new(),
        }
    }

    /// An event of a playback session: only the one the playback screen opened is taken (an
    /// old session's end, a refusal for it, are its own business).
    fn session_event(&mut self, e: PlaybackEvent, now: Duration) {
        if self.session.is_none() || Some(e.session()) != self.session {
            return;
        }
        match e {
            PlaybackEvent::Started { .. } | PlaybackEvent::Resumed { .. } => {
                self.phase = Phase::Playing;
                self.clock_moved(now);
            }
            PlaybackEvent::Paused { .. } => {
                // pausing (a key, the TV's standby) opens the overlay
                self.phase = Phase::Paused;
                self.overlay_open = true;
                self.clock_moved(now);
            }
            PlaybackEvent::Seeked { .. } => self.clock_moved(now),
            PlaybackEvent::Ended { end, .. } => self.ended(end, now),
            PlaybackEvent::Refused { request, refusal } => match request {
                // the file never opened: back to the list, saying why
                PlaybackRequest::Open { .. } => {
                    let name = self.playing_name();
                    let why = media::playback_refusal(refusal);
                    self.session = None;
                    self.leave_with(format!("Could not play {name}: {why}"), now);
                }
                // a refused transport or track request changes nothing (as before, when the
                // player dropped it without a word); a refused progress is asked again. A
                // `Stop` is refused only once its session has ended anyway (`NotCurrent`,
                // `NoPlayer`): the player never refuses one, nor the link (`tern_api::ui`), so
                // the list shown at once by `leave_playback` never hides a file playing on
                PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
                | PlaybackRequest::SeekBy { .. }
                | PlaybackRequest::Chapter { .. }
                | PlaybackRequest::Stop { .. }
                | PlaybackRequest::CycleSubtitles { .. }
                | PlaybackRequest::CycleAudio { .. }
                | PlaybackRequest::SelectAudio { .. }
                | PlaybackRequest::SelectSubtitles { .. }
                | PlaybackRequest::SetSubtitles { .. }
                | PlaybackRequest::Progress { .. } => {}
            },
            // the open was taken; the seek is on its way; a fallback shows in what it changed
            // (the audio's state, the display's)
            PlaybackEvent::Opening { .. }
            | PlaybackEvent::Seeking { .. }
            | PlaybackEvent::Fallback { .. } => {}
            // what the file is and how it plays, kept as told
            PlaybackEvent::Media { media, .. } => self.facts.media = Some(media),
            PlaybackEvent::Decoding { decoding, .. } => self.facts.decoding = Some(decoding),
            PlaybackEvent::Output { output, .. } => self.facts.output = Some(output),
            PlaybackEvent::Audio { audio, .. } => self.facts.audio = Some(audio),
            PlaybackEvent::Subtitles { subtitles, .. } => {
                self.facts.subtitles = Some(subtitles);
            }
            PlaybackEvent::Progress { progress, .. } => {
                self.sampled = Some((progress, now));
                self.resample = false;
            }
        }
    }

    /// The session's clock moved (it started, resumed, paused or seeked): the progress is
    /// asked for at once, and once more [`STATUS_SETTLE`] later.
    fn clock_moved(&mut self, now: Duration) {
        self.resample = true;
        self.settle = Some(now + STATUS_SETTLE);
    }

    /// Back to the list at the same entry with `message`, if the playback screen shows.
    fn leave_with(&mut self, message: String, now: Duration) {
        if self.screen != Screen::Playback {
            return;
        }
        self.message = Some((message, now + MESSAGE_TIMEOUT));
        self.screen = Screen::Files;
        self.overlay_open = false;
    }

    /// The session ended: back to the list at the same entry (if the playback screen still
    /// shows), saying why when the person didn't ask for it.
    fn ended(&mut self, end: End, now: Duration) {
        self.session = None;
        let name = self.playing_name();
        let message = match end {
            End::Finished | End::Stopped | End::Replaced => None,
            End::ModeGone => Some(format!("Stopped {name}: {MODE_GONE}")),
            End::TvStandby => Some(format!("Stopped {name}: {TV_STANDBY}")),
            End::SourceLost => Some(format!("Stopped {name}: {SOURCE_LOST}")),
            End::Failed(failure) => Some(format!(
                "Could not play {name}: {}",
                media::playback_failure(failure)
            )),
        };
        if self.screen != Screen::Playback {
            return;
        }
        if let Some(m) = message {
            self.message = Some((m, now + MESSAGE_TIMEOUT));
        }
        self.screen = Screen::Files;
        self.overlay_open = false;
    }

    fn handle_key(&mut self, key: Key, state: KeyState, now: Duration) -> Vec<Request> {
        if !state.is_down() {
            return Vec::new();
        }
        // any key dismisses a message
        self.message = None;
        match self.screen {
            Screen::Files => self.files_key(key, state, now),
            Screen::Playback => self.playback_key(key, state, now),
            Screen::Settings => self.settings_key(key),
        }
    }

    // --- the file list ---

    fn files_key(&mut self, key: Key, state: KeyState, now: Duration) -> Vec<Request> {
        let pressed = state == KeyState::Pressed;
        match key {
            Key::Up => self.move_focus(-1),
            Key::Down => self.move_focus(1),
            Key::PageUp | Key::ChannelUp => self.move_focus(-(ROWS_VISIBLE as isize - 1)),
            Key::PageDown | Key::ChannelDown => self.move_focus(ROWS_VISIBLE as isize - 1),
            Key::Select | Key::Right if pressed => {
                return self.open_focused(key == Key::Select, now);
            }
            Key::Play | Key::PlayPause if pressed => return self.play_focused(now),
            Key::Back | Key::Left | Key::Exit if pressed => {
                self.levels.pop();
            }
            Key::Stop if pressed && self.session.is_some() => {
                return self.session.map_or_else(Vec::new, |session| {
                    vec![PlaybackRequest::Stop { session }.into()]
                });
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

    /// A key on the settings page: a change it asks for goes to the core, under an id of its
    /// own; the core's answer comes as an event.
    fn settings_key(&mut self, key: Key) -> Vec<Request> {
        let id = SettingsId(self.last_settings + 1);
        let outcome = self
            .settings
            .key(key, &self.values, Catalogue::builtin(), id);
        if outcome.leave {
            self.screen = Screen::Files;
            self.settings = Nav::new();
        }
        match outcome.request {
            Some(r) => {
                self.last_settings = id.0;
                vec![r.into()]
            }
            None => Vec::new(),
        }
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
    fn open_focused(&mut self, may_play: bool, now: Duration) -> Vec<Request> {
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
            EntryKind::Video if may_play => self.play(path, now),
            EntryKind::Video => Vec::new(),
        }
    }

    fn play_focused(&mut self, now: Duration) -> Vec<Request> {
        let Some(level) = self.levels.last() else {
            return Vec::new();
        };
        let Some(entry) = level.entries.get(level.focus) else {
            return Vec::new();
        };
        match entry.kind {
            EntryKind::Video => {
                let path = entry.path.clone();
                self.play(path, now)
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

    fn play(&mut self, path: PathBuf, now: Duration) -> Vec<Request> {
        self.last_session += 1;
        let session = SessionId(self.last_session);
        self.screen = Screen::Playback;
        self.playing = Some(path.clone());
        self.session = Some(session);
        self.phase = Phase::Opening;
        self.facts = Facts::default();
        self.overlay_open = true;
        self.overlay_focus = 2;
        self.last_key = now;
        self.sampled = None;
        self.settle = None;
        // the core gives the player the settings before it opens the file
        vec![
            PlaybackRequest::Open { session, path }.into(),
            PlaybackRequest::Play { session }.into(),
        ]
    }

    /// A request for the session the playback screen plays; none when it has ended.
    fn ask(&self, r: impl FnOnce(SessionId) -> PlaybackRequest) -> Vec<Request> {
        self.session.map_or_else(Vec::new, |s| vec![r(s).into()])
    }

    /// Play or pause, by what the session's events said.
    fn toggle(&self) -> Vec<Request> {
        if self.phase == Phase::Playing {
            self.ask(|session| PlaybackRequest::Pause { session })
        } else {
            self.ask(|session| PlaybackRequest::Play { session })
        }
    }

    fn playback_key(&mut self, key: Key, state: KeyState, now: Duration) -> Vec<Request> {
        let pressed = state == KeyState::Pressed;
        // show what the key did at once
        self.resample = true;
        let visible = self.overlay_visible(now);
        let mut show = true;
        let commands = match key {
            Key::Play => self.ask(|session| PlaybackRequest::Play { session }),
            Key::Pause => self.ask(|session| PlaybackRequest::Pause { session }),
            Key::PlayPause => self.toggle(),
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
                        Button::PlayPause => self.toggle(),
                        Button::Forward10 => self.seek(SEEK_SMALL, state, now),
                        Button::Forward60 => self.seek(SEEK_BIG, state, now),
                        Button::Stop => return self.leave_playback(),
                    }
                } else {
                    self.overlay_focus = 2;
                    self.toggle()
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
            Key::Subtitle | Key::Yellow if pressed => {
                self.ask(|session| PlaybackRequest::CycleSubtitles { session })
            }
            Key::Audio | Key::Green if pressed => {
                self.ask(|session| PlaybackRequest::CycleAudio { session })
            }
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
        self.ask(|session| PlaybackRequest::SeekBy { session, millis })
    }

    fn chapter(&mut self, step: ChapterStep, state: KeyState, now: Duration) -> Vec<Request> {
        if !self.seek_allowed(state, now) {
            return Vec::new();
        }
        self.ask(|session| PlaybackRequest::Chapter { session, step })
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
        self.ask(|session| PlaybackRequest::Stop { session })
    }

    /// The time: the overlay and messages time out. Asks for the session's progress (the core
    /// answers at once) when a key or an event made it stale, once more [`STATUS_SETTLE`]
    /// after an event that moved the clock, and while the overlay shows the file playing,
    /// when it is older than [`STATUS_SAMPLE`] (or there is none yet); a hidden or paused
    /// overlay asks nothing more. The session's events move the screens.
    pub fn update(&mut self, now: Duration) -> Vec<Request> {
        if self
            .message
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.message = None;
        }
        if self.screen != Screen::Playback {
            self.sampled = None;
            self.settle = None;
            return Vec::new();
        }
        if self.overlay_open && !self.overlay_visible(now) {
            self.overlay_open = false;
        }
        let showing = self.overlay_visible(now);
        let ticking = showing && self.phase != Phase::Paused;
        let settled = self.settle.is_some_and(|t| now >= t);
        if settled {
            self.settle = None;
        }
        let due = self.resample
            || settled
            || match &self.sampled {
                Some((_, at)) => ticking && (now >= *at + STATUS_SAMPLE || now < *at),
                None => showing,
            };
        if due {
            self.ask(|session| PlaybackRequest::Progress { session })
        } else {
            Vec::new()
        }
    }

    /// The progress as the overlay shows it: asked for once a second, after keys and on the
    /// session's events (see [`STATUS_SAMPLE`]); none until the first answer.
    pub fn shown_progress(&self) -> Option<&Progress> {
        self.sampled.as_ref().map(|(p, _)| p)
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
    /// though no input comes: an overlay or message timing out, the overlay's clock. A
    /// listing on its way and the session's events wake the loop themselves.
    pub fn next_deadline(&self, now: Duration) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        let mut consider = |t: Duration| next = Some(next.map_or(t, |n: Duration| n.min(t)));
        if let Some((_, until)) = &self.message {
            consider(*until);
        }
        // the one look after an event that moved the clock, whatever shows
        if self.screen == Screen::Playback
            && let Some(t) = self.settle
        {
            consider(t.max(now));
        }
        // a paused overlay stays, and its status doesn't move
        if self.screen == Screen::Playback
            && self.overlay_visible(now)
            && self.phase != Phase::Paused
        {
            consider(self.last_key + OVERLAY_TIMEOUT_PLAYING);
            let at = self
                .sampled
                .as_ref()
                .map_or(now, |(_, at)| *at + STATUS_SAMPLE);
            consider(at.max(now));
        }
        next
    }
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
    use std::ffi::OsStr;
    use tern_api::browse::{ListErrorKind, Place};
    use tern_api::fake::FakeCore;
    use tern_api::fake::{DEFAULT_DURATION, OPEN_TIME};
    use tern_api::playback::status::PlayState;
    use tern_api::playback::{Failure, FailureKind};
    use tern_api::settings::{AutoGroup, SettingsRequest, Value};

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

    /// The session of the first file a test plays (the model counts from 1).
    const S1: SessionId = SessionId(1);

    fn open(path: &str) -> Request {
        PlaybackRequest::Open {
            session: S1,
            path: PathBuf::from(path),
        }
        .into()
    }

    fn play() -> Request {
        PlaybackRequest::Play { session: S1 }.into()
    }

    fn pause() -> Request {
        PlaybackRequest::Pause { session: S1 }.into()
    }

    fn stop() -> Request {
        PlaybackRequest::Stop { session: S1 }.into()
    }

    fn seek(millis: i64) -> Vec<Request> {
        vec![
            PlaybackRequest::SeekBy {
                session: S1,
                millis,
            }
            .into(),
        ]
    }

    fn chapter(step: ChapterStep) -> Vec<Request> {
        vec![PlaybackRequest::Chapter { session: S1, step }.into()]
    }

    /// A UI and the fake core wired as the host wires them, with a clock.
    struct Rig {
        app: App,
        core: FakeCore,
        now: Duration,
        /// The settings requests the model made, in order.
        asked: Vec<SettingsRequest>,
    }

    impl Rig {
        fn new() -> Rig {
            let core = FakeCore::new();
            Rig {
                app: App::new(FakeCore::roots(), core.settings()),
                core,
                now: Duration::from_secs(100),
                asked: Vec::new(),
            }
        }

        /// An event to the model; as the host does, its requests are carried out in order,
        /// and the core's answers given to it (a setting's change, at once).
        fn event(&mut self, event: CoreEvent) -> Vec<Request> {
            let requests = self.app.handle_event(event, self.now);
            for r in &requests {
                if let Request::Settings(s) = r {
                    self.asked.push(s.clone());
                }
                self.core.send(r.clone());
            }
            let answers = self.core.take_ready();
            self.deliver(answers);
            self.update();
            requests
        }

        /// The core's events to the model, which asks nothing for any of them.
        fn deliver(&mut self, events: Vec<CoreEvent>) {
            for e in events {
                let asked = self.app.handle_event(e, self.now);
                assert!(asked.is_empty(), "an answer asks nothing: {asked:?}");
            }
        }

        /// The model's look at the time; what it asks then (the progress) carried out.
        fn update(&mut self) {
            for r in self.app.update(self.now) {
                self.core.send(r);
            }
            let answers = self.core.take_ready();
            self.deliver(answers);
        }

        /// The TV goes to standby: the core's policy pauses a playing file.
        fn tv_standby(&mut self) {
            let said = self.core.tv_standby();
            self.deliver(said);
            self.update();
        }

        /// The TV no longer takes the playing file's mode: the core stops it.
        fn mode_gone(&mut self) {
            let said = self.core.mode_gone();
            self.deliver(said);
            self.update();
        }

        fn key(&mut self, key: Key) -> Vec<Request> {
            self.event(key_event(key, KeyState::Pressed))
        }

        fn held(&mut self, key: Key) -> Vec<Request> {
            self.event(key_event(key, KeyState::Repeated))
        }

        /// Time passes: the player moves on, and the core says what it did.
        fn wait(&mut self, dt: Duration) {
            self.now += dt;
            let said = self.core.advance(dt);
            self.deliver(said);
            self.update();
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
            let asked = self.app.handle_event(listed, self.now);
            assert!(asked.is_empty(), "a listing asks nothing: {asked:?}");
        }

        fn take_asked(&mut self) -> Vec<SettingsRequest> {
            std::mem::take(&mut self.asked)
        }

        /// Where the core's session stands: none when none is current.
        fn state(&self) -> Option<PlayState> {
            self.core.progress().map(|p| p.state)
        }

        fn overlay(&self) -> bool {
            self.app.overlay_visible(self.now)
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
        assert_eq!(rig.state(), Some(PlayState::Playing));
        // Back closes the overlay, Back again stops
        assert!(rig.key(Key::Back).is_empty());
        assert!(!rig.overlay());
        assert_eq!(rig.key(Key::Back), vec![stop()]);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.state(), None);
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
        // into System › Audio, the Auto switch off: one request, under a new id
        rig.key(Key::Down);
        rig.key(Key::Down);
        rig.key(Key::Down);
        rig.key(Key::Down); // System, the fifth section
        rig.key(Key::Select);
        rig.key(Key::Down); // Audio
        rig.key(Key::Select);
        assert!(rig.take_asked().is_empty(), "moving asks nothing");
        let off = rig.key(Key::Select); // Auto off
        assert!(
            matches!(
                off.as_slice(),
                [Request::Settings(SettingsRequest::Auto {
                    group: AutoGroup::Audio,
                    on: false,
                    ..
                })]
            ),
            "{off:?}"
        );
        // the core's answer is what the page shows
        assert!(!rig.app.settings().auto(AutoGroup::Audio));
        rig.key(Key::Down); // Passthrough
        rig.key(Key::Select); // off
        let asked = rig.take_asked();
        assert!(
            matches!(
                asked.as_slice(),
                [
                    SettingsRequest::Auto { id: first, .. },
                    SettingsRequest::Set { id: second, key, value: Value::Switch(false) }
                ] if key.as_str() == "audio.passthrough" && first.0 < second.0
            ),
            "{asked:?}"
        );
        assert_eq!(
            rig.app
                .settings()
                .get("audio.passthrough")
                .map(|s| &s.value),
            Some(&Value::Switch(false))
        );
        rig.key(Key::Back);
        rig.key(Key::Back);
        assert_eq!(rig.app.screen(), Screen::Settings);
        rig.key(Key::Back);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.focus(), 3, "on Settings again");
        // a file: the UI only opens it (the core gives the player its settings first)
        rig.key(Key::Up);
        rig.key(Key::Up);
        rig.key(Key::Select);
        rig.answer(&[("clip.mkv", VIDEO)]);
        let requests = rig.key(Key::Select);
        assert_eq!(requests, vec![open("/storage/videos/clip.mkv"), play()]);
        assert!(rig.take_asked().is_empty());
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
            rig.app.next_deadline(rig.now),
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
        let Some(Request::Playback(PlaybackRequest::Open { path, .. })) =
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
        let subtitles: Vec<Request> = vec![PlaybackRequest::CycleSubtitles { session: S1 }.into()];
        let audio: Vec<Request> = vec![PlaybackRequest::CycleAudio { session: S1 }.into()];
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
        rig.wait(DEFAULT_DURATION);
        assert_eq!(rig.state(), None);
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
            Some("Could not play fail.mkv: its video format isn't one Tern can play")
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

    /// The display can't keep the file's mode (a new TV): the core stops the file and the
    /// list says why.
    #[test]
    fn a_mode_the_tv_no_longer_takes_stops_the_file() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.mode_gone();
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.state(), None);
        let message = rig.app.message.as_ref().map(|(m, _)| m.clone());
        assert_eq!(
            message.as_deref(),
            Some("Stopped Film 2160p HDR.mkv: the TV no longer takes its mode")
        );
        assert_eq!(rig.core.session(), None, "the core ended the session");
        rig.mode_gone();
        assert_eq!(
            rig.app.screen(),
            Screen::Files,
            "nothing plays: nothing more"
        );
    }

    /// An old session's news (its end, a late start, a refusal for it) isn't taken for the
    /// file opened since, even the same file: the model takes only its current session's.
    #[test]
    fn an_old_end_is_not_taken_for_the_new_file() {
        let mut app = App::new(FakeCore::roots(), FakeCore::new().settings());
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
        // the last file was a.mkv too, and ended
        let now = Duration::from_secs(1);
        let asked = app.handle_event(key_event(Key::Select, KeyState::Pressed), now);
        let Some(Request::Playback(PlaybackRequest::Open { session, .. })) = asked.first() else {
            panic!("a.mkv opens: {asked:?}")
        };
        let (new, old) = (*session, SessionId(session.0 + 7));
        let tell = |app: &mut App, e: PlaybackEvent| {
            assert!(app.handle_event(e.into(), now).is_empty());
            app.update(now);
        };
        tell(&mut app, PlaybackEvent::Opening { session: new });
        for e in [
            PlaybackEvent::Started { session: old },
            PlaybackEvent::Ended {
                session: old,
                end: End::Finished,
            },
            PlaybackEvent::Refused {
                request: PlaybackRequest::Play { session: old },
                refusal: tern_api::playback::Refusal::NotCurrent,
            },
        ] {
            tell(&mut app, e);
        }
        assert_eq!(app.screen(), Screen::Playback);
        let crate::view::View::Playback(Some(shown)) = crate::view::View::build(&app, now) else {
            panic!("the overlay shows")
        };
        assert_eq!(shown.state, "Opening…", "not the old end");
        assert_eq!(shown.title, "a.mkv");
        // its own end is taken, even with no start seen
        tell(
            &mut app,
            PlaybackEvent::Ended {
                session: new,
                end: End::Finished,
            },
        );
        assert_eq!(app.screen(), Screen::Files, "now the end is this file's");
        assert!(app.message.is_none());
    }

    /// The core's policy pauses a playing file at the TV's standby; the model asks nothing
    /// and shows the pause as any other.
    #[test]
    fn the_tv_going_to_standby_pauses() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(30));
        assert!(!rig.overlay(), "closed while playing");
        assert!(
            rig.event(TvEvent::Standby.into()).is_empty(),
            "the core pauses, not the UI"
        );
        rig.tv_standby();
        assert_eq!(rig.state(), Some(PlayState::Paused));
        assert!(rig.overlay(), "pausing opens the overlay");
        rig.wait(Duration::from_secs(600));
        assert!(rig.overlay(), "and it stays while paused");
        rig.tv_standby();
        assert_eq!(rig.state(), Some(PlayState::Paused), "already paused");
        assert!(rig.event(TvEvent::On.into()).is_empty());
        assert!(rig.event(TvEvent::SourceLost.into()).is_empty());
        assert_eq!(rig.state(), Some(PlayState::Paused));
    }

    /// Each way a session ends takes the screen back to the list, and says why when the
    /// person didn't ask: a failure in the failure's words (its kind, the system's number);
    /// the core's stops in theirs.
    #[test]
    fn each_end_returns_to_the_list_with_its_reason() {
        let failure = Failure {
            kind: FailureKind::Unreadable,
            errno: None,
        };
        let cases = [
            (End::Finished, None),
            (End::Stopped, None),
            (End::Replaced, None),
            (
                End::TvStandby,
                Some("Stopped clip.mkv: the TV went to standby"),
            ),
            (
                End::SourceLost,
                Some("Stopped clip.mkv: the TV switched to another input"),
            ),
            (
                End::ModeGone,
                Some("Stopped clip.mkv: the TV no longer takes its mode"),
            ),
            (
                End::Failed(failure),
                Some("Could not play clip.mkv: the file can't be read"),
            ),
        ];
        for (end, said) in cases {
            let mut rig = Rig::new();
            rig.key(Key::Down); // Videos
            rig.key(Key::Select);
            rig.answer(&[("clip.mkv", VIDEO)]);
            rig.key(Key::Select);
            rig.wait(OPEN_TIME);
            assert_eq!(rig.app.screen(), Screen::Playback);
            let ended = PlaybackEvent::Ended { session: S1, end };
            rig.deliver(vec![ended.into()]);
            assert_eq!(rig.app.screen(), Screen::Files, "{end:?}");
            assert_eq!(
                rig.app.message.as_ref().map(|(m, _)| m.as_str()),
                said,
                "{end:?}"
            );
            assert_eq!(rig.focus(), 0, "at the same entry");
            // nothing is asked for it after its end
            assert!(rig.key(Key::Stop).is_empty(), "{end:?}");
        }
    }

    /// Nothing but the session's end says the file is over: the overlay keeps what it showed
    /// last (its progress, playing), and the screen changes with the end.
    #[test]
    fn the_overlay_shows_no_end_before_the_session_s() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(3600));
        assert_eq!(rig.app.screen(), Screen::Playback);
        let shown = rig.app.shown_progress().map(|p| p.state);
        assert_eq!(shown, Some(PlayState::Playing), "not the end");
        let said = rig.core.finished();
        rig.deliver(said);
        assert_eq!(rig.app.screen(), Screen::Files);
    }

    /// A refused request changes nothing; a refused open (the player's queue was full) takes
    /// the screen back to the list, saying so: that session never was.
    #[test]
    fn a_refused_open_returns_to_the_list() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        let refused = |request: Request, refusal| match request {
            Request::Playback(request) => PlaybackEvent::Refused { request, refusal }.into(),
            Request::Browse(_) | Request::Settings(_) => panic!("not a playback request"),
        };
        use tern_api::playback::Refusal;
        rig.deliver(vec![refused(play(), Refusal::Busy)]);
        assert_eq!(rig.app.screen(), Screen::Playback);
        rig.deliver(vec![refused(
            open("/storage/videos/Films/Film 2160p HDR.mkv"),
            Refusal::Busy,
        )]);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(
            rig.app.message.as_ref().map(|(m, _)| m.as_str()),
            Some("Could not play Film 2160p HDR.mkv: the player is busy; try again")
        );
        assert!(rig.key(Key::Stop).is_empty(), "no session to stop");
    }

    /// Requests go for the session opened last, under the id the model minted at its open:
    /// each open a new one.
    #[test]
    fn each_file_is_a_session_of_its_own() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        assert_eq!(rig.key(Key::Stop), vec![stop()]);
        assert_eq!(rig.core.session(), None);
        let asked = rig.key(Key::Select);
        let second = SessionId(2);
        assert_eq!(
            asked,
            vec![
                PlaybackRequest::Open {
                    session: second,
                    path: PathBuf::from("/storage/videos/Films/Film 2160p HDR.mkv"),
                }
                .into(),
                PlaybackRequest::Play { session: second }.into(),
            ]
        );
        assert_eq!(rig.core.session(), Some(second));
        rig.wait(OPEN_TIME);
        assert_eq!(
            rig.key(Key::Pause),
            vec![PlaybackRequest::Pause { session: second }.into()]
        );
        assert!(rig.overlay(), "the core's answer paused it");
    }

    #[test]
    fn deadlines() {
        let mut rig = Rig::new();
        assert_eq!(
            rig.app.next_deadline(rig.now),
            None,
            "a still list needs nothing"
        );
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        // the look once the start's position is surely taken, before the clock's second
        let d = rig.app.next_deadline(rig.now).expect("a running clock");
        assert_eq!(d, rig.now + STATUS_SETTLE);
        rig.wait(STATUS_SETTLE);
        let d = rig.app.next_deadline(rig.now).expect("a running clock");
        assert_eq!(
            d,
            rig.now + STATUS_SAMPLE,
            "a second after that look's answer"
        );
        rig.key(Key::Select); // pause
        assert_eq!(
            rig.app.next_deadline(rig.now),
            Some(rig.now + STATUS_SETTLE),
            "paused: one look once the pause's position is taken"
        );
        rig.wait(STATUS_SETTLE);
        assert_eq!(
            rig.app.next_deadline(rig.now),
            None,
            "paused: the overlay stays and nothing moves"
        );
        rig.key(Key::Back);
        assert!(!rig.overlay(), "Back closes it while paused");
        assert_eq!(rig.app.next_deadline(rig.now), None);
        rig.key(Key::Select); // play
        assert_eq!(
            rig.app.next_deadline(rig.now),
            Some(rig.now + STATUS_SETTLE)
        );
        rig.wait(STATUS_SETTLE);
        assert_eq!(
            rig.app.next_deadline(rig.now),
            Some(rig.now + STATUS_SAMPLE)
        );
        rig.wait(OVERLAY_TIMEOUT_PLAYING);
        assert!(!rig.overlay());
    }

    /// The progress is asked for while the overlay shows the file playing, every
    /// [`STATUS_SAMPLE`], and once after a key or an event; a hidden overlay, or a paused one
    /// once its pause is sampled, asks nothing however long it waits.
    #[test]
    fn a_hidden_or_paused_overlay_asks_no_progress() {
        let progress = |r: &[Request]| {
            r.iter()
                .filter(|r| matches!(r, Request::Playback(PlaybackRequest::Progress { .. })))
                .count()
        };
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        assert!(rig.overlay());
        rig.now += STATUS_SAMPLE;
        assert_eq!(progress(&rig.app.update(rig.now)), 1, "shown and playing");
        rig.update();
        assert_eq!(progress(&rig.app.update(rig.now)), 0, "just answered");
        rig.wait(OVERLAY_TIMEOUT_PLAYING);
        assert!(!rig.overlay());
        // the model's first look at each later time
        for _ in 0..3 {
            rig.now += STATUS_SAMPLE * 2;
            assert_eq!(progress(&rig.app.update(rig.now)), 0, "hidden");
        }
        // a pause opens the overlay and is sampled, at once and a grain later; then nothing
        // moves
        rig.key(Key::Pause);
        assert!(rig.overlay());
        assert_eq!(
            rig.app.shown_progress().map(|p| p.state),
            Some(PlayState::Paused)
        );
        rig.now += STATUS_SETTLE;
        assert_eq!(progress(&rig.app.update(rig.now)), 1, "the grain later");
        rig.update();
        for _ in 0..3 {
            rig.now += STATUS_SAMPLE * 2;
            assert_eq!(progress(&rig.app.update(rig.now)), 0, "paused");
        }
        // hidden while paused: still nothing
        rig.key(Key::Back);
        assert!(!rig.overlay());
        rig.now += STATUS_SAMPLE * 2;
        assert_eq!(progress(&rig.app.update(rig.now)), 0, "paused and hidden");
        // a key asks once, whatever shows
        rig.app
            .handle_event(key_event(Key::Info, KeyState::Pressed), rig.now);
        assert_eq!(progress(&rig.app.update(rig.now)), 1, "after a key");
    }

    /// A seek while paused: the core's answer right after `Seeked` may predate the seek (its
    /// player takes the position every `POSITION_GRAIN`), here the position before it; the
    /// model asks once more a grain later, so the new position shows with no key.
    #[test]
    fn a_seek_while_paused_shows_its_position_without_a_key() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(30));
        rig.key(Key::Pause);
        rig.wait(STATUS_SETTLE);
        assert_eq!(rig.app.next_deadline(rig.now), None, "paused and settled");
        let before = *rig.app.shown_progress().expect("a sample");
        assert_eq!(
            (before.state, before.position),
            (PlayState::Paused, Duration::from_secs(30))
        );
        rig.key(Key::FastForward);
        // the answer to the resample at `Seeked`, as the core's may be: taken before the seek
        let session = rig.core.session().expect("a session");
        rig.deliver(vec![CoreEvent::Playback(PlaybackEvent::Progress {
            session,
            progress: before,
        })]);
        assert_eq!(
            rig.app.shown_progress().map(|p| p.position),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            rig.app.next_deadline(rig.now),
            Some(rig.now + STATUS_SETTLE),
            "one look a grain after the seek, though paused"
        );
        rig.wait(STATUS_SETTLE);
        assert_eq!(
            rig.app.shown_progress().map(|p| (p.state, p.position)),
            Some((PlayState::Paused, Duration::from_secs(40)))
        );
        assert_eq!(rig.app.next_deadline(rig.now), None, "then nothing");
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
