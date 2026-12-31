// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The barebones UI's model and update: four screens, the file list, playback, the settings
//! (their screen's model is [`crate::settings`]) and power, and their focus. The core's events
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
//! Keys, remote first (the playback screen's are the table in
//! docs/tern-shell/architecture.md, which `tests::the_key_table_in_the_docs_is_the_code_s`
//! holds to this code):
//! - File list: Up and Down move (Page and Channel keys by a page), OK or Right opens a folder
//!   or plays a file, Back or Left goes up a folder, up to the three places; below them,
//!   "Settings" opens the settings, whose Back at the top returns here, and "Power" its
//!   screen.
//! - Library ([`crate::library`]): below the places, the films and TV the core recognised,
//!   each kind's "Resume", "Recently added" and "All" pages; an item plays by its id, from
//!   where it stopped (the core's), and the playback screen returns here.
//! - Power: Up and Down choose between rebooting and shutting the box down, and updating the
//!   library; OK asks the core for it (`tern_api::power`, a file playing stopped by the core
//!   first; `LibraryRequest::Scan`, its counts shown on its row), Back, Left or Exit return
//!   to the list. Opening the screen and OK on a row are two presses, so no single key ends
//!   the box. The core's answer shows as a message over the list.
//! - Playback, the skips (the user, 2026-12-13): at every press, held ones too (a held key at
//!   most every [`SEEK_REPEAT_INTERVAL`]), whatever shows, Left and Right seek 10 s, Up goes
//!   to the next chapter and Down to the start of this one (or the one before, in its first
//!   5 s), the setting's step each way in a file without chapters; fast forward and rewind seek 10 s, skip
//!   forward and back 60 s. A skip brings up only the thin bar (the position, the duration,
//!   the chapter after a chapter step), which takes no key and goes [`BAR_TIMEOUT`] after the
//!   last skip; the position it shows is where the skips go, at once
//!   ([`App::shown_position`]), until the core's progress shows them landed.
//! - Playback, the overlay (the status rows, the progress and a legend of the keys): a pause
//!   brings it up (OK or Play/Pause while playing, Pause, or the core's pause at the TV's
//!   standby) and it stays while paused; resumed (OK, Play, Play/Pause), it goes
//!   [`OVERLAY_TIMEOUT_PLAYING`] after, skips not keeping it. Info (or Menu) shows it without
//!   pausing, or hides it; the subtitle and audio keys (or yellow and green) step the tracks
//!   and show it, for the row they changed; the blue key lists the subtitles over the video
//!   ([`crate::subtitles`]), where more can be got online. It has no focus: every control it
//!   had is a key (the buttons it had until 2026-12-13 took Left and Right from the skips).
//!   Back hides it; with it hidden, Back stops and returns to the list, the bar showing or
//!   not. Stop stops at once. The other keys do nothing here.
//! - Opening a file shows the overlay ("Opening…") for its 5 s.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tern_api::browse::{
    BrowseEvent, BrowseRequest, Entry, EntryKind, ListError, ListId, Listing, Root,
};
use tern_api::input::{InputEvent, Key, KeyState};
use tern_api::library::{ItemId, LibraryEvent, LibraryRequest};
use tern_api::playback::status::{
    Chapter, Decoding, Media, Monotonic, Output, POSITION_GRAIN, Progress,
};
use tern_api::playback::tracks::{AudioState, SubtitleState};
use tern_api::playback::{
    ChapterStep, End, Failure, FailureKind, PlaybackEvent, PlaybackRequest, SessionId,
};
use tern_api::power::{PowerEvent, PowerRequest};
use tern_api::settings::{SettingsEvent, SettingsId, Snapshot};
use tern_api::setup::SetupEvent;
use tern_api::sources::SourcesEvent;
use tern_api::subtitles::{FindId, SubtitlesRequest};
use tern_api::tv::TvEvent;
use tern_api::{CoreEvent, Request};

use crate::library::{Outcome, Shelves};
use crate::media;
use crate::settings::{Catalogue, Nav};
use crate::subtitles::Menu;

/// The top list's row below the places.
pub const LIBRARY_LABEL: &str = "Library";
/// The top list's row below the library.
pub const SETTINGS_LABEL: &str = "Settings";
/// The top list's last row, below the settings.
pub const POWER_LABEL: &str = "Power";
/// The power screen's rows, in order; "Update library" ([`UPDATE_LIBRARY_LABEL`]) after them.
pub const POWER_ROWS: [PowerRequest; 2] = [PowerRequest::Reboot, PowerRequest::ShutDown];
/// The power screen's last row: a scan of every place (`LibraryRequest::Scan`).
pub const UPDATE_LIBRARY_LABEL: &str = "Update library";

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
/// The thin bar shows this long after the last skip, or after the last of its seeks landed
/// (a slow seek keeps it up until the picture is there).
pub const BAR_TIMEOUT: Duration = Duration::from_secs(3);
/// Skips whose seeks haven't all been answered this long after the last was asked are given
/// up on (an answer lost): the bar and the next skip go by the core's progress again. The
/// player gives a seek 10 s.
pub const SKIP_TRUST: Duration = Duration::from_secs(12);
/// The core's chapter rule (`tern_api::playback::ChapterStep`; the architecture's
/// `chapters`), to show where a chapter step goes before the core has carried it out: a step
/// back within this much of a chapter's start goes to the one before. Shown only: the core's
/// own position replaces it once the seek has landed.
const CHAPTER_RESTART: Duration = Duration::from_secs(5);
/// A position this much before a chapter's start counts as in it (the core's rule).
const CHAPTER_SLACK: Duration = Duration::from_millis(500);
/// A chapter step in a file with fewer than two chapters, until the core has said the file's
/// (`Media::step_without_chapters`).
const NO_CHAPTERS_STEP: Duration = Duration::from_secs(5 * 60);

/// The words for a file the core stopped because the TV no longer takes its mode.
const MODE_GONE: &str = "the TV no longer takes its mode";
/// The words for a file the core stopped by its TV policies (their defaults: the TV's standby
/// stops the file at once, another source once it has settled).
const TV_STANDBY: &str = "the TV went to standby";
const SOURCE_LOST: &str = "the TV switched to another input";
/// The words for a file ended because the player got stuck (a thread of it left behind):
/// the core restarts the program a few seconds after this end.
pub const PLAYER_STUCK: &str = "The player got stuck: Tern is restarting";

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
    Library,
    Playback,
    Settings,
    Power,
}

/// A skip: Left and Right, the seek keys, a chapter step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skip {
    /// By this many milliseconds, back when negative.
    By(i64),
    Chapter(ChapterStep),
}

/// Skips asked for whose seeks the core hasn't shown landed yet: where they go, so the bar
/// and the overlay show it at once, and the next skip goes on from there (the player carries
/// out each from where the one before it landed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Skips {
    /// Where playback is once they have landed, as far as the UI can tell: the position when
    /// the first was asked, moved by each (a chapter step by the core's rule), within the file.
    target: Duration,
    /// Asked and not yet answered `Seeked` (or refused).
    in_flight: u32,
    /// When the last was asked.
    asked: Duration,
    /// Once all have landed: a progress taken in from this time on shows where they went
    /// ([`STATUS_SETTLE`] after the last `Seeked`, as the API says of a seek's position).
    trusted_from: Option<Duration>,
}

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
    /// When a key last brought up the overlay (or kept it up): it goes
    /// [`OVERLAY_TIMEOUT_PLAYING`] after, unless paused.
    pub(crate) overlay_from: Duration,
    /// When the thin bar was last brought up (a skip, or a skip's seek landing while it
    /// showed); it goes [`BAR_TIMEOUT`] after.
    bar_from: Option<Duration>,
    /// The last skip was a chapter step: the bar says the chapter.
    bar_chapter: bool,
    /// Skips not yet seen landed.
    skips: Option<Skips>,
    pub(crate) message: Option<(String, Duration)>,
    pub(crate) last_seek: Option<Duration>,
    /// The name of the file or item being played (the overlay's title).
    pub(crate) playing: Option<String>,
    /// The screen the playback screen returns to: the list, or the library.
    return_to: Screen,
    /// The library screen's place, and the scan's counts.
    pub(crate) shelves: Shelves,
    /// The session the model opened last, until its end: only its events are taken.
    session: Option<SessionId>,
    /// What its events said.
    phase: Phase,
    /// What the session's events said of its file: what it is and how it plays.
    pub(crate) facts: Facts,
    /// The last session id minted ([`SessionId`]: a new one at each open).
    last_session: u64,
    /// The subtitles' list over the video, while it is open.
    pub(crate) subtitles: Option<Menu>,
    /// The last id minted for a request about subtitles online ([`FindId`]).
    last_find: u64,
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
    /// The power screen's focused row ([`POWER_ROWS`]).
    pub(crate) power_focus: usize,
    /// The power request asked and not refused: none other is asked meanwhile.
    pub(crate) power_asked: Option<PowerRequest>,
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
            overlay_from: Duration::ZERO,
            bar_from: None,
            bar_chapter: false,
            skips: None,
            message: None,
            last_seek: None,
            playing: None,
            return_to: Screen::Files,
            shelves: Shelves::default(),
            session: None,
            phase: Phase::Opening,
            facts: Facts::default(),
            last_session: 0,
            subtitles: None,
            last_find: 0,
            sampled: None,
            resample: false,
            settle: None,
            values: settings.pages(),
            settings: Nav::new(),
            last_list: 0,
            last_settings: 0,
            power_focus: 0,
            power_asked: None,
        }
    }

    /// The settings as the core last sent them.
    pub fn settings(&self) -> &Snapshot {
        &self.values
    }

    /// The top list's rows: the places, then the library, the settings and power.
    pub(crate) fn top_rows(&self) -> usize {
        self.roots.len() + 3
    }

    /// The power screen's rows: [`POWER_ROWS`], then "Update library".
    pub(crate) fn power_rows(&self) -> usize {
        POWER_ROWS.len() + 1
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    /// Whether the overlay shows at `now`: brought up by a key in the last 5 s, or by pausing
    /// (it stays while paused).
    pub fn overlay_visible(&self, now: Duration) -> bool {
        self.screen == Screen::Playback
            && self.overlay_open
            && (self.phase == Phase::Paused
                || now.saturating_sub(self.overlay_from) < OVERLAY_TIMEOUT_PLAYING)
    }

    /// Whether the thin bar is up at `now`: a skip in the last [`BAR_TIMEOUT`] (or a skip's
    /// seek landing then). The overlay, when it shows too, is drawn instead: it has the bar.
    pub fn bar_visible(&self, now: Duration) -> bool {
        self.screen == Screen::Playback
            && self
                .bar_from
                .is_some_and(|t| now.saturating_sub(t) < BAR_TIMEOUT)
    }

    /// The bar says the chapter: the last skip was a chapter step.
    pub fn bar_shows_chapter(&self) -> bool {
        self.bar_chapter
    }

    /// An event from the core: keys drive the screens; a listing fills its folder; the
    /// settings' changes replace the snapshot shown; the playback session's events move the
    /// playback screen (pausing opens the overlay; the end returns to the list, saying why
    /// when it wasn't asked for). The core applies its own policies: the TV's standby and
    /// another source stop the file (by default), a file whose mode the TV no longer takes
    /// stops; the model learns of them from the session's events. Returns what to ask of the
    /// core, in order.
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
                self.values = settings.pages();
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
            CoreEvent::Power(e) => {
                self.power_answer(e, now);
                Vec::new()
            }
            CoreEvent::Library(e) => self.library_event(e, now),
            // the text UI has no media sources' page: it asks for none, so none is answered
            CoreEvent::Sources(SourcesEvent::Sources { .. } | SourcesEvent::Changed) => Vec::new(),
            // (the backups are the GPU UI's Settings')
            CoreEvent::Backup(_) => Vec::new(),
            // nor a setup screen (the GPU UI's first-boot wizard): it asks for none either
            CoreEvent::Setup(
                SetupEvent::Started { .. }
                | SetupEvent::Ended { .. }
                | SetupEvent::Section { .. }
                | SetupEvent::Done { .. }
                | SetupEvent::Ssh { .. }
                | SetupEvent::WireGuard { .. }
                | SetupEvent::Refused { .. },
            ) => Vec::new(),
            // the subtitles' list asked for it; nobody's once that is closed
            CoreEvent::Subtitles(e) => {
                if let Some(menu) = &mut self.subtitles {
                    menu.event(e);
                }
                Vec::new()
            }
        }
    }

    /// The core's library news: the library screen's, and a refused `Play` of the item the
    /// playback screen opened (back with why) or another refusal (said over the list).
    fn library_event(&mut self, e: LibraryEvent, now: Duration) -> Vec<Request> {
        if let LibraryEvent::Refused { request, refusal } = &e {
            let why = crate::library::library_failure(refusal);
            match request {
                LibraryRequest::Play { session, .. } => {
                    if self.session == Some(*session) {
                        self.session = None;
                        let name = self.playing_name();
                        self.leave_with(format!("Could not play {name}: {why}"), now);
                    }
                }
                LibraryRequest::Row { .. }
                | LibraryRequest::All { .. }
                | LibraryRequest::SetWatched { .. }
                | LibraryRequest::ClearResume { .. }
                | LibraryRequest::Remove { .. }
                | LibraryRequest::SetSeasonWatched { .. }
                | LibraryRequest::RemoveSeason { .. }
                | LibraryRequest::Artwork { .. }
                | LibraryRequest::SetArtwork { .. }
                | LibraryRequest::ResetArtwork
                | LibraryRequest::CheckStore
                | LibraryRequest::RepairStore
                | LibraryRequest::Scan
                | LibraryRequest::Places { .. }
                | LibraryRequest::SetPlace { .. }
                | LibraryRequest::Picture { .. }
                | LibraryRequest::Episodes { .. }
                | LibraryRequest::Details { .. }
                | LibraryRequest::Explore { .. }
                | LibraryRequest::ExploreDetails { .. }
                | LibraryRequest::Search { .. }
                | LibraryRequest::RequestTitle { .. }
                | LibraryRequest::RequestSeasons { .. }
                | LibraryRequest::ArrStatus { .. }
                | LibraryRequest::ArrHookPreview { .. }
                | LibraryRequest::ArrHookInstall { .. }
                | LibraryRequest::ArrHookRemove { .. }
                | LibraryRequest::ArrTitleState { .. }
                | LibraryRequest::ArrChoices { .. }
                | LibraryRequest::FileInfo { .. } => {
                    self.message = Some((why, now + MESSAGE_TIMEOUT));
                }
            }
        }
        // said over the list, as a refusal is
        if let LibraryEvent::Arrived { arrival } = &e {
            self.message = Some((
                crate::library::arrival_words(arrival),
                now + MESSAGE_TIMEOUT,
            ));
        }
        self.shelves.event(e)
    }

    /// The core's answer to a power request: said over the list (the playback screen, if it
    /// showed, has gone with the file's end). Refused, the request may be asked again.
    fn power_answer(&mut self, e: PowerEvent, now: Duration) {
        let message = match e {
            PowerEvent::Accepted { request } => media::power_under_way(request),
            PowerEvent::Refused { request, refusal } => {
                if self.power_asked == Some(request) {
                    self.power_asked = None;
                }
                media::power_refused(request, refusal)
            }
        };
        self.message = Some((message, now + MESSAGE_TIMEOUT));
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
            PlaybackEvent::Seeked { .. } => {
                if let Some(s) = &mut self.skips {
                    s.in_flight = s.in_flight.saturating_sub(1);
                    if s.in_flight == 0 {
                        s.trusted_from = Some(now + STATUS_SETTLE);
                    }
                }
                // the bar shows where the picture landed for its while
                if self.bar_visible(now) {
                    self.bar_from = Some(now);
                }
                self.clock_moved(now);
            }
            PlaybackEvent::Ended { end, .. } => self.ended(end, now),
            PlaybackEvent::Refused { request, refusal } => match request {
                // the file never opened: back to the list, saying why
                PlaybackRequest::Open { .. } => {
                    let name = self.playing_name();
                    let why = media::playback_refusal(refusal);
                    self.session = None;
                    self.leave_with(format!("Could not play {name}: {why}"), now);
                }
                // a refused skip goes nowhere: the position shown takes it back (a chapter
                // step's can't be taken back exactly: the core's progress puts it right once
                // the others have landed)
                PlaybackRequest::SeekBy { millis, .. } => self.skip_refused(Some(millis), now),
                PlaybackRequest::Chapter { .. } => self.skip_refused(None, now),
                // a refused transport or track request changes nothing (as before, when the
                // player dropped it without a word); a refused progress is asked again. A
                // `Stop` is refused only once its session has ended anyway (`NotCurrent`,
                // `NoPlayer`): the player never refuses one, nor the link (`tern_api::ui`), so
                // the list shown at once by `leave_playback` never hides a file playing on
                PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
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
            PlaybackEvent::SubtitleTracks { tracks, .. } => {
                if let Some(m) = &mut self.facts.media {
                    m.subtitles = tracks;
                }
            }
            PlaybackEvent::Progress { progress, .. } => {
                self.sampled = Some((progress, now));
                self.resample = false;
                // taken once the skips have landed: the core's position from now on
                if self
                    .skips
                    .is_some_and(|s| s.in_flight == 0 && s.trusted_from.is_some_and(|t| now >= t))
                {
                    self.skips = None;
                }
            }
        }
    }

    /// A skip the core refused: one less on its way, and a seek's distance taken back.
    fn skip_refused(&mut self, millis: Option<i64>, now: Duration) {
        let end = self.duration();
        if let Some(s) = &mut self.skips {
            s.in_flight = s.in_flight.saturating_sub(1);
            if let Some(m) = millis {
                s.target = moved_by(s.target, -m, end);
            }
            if s.in_flight == 0 {
                s.trusted_from = Some(now);
            }
        }
        self.resample = true;
    }

    /// The file's duration, when the core said it.
    fn duration(&self) -> Option<Duration> {
        self.facts.media.as_deref().and_then(|m| m.duration)
    }

    /// The file's chapters, as the core said them (none before it did).
    fn chapters(&self) -> &[Chapter] {
        self.facts
            .media
            .as_deref()
            .map_or(&[], |m| m.chapters.as_slice())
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
        self.back_to_the_list();
    }

    /// From the playback screen to the list (or the library it was played from), nothing of
    /// it left to show.
    fn back_to_the_list(&mut self) {
        self.screen = self.return_to;
        self.overlay_open = false;
        self.bar_from = None;
        self.skips = None;
        // a search for subtitles ends with the session: the core stops it
        self.subtitles = None;
    }

    /// The session ended: back to the list at the same entry (if the playback screen still
    /// shows), saying why when the person didn't ask for it. The program's restart (the
    /// player got stuck) is said wherever the person is: the list shows it.
    fn ended(&mut self, end: End, now: Duration) {
        self.session = None;
        let name = self.playing_name();
        let restart = matches!(
            end,
            End::Failed(Failure {
                kind: FailureKind::LeftBehind,
                ..
            })
        );
        let message = match end {
            End::Finished | End::Stopped | End::Replaced => None,
            End::ModeGone => Some(format!("Stopped {name}: {MODE_GONE}")),
            End::TvStandby => Some(format!("Stopped {name}: {TV_STANDBY}")),
            End::SourceLost => Some(format!("Stopped {name}: {SOURCE_LOST}")),
            End::Failed(Failure {
                kind: FailureKind::LeftBehind,
                ..
            }) => Some(PLAYER_STUCK.to_string()),
            End::Failed(failure) => Some(format!(
                "Could not play {name}: {}",
                media::playback_failure(failure)
            )),
        };
        if self.screen != Screen::Playback && !restart {
            return;
        }
        if let Some(m) = message {
            self.message = Some((m, now + MESSAGE_TIMEOUT));
        }
        if self.screen == Screen::Playback {
            self.back_to_the_list();
        }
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
            Screen::Library => self.library_key(key, state, now),
            Screen::Settings => self.settings_key(key),
            Screen::Power => self.power_key(key, state),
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

    // --- the library ---

    /// A key on the library screen ([`crate::library`]).
    fn library_key(&mut self, key: Key, state: KeyState, now: Duration) -> Vec<Request> {
        match self.shelves.key(key, state == KeyState::Pressed) {
            Outcome::Nothing => Vec::new(),
            Outcome::Ask(requests) => requests,
            Outcome::Play(item, name) => self.play_item(item, name, now),
            Outcome::Leave => {
                self.screen = Screen::Files;
                Vec::new()
            }
        }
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

    // --- power ---

    /// A key on the power screen: Up and Down choose, OK asks the core (once: not again
    /// until it is refused), Back returns to the list.
    fn power_key(&mut self, key: Key, state: KeyState) -> Vec<Request> {
        let pressed = state == KeyState::Pressed;
        match key {
            Key::Up => self.power_focus = self.power_focus.saturating_sub(1),
            Key::Down => self.power_focus = (self.power_focus + 1).min(self.power_rows() - 1),
            // "Update library": the core scans (a scan running already is that one)
            Key::Select if pressed && self.power_focus == POWER_ROWS.len() => {
                return vec![LibraryRequest::Scan.into()];
            }
            Key::Select if pressed && self.power_asked.is_none() => {
                if let Some(&request) = POWER_ROWS.get(self.power_focus) {
                    self.power_asked = Some(request);
                    return vec![request.into()];
                }
            }
            Key::Back | Key::Left | Key::Exit if pressed => self.screen = Screen::Files,
            // nothing else here: no play key, no Right, ends the box
            Key::Select
            | Key::Right
            | Key::Back
            | Key::Left
            | Key::Exit
            | Key::PageUp
            | Key::PageDown
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::Play
            | Key::PlayPause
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
                    self.screen = Screen::Library;
                    // the menu, where it was left
                    self.shelves.open = None;
                    self.shelves.actions = None;
                    self.shelves.explore = None;
                } else if self.root_focus == self.roots.len() + 1 {
                    self.screen = Screen::Settings;
                    self.settings = Nav::new();
                } else if self.root_focus == self.roots.len() + 2 {
                    self.screen = Screen::Power;
                    self.power_focus = 0;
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
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let session = self.begin(name, Screen::Files, now);
        // the core gives the player the settings before it opens the file
        vec![
            PlaybackRequest::Open { session, path }.into(),
            PlaybackRequest::Play { session }.into(),
        ]
    }

    /// A library item played: the core opens its file, from where it stopped.
    fn play_item(&mut self, item: ItemId, name: String, now: Duration) -> Vec<Request> {
        let session = self.begin(name, Screen::Library, now);
        vec![
            LibraryRequest::Play { session, item }.into(),
            PlaybackRequest::Play { session }.into(),
        ]
    }

    /// A new session, the playback screen showing it opening; it returns to `back`.
    fn begin(&mut self, name: String, back: Screen, now: Duration) -> SessionId {
        self.last_session += 1;
        let session = SessionId(self.last_session);
        self.screen = Screen::Playback;
        self.return_to = back;
        self.playing = Some(name);
        self.session = Some(session);
        self.phase = Phase::Opening;
        self.facts = Facts::default();
        self.subtitles = None;
        self.overlay_open = true;
        self.overlay_from = now;
        self.bar_from = None;
        self.bar_chapter = false;
        self.skips = None;
        self.sampled = None;
        self.settle = None;
        session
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

    /// Brings up the overlay, or keeps it up: for [`OVERLAY_TIMEOUT_PLAYING`] from now, or
    /// while paused.
    fn show_overlay(&mut self, now: Duration) {
        self.overlay_open = true;
        self.overlay_from = now;
    }

    /// A key on the playback screen (the module's comment; held ones come as `Repeated`,
    /// releases don't come here). The skips act at every press and repeat, whatever shows;
    /// the other keys at a press only.
    fn playback_key(&mut self, key: Key, state: KeyState, now: Duration) -> Vec<Request> {
        let pressed = state == KeyState::Pressed;
        if let Some(menu) = &mut self.subtitles
            && !matches!(key, Key::Play | Key::Pause | Key::PlayPause | Key::Stop)
        {
            let tracks = self
                .facts
                .media
                .as_deref()
                .map_or(&[][..], |m| m.subtitles.as_slice());
            let outcome = menu.key(key, pressed, tracks, &mut self.last_find);
            if outcome.close {
                self.subtitles = None;
            }
            return outcome.requests;
        }
        // show what the key did at once
        self.resample = true;
        let small = millis(SEEK_SMALL);
        let big = millis(SEEK_BIG);
        match key {
            Key::Left | Key::Rewind => self.skip(Skip::By(-small), state, now),
            Key::Right | Key::FastForward => self.skip(Skip::By(small), state, now),
            Key::SkipBackward => self.skip(Skip::By(-big), state, now),
            Key::SkipForward => self.skip(Skip::By(big), state, now),
            Key::Up => self.skip(Skip::Chapter(ChapterStep::Next), state, now),
            Key::Down => self.skip(Skip::Chapter(ChapterStep::Previous), state, now),
            // OK pauses or resumes; a pause brings up the overlay, which stays while paused,
            // and a resume keeps it up its while
            Key::Select | Key::PlayPause if pressed => {
                self.show_overlay(now);
                self.toggle()
            }
            Key::Pause if pressed => {
                self.show_overlay(now);
                self.ask(|session| PlaybackRequest::Pause { session })
            }
            // Play while playing changes nothing the screen shows
            Key::Play if pressed => {
                if self.phase != Phase::Playing {
                    self.show_overlay(now);
                }
                self.ask(|session| PlaybackRequest::Play { session })
            }
            Key::Stop if pressed => self.leave_playback(),
            // Back hides the overlay; with it hidden (the bar takes no key) it stops
            Key::Back | Key::Exit if pressed => {
                if self.overlay_visible(now) {
                    self.overlay_open = false;
                    Vec::new()
                } else {
                    self.leave_playback()
                }
            }
            // Info shows the overlay without pausing, or hides it
            Key::Info | Key::Menu if pressed => {
                if self.overlay_visible(now) {
                    self.overlay_open = false;
                } else {
                    self.show_overlay(now);
                }
                Vec::new()
            }
            // the remote's subtitle key or yellow, its language key or green; the overlay
            // comes up to show what was chosen
            Key::Subtitle | Key::Yellow if pressed => {
                self.show_overlay(now);
                self.ask(|session| PlaybackRequest::CycleSubtitles { session })
            }
            Key::Audio | Key::Green if pressed => {
                self.show_overlay(now);
                self.ask(|session| PlaybackRequest::CycleAudio { session })
            }
            Key::Blue if pressed => self.open_subtitles(),
            // the rest do nothing here, nor the keys above when held: what shows stays
            Key::Select
            | Key::PlayPause
            | Key::Pause
            | Key::Play
            | Key::Stop
            | Key::Back
            | Key::Exit
            | Key::Info
            | Key::Menu
            | Key::Subtitle
            | Key::Yellow
            | Key::Audio
            | Key::Green
            | Key::Number(_)
            | Key::Red
            | Key::Blue
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::PageUp
            | Key::PageDown
            | Key::Power => Vec::new(),
        }
    }

    /// The subtitles' list over the video; whether more can be got online is asked with it.
    fn open_subtitles(&mut self) -> Vec<Request> {
        let Some(session) = self.session else {
            return Vec::new();
        };
        self.overlay_open = false;
        self.bar_from = None;
        self.last_find += 1;
        let id = FindId(self.last_find);
        let shows = self.facts.subtitles.as_ref().map(|s| s.selection);
        self.subtitles = Some(Menu::open(session, shows, id));
        vec![SubtitlesRequest::Offer { id }.into()]
    }

    /// A skip: asked of the core (a held key at most every [`SEEK_REPEAT_INTERVAL`]), the
    /// thin bar brought up, and where it goes shown at once. Whatever shows, the overlay
    /// included, takes no part: it stays as it was.
    fn skip(&mut self, skip: Skip, state: KeyState, now: Duration) -> Vec<Request> {
        self.bar_from = Some(now);
        self.bar_chapter = matches!(skip, Skip::Chapter(_));
        if !self.seek_allowed(state, now) {
            return Vec::new();
        }
        let Some(session) = self.session else {
            return Vec::new();
        };
        let from = self.skip_from(now);
        let end = self.duration();
        let target = match skip {
            Skip::By(m) => moved_by(from, m, end),
            Skip::Chapter(step) => {
                let media = self.facts.media.as_deref();
                let without = media.map_or(NO_CHAPTERS_STEP, |m| m.step_without_chapters);
                chapter_target(self.chapters(), from, step, without, end)
            }
        };
        let s = self.skips.get_or_insert(Skips {
            target,
            in_flight: 0,
            asked: now,
            trusted_from: None,
        });
        s.target = target;
        s.in_flight += 1;
        s.asked = now;
        s.trusted_from = None;
        let request = match skip {
            Skip::By(millis) => PlaybackRequest::SeekBy { session, millis },
            Skip::Chapter(step) => PlaybackRequest::Chapter { session, step },
        };
        vec![request.into()]
    }

    /// Where a skip asked now goes from: where the skips on their way go, or where playback
    /// is by the core's last progress (moved on by the time since, while it played: the
    /// link's clock is the player's).
    fn skip_from(&mut self, now: Duration) -> Duration {
        if let Some(s) = self.skips {
            if now.saturating_sub(s.asked) < SKIP_TRUST {
                return s.target;
            }
            self.skips = None;
        }
        let end = self.duration();
        self.sampled.as_ref().map_or(Duration::ZERO, |(p, _)| {
            p.position_at(Monotonic::from_duration(now), end)
        })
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
        self.back_to_the_list();
        self.ask(|session| PlaybackRequest::Stop { session })
    }

    /// The time: the overlay, the bar and messages time out, and skips whose answers never
    /// came are given up ([`SKIP_TRUST`]). Asks for the session's progress (the core answers
    /// at once) when a key or an event made it stale, once more [`STATUS_SETTLE`] after an
    /// event that moved the clock, and while the overlay or the bar shows the file playing,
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
        if self.bar_from.is_some() && !self.bar_visible(now) {
            self.bar_from = None;
        }
        if self
            .skips
            .is_some_and(|s| now.saturating_sub(s.asked) >= SKIP_TRUST)
        {
            self.skips = None;
        }
        let showing = self.overlay_visible(now) || self.bar_visible(now);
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

    /// Where the overlay and the bar say playback is: where the skips asked for go, at once,
    /// until the core's progress shows them landed; else the progress as last asked for (none
    /// before the first answer).
    pub fn shown_position(&self) -> Option<Duration> {
        match self.skips {
            Some(s) => Some(s.target),
            None => self.shown_progress().map(|p| p.position),
        }
    }

    /// The chapter [`App::shown_position`] is in (an index into the file's chapters), by the
    /// core's rule while skips are on their way, else as its progress said.
    pub fn shown_chapter(&self) -> Option<u32> {
        match self.skips {
            Some(s) => chapter_index(self.chapters(), s.target).and_then(|i| u32::try_from(i).ok()),
            None => self.shown_progress().and_then(|p| p.chapter),
        }
    }

    /// The file's name, for titles and messages.
    pub fn playing_name(&self) -> String {
        self.playing.clone().unwrap_or_default()
    }

    /// When the caller should look again (call `update` and redraw if the view changed),
    /// though no input comes: an overlay, the bar or a message timing out, their clock. A
    /// listing on its way and the session's events wake the loop themselves.
    pub fn next_deadline(&self, now: Duration) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        let mut consider = |t: Duration| next = Some(next.map_or(t, |n: Duration| n.min(t)));
        if let Some((_, until)) = &self.message {
            consider(*until);
        }
        if self.screen != Screen::Playback {
            return next;
        }
        // the one look after an event that moved the clock, whatever shows
        if let Some(t) = self.settle {
            consider(t.max(now));
        }
        // a paused overlay stays, and its status doesn't move
        let overlay = self.overlay_visible(now);
        if overlay && self.phase != Phase::Paused {
            consider(self.overlay_from + OVERLAY_TIMEOUT_PLAYING);
        }
        // the bar's end, unless a paused overlay is over it (that stays, and the bar's end
        // changes nothing on screen)
        let paused_overlay = overlay && self.phase == Phase::Paused;
        if let Some(t) = self.bar_from
            && self.bar_visible(now)
            && !paused_overlay
        {
            consider(t + BAR_TIMEOUT);
        }
        if (overlay || self.bar_visible(now)) && self.phase != Phase::Paused {
            let at = self
                .sampled
                .as_ref()
                .map_or(now, |(_, at)| *at + STATUS_SAMPLE);
            consider(at.max(now));
        }
        next
    }
}

/// Seconds as the milliseconds a seek asks for.
fn millis(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

/// `from` moved by `millis` (back when negative), within the file: not before its start, nor
/// past `end` when the core said the duration.
fn moved_by(from: Duration, millis: i64, end: Option<Duration>) -> Duration {
    let by = Duration::from_millis(millis.unsigned_abs());
    let to = if millis < 0 {
        from.saturating_sub(by)
    } else {
        from.saturating_add(by)
    };
    end.map_or(to, |e| to.min(e))
}

/// The chapter `at` is in, by the core's rule: none with fewer than two chapters, or before
/// the first; a position just short of a chapter's start counts as in it.
fn chapter_index(chapters: &[Chapter], at: Duration) -> Option<usize> {
    if chapters.len() < 2 {
        return None;
    }
    let at = at.saturating_add(CHAPTER_SLACK);
    chapters.iter().rposition(|c| c.start <= at)
}

/// Where a chapter step from `at` goes, by the core's rule (shown only; the core carries it
/// out): the next chapter's start; this one's, or the one before's in this one's first 5 s;
/// the file's start before the first and from its start; nowhere from the last, or to a
/// chapter past `end`; `without` each way with fewer than two chapters, on only while a whole
/// step is left.
fn chapter_target(
    chapters: &[Chapter],
    at: Duration,
    step: ChapterStep,
    without: Duration,
    end: Option<Duration>,
) -> Duration {
    if chapters.len() < 2 {
        let m = millis(without.as_secs_f64());
        return match step {
            ChapterStep::Next if end.is_some_and(|e| at + without > e) => at,
            ChapterStep::Next => moved_by(at, m, end),
            ChapterStep::Previous => moved_by(at, -m, end),
        };
    }
    let start = |i: usize| chapters.get(i).map(|c| c.start);
    let to = match (step, chapter_index(chapters, at)) {
        (ChapterStep::Next, None) => start(0),
        (ChapterStep::Next, Some(c)) => start(c + 1),
        (ChapterStep::Previous, None) => Some(Duration::ZERO),
        (ChapterStep::Previous, Some(c)) => start(c).map(|s| {
            if at.saturating_sub(s) >= CHAPTER_RESTART {
                s
            } else if c > 0 {
                start(c - 1).unwrap_or(s)
            } else {
                Duration::ZERO
            }
        }),
    };
    to.filter(|t| end.is_none_or(|e| *t <= e)).unwrap_or(at)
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
                Request::Playback(_)
                | Request::Settings(_)
                | Request::Power(_)
                | Request::Library(_)
                | Request::Sources(_)
                | Request::Setup(_)
                | Request::Backup(_)
                | Request::Subtitles(_) => None,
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
            let mut core = FakeCore::new();
            let now = Duration::from_secs(100);
            // the player's clock is the link's, as on the box
            core.set_clock(Monotonic::from_duration(now));
            Rig {
                app: App::new(FakeCore::roots(), core.settings()),
                core,
                now,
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

        /// The core's events to the model, which asks nothing for any of them but the
        /// library page it shows again when the core says it changed (carried out).
        fn deliver(&mut self, events: Vec<CoreEvent>) {
            let mut again = Vec::new();
            for e in events {
                let asked = self.app.handle_event(e, self.now);
                assert!(
                    asked.iter().all(|r| matches!(r, Request::Library(_))),
                    "an answer asks nothing: {asked:?}"
                );
                again.extend(asked);
            }
            if !again.is_empty() {
                self.chain(again);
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

        /// The TV goes to standby: the core's policy (its default) stops the current file.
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

    /// Power, the top list's last row: two presses to ask (the screen, then OK on a row), one
    /// request until it is refused, the core's answer said over the list; Back returns.
    #[test]
    fn power_opens_from_the_top_list_and_asks_once() {
        use tern_api::power::{PowerRefusal, PowerRequest};
        let mut rig = Rig::new();
        for _ in 0..5 {
            rig.key(Key::Down);
        }
        // Right opens it as it opens a place or the settings, asking nothing
        assert_eq!(rig.key(Key::Right), Vec::new());
        assert_eq!(rig.app.screen(), Screen::Power);
        rig.key(Key::Down);
        // Back returns, and the screen opens again on its first row
        assert!(rig.key(Key::Back).is_empty());
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.focus(), 5, "Power still focused");
        assert_eq!(
            rig.key(Key::Select),
            Vec::new(),
            "the screen opens, asks nothing"
        );
        assert_eq!(rig.app.screen(), Screen::Power);
        assert_eq!(rig.app.power_focus, 0);
        // no play key, Right or held OK asks anything
        for key in [Key::Play, Key::PlayPause, Key::Right, Key::Power, Key::Up] {
            assert!(rig.key(key).is_empty(), "{key:?}");
        }
        assert!(
            rig.event(InputEvent::key(Key::Select, KeyState::Repeated).into())
                .is_empty()
        );
        // refused by the system: said, and may be asked again
        let refusal = PowerRefusal::Failed { status: Some(1) };
        rig.core.refuse_power(Some(refusal));
        let reboot: Request = PowerRequest::Reboot.into();
        assert_eq!(rig.key(Key::Select), vec![reboot.clone()]);
        let said = rig.app.message.as_ref().map(|(m, _)| m.as_str());
        assert_eq!(
            said,
            Some("Could not reboot: the system refused (status 1)")
        );
        assert_eq!(rig.app.screen(), Screen::Power);
        // Shut down, accepted: said, and OK asks nothing more
        rig.core.refuse_power(None);
        rig.key(Key::Down);
        rig.key(Key::Down);
        rig.key(Key::Down);
        assert_eq!(
            rig.app.power_focus, 2,
            "three rows: Update library the last"
        );
        rig.key(Key::Up);
        assert_eq!(
            rig.key(Key::Select),
            vec![Request::Power(PowerRequest::ShutDown)]
        );
        assert_eq!(rig.core.power(), Some(PowerRequest::ShutDown));
        let said = rig.app.message.as_ref().map(|(m, _)| m.as_str());
        assert_eq!(said, Some("Shutting down…"));
        assert!(rig.key(Key::Select).is_empty(), "asked once");
        assert_eq!(rig.key(Key::Exit), Vec::new());
        assert_eq!(rig.app.screen(), Screen::Files);
    }

    impl Rig {
        /// An event whose requests (asking a page again) are carried out as the host does,
        /// with the core's answers, until nothing more is asked.
        fn chain(&mut self, first: Vec<Request>) {
            let mut asked = first;
            for _ in 0..8 {
                for r in asked.drain(..) {
                    self.core.send(r);
                }
                for e in self.core.take_ready() {
                    asked.extend(self.app.handle_event(e, self.now));
                }
                if asked.is_empty() {
                    return;
                }
            }
            panic!("the model keeps asking");
        }

        /// A key on the library screen, its requests carried out and answered.
        fn press(&mut self, key: Key) -> Vec<Request> {
            let requests = self
                .app
                .handle_event(key_event(key, KeyState::Pressed), self.now);
            self.chain(requests.clone());
            requests
        }

        fn page(&self) -> crate::view::FilesView {
            match crate::view::View::build(&self.app, self.now) {
                crate::view::View::Files(f) => f,
                crate::view::View::Playback(_)
                | crate::view::View::Bar(_)
                | crate::view::View::Subtitles(_)
                | crate::view::View::Settings(_) => panic!("not a list"),
            }
        }
    }

    /// The library, from the top list: its menu, a page, an item played by its id from
    /// where it stopped (less 5 s), Back from playback to the page, Back up to the top; an
    /// item's actions; a refused play said; "Update library" on the power screen.
    #[test]
    fn the_library_plays_items_by_id_and_every_page_is_left_by_back() {
        use tern_api::library::{Kind, LibraryError, Row};
        let mut rig = Rig::new();
        for _ in 0..3 {
            rig.press(Key::Down);
        }
        assert!(rig.press(Key::Select).is_empty());
        assert_eq!(rig.app.screen(), Screen::Library);
        // the eight pages, Explore's two, and TMDB's and MDBList's notices under them
        let menu = rig.page();
        assert_eq!(menu.rows.len(), 11);
        assert_eq!(menu.rows[2].label, "Films · Top of the year");
        assert_eq!(menu.rows[8].label, "Explore films");
        assert_eq!(menu.rows[9].label, "Explore TV");
        assert_eq!(menu.rows[10].label, tern_api::library::TMDB_NOTICE);
        assert_eq!(menu.rows[10].detail, tern_api::library::MDBLIST_NOTICE);
        assert!(!menu.rows[10].focused);
        // Films · Resume: the two films in progress, the last played first
        let asked = rig.press(Key::Select);
        assert!(matches!(
            asked.as_slice(),
            [Request::Library(LibraryRequest::Row {
                row: Row::Resume,
                kind: Kind::Films,
                limit: 50,
                ..
            })]
        ));
        let page = rig.page();
        assert_eq!(page.title, "Library › Films › Resume");
        let labels: Vec<_> = page.rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["Orbit Station 2049 (2019)", "Ten Lanterns (1999)"]);
        assert_eq!(page.rows[1].detail, "40:00 of 2:11:07");
        // OK plays Ten Lanterns: by its id, then play
        rig.press(Key::Down);
        let asked = rig.press(Key::Select);
        assert_eq!(
            asked,
            vec![
                LibraryRequest::Play {
                    session: S1,
                    item: ItemId(1)
                }
                .into(),
                play()
            ]
        );
        assert_eq!(rig.app.screen(), Screen::Playback);
        assert_eq!(rig.app.playing_name(), "Ten Lanterns (1999)");
        rig.wait(OPEN_TIME);
        assert_eq!(rig.state(), Some(PlayState::Playing));
        let at = rig.core.progress().map(|p| p.position).expect("a position");
        assert!(
            at >= Duration::from_secs(40 * 60 - 5) && at < Duration::from_secs(40 * 60),
            "{at:?}"
        );
        // Back, Back: stopped, and back on the page it was played from
        rig.key(Key::Back);
        rig.key(Key::Back);
        assert_eq!(rig.app.screen(), Screen::Library);
        assert!(rig.app.shelves.open.is_some());
        // its actions: Right; Back returns to the page
        rig.chain(Vec::new());
        rig.press(Key::Right);
        let actions = rig.page();
        assert!(
            actions.title.ends_with("› Orbit Station 2049 (2019)")
                || actions.title.ends_with("› Ten Lanterns (1999)")
        );
        assert_eq!(actions.rows[0].label, "Play");
        rig.press(Key::Back);
        assert!(rig.app.shelves.actions.is_none());
        // Back to the menu, Back to the top list
        rig.press(Key::Back);
        assert!(rig.app.shelves.open.is_none());
        rig.press(Key::Back);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.focus(), 3, "Library still focused");

        // a refused play: back to the library, saying why
        rig.press(Key::Select);
        rig.press(Key::Select);
        let asked = rig
            .app
            .handle_event(key_event(Key::Select, KeyState::Pressed), rig.now);
        let Some(Request::Library(LibraryRequest::Play { session, item })) = asked.first().cloned()
        else {
            panic!("a play: {asked:?}")
        };
        rig.app.handle_event(
            LibraryEvent::Refused {
                request: LibraryRequest::Play { session, item },
                refusal: LibraryError::Missing,
            }
            .into(),
            rig.now,
        );
        assert_eq!(rig.app.screen(), Screen::Library);
        assert_eq!(
            rig.app.message.as_ref().map(|(m, _)| m.as_str()),
            // Ten Lanterns first now: played last
            Some("Could not play Ten Lanterns (1999): Its file is missing (its place offline?)")
        );

        // Update library, on the power screen
        rig.press(Key::Back);
        rig.press(Key::Back);
        rig.press(Key::Down);
        rig.press(Key::Down);
        rig.press(Key::Select);
        assert_eq!(rig.app.screen(), Screen::Power);
        rig.press(Key::Down);
        rig.press(Key::Down);
        assert_eq!(rig.press(Key::Select), vec![LibraryRequest::Scan.into()]);
        assert_eq!(rig.core.library().scans(), 1);
        let row = rig.page().rows[2].clone();
        assert_eq!(row.label, "Update library");
        assert_eq!(row.detail, "Done: 8 files, 0 new, 0 missing");
    }

    /// A file playing when the power request goes: the core stops it first, and the model
    /// takes the session's end as a `Stop`'s (no message of a failure).
    #[test]
    fn power_with_a_file_playing_ends_its_session_quietly() {
        use tern_api::power::PowerRequest;
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        assert_eq!(rig.state(), Some(PlayState::Playing));
        // as another UI (or a later screen) would ask it, the playback screen up
        rig.core.send(PowerRequest::Reboot.into());
        let said = rig.core.take_ready();
        rig.deliver(said);
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.state(), None);
        let said = rig.app.message.as_ref().map(|(m, _)| m.as_str());
        assert_eq!(said, Some("Rebooting…"));
    }

    #[test]
    fn settings_open_from_the_top_list_and_back_returns_there() {
        let mut rig = Rig::new();
        for _ in 0..4 {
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
        assert_eq!(rig.focus(), 4, "on Settings again");
        // a file: the UI only opens it (the core gives the player its settings first)
        rig.key(Key::Up);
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
        for _ in 0..6 {
            rig.key(Key::Down);
        }
        assert_eq!(
            rig.focus(),
            5,
            "stops at the bottom (three places, then Library, Settings and Power)"
        );
        rig.key(Key::Up);
        rig.key(Key::Up);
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
        // OK pauses and shows the overlay
        assert_eq!(rig.key(Key::Select), vec![pause()]);
        assert!(rig.overlay());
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

    /// The core's policy (its default) stops the file at the TV's standby: the model asks
    /// nothing for what the TV did, and the session's end takes the screen back to the list
    /// at the same entry, saying why. (Another source's stop, after its settling, is the
    /// core's: tern-host's `another_source_stops_the_file_once_it_has_settled`; its end is
    /// worded as in `each_end_returns_to_the_list_with_its_reason`.)
    #[test]
    fn the_tv_going_to_standby_stops_and_returns_to_the_list() {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(Duration::from_secs(30));
        assert_eq!(rig.state(), Some(PlayState::Playing));
        let at = rig.focus();
        for tv in [
            TvEvent::SourceLost,
            TvEvent::SourceSelected,
            TvEvent::On,
            TvEvent::Standby,
        ] {
            assert!(
                rig.event(tv.into()).is_empty(),
                "{tv:?}: the core acts, not the UI"
            );
            assert_eq!(rig.app.screen(), Screen::Playback, "{tv:?}: until the end");
        }
        rig.tv_standby();
        assert_eq!(rig.state(), None, "stopped");
        assert_eq!(rig.app.screen(), Screen::Files);
        assert_eq!(rig.focus(), at, "at the same entry");
        assert_eq!(
            rig.app.message.as_ref().map(|(m, _)| m.as_str()),
            Some("Stopped Film 2160p HDR.mkv: the TV went to standby")
        );
        // nothing current: the standby is told, nothing ends
        rig.tv_standby();
        assert_eq!(rig.app.screen(), Screen::Files);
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
            (
                End::Failed(Failure {
                    kind: FailureKind::LeftBehind,
                    errno: None,
                }),
                Some("The player got stuck: Tern is restarting"),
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

    /// The core ends a file because the player got stuck, and restarts the program a few
    /// seconds later: said on the list even when the person had left the playback screen
    /// already (their stop came after the core's), where another end says nothing.
    #[test]
    fn the_player_stuck_is_said_on_the_list_whatever_the_screen() {
        let stuck = End::Failed(Failure {
            kind: FailureKind::LeftBehind,
            errno: None,
        });
        let unreadable = End::Failed(Failure {
            kind: FailureKind::Unreadable,
            errno: None,
        });
        for (end, said) in [(stuck, Some(PLAYER_STUCK)), (unreadable, None)] {
            let mut rig = Rig::new();
            into_a_film(&mut rig);
            rig.wait(OPEN_TIME);
            // the person's stop, which the core's own stop came before (so its end is the
            // core's): not given to the fake core, which would end the session at once
            let asked = rig
                .app
                .handle_event(key_event(Key::Stop, KeyState::Pressed), rig.now);
            assert_eq!(asked, vec![stop()]);
            assert_eq!(rig.app.screen(), Screen::Files);
            let ended = PlaybackEvent::Ended { session: S1, end };
            rig.deliver(vec![ended.into()]);
            assert_eq!(rig.app.screen(), Screen::Files);
            assert_eq!(
                rig.app.message.as_ref().map(|(m, _)| m.as_str()),
                said,
                "{end:?}"
            );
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
            Request::Browse(_)
            | Request::Settings(_)
            | Request::Power(_)
            | Request::Library(_)
            | Request::Sources(_)
            | Request::Setup(_)
            | Request::Backup(_)
            | Request::Subtitles(_) => {
                panic!("not a playback request")
            }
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
            rig.app.shown_position(),
            Some(Duration::from_secs(40)),
            "the overlay says where the seek goes, not the stale answer"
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
        assert_eq!(rig.app.shown_position(), Some(Duration::from_secs(40)));
        assert_eq!(
            rig.app.next_deadline(rig.now),
            None,
            "then nothing: the paused overlay is over the bar"
        );
    }

    // --- the skips, the bar and the overlay (the user, 2026-12-13) ---

    use crate::view::{Bar, View};

    /// What shows on the playback screen (or that the list does).
    fn shows(rig: &Rig) -> &'static str {
        match View::build(&rig.app, rig.now) {
            View::Files(_) => "list",
            View::Settings(_) => "settings",
            View::Playback(Some(_)) => "overlay",
            View::Bar(_) => "bar",
            View::Subtitles(_) => "subtitles' list",
            View::Playback(None) => "video only",
        }
    }

    /// The bar on screen; it fails the test when something else shows.
    fn bar(rig: &Rig) -> Bar {
        match View::build(&rig.app, rig.now) {
            View::Bar(b) => b,
            other @ (View::Files(_)
            | View::Settings(_)
            | View::Subtitles(_)
            | View::Playback(_)) => {
                panic!("not the bar: {other:?}")
            }
        }
    }

    /// The film playing `at` from its start, its overlay (the open's) gone.
    fn playing_at(at: Duration) -> Rig {
        let mut rig = Rig::new();
        into_a_film(&mut rig);
        rig.wait(OPEN_TIME);
        rig.wait(at);
        assert_eq!(rig.state(), Some(PlayState::Playing));
        assert_eq!(shows(&rig), "video only");
        rig
    }

    /// Right, again and again (a remote's presses, 400 ms apart): each is a seek of its own,
    /// none taken by anything on screen, and only the bar comes up, saying where they go.
    #[test]
    fn every_skip_press_seeks_and_brings_up_only_the_bar() {
        let mut rig = playing_at(Duration::from_secs(120));
        for _ in 0..5 {
            rig.wait(Duration::from_millis(400));
            assert_eq!(rig.key(Key::Right), seek(10_000));
            assert!(!rig.overlay(), "never the overlay");
            assert_eq!(shows(&rig), "bar");
        }
        // 2:00, 2 s of presses and five times 10 s
        assert_eq!(bar(&rig).position, "2:52");
        assert_eq!(bar(&rig).chapter, None, "no chapter after a time skip");
        assert_eq!(rig.key(Key::Left), seek(-10_000));
        assert_eq!(rig.key(Key::Left), seek(-10_000));
        assert_eq!(bar(&rig).position, "2:32");
        assert_eq!(
            rig.core.progress().map(|p| p.position),
            Some(Duration::from_secs(152)),
            "the core went where the bar says"
        );
        // the seek keys too: fast forward and rewind 10 s, skip forward and back 60 s
        assert_eq!(rig.key(Key::FastForward), seek(10_000));
        assert_eq!(rig.key(Key::Rewind), seek(-10_000));
        assert_eq!(rig.key(Key::SkipForward), seek(60_000));
        assert_eq!(rig.key(Key::SkipBackward), seek(-60_000));
        assert_eq!(shows(&rig), "bar");
    }

    /// A held key skips at each repeat the TV sends (every 400 to 500 ms), and at most every
    /// 300 ms for a keyboard's faster ones; the bar stays up while it is held.
    #[test]
    fn a_held_skip_key_skips_at_its_repeats() {
        let mut rig = playing_at(Duration::from_secs(600));
        assert_eq!(rig.key(Key::Right), seek(10_000));
        for _ in 0..6 {
            rig.wait(Duration::from_millis(450));
            assert_eq!(rig.held(Key::Right), seek(10_000), "a remote's repeat");
            assert_eq!(shows(&rig), "bar");
        }
        let mut seeks = 0;
        for _ in 0..10 {
            rig.wait(Duration::from_millis(100));
            seeks += rig.held(Key::Left).len();
            assert_eq!(shows(&rig), "bar");
        }
        assert_eq!(seeks, 3, "a keyboard's repeats, one seek per 300 ms");
        assert!(
            rig.event(key_event(Key::Left, KeyState::Released))
                .is_empty()
        );
        assert!(!rig.overlay());
    }

    /// Up and Down step chapters as Left and Right skip, and the bar names the chapter they
    /// go to at once (the film's chapters start every 10 minutes; the seventh has a title).
    #[test]
    fn chapter_steps_bring_up_the_bar_with_the_chapter() {
        let mut rig = playing_at(Duration::from_secs(55 * 60));
        assert_eq!(rig.key(Key::Up), chapter(ChapterStep::Next));
        assert_eq!(
            bar(&rig),
            Bar {
                position: "1:00:00".into(),
                duration: "2:11:07".into(),
                progress: Some(458),
                chapter: Some("Chapter 7/13 · The Long Night".into()),
            }
        );
        assert_eq!(rig.key(Key::Up), chapter(ChapterStep::Next));
        assert_eq!(bar(&rig).chapter.as_deref(), Some("Chapter 8/13"));
        // within a chapter's first 5 s, Down goes to the one before
        rig.wait(Duration::from_secs(2));
        assert_eq!(rig.key(Key::Down), chapter(ChapterStep::Previous));
        assert_eq!(bar(&rig).position, "1:00:00");
        // past them, to this one's start
        rig.wait(Duration::from_secs(30));
        assert_eq!(rig.key(Key::Down), chapter(ChapterStep::Previous));
        assert_eq!(
            (bar(&rig).position.as_str(), bar(&rig).chapter.as_deref()),
            ("1:00:00", Some("Chapter 7/13 · The Long Night"))
        );
        assert!(!rig.overlay());
        // a time skip after it: the bar without the chapter
        rig.key(Key::Right);
        assert_eq!(bar(&rig).chapter, None);
    }

    /// The bar goes by itself 3 s after the last skip (after the last seek landed), and then
    /// nothing wakes the UI.
    #[test]
    fn the_bar_goes_by_itself() {
        let mut rig = playing_at(Duration::from_secs(300));
        rig.key(Key::Right);
        assert_eq!(shows(&rig), "bar");
        assert_eq!(
            rig.app.next_deadline(rig.now),
            Some(rig.now + STATUS_SETTLE),
            "the look once the seek's position is taken"
        );
        rig.wait(STATUS_SETTLE);
        assert_eq!(
            rig.app.next_deadline(rig.now),
            Some(rig.now + STATUS_SAMPLE),
            "the bar's clock: its position moves on by seconds"
        );
        rig.wait(BAR_TIMEOUT - STATUS_SETTLE - Duration::from_millis(1));
        assert_eq!(shows(&rig), "bar");
        rig.wait(Duration::from_millis(1));
        assert_eq!(shows(&rig), "video only");
        assert_eq!(rig.app.next_deadline(rig.now), None, "nothing to wake for");
        // every skip starts its time again
        rig.key(Key::Left);
        rig.wait(Duration::from_secs(2));
        rig.key(Key::Left);
        rig.wait(Duration::from_secs(2));
        assert_eq!(shows(&rig), "bar");
        rig.wait(Duration::from_secs(1));
        assert_eq!(shows(&rig), "video only");
    }

    /// A pause (OK, Play/Pause, Pause) brings up the overlay, which stays while paused; a
    /// resume lets it go its usual 5 s later.
    #[test]
    fn a_pause_brings_up_the_overlay_and_a_resume_lets_it_go() {
        for (pause_key, play_key) in [
            (Key::Select, Key::Select),
            (Key::PlayPause, Key::PlayPause),
            (Key::Pause, Key::Play),
        ] {
            let mut rig = playing_at(Duration::from_secs(60));
            assert_eq!(rig.key(pause_key), vec![pause()], "{pause_key:?}");
            assert_eq!(shows(&rig), "overlay");
            rig.wait(Duration::from_secs(600));
            assert_eq!(shows(&rig), "overlay", "it stays while paused");
            assert_eq!(rig.key(play_key), vec![play()], "{play_key:?}");
            assert_eq!(rig.state(), Some(PlayState::Playing));
            rig.wait(OVERLAY_TIMEOUT_PLAYING - Duration::from_millis(1));
            assert_eq!(shows(&rig), "overlay");
            rig.wait(Duration::from_millis(1));
            assert_eq!(shows(&rig), "video only", "gone 5 s after the resume");
            // Play while playing changes nothing on screen
            assert_eq!(rig.key(Key::Play), vec![play()]);
            assert_eq!(shows(&rig), "video only");
        }
    }

    /// The overlay up, the skip keys still skip: it has no focus to give them. Shown by Info
    /// while playing, it goes 5 s after Info, skips not keeping it; the bar shows for the
    /// rest of its own time.
    #[test]
    fn with_the_overlay_up_the_skip_keys_still_skip() {
        let mut rig = playing_at(Duration::from_secs(60));
        assert!(rig.key(Key::Info).is_empty(), "Info pauses nothing");
        assert_eq!(shows(&rig), "overlay");
        assert_eq!(rig.state(), Some(PlayState::Playing));
        rig.wait(Duration::from_secs(3));
        for (key, asked) in [
            (Key::Right, seek(10_000)),
            (Key::Left, seek(-10_000)),
            (Key::Up, chapter(ChapterStep::Next)),
            (Key::Down, chapter(ChapterStep::Previous)),
            (Key::Right, seek(10_000)),
        ] {
            assert_eq!(rig.key(key), asked, "{key:?}");
            assert_eq!(shows(&rig), "overlay");
        }
        let View::Playback(Some(o)) = View::build(&rig.app, rig.now) else {
            panic!("the overlay")
        };
        // 1:03 +10 −10, to chapter 2 at 10:00, back to chapter 1 (in 2's first 5 s), +10
        assert_eq!(o.position, "0:10", "the overlay says where the skips went");
        // 5 s after Info: the overlay goes, the bar of the last skip shows its last second
        rig.wait(Duration::from_secs(2));
        assert_eq!(shows(&rig), "bar");
        rig.wait(Duration::from_secs(1));
        assert_eq!(shows(&rig), "video only");
        // paused, the same
        rig.key(Key::Select);
        for (key, asked) in [
            (Key::Right, seek(10_000)),
            (Key::Left, seek(-10_000)),
            (Key::Up, chapter(ChapterStep::Next)),
        ] {
            assert_eq!(rig.key(key), asked, "{key:?}");
            assert_eq!(shows(&rig), "overlay");
        }
        assert_eq!(
            rig.state(),
            Some(PlayState::Paused),
            "skipping keeps it paused"
        );
        // Info while it shows hides it
        assert!(rig.key(Key::Info).is_empty());
        assert_eq!(shows(&rig), "bar", "the last skip's bar, its while");
        rig.wait(BAR_TIMEOUT);
        assert_eq!(shows(&rig), "video only");
        rig.key(Key::Menu);
        assert_eq!(shows(&rig), "overlay", "Menu as Info");
    }

    /// Back: with the overlay up it hides it; with it hidden it stops, the bar showing or not
    /// (the bar takes no key). Stop stops whatever shows. Each stop is asked at once and the
    /// list shows only with it.
    #[test]
    fn back_hides_the_overlay_else_stops() {
        // the bar up
        let mut rig = playing_at(Duration::from_secs(60));
        rig.key(Key::Right);
        assert_eq!(shows(&rig), "bar");
        assert_eq!(rig.key(Key::Back), vec![stop()]);
        assert_eq!((shows(&rig), rig.state()), ("list", None));
        // paused: Back hides the overlay, Back again stops
        let mut rig = playing_at(Duration::from_secs(60));
        rig.key(Key::Select);
        assert!(rig.key(Key::Back).is_empty());
        assert_eq!(
            (shows(&rig), rig.state()),
            ("video only", Some(PlayState::Paused))
        );
        assert_eq!(rig.key(Key::Exit), vec![stop()], "Exit as Back");
        assert_eq!((shows(&rig), rig.state()), ("list", None));
        // the overlay up, Stop stops at once
        let mut rig = playing_at(Duration::from_secs(60));
        rig.key(Key::Info);
        assert_eq!(rig.key(Key::Stop), vec![stop()]);
        assert_eq!((shows(&rig), rig.state()), ("list", None));
        // nothing showing
        let mut rig = playing_at(Duration::from_secs(60));
        assert_eq!(rig.key(Key::Back), vec![stop()]);
        assert_eq!((shows(&rig), rig.state()), ("list", None));
    }

    /// The keys with no part in playback do nothing, and bring up nothing.
    #[test]
    fn other_keys_bring_up_nothing() {
        let mut rig = playing_at(Duration::from_secs(60));
        for key in [
            Key::Red,
            Key::number(5).expect("a digit"),
            Key::ChannelUp,
            Key::ChannelDown,
            Key::PageUp,
            Key::PageDown,
            Key::Power,
        ] {
            assert!(rig.key(key).is_empty(), "{key:?}");
            assert_eq!(shows(&rig), "video only", "{key:?}");
        }
        // the track keys step the tracks and show the overlay, for the row they changed
        assert_eq!(
            rig.key(Key::Yellow),
            vec![PlaybackRequest::CycleSubtitles { session: S1 }.into()]
        );
        assert_eq!(shows(&rig), "overlay");
    }

    /// Where skips go shows at once, before the core has carried them out: a core slower than
    /// the fake (whose seeks land at once), its answers given by hand. The position shown is
    /// the target until a progress taken a grain after the last seek landed; a refused seek
    /// is taken back; a chapter step goes by the core's rule; skips whose answers never come
    /// are given up after [`SKIP_TRUST`].
    #[test]
    fn skips_show_where_they_go_before_the_core_has_landed_them() {
        use tern_api::playback::fake::sample_media;
        use tern_api::playback::status::Counters;
        let mut app = App::new(FakeCore::roots(), FakeCore::new().settings());
        let dir = PathBuf::from("/storage/videos");
        app.levels.push(Level {
            entries: vec![Entry::new(&dir, OsStr::new("Film 2160p.mkv"), VIDEO)],
            dir,
            list_id: ListId(1),
            place: "Videos".into(),
            truncated: false,
            loading: Loading::Ready,
            focus: 0,
            top: 0,
        });
        let mut now = Duration::from_secs(1000);
        let asked = app.handle_event(key_event(Key::Select, KeyState::Pressed), now);
        let Some(Request::Playback(PlaybackRequest::Open { session, .. })) = asked.first() else {
            panic!("the film opens: {asked:?}")
        };
        let session = *session;
        let tell = |app: &mut App, e: PlaybackEvent, now| {
            assert!(app.handle_event(e.into(), now).is_empty());
        };
        let progress = |position: u64, now: Duration| PlaybackEvent::Progress {
            session,
            progress: Progress {
                state: PlayState::Playing,
                position: Duration::from_secs(position),
                at: Monotonic::from_duration(now),
                advancing: true,
                chapter: None,
                counters: Counters::default(),
                av_offset_micros: 0,
            },
        };
        let seeked = PlaybackEvent::Seeked { session };
        let media = Box::new(sample_media("Film 2160p.mkv"));
        tell(&mut app, PlaybackEvent::Opening { session }, now);
        tell(&mut app, PlaybackEvent::Media { session, media }, now);
        tell(&mut app, PlaybackEvent::Started { session }, now);
        now += Duration::from_secs(10);
        tell(&mut app, progress(30, now), now);
        assert_eq!(app.shown_position(), Some(Duration::from_secs(30)));
        // a second on, three presses: the target moves at once, from where playback is now
        now += Duration::from_secs(1);
        for _ in 0..3 {
            let asked = app.handle_event(key_event(Key::Right, KeyState::Pressed), now);
            assert!(matches!(
                asked.as_slice(),
                [Request::Playback(PlaybackRequest::SeekBy {
                    millis: 10_000,
                    ..
                })]
            ));
        }
        assert_eq!(app.shown_position(), Some(Duration::from_secs(61)));
        // the core's answers come slowly; a progress taken before they landed changes nothing
        tell(&mut app, PlaybackEvent::Seeking { session }, now);
        tell(&mut app, progress(31, now), now);
        assert_eq!(app.shown_position(), Some(Duration::from_secs(61)));
        now += Duration::from_millis(600);
        tell(&mut app, seeked.clone(), now);
        tell(&mut app, seeked.clone(), now);
        tell(&mut app, progress(41, now), now);
        assert_eq!(
            app.shown_position(),
            Some(Duration::from_secs(61)),
            "one to go"
        );
        now += Duration::from_millis(600);
        tell(&mut app, seeked.clone(), now);
        tell(&mut app, progress(51, now), now);
        assert_eq!(
            app.shown_position(),
            Some(Duration::from_secs(61)),
            "landed, but the answer may predate it"
        );
        now += STATUS_SETTLE;
        tell(&mut app, progress(61, now), now);
        assert_eq!(app.shown_position(), Some(Duration::from_secs(61)));
        now += Duration::from_secs(1);
        tell(&mut app, progress(62, now), now);
        assert_eq!(
            app.shown_position(),
            Some(Duration::from_secs(62)),
            "the core's own position again"
        );
        // two more, one refused (the player busy): taken back
        for _ in 0..2 {
            app.handle_event(key_event(Key::Right, KeyState::Pressed), now);
        }
        assert_eq!(app.shown_position(), Some(Duration::from_secs(82)));
        tell(
            &mut app,
            PlaybackEvent::Refused {
                request: PlaybackRequest::SeekBy {
                    session,
                    millis: 10_000,
                },
                refusal: tern_api::playback::Refusal::Busy,
            },
            now,
        );
        assert_eq!(app.shown_position(), Some(Duration::from_secs(72)));
        // a chapter step on top: the next chapter's start, by the core's rule, named at once
        app.handle_event(key_event(Key::Up, KeyState::Pressed), now);
        assert_eq!(app.shown_position(), Some(Duration::from_secs(600)));
        assert_eq!(app.shown_chapter(), Some(1));
        let View::Bar(b) = View::build(&app, now) else {
            panic!("the bar")
        };
        assert_eq!(b.chapter.as_deref(), Some("Chapter 2/13"));
        // their answers never come: given up, the core's last progress again
        now += SKIP_TRUST;
        app.update(now);
        assert_eq!(app.shown_position(), Some(Duration::from_secs(62)));
    }

    /// Where a chapter step goes, by the core's rule (`tern_api`'s fake carries out the same).
    #[test]
    fn chapter_targets_follow_the_core_s_rule() {
        let s = Duration::from_secs;
        let chapters: Vec<Chapter> = [0, 600, 1200]
            .iter()
            .map(|&t| Chapter {
                start: s(t),
                title: String::new(),
            })
            .collect();
        let end = Some(s(1500));
        let min = s(60);
        let next = ChapterStep::Next;
        let previous = ChapterStep::Previous;
        assert_eq!(chapter_target(&chapters, s(10), next, min, end), s(600));
        assert_eq!(
            chapter_target(&chapters, s(700), previous, min, end),
            s(600)
        );
        assert_eq!(chapter_target(&chapters, s(603), previous, min, end), s(0));
        assert_eq!(
            chapter_target(&chapters, s(1300), next, min, end),
            s(1300),
            "the last"
        );
        assert_eq!(
            chapter_target(&chapters, s(700), next, min, Some(s(1100))),
            s(700),
            "past the end"
        );
        // just short of a chapter's start counts as in it
        let near = s(600) - Duration::from_millis(300);
        assert_eq!(chapter_index(&chapters, near), Some(1));
        // without chapters, the step given each way within the file
        assert_eq!(chapter_target(&[], s(100), next, min, end), s(160));
        assert_eq!(chapter_target(&[], s(30), previous, min, end), s(0));
        assert_eq!(chapter_target(&[], s(1480), next, min, end), s(1480));
        // a first chapter that starts late: from its start to the file's
        assert_eq!(
            chapter_target(&chapters[1..], s(602), previous, min, end),
            s(0)
        );
    }

    /// The playback keys' table in docs/tern-shell/architecture.md is this code's: each key's
    /// row made here by pressing it in each place on the fake core, and compared with the
    /// doc's. Every key the core sends is in a row.
    #[test]
    fn the_key_table_in_the_docs_is_the_code_s() {
        #[derive(Clone, Copy)]
        enum Before {
            Playing,
            Bar,
            Overlay,
            Paused,
            PausedHidden,
        }
        const BEFORE: [(Before, &str); 5] = [
            (Before::Playing, "Playing"),
            (Before::Bar, "Bar up"),
            (Before::Overlay, "Overlay up (Info)"),
            (Before::Paused, "Paused (overlay up)"),
            (Before::PausedHidden, "Paused, overlay hidden"),
        ];
        let digits: Vec<Key> = (0..10).filter_map(Key::number).collect();
        let rows: Vec<(&str, Vec<Key>)> = vec![
            ("Left", vec![Key::Left]),
            ("Right", vec![Key::Right]),
            ("Up", vec![Key::Up]),
            ("Down", vec![Key::Down]),
            ("Rewind", vec![Key::Rewind]),
            ("Fast forward", vec![Key::FastForward]),
            ("Skip back", vec![Key::SkipBackward]),
            ("Skip forward", vec![Key::SkipForward]),
            ("OK", vec![Key::Select]),
            ("Play/Pause", vec![Key::PlayPause]),
            ("Pause", vec![Key::Pause]),
            ("Play", vec![Key::Play]),
            ("Back, Exit", vec![Key::Back, Key::Exit]),
            ("Stop", vec![Key::Stop]),
            ("Info, Menu", vec![Key::Info, Key::Menu]),
            ("Subtitle, yellow", vec![Key::Subtitle, Key::Yellow]),
            ("Audio, green", vec![Key::Audio, Key::Green]),
            ("Blue", vec![Key::Blue]),
            (
                "Red, digits, Channel, Page, Power",
                [
                    vec![Key::Red],
                    digits,
                    vec![
                        Key::ChannelUp,
                        Key::ChannelDown,
                        Key::PageUp,
                        Key::PageDown,
                        Key::Power,
                    ],
                ]
                .concat(),
            ),
        ];
        for key in Key::ALL {
            assert!(
                rows.iter().any(|(_, keys)| keys.contains(&key)),
                "{key:?} has no row in the table"
            );
        }
        let rig_in = |before: Before| {
            let mut rig = playing_at(Duration::from_secs(32 * 60));
            match before {
                Before::Playing => {}
                Before::Bar => {
                    rig.key(Key::Right);
                    rig.wait(Duration::from_secs(1));
                }
                Before::Overlay => {
                    rig.key(Key::Info);
                }
                Before::Paused => {
                    rig.key(Key::Pause);
                }
                Before::PausedHidden => {
                    rig.key(Key::Pause);
                    rig.key(Key::Back);
                }
            }
            rig
        };
        let action = |r: &Request| -> Option<String> {
            let Request::Playback(r) = r else {
                // the list asks whether more can be got: nothing a person sees
                let offer = matches!(r, Request::Subtitles(SubtitlesRequest::Offer { .. }));
                return (!offer).then(|| format!("{r:?}"));
            };
            Some(match r {
                PlaybackRequest::SeekBy { millis, .. } => {
                    let sign = if *millis < 0 { '−' } else { '+' };
                    format!("{sign}{} s", millis.unsigned_abs() / 1000)
                }
                PlaybackRequest::Chapter {
                    step: ChapterStep::Next,
                    ..
                } => "next chapter".into(),
                PlaybackRequest::Chapter {
                    step: ChapterStep::Previous,
                    ..
                } => "previous chapter".into(),
                PlaybackRequest::Play { .. } => "play".into(),
                PlaybackRequest::Pause { .. } => "pause".into(),
                PlaybackRequest::Stop { .. } => "stop".into(),
                PlaybackRequest::CycleSubtitles { .. } => "next subtitles".into(),
                PlaybackRequest::CycleAudio { .. } => "next audio".into(),
                PlaybackRequest::Progress { .. } => return None,
                PlaybackRequest::Open { .. }
                | PlaybackRequest::SelectAudio { .. }
                | PlaybackRequest::SelectSubtitles { .. }
                | PlaybackRequest::SetSubtitles { .. } => format!("{r:?}"),
            })
        };
        let cell = |key: Key, before: Before| {
            let mut rig = rig_in(before);
            let was = shows(&rig);
            let asked: Vec<String> = rig.key(key).iter().filter_map(action).collect();
            let now = shows(&rig);
            match (asked.is_empty(), now == was) {
                (false, _) => format!("{} · {now}", asked.join(" + ")),
                (true, false) => now.to_string(),
                (true, true) => "—".to_string(),
            }
        };
        let mut table = vec![
            format!(
                "| Key | {} |",
                BEFORE
                    .iter()
                    .map(|(_, h)| *h)
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
            format!("|---|{}", "---|".repeat(BEFORE.len())),
        ];
        for (name, keys) in &rows {
            let cells: Vec<String> = BEFORE.iter().map(|(b, _)| cell(keys[0], *b)).collect();
            for &key in &keys[1..] {
                let same: Vec<String> = BEFORE.iter().map(|(b, _)| cell(key, *b)).collect();
                assert_eq!(same, cells, "{key:?} acts as {name}");
            }
            table.push(format!("| {name} | {} |", cells.join(" | ")));
        }
        let table = table.join("\n");
        let doc = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../../../docs/tern-shell/architecture.md");
        let doc = std::fs::read_to_string(&doc).unwrap_or_default();
        let documented: Vec<&str> = doc
            .lines()
            .skip_while(|l| !l.starts_with("| Key | Playing |"))
            .take_while(|l| l.starts_with('|'))
            .collect();
        assert_eq!(
            documented.join("\n"),
            table,
            "docs/tern-shell/architecture.md's key table differs from the code; the code's:\n{table}\n"
        );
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
