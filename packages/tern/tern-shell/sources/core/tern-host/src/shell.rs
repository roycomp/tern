// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The normal mode: the remote and the keyboard, the player, the TV and the settings, driven
//! by one main loop on the program's first thread, for the front end the binary names, which
//! runs on a thread of its own (`front`).
//!
//! The loop waits (poll) on four descriptors and a deadline:
//! - the input (`tern_input::Input`'s epoll: keyboards, CEC, device hot-plug, key timers);
//! - the stop signals (a signalfd);
//! - the kernel's display hot-plug events (a uevent socket: the TV coming on or going to
//!   standby, a new EDID), passed to the screen thread, which follows the TV;
//! - a wake-up pipe the other threads write after putting news on a bounded channel: the
//!   screen thread (the display is open, the player made, the TV found at a connection),
//!   the player's events (a small forwarding thread, as the player reports on an mpsc
//!   channel), a listing that is done, the UI (a request, or its thread's end);
//! - the deadline: a listing's, a pending pause, release or stop's retry, the end of a source
//!   loss's settling time, the program's restart after the player left a thread behind or to
//!   repair the library's store, and the UI's hang check while an event of an earlier pass
//!   waits unread.
//!
//! Each pass ([`Shell::turn`]) takes what is there, sends it to the front end as the API's
//! events (`tern_api::CoreEvent`, turned from the core's own types in `api`), and carries out
//! what the front end asked (`tern_api::Request`): the player its commands (none blocks: they
//! go on the player's queue), the lister its folders (each on a thread of its own), the
//! settings' keeper its changes (`settings`: the store's new text then goes to the saver, a
//! thread of its own, and the UI mode to the screen thread). The settings are the core's: the
//! loop gives the player a file's settings before its open, follows the TV's detection, and
//! tells the UI of every change as the API's events. Playback is in sessions the UI opens
//! (`session`): the loop refuses a request for any session but the current one, turns the
//! player's events into the session's, and applies the core's policies (the TV's standby
//! stops the file, and so does the TV staying on another source for [`SOURCE_SETTLE`]; a file
//! whose mode the TV no longer takes stops; a thread the player left behind restarts the
//! program: [`PLAYER_LEFT_BEHIND`]). A UI's power request (`tern_api::power`, and only that)
//! stops the current file as a `Stop` does, then asks the system for the reboot or the
//! power-off (`power`). The UI's plane is the display's, lent (`plane`):
//! the loop says when it can be drawn on and when what it shows may be stale. The loop never
//! waits on the display, a share, the SD card, the player or the UI, so the TV's CEC messages
//! are answered at once whatever else happens.

use std::collections::{HashMap, VecDeque};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use tern_api::backup::{BackupError, BackupEvent, BackupRequest, PartDone};
use tern_api::browse::{BrowseRequest, ListId};
use tern_api::library::{
    ArrApp, HookFailure, HookPreview, ItemId, LibraryError, LibraryEvent, LibraryRequest, QueryId,
    start_at,
};
use tern_api::plane::PlaneEvent;
use tern_api::playback::status::PlayState;
use tern_api::playback::{
    ChapterStep as ApiChapterStep, End, PlaybackEvent, PlaybackRequest, Refusal, SessionId,
};
use tern_api::power::{PowerEvent, PowerRefusal, PowerRequest};
use tern_api::settings::{Refusal as SettingsRefusal, SettingsEvent, SettingsRequest};
use tern_api::settings::{SettingsId, Value};
use tern_api::setup::{
    EndReason, SetupError, SetupEvent, SetupId, SetupRequest, SshError, WireGuardError,
};
use tern_api::sources::{SCAN_AFTER, SourcesError, SourcesEvent, SourcesRequest};
use tern_api::subtitles::{
    FindError, Refusal as SubtitlesRefusal, SubtitlesEvent, SubtitlesRequest,
};
use tern_api::ui::{self, Start, Ui};
use tern_api::{CoreEvent, Request};
use tern_core::browse::{ListError, NETWORK_SHARE, Root, RootKind};
use tern_core::chapters::ChapterStep;
use tern_core::event::Event;
use tern_core::mode::UiModeOutcome;
use tern_core::prefs::{Detected, PLAYER_SKIP_INTRO, PLAYER_UP_NEXT, Prefs};
use tern_core::settings::Settings;
use tern_core::status::{
    Dropped, Failure, FailureKind, PlayerControl, PlayerEvent, PlayerState, PlayerStatus,
    SubtitleInfo, TrackKind, TrackRefusal,
};
use tern_core::subtitle::{Selection, SubtitleMode};
use tern_display::{Display, DrmHotplug, Hotplug, HotplugMonitor};
use tern_input::{Input, monotonic_now, wait_readable};

use crate::api;
use crate::backup::{self, BackupNote, Backups, BackupsConfig};
use crate::front::{Ended, Front, FrontConfig, Health, Stopped, UI_ENDED, UI_HUNG};
use crate::library::marks::{Facts, Gathering};
use crate::library::recorder::{Recorder, Save};
use crate::library::{LibraryConfig, LibraryHost, LibraryNote};
use crate::lister::{ListFn, Lister, Notify};
use crate::netwait::NetworkWait;
use crate::persist::{SaveFn, Saver};
use crate::plane::{HostPlane, PlaneSlot};
use crate::power::PowerFn;
use crate::screen::{MakePlayer, OnDisplay, OpenDisplay, Screen, ScreenConfig};
use crate::session::{OnTv, Sessions, TvPolicy};
use crate::settings::{Keeper, OnTheBox, Outcome};
use crate::setup::{Call, HelperAsk, Reply, Session, SetupConfig, SetupNote};
use crate::signals::SignalFd;
use crate::sleep::{Do, Hold, Length, Sleep, SleepConfig};
use crate::sources::{OwnSources, SourcesKeeper};
use crate::ssh::{SshGate, SshJob, SshWorker, Wiped};
use crate::subtitles::{Ask, Online, OnlineConfig, OnlineNote};
use crate::threads;
use crate::timezone::TimeZone;
use crate::wake::{self, WakeReader, Waker};
use crate::wireguard::{WireGuardGate, WireGuardJob, WireGuardWorker};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// Playback requests kept at most for a library item being looked up.
const LOOKUP_WAITING: usize = 16;

/// News waiting for the loop at most (the senders are other threads; they wait if it's full).
const NOTES: usize = 32;

/// Where events come from: the real input, or a script in tests.
pub(crate) trait EventSource {
    /// Readable when `next_event` has something.
    fn fd(&self) -> BorrowedFd<'_>;
    /// The next event; never blocks.
    fn next_event(&mut self) -> Option<Event>;
    /// The player's state, for the TV's Deck Status.
    fn set_player_state(&mut self, state: &PlayerState);
    /// Whether a key may be named in the log (the debug switch `TERN_TRACE_KEYS`,
    /// `tern_input`'s module comment); off, only its kind is.
    fn key_names(&self) -> bool {
        false
    }
    /// The box slept: CEC is set up again.
    fn woke(&mut self);
    /// Asks the TV whether it is on; false when it couldn't be asked.
    fn ask_tv_power(&mut self) -> bool;
}

impl EventSource for Input {
    fn fd(&self) -> BorrowedFd<'_> {
        self.as_fd()
    }
    fn next_event(&mut self) -> Option<Event> {
        Input::next_event(self)
    }
    fn set_player_state(&mut self, state: &PlayerState) {
        Input::set_player_state(self, state)
    }
    fn key_names(&self) -> bool {
        Input::key_names(self)
    }
    fn woke(&mut self) {
        Input::woke(self)
    }
    fn ask_tv_power(&mut self) -> bool {
        Input::ask_tv_power(self)
    }
}

/// Where the display's hot-plug events come from: the kernel's uevents, or a script in tests.
pub(crate) trait HotplugSource: Send {
    /// Readable when `take` has something.
    fn fd(&self) -> BorrowedFd<'_>;
    /// The events waiting; never blocks.
    fn take(&mut self) -> std::io::Result<Vec<DrmHotplug>>;
}

impl HotplugSource for HotplugMonitor {
    fn fd(&self) -> BorrowedFd<'_> {
        self.as_fd()
    }
    fn take(&mut self) -> std::io::Result<Vec<DrmHotplug>> {
        self.read()
    }
}

/// Makes the player once the display is open: `tern_media::hw_player` on the Pi.
pub(crate) type PlayerMaker = Box<
    dyn FnOnce(Arc<Display>, Sender<PlayerEvent>) -> Result<Box<dyn PlayerControl + Send>, String>
        + Send,
>;

/// News for the loop from its other threads.
pub(crate) enum Note {
    Ready {
        display: Arc<Display>,
        player: Result<Box<dyn PlayerControl + Send>, String>,
    },
    Player(PlayerEvent),
    /// The screen thread followed the TV and the file playing can't stay
    /// ([`Hotplug::PlayingModeGone`]).
    Display(Hotplug),
    /// A TV is there (the display opened on it, or a hot-plug or a look found it): what it
    /// takes, for the settings' Auto groups.
    Sink(Detected),
    /// The TV went (a hot-plug or a look found none): the settings fall back to the last
    /// detection, marked as such.
    SinkGone,
    /// What the display made of the settings' UI mode (at open, a connection, a change, a
    /// file's end): the UI is told (the settings screen shows a refusal).
    UiMode(UiModeOutcome),
    /// The library's threads: an answer, a change, a scan's counts, an item looked up.
    Library(LibraryNote),
    /// The setup page's server, SSH's and WireGuard's answers (`setup`, `ssh`, `wireguard`).
    Setup(SetupNote),
    /// The search for subtitles online (`subtitles`): a step, or its end.
    Subtitles(OnlineNote),
    /// The backups' thread (`backup`): an answer, or what it needs of the loop.
    Backup(BackupNote),
}

/// What other threads use to give the loop news: the channel, then a wake-up.
#[derive(Clone)]
pub(crate) struct Notifier {
    tx: SyncSender<Note>,
    waker: Waker,
}

impl Notifier {
    pub(crate) fn send(&self, note: Note) {
        if self.tx.send(note).is_ok() {
            self.waker.wake();
        }
    }

    /// The same, never waiting: false when the queue had no room (or the loop is gone).
    pub(crate) fn try_send(&self, note: Note) -> bool {
        let sent = self.tx.try_send(note).is_ok();
        if sent {
            self.waker.wake();
        }
        sent
    }
}

pub(crate) struct ShellConfig {
    pub(crate) roots: Vec<Root>,
    /// The waits between attempts to open the display; the last repeats.
    pub(crate) display_retry: Vec<Duration>,
    /// An early attempt (the TV came on) comes at most this soon after the last.
    pub(crate) display_min_gap: Duration,
    pub(crate) on_display: Option<OnDisplay>,
    /// How folders are listed and how long they may take (`browse::list_dir` and 10 s by
    /// default); the shares' folder it lists by is the place of kind `Shares` in `roots`.
    pub(crate) list: Option<(ListFn, Duration)>,
    /// The display's hot-plug events; without them the display keeps what it found at open.
    pub(crate) hotplug: Option<Box<dyn HotplugSource>>,
    /// The settings as loaded (the player is made with their `settings()`).
    pub(crate) prefs: Prefs,
    /// Where the settings store goes; none: changes last until the program stops.
    pub(crate) save: Option<SaveFn>,
    /// What a playing file does when the TV goes to standby or to another source.
    pub(crate) tv: TvPolicy,
    /// The bounds the UI is held to.
    pub(crate) front: FrontConfig,
    /// How the box is rebooted or shut down at a UI's request (`power::systemctl` on the
    /// box); none: such a request is refused `Unavailable`.
    pub(crate) power: Option<PowerFn>,
    /// How the box sleeps with the TV (`sleep::SleepConfig::on_the_box`); none: it doesn't.
    pub(crate) sleep: Option<SleepConfig>,
    /// The library (its store, places and clocks); none: the UI's library requests are
    /// answered `NoLibrary`, and nothing played is recorded.
    pub(crate) library: Option<LibraryConfig>,
    /// How a change of the time zone is carried out (`timezone::TimeZone` on the box's
    /// paths); none: it changes the store only.
    pub(crate) time_zone: Option<TimeZone>,
    /// How a change of the network wait at start is kept (`netwait::NetworkWait` on the
    /// box's marker); none: it changes the store only.
    pub(crate) network_wait: Option<NetworkWait>,
    /// The weekly backups (`backup::BackupsConfig::on_the_box`); none: none is made, and their
    /// requests are answered `Unavailable`.
    pub(crate) backups: Option<BackupsConfig>,
    /// The media sources' keeper (`sources::SourcesKeeper` on the box's paths); none: every
    /// sources request is refused `Failed`.
    pub(crate) sources: Option<SourcesKeeper>,
    /// How setup sessions are made (`setup::SetupConfig::on_the_box`); none: a `Start` is
    /// refused `Unavailable`.
    pub(crate) setup: Option<SetupConfig>,
    /// SSH's helper (`ssh::BoxHelper` on the box); none: SSH's requests are answered
    /// `Unavailable`.
    pub(crate) ssh: Option<Arc<SshGate>>,
    /// WireGuard's helper (`wireguard::BoxWireGuard` on the box); none: its requests are
    /// answered `Unavailable`.
    pub(crate) wireguard: Option<Arc<WireGuardGate>>,
    /// The search for subtitles online (`subtitles::OnlineConfig::on_the_box`); none: a search
    /// fails.
    pub(crate) online: Option<OnlineConfig>,
}

/// How often the loop tries again what the core does on the user's or the TV's behalf and
/// the player's queue couldn't take yet ([`Pending`]).
const PENDING_RETRY: Duration = Duration::from_millis(50);

/// When a change of the media sources is looked at again, after it: whether the system has set
/// each source up (the helper takes a fraction of a second; a slow card, seconds).
const SOURCES_CHECKS: [Duration; 4] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(45),
];

/// After a wake the shares come back some seconds after the network does: how often one that
/// can't be listed yet is looked at again, and how long the library waits for them all.
const SHARE_AGAIN: Duration = Duration::from_secs(5);
const SHARES_WITHIN: Duration = Duration::from_secs(3 * 60);
/// The network comes back before them (an address takes 3 to 8 s): how often it is looked for,
/// and how long at most before the shares are looked at all the same. A connection begun
/// without the address fails, and the kernel's NFS client tries again only after a while, each
/// time a longer one.
const NETWORK_AGAIN: Duration = Duration::from_millis(500);
const NETWORK_WITHIN: Duration = Duration::from_secs(20);
/// How long a library item waits for its share after a wake before it is opened all the same.
const PLAY_WAITS: Duration = Duration::from_secs(45);
/// The id of the loop's own looks at a share; a UI counts its ids up from the start.
const A_SHARE: ListId = ListId(u64::MAX);

/// How long the TV must stay on another source before the core's policy for it acts: the TV
/// coming back to the box sooner (a route's flicker) leaves the file alone. A receiver between
/// box and TV re-routing (the TV's route to it, its Routing Information back), or a TV passing
/// over the box's input, takes a message or two, each answered within CEC's required maximum
/// response time of 1 s (`linux/cec.h`, `struct cec_msg`'s `reply`); 3 s holds two of them
/// and the bus's own time, and a film switched away from plays on unseen for no longer.
pub(crate) const SOURCE_SETTLE: Duration = Duration::from_secs(3);

/// The exit code after the player left a thread of a file behind (`PlayerEvent::LeftBehind`:
/// a decoder stuck inside FFmpeg). The thread holds the decoder's device and its memory until
/// the process ends, so later files may not play: the program ends with a code of its own and
/// systemd starts it again 2 s later (`Restart=on-failure`), as after the UI's end or hang
/// ([`UI_ENDED`], [`UI_HUNG`]). Reached only from the player's event, so a start without one
/// never restarts again.
pub(crate) const PLAYER_LEFT_BEHIND: u8 = 5;

/// How long the program goes on after the player left a thread behind, from the pass that
/// finds no session current (the last file's end told): the UI shows why the file ended
/// (the text UI's message), then the program ends with [`PLAYER_LEFT_BEHIND`]. An open asked
/// meanwhile is refused (`NoPlayer`, the program quitting).
pub(crate) const RESTART_AFTER: Duration = Duration::from_secs(3);

/// How long the program waits at most for the session current after a thread was left
/// behind to end: past it, the program ends all the same (its session then ends `Stopped`,
/// as at any quit), so a player that never takes the stop can't keep it from restarting.
pub(crate) const RESTART_AT_THE_LATEST: Duration = Duration::from_secs(10);

/// The exit code of a restart that repairs the library's store (`RepairStore`): the next start
/// does it before anything opens the store (`library::worker`), and systemd starts it as after
/// [`PLAYER_LEFT_BEHIND`].
pub(crate) const REPAIR_THE_STORE: u8 = 6;

/// How long the program goes on once the UI was told of that restart: it shows it.
pub(crate) const REPAIR_AFTER: Duration = Duration::from_secs(2);

/// How long the program's end waits for the player events' forwarder once the player is
/// gone: it ends at once then, unless a thread the player left behind still holds the
/// events' channel, and that thread never ends on its own (it is why the program restarts).
const FORWARDER_PATIENCE: Duration = Duration::from_secs(1);

/// How long a power request waits for the current file's stop to be taken by the player
/// (usually at once) before the system is asked all the same: the program's own end stops
/// the file anyway, at the system's stop signal.
pub(crate) const POWER_STOP_WAIT: Duration = Duration::from_secs(3);

/// A UI's power request under way: waiting for the file's stop, then asked of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Powering {
    pub(crate) request: PowerRequest,
    /// When the UI asked.
    since: Duration,
    /// The system has taken it: the box is going down (every later request is `Busy`).
    pub(crate) accepted: bool,
}

/// The program's restart after the player left a thread behind ([`PLAYER_LEFT_BEHIND`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Restart {
    /// The open whose file left it, when that file's session was still current: its end comes
    /// next from the player. Any other session current is a file opened after it, which the
    /// core stops at once.
    behind: Option<u64>,
    /// The loop's first pass after the player's event.
    heard: Option<Duration>,
    /// When the program ends: [`RESTART_AFTER`] after the first pass with no session current.
    at: Option<Duration>,
}

/// A repair of the library's store asked by the UI: no file begins meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Repairing {
    /// The worker is asked to have the next start do it.
    Asked,
    /// It will: the program ends then ([`REPAIR_AFTER`], [`REPAIR_THE_STORE`]).
    At(Duration),
}

/// A pause, release or stop the player's queue couldn't take yet, which must not be lost:
/// tried again on the loop until the player takes it or its session ends. The core's own
/// (the TV's standby, a policy's stop, a mode the TV no longer takes) and a UI's `Stop`; any
/// other request of a UI's that the queue drops is refused instead. Keyed by the session's
/// open ([`Sessions::current_open`]), not by the UI's id, which a UI may mint again once the
/// session has ended; cleared when that session ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    /// The TV's policy (its standby, another source): the session's file pauses, and at a
    /// standby (`release`) the audio kept alive through the pause is released once the
    /// pause is taken ([`Pending::Release`]). Given up once the file doesn't play (a
    /// standby's release still goes if it is paused), the TV is on again, or a UI's play,
    /// pause or stop for it was taken (after a pause of theirs, the release still goes).
    Pause { open: u64, release: bool },
    /// The TV's standby, after its pause or for a file paused already: the HDMI audio kept
    /// alive through the pause closes (`PlayerControl::release_audio`), so the sound system
    /// may sleep too. Given up once the TV is on again or a UI's play or stop for it was
    /// taken (the play reopens the audio).
    Release(u64),
    /// A UI's `Stop` (`End::Stopped`), a TV policy's stop, or a mode the TV no longer takes:
    /// the file stops and the session ends so, once the player has taken it.
    Stop(u64, End),
}

impl Pending {
    /// The open it is for.
    fn open(self) -> u64 {
        match self {
            Pending::Pause { open, .. } | Pending::Release(open) | Pending::Stop(open, _) => open,
        }
    }
}

/// Stands in for the player while there is none: before the display is open, or when the
/// player couldn't be made. Every file it is given fails with the reason (its session ends at
/// once: [`PlayerSlot::stand_in`]).
struct NoPlayer {
    reason: String,
    status: PlayerStatus,
}

impl PlayerControl for NoPlayer {
    fn open(&mut self, path: &Path) {
        self.status = PlayerStatus {
            state: PlayerState::Failed(self.reason.clone()),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            opened: self.status.opened + 1,
            ..PlayerStatus::default()
        };
    }
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, _seconds: f64, _relative: bool) {}
    fn chapter(&mut self, _step: ChapterStep) {}
    fn stop(&mut self) {}
    // no file: no audio to release
    fn release_audio(&mut self) {}
    fn set_followed(&mut self, _followed: bool) {}
    fn status(&self) -> PlayerStatus {
        self.status.clone()
    }
    // no file, no tracks: the loop refuses these for the stand-in (`PlayerSlot::stand_in`)
    // and never gives them
    fn cycle_subtitles(&mut self) {}
    fn cycle_audio(&mut self) {}
    fn select_audio(&mut self, _index: usize) {}
    fn select_subtitles(&mut self, _index: usize) {}
    fn set_subtitle_mode(&mut self, _mode: SubtitleMode) {}
    fn add_subtitle(&mut self, _path: &Path) {}
}

/// The player the loop uses: the stand-in, then the real one. The count of opens carries on
/// across the change, as the model compares it.
struct PlayerSlot {
    player: Box<dyn PlayerControl + Send>,
    base: u64,
    real: bool,
    /// What a stand-in's failure is (no display yet, or no player).
    stand_in: FailureKind,
}

impl PlayerSlot {
    fn none(reason: &str) -> PlayerSlot {
        PlayerSlot {
            player: Box::new(NoPlayer {
                reason: reason.to_string(),
                status: PlayerStatus::default(),
            }),
            base: 0,
            real: false,
            stand_in: FailureKind::NoDisplay,
        }
    }

    fn replace(&mut self, player: Box<dyn PlayerControl + Send>, real: bool) {
        self.base += self.player.status().opened;
        self.player = player;
        self.real = real;
    }

    /// The failure a stand-in gives every file; none from the real player.
    fn stand_in(&self) -> Option<Failure> {
        (!self.real).then(|| Failure::new(self.stand_in, None, "no player"))
    }
}

impl PlayerControl for PlayerSlot {
    fn open(&mut self, path: &Path) {
        self.player.open(path)
    }
    fn play(&mut self) {
        self.player.play()
    }
    fn pause(&mut self) {
        self.player.pause()
    }
    fn seek(&mut self, seconds: f64, relative: bool) {
        self.player.seek(seconds, relative)
    }
    fn chapter(&mut self, step: ChapterStep) {
        self.player.chapter(step)
    }
    fn stop(&mut self) {
        self.player.stop()
    }
    fn release_audio(&mut self) {
        self.player.release_audio()
    }
    fn set_followed(&mut self, followed: bool) {
        self.player.set_followed(followed)
    }
    fn status(&self) -> PlayerStatus {
        let mut s = self.player.status();
        s.opened += self.base;
        s
    }
    fn configure(&mut self, settings: &Settings) {
        self.player.configure(settings)
    }
    fn cycle_subtitles(&mut self) {
        self.player.cycle_subtitles()
    }
    fn cycle_audio(&mut self) {
        self.player.cycle_audio()
    }
    fn select_audio(&mut self, index: usize) {
        self.player.select_audio(index)
    }
    fn select_subtitles(&mut self, index: usize) {
        self.player.select_subtitles(index)
    }
    fn set_subtitle_mode(&mut self, mode: SubtitleMode) {
        self.player.set_subtitle_mode(mode)
    }
    fn add_subtitle(&mut self, path: &Path) {
        self.player.add_subtitle(path)
    }
    fn dropped(&mut self) -> Option<Dropped> {
        self.player.dropped()
    }
}

fn state_name(s: &PlayerState) -> String {
    match s {
        PlayerState::Idle => "idle".into(),
        PlayerState::Opening => "opening".into(),
        PlayerState::Playing => "playing".into(),
        PlayerState::Paused => "paused".into(),
        PlayerState::Ended => "ended".into(),
        PlayerState::Failed(e) => format!("failed ({e})"),
    }
}

/// A listing's failure, for the journal: the core's error as it is, and the system's words
/// for its number when it has one (the screen's words are the UI's).
fn failure(e: &ListError) -> String {
    match e.kind.errno() {
        Some(errno) => format!("{e:?}: {}", std::io::Error::from_raw_os_error(errno)),
        None => format!("{e:?}"),
    }
}

/// A seek's milliseconds as the player takes them.
fn seconds(millis: i64) -> f64 {
    millis as f64 / 1000.0
}

/// Whether a UI's request, once taken, replaces the core's pending standby pause or release
/// of its session (the person asked for something about play and pause themselves).
fn overrides_the_tv(r: &PlaybackRequest) -> bool {
    match r {
        PlaybackRequest::Play { .. }
        | PlaybackRequest::Pause { .. }
        | PlaybackRequest::Stop { .. } => true,
        PlaybackRequest::Open { .. }
        | PlaybackRequest::SeekBy { .. }
        | PlaybackRequest::Chapter { .. }
        | PlaybackRequest::CycleSubtitles { .. }
        | PlaybackRequest::CycleAudio { .. }
        | PlaybackRequest::SelectAudio { .. }
        | PlaybackRequest::SelectSubtitles { .. }
        | PlaybackRequest::SetSubtitles { .. }
        | PlaybackRequest::Progress { .. } => false,
    }
}

/// A playback request, for the journal.
fn playback_text(r: &PlaybackRequest) -> String {
    match r {
        PlaybackRequest::Open { path, .. } => format!("open {}", path.display()),
        PlaybackRequest::Play { .. } => "play".into(),
        PlaybackRequest::Pause { .. } => "pause".into(),
        PlaybackRequest::SeekBy { millis, .. } => format!("seek {:+} s", seconds(*millis)),
        PlaybackRequest::Chapter {
            step: ApiChapterStep::Next,
            ..
        } => "next chapter".into(),
        PlaybackRequest::Chapter {
            step: ApiChapterStep::Previous,
            ..
        } => "previous chapter".into(),
        PlaybackRequest::Stop { .. } => "stop".into(),
        PlaybackRequest::CycleSubtitles { .. } => "next subtitles".into(),
        PlaybackRequest::CycleAudio { .. } => "next audio track".into(),
        PlaybackRequest::SelectAudio { track, .. } => format!("audio track #{}", track.0),
        PlaybackRequest::SelectSubtitles { track, .. } => format!("subtitles #{}", track.0),
        PlaybackRequest::SetSubtitles { mode, .. } => format!("subtitles {mode:?}"),
        PlaybackRequest::Progress { .. } => "progress".into(),
    }
}

/// A refused settings request, for the journal: the setting's name (or the group) and the
/// refusal, never the value asked for (a key is set as a text).
fn settings_refused_text(r: &SettingsRequest, refusal: &SettingsRefusal) -> String {
    match r {
        SettingsRequest::Set { id, key, .. } => {
            format!(
                "settings: #{} set {} refused: {refusal:?}",
                id.0,
                key.as_str()
            )
        }
        SettingsRequest::Reset { id, key } => {
            format!(
                "settings: #{} reset {} refused: {refusal:?}",
                id.0,
                key.as_str()
            )
        }
        SettingsRequest::Auto { id, group, on } => format!(
            "settings: #{} {group:?} Auto {} refused: {refusal:?}",
            id.0,
            if *on { "on" } else { "off" }
        ),
    }
}

/// A change of the settings kept on the box itself, carried out by whoever keeps it.
fn on_the_box(
    time_zone: Option<&mut TimeZone>,
    network_wait: Option<&NetworkWait>,
    change: OnTheBox<'_>,
) -> Result<(), tern_core::prefs::Refusal> {
    match change {
        OnTheBox::TimeZone(zone) => time_zone.map_or(Ok(()), |tz| tz.apply(zone)),
        OnTheBox::NetworkWait(on) => network_wait.map_or(Ok(()), |nw| nw.apply(on)),
    }
}

/// How long the box slept, for the journal.
fn length_text(length: Length) -> String {
    let s = match length {
        Length::Known(d) => d.as_secs(),
        Length::NotKnown => return "a time not known (the clocks show no sleep)".into(),
    };
    match (s / 3600, s / 60 % 60) {
        (0, 0) => format!("{s} s"),
        (0, m) => format!("{m} min {} s", s % 60),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Whether an event may mean a TV is there now to open the display on.
fn wakes_the_display(e: &Event) -> bool {
    match e {
        Event::TvOn | Event::SourceSelected => true,
        Event::Key { state, .. } => state.is_down(),
        Event::TvStandby | Event::SourceLost => false,
    }
}

/// The shares looked at after a wake, one at a time, before the library is scanned.
struct SharesBack {
    left: VecDeque<PathBuf>,
    /// When the next one is looked at; none while one is.
    next: Option<Duration>,
    until: Duration,
    /// The network is waited for until then; none once it is there.
    network_by: Option<Duration>,
}

/// A library `Play` not opened yet.
struct ToPlay {
    session: SessionId,
    item: ItemId,
    /// The playback requests for its session that came meanwhile (asked once it opens).
    waiting: Vec<PlaybackRequest>,
    /// None while the item is being looked up; then what was found, whose share isn't back yet
    /// after a wake.
    found: Option<ShareWait>,
}

struct ShareWait {
    share: PathBuf,
    path: PathBuf,
    playing: tern_api::library::Item,
    until: Duration,
}

pub(crate) struct Shell<S: EventSource> {
    /// The front end on its thread, and the core's end of their link.
    front: Option<Front>,
    /// The display, for the UI's plane, while it may be drawn on.
    plane: PlaneSlot,
    /// Why the loop ends without a stop signal (the UI ended or hung): the exit code.
    ending: Option<ExitCode>,
    /// The settings, the core's: the UI asks for changes and is told of them.
    settings: Keeper,
    /// The playback sessions: which is current, which the player's events are about.
    sessions: Sessions,
    tv: TvPolicy,
    /// A pause or stop waiting for room in the player's queue.
    pending: Option<Pending>,
    /// The TV left the box for another source while this open was current, at this time: its
    /// policy acts at [`SOURCE_SETTLE`] after, unless the TV comes back to the box first.
    source_lost: Option<(u64, Duration)>,
    /// The player left a thread behind: the program restarts.
    restart: Option<Restart>,
    /// The program restarts to repair the library's store.
    repairing: Option<Repairing>,
    /// How the box is rebooted or shut down, and the request under way, if any.
    power: Option<PowerFn>,
    pub(crate) powering: Option<Powering>,
    /// When the box sleeps with the TV, if it can; and the shares waited for after a wake.
    sleep: Option<(SleepConfig, Sleep)>,
    shares_back: Option<SharesBack>,
    /// A UI asked for a check of the library's store, and it isn't answered.
    checking: bool,
    /// The library's threads, if it runs.
    library: Option<LibraryHost>,
    /// The backups' thread, if it runs, and the restore or the backup asked for that is under
    /// way: one at a time.
    backups: Option<Backups>,
    backup_job: Option<BackupRequest>,
    /// How a change of the time zone is carried out, if it is.
    time_zone: Option<TimeZone>,
    /// How a change of the network wait at start is kept, if it is.
    network_wait: Option<NetworkWait>,
    /// The media sources' keeper, if there is one.
    sources: Option<SourcesKeeper>,
    /// When the library scans after a source added or changed (`SCAN_AFTER` after the
    /// latest: close changes give one scan).
    sources_scan: Option<Duration>,
    /// A change of the sources to look at again: when it was made, and the next of
    /// [`SOURCES_CHECKS`].
    sources_check: Option<(Duration, usize)>,
    /// How setup sessions are made, if they can be.
    setup_cfg: Option<SetupConfig>,
    /// The setup session open, if one is (`setup`).
    setup: Option<Session>,
    /// Sessions ended whose thread hasn't yet: joined once it has.
    setup_ending: Vec<Session>,
    /// The last session's serial, and the last id the page's requests were made under.
    setup_serial: u64,
    setup_ids: u64,
    /// The page's request to Radarr or Sonarr under way, and where its answer goes.
    setup_helper: Option<(QueryId, SyncSender<Reply>)>,
    /// SSH's helper, and the thread a UI's SSH requests run on.
    ssh_gate: Option<Arc<SshGate>>,
    ssh: Option<SshWorker>,
    wireguard_gate: Option<Arc<WireGuardGate>>,
    wireguard: Option<WireGuardWorker>,
    /// The search for subtitles online, if its thread runs.
    online: Option<Online>,
    /// The file the player was given last, with its open: what subtitles are looked for.
    film: Option<(u64, PathBuf)>,
    /// For the setup page's server: the loop's news.
    notifier: Notifier,
    /// The library's items the UI was told of, with their files, so a `Play` opens at once
    /// (from the item's resume point) and says what plays.
    items: HashMap<ItemId, (PathBuf, tern_api::library::Item)>,
    /// A library `Play` being opened: its refusal is the `Play`'s.
    library_open: Option<(SessionId, ItemId)>,
    /// The item it plays (a show's: the episode chosen), said just before its `Opening`.
    library_playing: Option<(SessionId, tern_api::library::Item)>,
    /// A library `Play` of an item the loop didn't know, being looked up, or one that waits for
    /// its share.
    looking_up: Option<ToPlay>,
    /// The marks of the episode that plays, until they are said.
    marks: Option<Gathering>,
    /// Where the file playing stopped, recorded as it plays.
    recorder: Recorder,
    /// The loop's clock at its last pass (for what is told between two).
    clock: Duration,
    input: Option<S>,
    player: Option<PlayerSlot>,
    lister: Option<Lister>,
    saver: Option<Saver>,
    screen: Option<Screen>,
    display: Option<Arc<Display>>,
    hotplug: Option<Box<dyn HotplugSource>>,
    notes: Option<Receiver<Note>>,
    wake: WakeReader,
    forwarder: Option<JoinHandle<()>>,
    /// The player's state as the loop last saw it, for the log and the UI's redraws.
    seen_state: PlayerState,
    /// The player's mode changes heard (each asks the UI to draw again).
    mode_changes: u64,
    /// What the UI's plane did (tests).
    #[cfg(test)]
    plane_counts: std::sync::Arc<std::sync::Mutex<crate::plane::PlaneCounts>>,
    /// The sessions' events told to the front end, in order.
    #[cfg(test)]
    told: Vec<PlaybackEvent>,
    stopped: bool,
}

/// Why the normal mode couldn't start: what failed, and the system's error (its number in
/// `error.raw_os_error()`, shown as "(os error N)").
#[derive(Debug)]
pub(crate) struct StartError {
    pub(crate) what: &'static str,
    pub(crate) error: std::io::Error,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.what, self.error)
    }
}

/// What [`Shell::start`] has started so far. Dropped when a later part can't start, it stops
/// them again, every thread joined: the news first (so the screen thread never waits to send
/// any, and a player it made already goes with them, its teardown putting the display back in
/// SDR), the saver, the screen thread (the display it opened closed), then the player events'
/// forwarder, which ends once the player maker and every player are gone. A shell that
/// starts takes them all.
#[derive(Default)]
struct Starting {
    notes: Option<Receiver<Note>>,
    saver: Option<Saver>,
    screen: Option<Screen>,
    forwarder: Option<JoinHandle<()>>,
}

impl Drop for Starting {
    fn drop(&mut self) {
        if self.screen.is_none() && self.forwarder.is_none() && self.saver.is_none() {
            return;
        }
        if let Some(rx) = self.notes.take() {
            for note in rx.try_iter() {
                if let Note::Ready { player: Ok(_), .. } = note {
                    log!("stopping a player made as the start failed");
                }
            }
        }
        drop(self.saver.take());
        drop(self.screen.take());
        if let Some(t) = self.forwarder.take()
            && t.join().is_err()
        {
            log!("the player events' thread panicked");
        }
        log!("the start failed: what had started is stopped");
    }
}

impl<S: EventSource> Shell<S> {
    /// Starts the screen thread (which opens the display and makes the player), the
    /// player events' forwarder, the settings' saver and the front end `ui` on its thread; the
    /// loop itself runs in [`Shell::run`] or [`Shell::turn`]. When a part can't start, what
    /// started before it is stopped again ([`Starting`]) and the error says which part.
    pub(crate) fn start(
        input: S,
        open: OpenDisplay,
        make_player: PlayerMaker,
        ui: Box<dyn Ui>,
        cfg: ShellConfig,
    ) -> Result<Shell<S>, StartError> {
        let failed = |what: &'static str| move |error| StartError { what, error };
        let (wake, waker) = wake::pipe().map_err(failed("the wake-up pipe"))?;
        let (tx, notes) = mpsc::sync_channel(NOTES);
        let mut started = Starting::default();
        started.notes = Some(notes);
        let notifier = Notifier {
            tx,
            waker: waker.clone(),
        };
        let library_notifier = notifier.clone();
        let setup_notifier = notifier.clone();
        // the player reports on an mpsc channel; this thread turns each report into news
        // and a wake-up. It ends when the player (the channel's only sender) is gone.
        let (events_tx, events_rx) = mpsc::channel::<PlayerEvent>();
        let fwd = notifier.clone();
        let forwarder = threads::spawn("player-events", move || {
            while let Ok(ev) = events_rx.recv() {
                fwd.send(Note::Player(ev));
            }
        })
        .map_err(failed("the player-events thread"))?;
        started.forwarder = Some(forwarder);
        let make: MakePlayer = Box::new(move |display| make_player(display, events_tx));
        let screen = Screen::start(
            open,
            make,
            notifier,
            ScreenConfig {
                retry: cfg.display_retry,
                min_gap: cfg.display_min_gap,
                on_display: cfg.on_display,
            },
        )
        .map_err(failed("the screen thread"))?;
        let notify_waker = waker.clone();
        let notify: Notify = Arc::new(move || notify_waker.wake());
        let shares = cfg.roots.iter().find(|r| r.kind == RootKind::Shares);
        let shares = shares.map_or(Path::new(NETWORK_SHARE), |r| r.path.as_path());
        let lister = match cfg.list {
            Some((list, timeout)) => Lister::with(list, shares, timeout, notify),
            None => Lister::new(notify),
        };
        if cfg.hotplug.is_none() {
            log!("no hot-plug events: the display keeps the TV it finds at open");
        }
        let places = cfg
            .roots
            .iter()
            .map(|r| format!("{:?} ({})", r.kind, r.path.display()))
            .collect::<Vec<_>>()
            .join(", ");
        // the UI mode the settings ask for: the display takes it once open (on the Pi it
        // already has it from the settings it opened with)
        // the UI's buffers are the size the display is opened with
        let ui_size = cfg.prefs.settings().ui_size;
        let settings = Keeper::new(cfg.prefs);
        screen.set_ui_mode(settings.ui_mode());
        started.screen = Some(screen);
        started.saver = match cfg.save {
            Some(save) => Some(Saver::start(save).map_err(failed("the settings-saver thread"))?),
            None => {
                log!("no settings store: changes last until the program stops");
                None
            }
        };
        log!("normal mode: places {places}");
        let start = Start {
            roots: cfg.roots.iter().map(api::root).collect(),
            settings: settings.snapshot(),
        };
        let ui_waker = waker.clone();
        let link = ui::channel(
            Arc::new(monotonic_now),
            Arc::new(move || ui_waker.wake()),
            Some(shares.to_path_buf()),
        );
        let slot = PlaneSlot::default();
        let plane = HostPlane::new(slot.clone(), ui_size);
        #[cfg(test)]
        let plane_counts = plane.counts.clone();
        if cfg.power.is_none() {
            log!("no way to reboot or shut down: a UI's power request is refused");
        }
        // the library: a part the program does without when it can't start (logged)
        let mut library = match cfg.library {
            Some(lib) => match LibraryHost::start(
                lib,
                Arc::new(move |n| library_notifier.send(Note::Library(n))),
            ) {
                Ok(host) => {
                    // the first settings: nothing changed for a UI
                    let _ = host.set_prefs(settings.prefs().library());
                    host.set_arr(settings.prefs().arr());
                    Some(host)
                }
                Err(e) => {
                    log!("library: can't start its threads ({e}): no library this run");
                    None
                }
            },
            None => {
                log!("no library: its requests are refused, nothing played is recorded");
                None
            }
        };
        let ssh = match &cfg.ssh {
            Some(gate) => {
                let tell = setup_notifier.clone();
                match SshWorker::start(
                    gate.clone(),
                    Arc::new(move |e| tell.send(Note::Setup(SetupNote::Answer(e)))),
                ) {
                    Ok(w) => Some(w),
                    Err(e) => {
                        log!("ssh: no thread for its helper ({e}): its requests are refused");
                        None
                    }
                }
            }
            None => None,
        };
        let wireguard = cfg.wireguard.as_ref().and_then(|gate| {
            let tell = setup_notifier.clone();
            WireGuardWorker::start(
                gate.clone(),
                Arc::new(move |e| tell.send(Note::Setup(SetupNote::Answer(e)))),
            )
            .inspect_err(|e| {
                log!("wireguard: no thread for its helper ({e}): its requests are refused");
            })
            .ok()
        });
        let backups = cfg.backups.and_then(|backups| {
            let tell = setup_notifier.clone();
            Backups::start(
                backups,
                library.as_mut().and_then(LibraryHost::hold),
                cfg.wireguard.clone(),
                Arc::new(move |n| tell.send(Note::Backup(n))),
            )
            .inspect_err(|e| log!("backup: no thread for it ({e}): none is made in this run"))
            .ok()
        });
        let online = cfg.online.and_then(|online| {
            let tell = setup_notifier.clone();
            Online::start(online, Arc::new(move |n| tell.send(Note::Subtitles(n))))
                .inspect_err(|e| log!("subtitles: no thread to look for them online ({e})"))
                .ok()
        });
        let front = Front::start(ui, start, link, Box::new(plane), waker, cfg.front)
            .map_err(failed("the ui thread"))?;
        log!("front end: {}", front.name());
        Ok(Shell {
            front: Some(front),
            plane: slot,
            ending: None,
            settings,
            sessions: Sessions::new(),
            tv: cfg.tv,
            pending: None,
            restart: None,
            repairing: None,
            power: cfg.power,
            powering: None,
            sleep: cfg.sleep.map(|s| (s, Sleep::new())),
            shares_back: None,
            checking: false,
            library,
            backups,
            backup_job: None,
            time_zone: cfg.time_zone,
            network_wait: cfg.network_wait,
            sources: cfg.sources,
            sources_scan: None,
            sources_check: None,
            setup_cfg: cfg.setup,
            setup: None,
            setup_ending: Vec::new(),
            setup_serial: 0,
            setup_ids: 0,
            setup_helper: None,
            ssh_gate: cfg.ssh,
            ssh,
            wireguard_gate: cfg.wireguard,
            wireguard,
            online,
            film: None,
            notifier: setup_notifier,
            items: HashMap::new(),
            library_open: None,
            library_playing: None,
            looking_up: None,
            marks: None,
            recorder: Recorder::default(),
            clock: Duration::ZERO,
            source_lost: None,
            input: Some(input),
            player: Some(PlayerSlot::none(
                "no display yet (is the TV on and connected to HDMI0?)",
            )),
            lister: Some(lister),
            saver: started.saver.take(),
            screen: started.screen.take(),
            display: None,
            hotplug: cfg.hotplug,
            notes: started.notes.take(),
            wake,
            forwarder: started.forwarder.take(),
            seen_state: PlayerState::Idle,
            mode_changes: 0,
            #[cfg(test)]
            plane_counts,
            #[cfg(test)]
            told: Vec::new(),
            stopped: false,
        })
    }

    /// Runs the loop until a stop signal, the UI's end or hang, or a restart (a thread the
    /// player left behind, a repair of the library's store): then stops the UI and playback
    /// (the display back in SDR),
    /// stops the threads, writes the settings that wait, releases the input, and returns
    /// success after a stop signal, [`UI_ENDED`] or [`UI_HUNG`] after the UI's,
    /// [`PLAYER_LEFT_BEHIND`] or [`REPAIR_THE_STORE`] for the restart.
    pub(crate) fn run(mut self, stop: &SignalFd) -> ExitCode {
        let code = loop {
            let timeout = self.turn(monotonic_now());
            if let Some(code) = self.ending {
                break code;
            }
            let Some(input) = self.input.as_ref() else {
                break ExitCode::FAILURE;
            };
            let mut fds = vec![input.fd(), stop.as_fd(), self.wake.as_fd()];
            if let Some(h) = self.hotplug.as_ref() {
                fds.push(h.fd());
            }
            match wait_readable(&fds, timeout) {
                Ok(ready) => {
                    if ready.get(1).copied().unwrap_or(false) {
                        match stop.take() {
                            Ok(Some(name)) => {
                                log!("{name}: stopping");
                                break ExitCode::SUCCESS;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                log!("reading the stop signal failed: {e}; stopping");
                                break ExitCode::FAILURE;
                            }
                        }
                    }
                }
                Err(e) => {
                    log!("waiting for input failed: {e}; stopping");
                    break ExitCode::FAILURE;
                }
            }
        };
        match self.shutdown() {
            // a UI that doesn't stop when told hangs, whatever ended the loop
            Some(Stopped::Left) if code == ExitCode::SUCCESS => ExitCode::from(UI_HUNG),
            Some(Stopped::Left | Stopped::Joined) | None => code,
        }
    }

    /// One pass of the loop at `now` (the monotonic clock): takes what is there and hands on
    /// what changed. Returns how long the loop may sleep without input.
    pub(crate) fn turn(&mut self, now: Duration) -> Option<Duration> {
        self.clock = now;
        if let Some(f) = self.front.as_mut() {
            f.begin_pass();
        }
        // (before anything that came in since is taken)
        self.look_for_a_sleep(now);
        self.wake.drain();
        let notes: Vec<Note> = match &self.notes {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        for note in notes {
            self.note(note);
        }
        // what changed without an event saying so (the player's threads report through the
        // status)
        self.facts();
        self.hotplugs();
        while let Some(event) = self.input.as_mut().and_then(|i| i.next_event()) {
            if self.display.is_none()
                && wakes_the_display(&event)
                && let Some(s) = &self.screen
            {
                s.retry_display();
            }
            match api::event(&event) {
                Some(e) => self.send(e),
                None => {
                    let names = self.input.as_ref().is_some_and(|i| i.key_names());
                    log!(
                        "{}: not a key the UI can take",
                        tern_input::event_text(&event, names)
                    );
                }
            }
            let suspends = self.settings.prefs().suspend_with_cec();
            if let Some((_, sleep)) = self.sleep.as_mut() {
                sleep.event(&event, now, suspends);
            }
            // the core's policies, once the UI knows what the TV did
            match event {
                Event::TvStandby => {
                    // its own policy, at once, in place of a source loss settling (the box
                    // loses the source as the TV goes to standby)
                    self.source_lost = None;
                    // nothing begins to play with the TV off
                    self.give_up_lookup();
                    self.on_tv(self.tv.standby, End::TvStandby);
                }
                Event::SourceLost => self.lose_source(now),
                Event::SourceSelected => {
                    if self.source_lost.take().is_some() {
                        log!("the TV is back on the box: the file goes on");
                    }
                }
                Event::TvOn => {
                    // the standby is over: a pause or release still waiting for the player
                    // goes
                    if let Some(p @ (Pending::Pause { .. } | Pending::Release(_))) = self.pending {
                        log!("the TV is on again: {p:?} is given up");
                        self.pending = None;
                    }
                }
                Event::Key { .. } => {}
            }
        }
        self.settle_source(now);
        // the UI's requests, in order; then it may draw what they changed
        let requests = match &self.front {
            Some(f) => f.link().take_requests(),
            None => Vec::new(),
        };
        for request in requests {
            self.request(request, now);
        }
        if let Some(f) = &self.front {
            f.link().answered();
        }
        let done = match self.lister.as_mut() {
            Some(lister) => lister.poll(now),
            None => Vec::new(),
        };
        for (mut ids, dir, listing) in done {
            if ids.contains(&A_SHARE) {
                ids.retain(|id| *id != A_SHARE);
                self.share_looked_at(&dir, listing.is_ok(), now);
                if ids.is_empty() {
                    continue;
                }
            }
            match &listing {
                Ok(l) => log!(
                    "listed {}: {} entries{}",
                    dir.display(),
                    l.entries.len(),
                    if l.truncated { ", more not read" } else { "" }
                ),
                Err(e) => log!("can't list {}: {}", dir.display(), failure(e)),
            }
            for event in api::listed(&ids, dir, listing) {
                self.send(event);
            }
        }
        self.retry_pending();
        self.subtitle_got();
        self.power_due(now);
        self.restart(now);
        self.repair_due(now);
        self.sources_check_due(now);
        self.sources_scan_due(now);
        self.setup_due(now);
        let status = self.player.as_ref().map(|p| p.status()).unwrap_or_default();
        if status.state != self.seen_state {
            log!(
                "player: {} -> {}{}",
                state_name(&self.seen_state),
                state_name(&status.state),
                if status.name.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", status.name)
                }
            );
            self.seen_state = status.state.clone();
            // the output may have changed (HDR on or off), and a presenter that stopped may
            // have left a UI change uncommitted: draw again
            self.plane_event(PlaneEvent::Redraw);
        }
        if let Some(input) = self.input.as_mut() {
            input.set_player_state(&status.state);
        }
        // the library: where the file playing is, recorded every so often; the scanner
        // steps back while a file plays
        if self.sessions.theirs()
            && let Some(session) = self.sessions.current()
        {
            self.recorder
                .observe(session, status.position, status.duration);
        }
        if let Some(save) = self.recorder.tick(now) {
            self.record(save);
        }
        if let Some(lib) = &self.library {
            let playing = self
                .sessions
                .state()
                .is_some_and(|s| s != PlayState::Paused);
            lib.playing(playing);
        }
        self.sleep_due(now);
        self.look_at_the_shares(now);
        self.play_what_waited(now);
        self.check_the_ui();

        let mut next: Option<Duration> = None;
        let mut consider = |t: Duration| next = Some(next.map_or(t, |n: Duration| n.min(t)));
        if let Some(t) = self.lister.as_ref().and_then(|l| l.next_deadline()) {
            consider(t);
        }
        if self.pending.is_some() || self.online.as_ref().is_some_and(|o| o.to_add().is_some()) {
            consider(now + PENDING_RETRY);
        }
        if let Some(p) = self.powering.filter(|p| !p.accepted) {
            consider(p.since + POWER_STOP_WAIT);
        }
        if let Some((_, at)) = self.source_lost {
            consider(at + SOURCE_SETTLE);
        }
        if let Some(at) = self.sources_scan {
            consider(at);
        }
        if let Some((changed, n)) = self.sources_check {
            consider(changed + SOURCES_CHECKS[n]);
        }
        if let Some((_, sleep)) = &self.sleep {
            consider(sleep.next(now));
        }
        if let Some(s) = &self.shares_back {
            consider(s.next.map_or(s.until, |at| at.min(s.until)));
        }
        if let Some(w) = self.looking_up.as_ref().and_then(|p| p.found.as_ref()) {
            consider(w.until);
        }
        if let Some(s) = &self.setup {
            consider(s.ends_at);
        }
        if !self.setup_ending.is_empty() {
            // a thread ended: joined at a later pass
            consider(now + Duration::from_millis(250));
        }
        if let Some(r) = self.restart.filter(|_| self.ending.is_none()) {
            // the end's time, or while a session is current, when the core stops it or gives
            // up on it (a pending stop's retries wake the loop meanwhile)
            if let Some(at) = r.at {
                consider(at);
            } else if let Some(heard) = r.heard {
                for t in [heard + RESTART_AFTER, heard + RESTART_AT_THE_LATEST] {
                    if t > now {
                        consider(t);
                    }
                }
            }
        }
        if let Some(Repairing::At(at)) = self.repairing.filter(|_| self.ending.is_none()) {
            consider(at);
        }
        if let Some(left) = self.front.as_ref().and_then(|f| f.deadline()) {
            consider(now + left);
        }
        if let Some(t) = self.recorder.next(now) {
            consider(t.max(now));
        }
        next.map(|t| t.saturating_sub(now))
    }

    /// An event to the front end. A full queue means the UI has stopped reading: the program
    /// ends ([`Shell::check_the_ui`]).
    fn send(&mut self, event: CoreEvent) {
        if let Some(f) = &self.front
            && f.link().send(event).is_err()
        {
            self.check_the_ui();
        }
    }

    /// News of the UI's plane to the front end.
    fn plane_event(&mut self, event: PlaneEvent) {
        if let Some(f) = &self.front
            && f.link().plane(event).is_err()
        {
            self.check_the_ui();
        }
    }

    /// Whether the UI is still there: once it has ended or hangs, the loop ends with its exit
    /// code (`front`), said once.
    fn check_the_ui(&mut self) {
        if self.ending.is_some() || self.stopped {
            return;
        }
        let Some(front) = &self.front else {
            return;
        };
        let name = front.name();
        let code = match front.health() {
            Health::Running => return,
            Health::Ended(Ended::Returned) => {
                log!("the UI ({name}) ended on its own: stopping");
                UI_ENDED
            }
            Health::Ended(Ended::Panicked) => {
                log!("the UI ({name}) panicked: stopping");
                UI_ENDED
            }
            Health::Unread(after) => {
                log!(
                    "the UI ({name}) left an event unread for {:.1} s: it hangs; stopping",
                    after.as_secs_f64()
                );
                UI_HUNG
            }
            Health::Full => {
                log!(
                    "the UI ({name}) has {} events unread: it hangs; stopping",
                    ui::EVENTS
                );
                UI_HUNG
            }
        };
        self.ending = Some(ExitCode::from(code));
    }

    /// Passes the display's hot-plug events to the screen thread (which probes the
    /// connector: the loop never calls the display). A source that fails is dropped, so it
    /// can't keep the loop busy.
    fn hotplugs(&mut self) {
        let Some(source) = self.hotplug.as_mut() else {
            return;
        };
        match source.take() {
            Ok(events) if events.is_empty() => {}
            Ok(events) => {
                for e in &events {
                    log!("hot-plug: {e}");
                }
                if let Some(s) = &self.screen {
                    s.hotplug(events);
                }
            }
            Err(e) => {
                log!("reading hot-plug events failed: {e}; the display keeps its TV as it is");
                self.hotplug = None;
            }
        }
    }

    fn note(&mut self, note: Note) {
        match note {
            Note::Display(Hotplug::PlayingModeGone { playing, ui }) => {
                log!(
                    "the TV no longer takes {playing}: stopping the file; the list comes back in {ui}"
                );
                self.stop_for(End::ModeGone);
            }
            Note::Display(_) => {}
            Note::SinkGone => {
                if let Some((_, sleep)) = self.sleep.as_mut() {
                    sleep.sink(false);
                }
                let out = self.settings.sink_lost();
                log!("settings: no TV now; the last detection stands in");
                self.settings_outcome(out);
            }
            Note::Sink(d) => {
                if let Some((_, sleep)) = self.sleep.as_mut() {
                    sleep.sink(true);
                }
                let out = self.settings.sink_detected(d);
                log!("settings: {}", self.settings.prefs().describe());
                self.settings_outcome(out);
            }
            Note::Library(n) => self.library_note(n),
            Note::Setup(n) => self.setup_note(n),
            Note::Backup(n) => self.backup_note(n),
            Note::Subtitles(n) => {
                let event = self.online.as_mut().and_then(|o| o.note(n));
                self.subtitles_events(event);
            }
            Note::UiMode(outcome) => {
                log!("UI mode: {outcome}");
                let out = self.settings.ui_mode_applied(outcome);
                self.settings_outcome(out);
            }
            Note::Ready { display, player } => {
                // kept only to close it last; the loop itself never calls the display (its
                // lock can be held through a modeset), the UI's thread draws on it
                self.plane.set(display.clone());
                self.display = Some(display);
                self.plane_event(PlaneEvent::Ready);
                if let Some(slot) = self.player.as_mut() {
                    match player {
                        Ok(p) => {
                            log!("player ready");
                            slot.replace(p, true);
                            // made with the settings at start: what they are now
                            slot.configure(&self.settings.reconfigure());
                            match slot.dropped() {
                                None => {}
                                Some(Dropped::Busy) => {
                                    log!(
                                        "the new player didn't take the settings: again with the next file"
                                    );
                                    self.settings.not_given();
                                }
                                Some(Dropped::Stopped) => self.player_gone(),
                            }
                        }
                        Err(e) => {
                            log!("no player: {e}; files can't be played");
                            slot.replace(
                                Box::new(NoPlayer {
                                    reason: format!("no player ({e})"),
                                    status: PlayerStatus::default(),
                                }),
                                false,
                            );
                            slot.stand_in = FailureKind::NoPlayer;
                        }
                    }
                }
            }
            Note::Player(ev) => {
                log!("player event: {ev:?}");
                if ev == PlayerEvent::ModeChanged {
                    self.mode_changes += 1;
                    // the overlay's curve may have changed with the output
                    self.plane_event(PlaneEvent::Redraw);
                }
                if ev == PlayerEvent::LeftBehind {
                    self.left_behind();
                }
                // the session's events, after what the file is and how it plays (`Media`
                // before `Started`), and a track request's answer
                let events = self.sessions.player(&ev);
                self.facts();
                if let PlayerEvent::TrackDone(done) = ev {
                    self.track_answer(done);
                }
                if let PlayerEvent::SubtitleAdded(done) = ev {
                    let event = self.online.as_mut().and_then(|o| o.answered(done));
                    self.subtitles_events(event);
                }
                for e in events {
                    self.tell(e);
                }
            }
        }
    }

    /// A session's event to the front end, with the player's status as it is now.
    fn tell(&mut self, e: PlaybackEvent) {
        // a library Play's open refused: the Play's refusal, and no session
        if let PlaybackEvent::Refused {
            request: PlaybackRequest::Open { session, .. },
            refusal,
        } = &e
            && let Some((s, item)) = self.library_open
            && s == *session
        {
            log!("library: playing item {} refused: {refusal:?}", item.0);
            let event = LibraryEvent::Refused {
                request: LibraryRequest::Play { session: s, item },
                refusal: LibraryError::Playback(*refusal),
            };
            return self.send(event.into());
        }
        // a library Play's open begins: the item it plays first
        if let PlaybackEvent::Opening { session } = &e
            && let Some((s, item)) = self.library_playing.take_if(|(s, _)| *s == *session)
        {
            self.send(LibraryEvent::Playing { session: s, item }.into());
        }
        if let Some(save) = self.recorder.event(&e, self.clock) {
            self.record(save);
        }
        // a session's end takes its pending command with it, before the UI answers (it may
        // open a file under the same id at once)
        if let PlaybackEvent::Ended { .. } = e
            && let Some(p) = self.pending
            && Some(p.open()) != self.sessions.current_open()
        {
            log!("{p:?} given up: its session ended");
            self.pending = None;
        }
        #[cfg(test)]
        self.told.push(e.clone());
        let ended = matches!(e, PlaybackEvent::Ended { .. });
        // the episode playing is read: its marks can be said, after what it is
        let read = match (&e, self.marks.as_mut()) {
            (PlaybackEvent::Media { session, media }, Some(g)) if g.session == *session => {
                g.media(media);
                true
            }
            _ => false,
        };
        self.send(e.into());
        if read {
            self.say_marks();
        }
        // its search ends with it, told after it
        if ended {
            let open = self.sessions.current_open();
            let event = self.online.as_mut().and_then(|o| o.session(open));
            self.subtitles_events(event);
        }
    }

    /// What the current session's file is and how it plays, told as it changes (ADR-0011's
    /// step 9): what the file is once the player has read it, then how it is decoded, the
    /// display, the audio and the subtitles, each when it first shows in the player's status
    /// and again when it changes.
    fn facts(&mut self) {
        let status = self.status();
        // a change a track request made is told as its answer, once
        let (audio_waits, subtitles_waits) = self.sessions.tracks_waiting();
        let Some((session, told)) = self.sessions.told() else {
            return;
        };
        let mut out = Vec::new();
        if !told.media
            && let Some(media) = api::media(&status)
        {
            told.media = true;
            told.subtitle_tracks = media.subtitles.len();
            out.push(PlaybackEvent::Media {
                session,
                media: Box::new(media),
            });
        }
        if told.media {
            let decoding = status
                .video
                .as_ref()
                .and_then(|v| v.decoding.as_ref())
                .map(api::decoding);
            if let Some(d) = decoding.filter(|d| told.decoding.as_ref() != Some(d)) {
                told.decoding = Some(d.clone());
                out.push(PlaybackEvent::Decoding {
                    session,
                    decoding: d,
                });
            }
            let output = status.output.as_ref().map(api::output);
            if let Some(o) = output.filter(|o| told.output.as_ref() != Some(o)) {
                told.output = Some(o.clone());
                out.push(PlaybackEvent::Output {
                    session,
                    output: Box::new(o),
                });
            }
            let audio = status.audio.as_ref().map(api::audio_state);
            if let Some(a) = audio.filter(|a| !audio_waits && told.audio.as_ref() != Some(a)) {
                told.audio = Some(a);
                out.push(PlaybackEvent::Audio { session, audio: a });
            }
            // the list before what shows of it, so a UI knows the track
            if status.subtitle_list.len() > told.subtitle_tracks {
                told.subtitle_tracks = status.subtitle_list.len();
                out.push(PlaybackEvent::SubtitleTracks {
                    session,
                    tracks: api::subtitle_tracks(&status),
                });
            }
            let subtitles = status.subtitle.as_ref().map(api::subtitle_state);
            if let Some(s) =
                subtitles.filter(|s| !subtitles_waits && told.subtitles.as_ref() != Some(s))
            {
                told.subtitles = Some(s);
                out.push(PlaybackEvent::Subtitles {
                    session,
                    subtitles: s,
                });
            }
        }
        for e in out {
            self.tell(e);
        }
    }

    /// The player answered its oldest track request: the state it left (also when nothing
    /// changed; [`Shell::facts`] held a change back for it), or why it refused. Every request
    /// of a session still current is answered once, whatever the status holds.
    fn track_answer(&mut self, done: Result<TrackKind, TrackRefusal>) {
        let Some(request) = self.sessions.track_answered() else {
            return;
        };
        let kind = match done {
            Ok(kind) => kind,
            Err(r) => {
                let refusal = api::track_refusal(r);
                log!("command: {} refused: {refusal:?}", playback_text(&request));
                return self.tell(PlaybackEvent::Refused { request, refusal });
            }
        };
        let status = self.status();
        let session = request.session();
        // a status without the state (none before a file opens) says nothing plays, or shows
        let told = self.sessions.told().map(|(_, t)| t);
        let answer = match kind {
            TrackKind::Audio => {
                let audio = api::audio_state(&status.audio.unwrap_or_default());
                if let Some(t) = told {
                    t.audio = Some(audio);
                }
                PlaybackEvent::Audio { session, audio }
            }
            TrackKind::Subtitles => {
                let subtitles = api::subtitle_state(&status.subtitle.unwrap_or(SubtitleInfo {
                    selection: Selection::Off,
                    failed: None,
                    by_request: false,
                }));
                if let Some(t) = told {
                    t.subtitles = Some(subtitles);
                }
                PlaybackEvent::Subtitles { session, subtitles }
            }
        };
        self.tell(answer);
    }

    /// What the TV did, by the core's policy: a playing file pauses, or the current one
    /// stops (its session ends for `end`), or nothing. At its standby, a file left paused (by
    /// the policy's pause, or by the person before) also lets the sound system sleep: the
    /// audio kept alive through the pause is released, after the pause, whatever the policy
    /// (a stop closes the audio anyway; a file still playing keeps its sound).
    fn on_tv(&mut self, policy: OnTv, end: End) {
        let Some(open) = self.sessions.current_open() else {
            return;
        };
        let release = end == End::TvStandby;
        match policy {
            OnTv::Stop => self.stop_for(end),
            OnTv::Pause if self.sessions.playing() => self.act(Pending::Pause { open, release }),
            OnTv::Pause | OnTv::Nothing => {
                if release && self.sessions.state() == Some(PlayState::Paused) {
                    self.act(Pending::Release(open));
                }
            }
        }
    }

    /// The TV left the box for another source at `now`: its policy for the current file waits
    /// for [`SOURCE_SETTLE`] ([`Shell::settle_source`]). Nothing with no file, or a policy that
    /// does nothing.
    fn lose_source(&mut self, now: Duration) {
        if let OnTv::Nothing = self.tv.source_lost {
            return;
        }
        let Some(open) = self.sessions.current_open() else {
            return;
        };
        if self.source_lost.is_some_and(|(o, _)| o == open) {
            return;
        }
        log!(
            "the TV left the box: {:?} in {SOURCE_SETTLE:?} unless it comes back",
            self.tv.source_lost
        );
        self.source_lost = Some((open, now));
    }

    /// The TV has stayed away from the box for [`SOURCE_SETTLE`]: its policy acts on the file,
    /// if it is still the one current at the loss.
    fn settle_source(&mut self, now: Duration) {
        let Some((open, at)) = self.source_lost else {
            return;
        };
        if self.sessions.current_open() != Some(open) {
            self.source_lost = None;
            return;
        }
        if now < at + SOURCE_SETTLE {
            return;
        }
        self.source_lost = None;
        self.on_tv(self.tv.source_lost, End::SourceLost);
    }

    /// The player left a thread of the file it ended behind (it comes before that file's last
    /// event, or before the next file's `Opening`): the program restarts ([`Shell::restart`]).
    /// The file it is about is the current session's if the player's events are about it
    /// still; once armed, the restart stays as it is.
    fn left_behind(&mut self) {
        if self.restart.is_some() {
            log!("another thread left behind: the restart is under way");
            return;
        }
        let behind = if self.sessions.theirs() {
            self.sessions.current_open()
        } else {
            None
        };
        log!(
            "a thread of the last file was left behind, holding the decoder: the program restarts \
             once no file is current (exit {PLAYER_LEFT_BEHIND})"
        );
        self.restart = Some(Restart {
            behind,
            heard: None,
            at: None,
        });
    }

    /// The restart after a thread left behind, on each pass: a file opened after the one that
    /// left it is stopped at once, typed (`Failed(LeftBehind)`), and that one too if its end
    /// hasn't come within [`RESTART_AFTER`]; once no session is current, the program ends
    /// [`RESTART_AFTER`] later (the UI has shown why), or at [`RESTART_AT_THE_LATEST`] whatever
    /// is current.
    fn restart(&mut self, now: Duration) {
        let Some(mut r) = self.restart.filter(|_| self.ending.is_none()) else {
            return;
        };
        let heard = *r.heard.get_or_insert(now);
        if let Some(open) = self.sessions.current_open() {
            r.at = None;
            let stopping = matches!(self.pending, Some(Pending::Stop(o, _)) if o == open);
            if !stopping && (r.behind != Some(open) || now >= heard + RESTART_AFTER) {
                let failure = Failure::new(
                    FailureKind::LeftBehind,
                    None,
                    "the player left a thread of the last file behind",
                );
                self.stop_for(End::Failed(api::failure(&failure)));
            }
        }
        let late = now >= heard + RESTART_AT_THE_LATEST;
        if self.sessions.current_open().is_some() && !late {
            self.restart = Some(r);
            return;
        }
        let at = *r.at.get_or_insert(now + RESTART_AFTER);
        self.restart = Some(r);
        if now >= at || late {
            if self.sessions.current_open().is_some() {
                log!("the last file's stop wasn't taken in time: restarting all the same");
            }
            log!("restarting: a thread the player left behind holds the decoder");
            self.ending = Some(ExitCode::from(PLAYER_LEFT_BEHIND));
        }
    }

    /// The restart for a repair of the library's store, once due.
    fn repair_due(&mut self, now: Duration) {
        let due = matches!(self.repairing, Some(Repairing::At(at)) if now >= at);
        if due && self.ending.is_none() {
            log!("restarting: the library's store is repaired at the next start");
            self.ending = Some(ExitCode::from(REPAIR_THE_STORE));
        }
    }

    /// The core stops the current file for `end` (a policy, a mode the TV no longer takes).
    fn stop_for(&mut self, end: End) {
        if let Some(open) = self.sessions.current_open() {
            self.act(Pending::Stop(open, end));
        }
    }

    /// The core's own pause, release or stop: given to the player now, or kept until its
    /// queue has room. A stop waiting for the file wins over anything else for it: a pause or
    /// a release is dropped, and a second stop leaves the first one's cause (the session ends
    /// for what stopped it first: a UI's stop and then the TV's standby end it `Stopped`).
    fn act(&mut self, action: Pending) {
        // where the file is as it stops: what the library records
        if let Pending::Stop(..) = action {
            self.observe();
        }
        if let Some(Pending::Stop(open, end)) = self.pending
            && open == action.open()
        {
            if let Pending::Stop(_, also) = action {
                log!("command: stop ({also:?}): a stop ({end:?}) already waits for the file");
            }
            return;
        }
        match action {
            Pending::Pause { release: true, .. } => log!("command: pause (the TV's standby)"),
            Pending::Pause { release: false, .. } => log!("command: pause (the TV's policy)"),
            Pending::Release(_) => {
                log!("command: release the audio kept alive (the TV's standby)")
            }
            Pending::Stop(_, End::Stopped) => log!("command: stop"),
            Pending::Stop(_, end) => log!("command: stop ({end:?})"),
        }
        self.pending = Some(action);
        self.try_pending(true);
    }

    /// The player has stopped (its queue is gone): the stand-in takes its place and fails
    /// every file from now on, and the current session ends `Failed(NoPlayer)`.
    fn player_gone(&mut self) {
        log!("the player has stopped: files can't be played");
        if let Some(slot) = self.player.as_mut() {
            slot.replace(
                Box::new(NoPlayer {
                    reason: "no player (it stopped)".to_string(),
                    status: PlayerStatus::default(),
                }),
                false,
            );
            slot.stand_in = FailureKind::NoPlayer;
        }
        self.pending = None;
        self.sessions.player_gone();
        if let Some(o) = self.online.as_mut() {
            o.player_gone();
        }
        let gone = Failure::new(FailureKind::NoPlayer, None, "the player stopped");
        for e in self.sessions.end(End::Failed(api::failure(&gone))) {
            self.tell(e);
        }
    }

    /// The loop's retry of the core's pending pause, release or stop.
    fn retry_pending(&mut self) {
        self.try_pending(false);
    }

    /// Tries the core's pending pause, release or stop: given up when its session ended (or,
    /// a pause, when the file no longer plays: its release then follows if the file is
    /// paused), done when the player's queue takes it (a standby's pause is followed by its
    /// release), else kept for the loop's next pass. The journal has a line when it first
    /// waits and when it is taken after waiting.
    fn try_pending(&mut self, first: bool) {
        let Some(action) = self.pending else {
            return;
        };
        let open = action.open();
        let ended = self.sessions.current_open() != Some(open);
        if let Pending::Pause { release, .. } = action
            && !ended
            && !self.sessions.playing()
        {
            // it doesn't play (the person paused it, or it ended): no pause; a standby's
            // release still goes to a paused file
            self.pending = None;
            if release && self.sessions.state() == Some(PlayState::Paused) {
                self.act(Pending::Release(open));
            } else if !first {
                log!("{action:?} given up: the file doesn't play");
            }
            return;
        }
        let Some(player) = self.player.as_mut().filter(|_| !ended) else {
            if !first {
                log!("{action:?} given up: its session ended");
            }
            self.pending = None;
            return;
        };
        match action {
            Pending::Pause { .. } => player.pause(),
            Pending::Release(_) => player.release_audio(),
            Pending::Stop(..) => player.stop(),
        }
        match player.dropped() {
            None => {}
            Some(Dropped::Busy) => {
                if first {
                    log!("the player is busy: tried again every {PENDING_RETRY:?}");
                }
                return;
            }
            Some(Dropped::Stopped) => return self.player_gone(),
        }
        if !first {
            log!("{action:?} taken by the player");
        }
        self.pending = None;
        match action {
            Pending::Pause {
                open,
                release: true,
            } => self.act(Pending::Release(open)),
            Pending::Pause { release: false, .. } | Pending::Release(_) => {}
            Pending::Stop(_, end) => {
                for e in self.sessions.end(end) {
                    self.tell(e);
                }
            }
        }
    }

    /// A playback request: refused unless it names the current session (an `Open`, a new
    /// one); else given to the player (a file's settings before its open), and what follows
    /// at once told: the session opening and the one it replaced ending, a stop's end, or the
    /// player's refusal. The rest of the answer comes as the player's events.
    fn playback(&mut self, r: PlaybackRequest, now: Duration) {
        // a library item not opened yet: its session's requests wait for its open (its progress
        // is answered, as a UI asks until it is; a stop gives it up); another file opened first
        // replaces it before it began
        if let Some(p) = self.looking_up.as_mut() {
            if r.session() == p.session {
                match r {
                    PlaybackRequest::Progress { session } => {
                        let status = self.status();
                        let progress = api::progress(&status, false, PlayState::Opening, now);
                        self.tell(PlaybackEvent::Progress { session, progress });
                    }
                    PlaybackRequest::Stop { .. } => {
                        log!("library: item {} stopped before it opened", p.item.0);
                        p.waiting.push(r);
                        self.give_up_lookup();
                    }
                    _ if p.waiting.len() < LOOKUP_WAITING => p.waiting.push(r),
                    _ => self.tell(PlaybackEvent::Refused {
                        request: r,
                        refusal: Refusal::Busy,
                    }),
                }
                return;
            }
            if matches!(r, PlaybackRequest::Open { .. }) {
                log!("library: item {} replaced before it was found", p.item.0);
                self.give_up_lookup();
            }
        }
        // the program is ending: its last session has ended, and no other begins
        if self.stopped {
            let refusal = Refusal::NoPlayer;
            log!(
                "command: {} refused: {refusal:?} (quitting)",
                playback_text(&r)
            );
            return self.tell(PlaybackEvent::Refused {
                request: r,
                refusal,
            });
        }
        // the box is going down (a UI's power request): no file begins
        if self.powering.is_some() && matches!(r, PlaybackRequest::Open { .. }) {
            let refusal = Refusal::NoPlayer;
            log!(
                "command: {} refused: {refusal:?} (a {} is under way)",
                playback_text(&r),
                crate::power::verb(self.powering.map_or(PowerRequest::Reboot, |p| p.request))
            );
            return self.tell(PlaybackEvent::Refused {
                request: r,
                refusal,
            });
        }
        // the program restarts (a thread left behind, a repair): no file begins
        if (self.restart.is_some() || self.repairing.is_some())
            && matches!(r, PlaybackRequest::Open { .. })
        {
            let refusal = Refusal::NoPlayer;
            log!(
                "command: {} refused: {refusal:?} (restarting)",
                playback_text(&r)
            );
            return self.tell(PlaybackEvent::Refused {
                request: r,
                refusal,
            });
        }
        if let Err(refusal) = self.sessions.admit(&r) {
            log!("command: {} refused: {refusal:?}", playback_text(&r));
            return self.tell(PlaybackEvent::Refused {
                request: r,
                refusal,
            });
        }
        if let PlaybackRequest::Stop { .. } = r
            && let Some(open) = self.sessions.current_open()
        {
            // never lost: kept until the player takes it, the session's end then
            return self.act(Pending::Stop(open, End::Stopped));
        }
        // answered at once from the player's status, and not logged: a UI asks it every
        // second while it shows a clock
        if let PlaybackRequest::Progress { session } = r {
            if let Some(state) = self.sessions.state() {
                let status = self.status();
                let progress = api::progress(&status, self.sessions.theirs(), state, now);
                self.tell(PlaybackEvent::Progress { session, progress });
            }
            return;
        }
        let Some(player) = self.player.as_mut() else {
            let refusal = Refusal::NoPlayer;
            log!("command: {} refused: {refusal:?}", playback_text(&r));
            return self.tell(PlaybackEvent::Refused {
                request: r,
                refusal,
            });
        };
        // the settings changed since the player was last given them: before the open, and
        // the open only when the player took them (not a file with stale settings)
        if matches!(r, PlaybackRequest::Open { .. })
            && let Some(settings) = self.settings.for_open()
        {
            log!(
                "command: settings for the next file{}",
                if player.real { "" } else { " (no player)" }
            );
            player.configure(&settings);
            if let Some(d) = player.dropped() {
                self.settings.not_given();
                let refusal = api::dropped(d);
                log!(
                    "command: {} refused: {refusal:?} (the settings before it weren't taken)",
                    playback_text(&r)
                );
                self.tell(PlaybackEvent::Refused {
                    request: r,
                    refusal,
                });
                if d == Dropped::Stopped {
                    self.player_gone();
                }
                return;
            }
        }
        log!(
            "command: {}{}",
            playback_text(&r),
            if player.real { "" } else { " (no player)" }
        );
        match &r {
            PlaybackRequest::Open { path, .. } => {
                // where the file it replaces is, for the library, before it goes
                if self.sessions.theirs() {
                    let status = player.status();
                    if let Some(session) = self.sessions.current() {
                        self.recorder
                            .observe(session, status.position, status.duration);
                    }
                }
                player.open(path)
            }
            PlaybackRequest::Play { .. } => player.play(),
            PlaybackRequest::Pause { .. } => player.pause(),
            PlaybackRequest::SeekBy { millis, .. } => player.seek(seconds(*millis), true),
            PlaybackRequest::Chapter { step, .. } => player.chapter(api::chapter_step(*step)),
            // carried out above, as a pending stop
            PlaybackRequest::Stop { .. } => {}
            PlaybackRequest::CycleSubtitles { .. } => player.cycle_subtitles(),
            PlaybackRequest::CycleAudio { .. } => player.cycle_audio(),
            PlaybackRequest::SelectAudio { track, .. } => {
                player.select_audio(api::stream_index(*track));
            }
            PlaybackRequest::SelectSubtitles { track, .. } => {
                player.select_subtitles(api::stream_index(*track));
            }
            PlaybackRequest::SetSubtitles { mode, .. } => {
                player.set_subtitle_mode(api::subtitle_mode(*mode));
            }
            // answered above
            PlaybackRequest::Progress { .. } => {}
        }
        let stand_in = player.stand_in();
        let dropped = player.dropped();
        // the person's own play or pause comes after the TV's standby: its pending pause
        // goes; a release goes with a play (it reopens the audio), and follows a pause
        if dropped.is_none()
            && overrides_the_tv(&r)
            && let Some(p) = self.pending
            && Some(p.open()) == self.sessions.current_open()
        {
            let play = matches!(r, PlaybackRequest::Play { .. });
            self.pending = match p {
                Pending::Pause {
                    open,
                    release: true,
                }
                | Pending::Release(open)
                    if !play =>
                {
                    Some(Pending::Release(open))
                }
                Pending::Pause { .. } | Pending::Release(_) => None,
                Pending::Stop(..) => Some(p),
            };
        }
        let events = match dropped {
            Some(d) => {
                let refusal = api::dropped(d);
                log!("command: {} refused: {refusal:?}", playback_text(&r));
                self.tell(PlaybackEvent::Refused {
                    request: r,
                    refusal,
                });
                if d == Dropped::Stopped {
                    self.player_gone();
                }
                return;
            }
            None => match &r {
                PlaybackRequest::Open { session, .. } => {
                    let mut out = Vec::new();
                    // a stop still waiting for the player: the session it was for ends as
                    // asked (the open finishes the old file in the player anyway)
                    if let Some(Pending::Stop(stopped, end)) = self.pending
                        && self.sessions.current_open() == Some(stopped)
                    {
                        self.pending = None;
                        out.extend(self.sessions.end(end));
                    }
                    match stand_in {
                        // the stand-in fails the file at once and says nothing more
                        Some(f) => {
                            out.extend(self.sessions.opened(*session, false));
                            out.extend(self.sessions.end(End::Failed(api::failure(&f))));
                        }
                        None => {
                            out.extend(self.sessions.opened(*session, true));
                            if let PlaybackRequest::Open { path, .. } = &r {
                                self.film = self
                                    .sessions
                                    .current_open()
                                    .map(|open| (open, path.clone()));
                                // the item that plays (a show's item: its episode)
                                let item = self
                                    .library_playing
                                    .as_ref()
                                    .filter(|(s, _)| s == session)
                                    .map(|(_, i)| i.id);
                                // the file it replaces, where it was (read before the
                                // open): its end reaches the recorder only after this
                                let replaced =
                                    self.recorder.begin(*session, path.clone(), item, now);
                                if let Some(save) = replaced {
                                    self.record(save);
                                }
                            }
                        }
                    }
                    out
                }
                PlaybackRequest::Stop { .. }
                | PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
                | PlaybackRequest::SeekBy { .. }
                | PlaybackRequest::Chapter { .. }
                | PlaybackRequest::Progress { .. } => Vec::new(),
                PlaybackRequest::CycleSubtitles { .. }
                | PlaybackRequest::CycleAudio { .. }
                | PlaybackRequest::SelectAudio { .. }
                | PlaybackRequest::SelectSubtitles { .. }
                | PlaybackRequest::SetSubtitles { .. } => match stand_in {
                    // the player answers it, in order (`Shell::track_answer`)
                    None => {
                        self.sessions.track_taken(r.clone());
                        Vec::new()
                    }
                    // the stand-in has no file, no tracks
                    Some(_) => vec![PlaybackEvent::Refused {
                        request: r.clone(),
                        refusal: Refusal::NoPlayer,
                    }],
                },
            },
        };
        for e in events {
            self.tell(e);
        }
    }

    /// A settings request: the keeper's answer carried out, then given to the front end.
    fn settings_request(&mut self, r: &SettingsRequest) {
        let out = self.settings_apply(r);
        self.settings_outcome(out);
    }

    /// A settings request to the keeper, with what is kept on the box applied: what follows.
    fn settings_apply(&mut self, r: &SettingsRequest) -> Outcome {
        let (time_zone, network_wait) = (&mut self.time_zone, &self.network_wait);
        let out = self.settings.request_with(r, &mut |change| {
            on_the_box(time_zone.as_mut(), network_wait.as_ref(), change)
        });
        if let Some(SettingsEvent::Refused { refusal, .. }) = &out.event {
            log!("{}", settings_refused_text(r, refusal));
        }
        out
    }

    /// A setting changed for the core's own reasons (the setup's), as a UI's change is
    /// carried out; a UI is told of a change made (`by: None`, as for the core's changes),
    /// not of the answer. The refusal, if refused.
    fn settings_by_the_core(&mut self, key: &str, value: Value) -> Result<(), SettingsRefusal> {
        self.setup_ids += 1;
        let r = SettingsRequest::Set {
            id: SettingsId(crate::setup::IDS_FROM - self.setup_ids),
            key: key.into(),
            value,
        };
        let mut out = self.settings_apply(&r);
        let answer = match out.event.take() {
            Some(SettingsEvent::Refused { refusal, .. }) => Err(refusal),
            Some(SettingsEvent::Changed {
                changes, settings, ..
            }) => {
                out.event = Some(SettingsEvent::Changed {
                    by: None,
                    changes,
                    settings,
                });
                Ok(())
            }
            Some(SettingsEvent::Unchanged { .. }) | None => Ok(()),
        };
        self.settings_outcome(out);
        answer
    }

    /// What follows from a change of the settings: the store's text to the saver, the UI
    /// mode to the screen thread (the loop never calls the display), the event to the front
    /// end.
    fn settings_outcome(&mut self, out: Outcome) {
        if let Some(text) = out.save {
            match &self.saver {
                Some(saver) => saver.save(text),
                None => log!("settings changed; no store to save them in"),
            }
        }
        if let Some(wish) = out.ui_mode {
            match wish {
                None => log!("command: UI mode: the TV's preferred"),
                Some(k) => log!("command: UI mode: {}", k.label()),
            }
            if let Some(s) = &self.screen {
                s.set_ui_mode(wish);
            }
        }
        if let Some(event) = out.event {
            self.send(event.into());
        }
        let changed = match &self.library {
            Some(lib) => {
                lib.set_arr(self.settings.prefs().arr());
                lib.set_prefs(self.settings.prefs().library())
            }
            None => Vec::new(),
        };
        for e in changed {
            self.send(e.into());
        }
    }

    /// A UI's power request: refused `Busy` while one is under way (or was accepted), and
    /// `Unavailable` with no way to ask the system; else the current file stops as at a UI's
    /// `Stop` (no file opens from now on), and the system is asked once the stop is taken
    /// ([`Shell::power_due`]). The only way the core reboots or shuts the box down.
    fn power_request(&mut self, request: PowerRequest, now: Duration) {
        let verb = crate::power::verb(request);
        let refuse = |shell: &mut Self, refusal: PowerRefusal| {
            log!("command: {verb} refused: {refusal:?}");
            shell.send(PowerEvent::Refused { request, refusal }.into());
        };
        if self.powering.is_some() {
            return refuse(self, PowerRefusal::Busy);
        }
        if self.power.is_none() {
            return refuse(self, PowerRefusal::Unavailable { errno: None });
        }
        log!("command: {verb} (asked by the UI): the file stops first");
        self.powering = Some(Powering {
            request,
            since: now,
            accepted: false,
        });
        self.stop_for(End::Stopped);
        self.power_due(now);
    }

    /// The power request under way, on each pass: once no file is current (its stop taken),
    /// or [`POWER_STOP_WAIT`] after the request whatever is, the system is asked, and the UI
    /// told its answer. Accepted, the request stays (the box goes down; the program's end
    /// comes as systemd's stop signal); refused, it goes, and files open again.
    fn power_due(&mut self, now: Duration) {
        let Some(p) = self.powering.filter(|p| !p.accepted) else {
            return;
        };
        if self.sessions.current_open().is_some() {
            if now < p.since + POWER_STOP_WAIT {
                return;
            }
            log!(
                "the file's stop wasn't taken in time: {} all the same",
                crate::power::verb(p.request)
            );
        }
        let request = p.request;
        let verb = crate::power::verb(request);
        let answer = match self.power.as_mut() {
            Some(power) => power(request),
            None => Err(PowerRefusal::Unavailable { errno: None }),
        };
        let event = match answer {
            Ok(()) => {
                log!("{verb}: the system has taken it");
                self.powering = Some(Powering {
                    accepted: true,
                    ..p
                });
                PowerEvent::Accepted { request }
            }
            Err(refusal) => {
                log!("{verb} refused by the system: {refusal:?}");
                self.powering = None;
                PowerEvent::Refused { request, refusal }
            }
        };
        self.send(event.into());
    }

    /// Whether the box slept since the last pass, and what is set up again at once then: CEC
    /// (the adapter comes back without its address, and what the TV did isn't known), the
    /// display (its TV looked at as after a hot plug: the kernel looks at neither its EDID nor
    /// a hot plug that came in the sleep), and the UI, for which the time went on.
    fn look_for_a_sleep(&mut self, now: Duration) {
        let Some((cfg, sleep)) = self.sleep.as_mut() else {
            return;
        };
        let Some(length) = sleep.signs(now, (cfg.slept)(), (cfg.count)()) else {
            return;
        };
        log!("sleep: awake again after {}", length_text(length));
        if let Some(f) = self.front.as_mut() {
            f.woke();
        }
        if let Some(input) = self.input.as_mut() {
            input.woke();
        }
        if let Some(s) = &self.screen {
            s.hotplug(vec![DrmHotplug {
                devname: None,
                connector: None,
            }]);
        }
        self.shares_back = None;
        self.plane_event(PlaneEvent::Redraw);
    }

    /// What the sleep with the TV asks of the loop now ([`Sleep::tick`]).
    fn sleep_due(&mut self, now: Duration) {
        let Some((mut cfg, mut sleep)) = self.sleep.take() else {
            return;
        };
        let on = self.settings.prefs().suspend_with_cec();
        while let Some(what) = sleep.tick(now, on, &mut || self.holds(&cfg)) {
            match what {
                Do::BackUp => {
                    if !self.backups.as_ref().is_some_and(Backups::look_now) {
                        sleep.backed_up(now);
                    }
                }
                Do::Suspend => {
                    log!("sleep: the box sleeps now");
                    let failed = (cfg.failures)().count;
                    let answer = (cfg.suspend)();
                    sleep.answered(answer, failed, now);
                }
                Do::NotSlept => sleep.not_slept(&(cfg.failures)(), now),
                Do::AskTv => {
                    let sent = (self.input.as_mut()).is_some_and(|i| i.ask_tv_power());
                    sleep.asked(sent, now);
                }
                Do::StartAgain => {
                    self.shares_back = Some(SharesBack {
                        left: (cfg.shares)().into(),
                        next: Some(now),
                        until: now + SHARES_WITHIN,
                        network_by: Some(now + NETWORK_WITHIN),
                    });
                }
            }
        }
        self.sleep = Some((cfg, sleep));
    }

    /// What holds a sleep back now.
    fn holds(&self, cfg: &SleepConfig) -> Option<Hold> {
        let ending = self.powering.is_some()
            || self.restart.is_some()
            || self.ending.is_some()
            || self.stopped;
        if ending {
            Some(Hold::Ending)
        } else if self.sessions.current_open().is_some() || self.looking_up.is_some() {
            Some(Hold::File)
        } else if self.checking || self.repairing.is_some() {
            Some(Hold::Store)
        } else if let Some(job) = &self.backup_job {
            Some(match job {
                BackupRequest::Make { .. } => Hold::Backup,
                _ => Hold::Restore,
            })
        } else if self.setup.is_some() {
            Some(Hold::Setup)
        } else if self.saver.as_ref().is_some_and(Saver::busy) {
            Some(Hold::Settings)
        } else {
            (cfg.ssh)().then_some(Hold::Ssh)
        }
    }

    /// After a wake: each share listed once, tried again while it can't be (the look mounts
    /// it, if it can), then the library's places scanned; [`SHARES_WITHIN`] at the latest (a
    /// place that can't be listed loses nothing in the library). None before the network is
    /// there ([`NETWORK_WITHIN`]).
    fn look_at_the_shares(&mut self, now: Duration) {
        let Some(s) = self.shares_back.as_mut() else {
            return;
        };
        if let Some(by) = s.network_by
            && !s.left.is_empty()
        {
            if s.next.is_some_and(|at| now < at) {
                return;
            }
            let there = (self.sleep.as_ref()).is_none_or(|(cfg, _)| (cfg.network)());
            if !there && now < by {
                s.next = Some(now + NETWORK_AGAIN);
                return;
            }
            if !there {
                log!("sleep: still no address on the local network: the shares are tried");
            }
            s.network_by = None;
        }
        let Some(dir) = s.left.front().filter(|_| now < s.until) else {
            log!(
                "sleep: {}: the library is looked at again",
                match s.left.len() {
                    0 => "the shares are back".to_string(),
                    n => format!("{n} share(s) still not there"),
                }
            );
            self.shares_back = None;
            if let Some(lib) = &self.library {
                lib.woke();
            }
            return;
        };
        if s.next.is_some_and(|at| now >= at)
            && let Some(lister) = self.lister.as_mut()
        {
            s.next = None;
            lister.request(A_SHARE, dir, now);
        }
    }

    /// The look at the share `dir` is over: the next one at once, or this one again later.
    fn share_looked_at(&mut self, dir: &Path, listed: bool, now: Duration) {
        let Some(s) = self.shares_back.as_mut() else {
            return;
        };
        if s.left.front().is_none_or(|d| d != dir) {
            return;
        }
        if let Some(dir) = s.left.pop_front().filter(|_| !listed) {
            s.left.push_back(dir);
        }
        s.next = Some(if listed { now } else { now + SHARE_AGAIN });
    }

    /// A library item found: played, or while its share isn't back yet after a wake, kept
    /// until it is ([`Self::play_what_waited`]). `waiting`: what came for its session meanwhile.
    fn play_when_there(
        &mut self,
        (session, item): (SessionId, ItemId),
        path: PathBuf,
        playing: tern_api::library::Item,
        waiting: Vec<PlaybackRequest>,
        now: Duration,
    ) {
        // one not opened yet is replaced
        self.give_up_lookup();
        if let Some(s) = self.shares_back.as_mut()
            && let Some(i) = s.left.iter().position(|d| path.starts_with(d))
            && let Some(share) = s.left.get(i).cloned()
        {
            log!(
                "library: item {} waits for its share after the wake",
                item.0
            );
            // the next one looked at, unless one is being looked at
            if s.next.is_some() {
                s.left.swap(0, i);
            }
            self.looking_up = Some(ToPlay {
                session,
                item,
                waiting,
                found: Some(ShareWait {
                    share,
                    path,
                    playing,
                    until: now + PLAY_WAITS,
                }),
            });
            return;
        }
        self.play_item(session, item, path, playing, now);
        // in order (refused `NotCurrent` if it didn't open)
        for r in waiting {
            self.playback(r, now);
        }
    }

    /// The item that waited for its share is opened once the share is back, or has been waited
    /// for long enough: what is wrong then is the player's to say.
    fn play_what_waited(&mut self, now: Duration) {
        let shares = self.shares_back.as_ref();
        let there =
            |w: &ShareWait| now >= w.until || shares.is_none_or(|s| !s.left.contains(&w.share));
        let ready = self
            .looking_up
            .take_if(|p| p.found.as_ref().is_some_and(there));
        let Some(ToPlay {
            session,
            item,
            waiting,
            found: Some(w),
        }) = ready
        else {
            return;
        };
        self.play_item(session, item, w.path, w.playing, now);
        for r in waiting {
            self.playback(r, now);
        }
    }

    /// One request from the front end: a folder to the lister, the player's to the player
    /// (by its session: [`Shell::playback`]), the settings' to the keeper, a power request
    /// to [`Shell::power_request`].
    fn request(&mut self, request: Request, now: Duration) {
        match request {
            Request::Browse(BrowseRequest::List { id, dir }) => {
                if let Some(lister) = self.lister.as_mut() {
                    log!("listing {}", dir.display());
                    lister.request(id, &dir, now);
                }
            }
            Request::Settings(r) => self.settings_request(&r),
            Request::Playback(r) => self.playback(r, now),
            Request::Power(r) => self.power_request(r, now),
            Request::Library(r) => self.library_request(r, now),
            Request::Sources(r) => self.sources_request(&r, now),
            Request::Setup(r) => self.setup_request(r, now),
            Request::Backup(r) => self.backup_request(r),
            Request::Subtitles(r) => self.subtitles_request(r),
        }
    }

    /// A UI's request about the backups, to their thread; a restore and a backup to make refused
    /// `Busy` while a file is open or opening, another of the two runs, or the program is ending.
    fn backup_request(&mut self, r: BackupRequest) {
        let make = matches!(r, BackupRequest::Make { .. });
        let job = (make || matches!(r, BackupRequest::Restore { .. })).then(|| r.clone());
        let busy = self.sessions.current_open().is_some()
            || self.looking_up.is_some()
            || self.backup_job.is_some()
            || self.repairing.is_some()
            || self.restart.is_some()
            || self.powering.is_some();
        let asked = match &self.backups {
            None => Err(r.refused(BackupError::Unavailable)),
            Some(_) if job.is_some() && busy => Err(r.refused(BackupError::Busy)),
            Some(b) => b.ask(r),
        };
        match asked {
            Ok(()) if job.is_some() => self.backup_job = job,
            Ok(()) => {}
            Err(refused) => {
                if let BackupEvent::Made { made: Err(why), .. } = &refused {
                    log!("backup: asked for, none made ({why:?}); those kept stay");
                }
                self.send(refused.into());
            }
        }
    }

    /// The backups' thread: an answer for the UI, or a part whose keeper is the loop.
    fn backup_note(&mut self, n: BackupNote) {
        match n {
            BackupNote::Event(event) => {
                if matches!(
                    event,
                    BackupEvent::Restored { .. } | BackupEvent::Made { .. }
                ) {
                    self.backup_job = None;
                }
                self.send(event.into());
            }
            BackupNote::Looked => {
                if let Some((_, sleep)) = self.sleep.as_mut() {
                    sleep.backed_up(self.clock);
                }
            }
            BackupNote::Call { call, reply } => {
                let answer = match call {
                    backup::Call::Settings => {
                        backup::Reply::Settings(self.settings.prefs().store_to_back_up())
                    }
                    backup::Call::RestoreSettings(store) => {
                        backup::Reply::Done(self.settings_restore(store))
                    }
                    backup::Call::RestoreSources(sources) => {
                        backup::Reply::Done(self.sources_restore(&sources))
                    }
                };
                // room for one: never waits
                let _ = reply.try_send(answer);
            }
        }
    }

    /// A backup's settings in place of today's, carried out as a UI's change is.
    fn settings_restore(&mut self, store: tern_core::store::Store) -> PartDone {
        let (time_zone, network_wait) = (&mut self.time_zone, &self.network_wait);
        let done = self.settings.restore(store, &mut |change| {
            on_the_box(time_zone.as_mut(), network_wait.as_ref(), change)
        });
        match done {
            Ok((out, later, tidied)) => {
                for line in tidied.said() {
                    log!("{line}");
                }
                self.settings_outcome(out);
                match later {
                    true => PartDone::AtNextStart,
                    false => PartDone::Restored,
                }
            }
            Err(refusal) => {
                log!("backup: the settings' restore refused: {refusal:?}");
                PartDone::Failed
            }
        }
    }

    /// A backup's sources in place of today's: a scan soon, as for one added, and the places of
    /// those gone out of the library, what the user left there kept for them.
    fn sources_restore(&mut self, sources: &OwnSources) -> PartDone {
        let Some(Ok(gone)) = self.sources.as_mut().map(|keeper| keeper.restore(sources)) else {
            return PartDone::Failed;
        };
        self.sources_scan = Some(self.clock + SCAN_AFTER);
        self.sources_check = Some((self.clock, 0));
        if let Some(lib) = &self.library {
            for folder in gone {
                if let Err(e) = lib.forget_place(folder.clone(), true) {
                    log!(
                        "library: {}'s titles stay until they have been missing long enough ({e:?})",
                        folder.display()
                    );
                }
            }
        }
        self.send(SourcesEvent::Changed.into());
        PartDone::Restored
    }

    /// A UI's request about subtitles online (`tern_api::subtitles`).
    fn subtitles_request(&mut self, r: SubtitlesRequest) {
        let prefs = self.settings.prefs().online_subtitles();
        let refuse = |shell: &mut Self, request, refusal| {
            log!("subtitles: a search refused: {refusal:?}");
            shell.send(SubtitlesEvent::Refused { request, refusal }.into());
        };
        match r {
            SubtitlesRequest::Offer { id } => {
                let offer = match &self.online {
                    Some(o) => o.offer(&prefs),
                    None => crate::subtitles::offer(&prefs),
                };
                self.send(SubtitlesEvent::Offer { id, offer }.into());
            }
            SubtitlesRequest::Find {
                id,
                session,
                ref language,
                content,
            } => {
                let current = self.sessions.current() == Some(session);
                // a session is current only once the player took its file
                let film = self
                    .film
                    .clone()
                    .filter(|(open, _)| current && self.sessions.current_open() == Some(*open));
                let Some((open, film)) = film else {
                    return refuse(self, r, SubtitlesRefusal::NotCurrent);
                };
                let known = tern_api::subtitles::LANGUAGES.iter().any(|(c, region)| {
                    *c == language.code && *region == language.region.as_deref()
                });
                if !known {
                    return refuse(self, r, SubtitlesRefusal::NoSuchLanguage);
                }
                log!("command: subtitles online: {} {content:?}", language.tag());
                // what the player knows of the file, once it has begun it
                let status = if self.sessions.theirs() {
                    self.status()
                } else {
                    PlayerStatus::default()
                };
                let ask = Ask {
                    id,
                    session,
                    open,
                    film,
                    duration: status.duration,
                    frame_rate: status.video.map(|v| v.frame_rate),
                    language: language.clone(),
                    content,
                };
                let events = match self.online.as_mut() {
                    Some(o) => o.find(ask, prefs),
                    None => vec![SubtitlesEvent::Found {
                        id,
                        session,
                        result: Err(if prefs.key.is_none() {
                            FindError::NoKey
                        } else {
                            FindError::Failed
                        }),
                    }],
                };
                self.subtitles_events(events);
            }
            SubtitlesRequest::Cancel { id } => {
                let event = self.online.as_mut().and_then(|o| o.cancel(id));
                self.subtitles_events(event);
            }
        }
    }

    fn subtitles_events(&mut self, events: impl IntoIterator<Item = SubtitlesEvent>) {
        for e in events {
            if let SubtitlesEvent::Found { result: Ok(s), .. } = &e {
                log!(
                    "subtitles: got online: #{}, {:?}, {:?}, {} left today",
                    s.track.0,
                    s.matched,
                    s.timing,
                    s.left_today.map_or("?".into(), |n| n.to_string())
                );
            }
            self.send(e.into());
        }
    }

    /// The subtitle a search got, given to the player; again at the next pass when its queue is
    /// full.
    fn subtitle_got(&mut self) {
        let Some(path) = self.online.as_ref().and_then(Online::to_add) else {
            return;
        };
        let Some(player) = self.player.as_mut() else {
            return;
        };
        player.add_subtitle(&path);
        match player.dropped() {
            None => {
                if let Some(o) = self.online.as_mut() {
                    o.taken();
                }
            }
            Some(Dropped::Busy) => {}
            Some(Dropped::Stopped) => self.player_gone(),
        }
    }

    /// A UI's setup request (`tern_api::setup`): a session started (the only way one is) or
    /// ended, `setup.done` switched, SSH's and WireGuard's to their threads.
    fn setup_request(&mut self, r: SetupRequest, now: Duration) {
        let id = r.id();
        let refuse = |shell: &mut Self, error| {
            log!("setup: {r:?} refused: {error:?}");
            shell.send(SetupEvent::Refused { id, error }.into());
        };
        let ssh = |shell: &mut Self, job| {
            let asked = match &shell.ssh {
                Some(w) => w.ask(id, job).map_err(SshError::from),
                None => Err(SshError::Unavailable),
            };
            if let Err(e) = asked {
                shell.send(SetupEvent::Ssh { id, status: Err(e) }.into());
            }
        };
        let wireguard = |shell: &mut Self, job| {
            let asked = match &shell.wireguard {
                Some(w) => w.ask(id, job).map_err(WireGuardError::from),
                None => Err(WireGuardError::Unavailable),
            };
            if let Err(e) = asked {
                shell.send(SetupEvent::WireGuard { id, status: Err(e) }.into());
            }
        };
        match r {
            SetupRequest::Start { .. } => {
                if self.setup.is_some() {
                    return refuse(self, SetupError::Busy);
                }
                let Some(cfg) = self.setup_cfg.clone() else {
                    return refuse(self, SetupError::Unavailable);
                };
                self.setup_serial += 1;
                let notifier = self.notifier.clone();
                let post: crate::setup::Post = Arc::new(move |n| notifier.try_send(Note::Setup(n)));
                let helpers = crate::setup::Helpers {
                    ssh: self.ssh_gate.clone(),
                    wireguard: self.wireguard_gate.clone(),
                };
                match Session::start(&cfg, self.setup_serial, now, post, helpers) {
                    Ok((session, told)) => {
                        self.setup = Some(session);
                        self.send(SetupEvent::Started { id, session: told }.into());
                    }
                    Err(e) => refuse(self, e),
                }
            }
            SetupRequest::End { .. } => {
                if self.setup.is_none() {
                    return refuse(self, SetupError::NoSession);
                }
                self.end_setup(Some(id), EndReason::Asked);
            }
            SetupRequest::Finish { .. } => {
                match self.settings_by_the_core(tern_api::setup::SETUP_DONE, Value::Switch(true)) {
                    Ok(()) => {
                        log!("setup: setup.done on");
                        self.send(SetupEvent::Done { id, done: true }.into());
                    }
                    Err(_) => refuse(self, SetupError::Failed),
                }
            }
            SetupRequest::SshStatus { .. } => ssh(self, SshJob::Status),
            SetupRequest::SshSwitch { on, .. } => ssh(self, SshJob::Switch(on)),
            SetupRequest::SshPassword { password, .. } => {
                let job = SshJob::Password(Wiped::from_str(password.expose()));
                drop(password);
                ssh(self, job);
            }
            SetupRequest::WireGuardStatus { .. } => wireguard(self, WireGuardJob::Status),
            SetupRequest::WireGuardImport { config, .. } => {
                let job = WireGuardJob::Import(Wiped::from_str(config.expose()));
                drop(config);
                wireguard(self, job);
            }
            SetupRequest::WireGuardSwitch { on, .. } => wireguard(self, WireGuardJob::Switch(on)),
            SetupRequest::WireGuardRemove { .. } => wireguard(self, WireGuardJob::Remove),
        }
    }

    /// The session open ends (its socket closed at once, its thread joined once it has
    /// ended), and the UI is told.
    fn end_setup(&mut self, by: Option<SetupId>, reason: EndReason) {
        if let Some(s) = self.setup.take() {
            log!("setup: the page on port {} closes ({reason:?})", s.port);
            s.stop();
            self.setup_ending.push(s);
            self.send(SetupEvent::Ended { by, reason }.into());
        }
    }

    /// The session's time, and the ended sessions' threads joined once they have ended.
    fn setup_due(&mut self, now: Duration) {
        if self.setup.as_ref().is_some_and(|s| now >= s.ends_at) {
            self.end_setup(None, EndReason::Expired);
        }
        // the server ended it itself and its note was dropped (the queue full): ended here
        if let Some(reason) = self.setup.as_ref().and_then(Session::ended_itself) {
            self.end_setup(None, reason);
        }
        self.setup_ending.retain(|s| !s.finished());
    }

    /// News of the setup page's server, or SSH's or WireGuard's answer.
    fn setup_note(&mut self, n: SetupNote) {
        let current =
            |shell: &Self, serial| shell.setup.as_ref().is_some_and(|s| s.serial == serial);
        match n {
            SetupNote::Answer(e) => self.send(e.into()),
            SetupNote::Tell { serial, event } => {
                if current(self, serial) {
                    self.send(event.into());
                }
            }
            SetupNote::End { serial, reason } => {
                if current(self, serial) {
                    self.end_setup(None, reason);
                }
            }
            SetupNote::Call {
                serial,
                call,
                reply,
            } => {
                let answer = if current(self, serial) {
                    match call {
                        Call::View => Reply::View(self.setup_view()),
                        Call::Settings(sets) => {
                            let mut done = Ok(());
                            for (key, value) in sets {
                                if let Err(e) = self.settings_by_the_core(key, value) {
                                    done = Err(e);
                                    break;
                                }
                            }
                            Reply::Settings {
                                done,
                                arr: Box::new(self.settings.prefs().arr()),
                            }
                        }
                        Call::Sources(r) => Reply::Sources(self.setup_sources(&r)),
                        Call::Helper(app, ask) => match self.setup_helper_ask(app, ask, &reply) {
                            // answered when the requests' thread has done it
                            Ok(()) => return,
                            Err(e) => Reply::Helper(Box::new(Err(e))),
                        },
                    }
                } else {
                    Reply::Stale
                };
                // room for one: never waits
                let _ = reply.try_send(answer);
            }
        }
    }

    /// The Tern helper in Radarr or Sonarr, as the setup page's buttons ask: the request a UI
    /// makes, under an id of the page's; its answer goes to `reply` ([`Self::setup_helper_told`]).
    fn setup_helper_ask(
        &mut self,
        app: ArrApp,
        ask: HelperAsk,
        reply: &SyncSender<Reply>,
    ) -> Result<(), HookFailure> {
        self.setup_ids += 1;
        let id = QueryId(crate::setup::IDS_FROM - self.setup_ids);
        let request = match ask {
            HelperAsk::Preview => LibraryRequest::ArrHookPreview { id, app },
            HelperAsk::Install => LibraryRequest::ArrHookInstall { id, app },
            HelperAsk::Remove => LibraryRequest::ArrHookRemove { id, app },
        };
        let asked = match &self.library {
            Some(lib) => lib.ask(request),
            None => Err(LibraryError::NoLibrary),
        };
        match asked {
            Ok(()) => {
                self.setup_helper = Some((id, reply.clone()));
                Ok(())
            }
            Err(LibraryError::Busy) => Err(HookFailure::Busy),
            Err(_) => Err(HookFailure::Backlog),
        }
    }

    /// Whether `e` answers a request of the setup page's: given to the page if it still waits,
    /// never to the UI, which minted no such id.
    fn setup_helper_told(&mut self, e: &LibraryEvent) -> bool {
        let (id, done): (QueryId, Result<Option<HookPreview>, HookFailure>) = match e {
            LibraryEvent::ArrHookPreview { id, result, .. } => (*id, result.clone().map(Some)),
            LibraryEvent::ArrHookDone { id, result, .. } => (*id, result.clone().map(|()| None)),
            _ => return false,
        };
        if crate::setup::IDS_FROM - id.0 > self.setup_ids {
            return false;
        }
        if let Some((_, reply)) = self.setup_helper.take_if(|(asked, _)| *asked == id) {
            // room for one: never waits; the page may have stopped waiting
            let _ = reply.try_send(Reply::Helper(Box::new(done)));
        }
        true
    }

    /// What the setup page shows: the services' settings as a UI sees them (keys only as
    /// set or not), and the sources.
    fn setup_view(&mut self) -> crate::setup::page::PageData {
        const KEYS: [&str; 9] = [
            tern_core::prefs::LIBRARY_TMDB_KEY,
            tern_core::prefs::LIBRARY_MDBLIST_KEY,
            tern_core::prefs::LIBRARY_OPENSUBTITLES_KEY,
            tern_core::prefs::LIBRARY_OPENSUBTITLES_USER,
            tern_core::prefs::LIBRARY_OPENSUBTITLES_PASSWORD,
            tern_core::prefs::RADARR_URL,
            tern_core::prefs::RADARR_API_KEY,
            tern_core::prefs::SONARR_URL,
            tern_core::prefs::SONARR_API_KEY,
        ];
        let snapshot = self.settings.snapshot();
        let values = KEYS
            .iter()
            .filter_map(|k| snapshot.get(k).map(|s| (k.to_string(), s.value.clone())))
            .collect();
        self.setup_ids += 1;
        let list = SourcesRequest::List {
            id: tern_api::sources::SourcesId(crate::setup::IDS_FROM - self.setup_ids),
        };
        crate::setup::page::PageData {
            values,
            sources: self.setup_sources(&list).ok(),
            ssh: None,
            wireguard: None,
            helpers: (self.library.as_ref())
                .map(LibraryHost::entries_on)
                .unwrap_or_default(),
        }
    }

    /// A sources request of the setup page's: carried out as a UI's, the list's change told
    /// to the UI, the answer to the page.
    fn setup_sources(
        &mut self,
        r: &SourcesRequest,
    ) -> Result<Vec<tern_api::sources::SourceInfo>, SourcesError> {
        let mut answer = Err(SourcesError::Failed("no answer".into()));
        for e in self.sources_apply(r, self.clock) {
            match e {
                SourcesEvent::Sources { sources, .. } => answer = sources,
                SourcesEvent::Changed => self.send(e.into()),
            }
        }
        answer
    }

    /// A while after a change of the sources: whether the system has set each of them up. One
    /// it hasn't gets the list written again, which has the helper run again, and is looked at
    /// once more; once it is there, a scan finds it (the one of the change was too early).
    fn sources_check_due(&mut self, now: Duration) {
        let Some((changed, n)) = self.sources_check else {
            return;
        };
        if now < changed + SOURCES_CHECKS[n] {
            return;
        }
        self.sources_check = None;
        let Some(keeper) = &self.sources else {
            return;
        };
        let missing = keeper.not_connected();
        if missing.is_empty() {
            if n > 0 {
                self.sources_scan = Some(now);
            }
            return;
        }
        let names: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        if n + 1 == SOURCES_CHECKS.len() {
            log!(
                "sources: {} still not set up: no more tries until a change or a start",
                names.join(", ")
            );
            return;
        }
        log!("sources: {} not set up yet: asked again", names.join(", "));
        // a failure is said by the keeper
        let _ = keeper.write_again();
        self.sources_check = Some((changed, n + 1));
    }

    /// The scan asked by a source added or changed, once due.
    fn sources_scan_due(&mut self, now: Duration) {
        if self.sources_scan.is_some_and(|at| at <= now) {
            self.sources_scan = None;
            if let Some(lib) = &self.library {
                log!("library: a scan of every place (a media source added or changed)");
                lib.scan();
            }
        }
    }

    /// A UI's sources request, to the keeper (on the loop: small files on the box's own
    /// card). The states it reads take the library's offline places; a source removed has
    /// its titles dropped from the library at once (Tern-side only: its files are never
    /// touched).
    fn sources_request(&mut self, r: &SourcesRequest, now: Duration) {
        for e in self.sources_apply(r, now) {
            self.send(e.into());
        }
    }

    /// A sources request carried out (the scan asked, a source's titles dropped): the events
    /// a UI would be told.
    fn sources_apply(&mut self, r: &SourcesRequest, now: Duration) -> Vec<SourcesEvent> {
        let offline = self
            .library
            .as_ref()
            .map(LibraryHost::offline_places)
            .unwrap_or_default();
        let Some(keeper) = self.sources.as_mut() else {
            return vec![SourcesEvent::Sources {
                id: r.id(),
                sources: Err(SourcesError::Failed("no sources keeper in this run".into())),
            }];
        };
        let answer = keeper.request(r, &offline);
        // a source added or changed: a scan finds it (its first access mounts it) once the
        // helper has been through the list
        let made = answer.events.contains(&SourcesEvent::Changed);
        if made
            && matches!(
                r,
                SourcesRequest::Add { .. } | SourcesRequest::Update { .. }
            )
        {
            self.sources_scan = Some(now + SCAN_AFTER);
            self.sources_check = Some((now, 0));
        }
        if let (Some(folder), Some(lib)) = (answer.removed, &self.library)
            && let Err(e) = lib.forget_place(folder.clone(), false)
        {
            log!(
                "library: {}'s titles stay until they have been missing long enough ({e:?})",
                folder.display()
            );
        }
        answer.events
    }

    /// The player's position and the file's length, read now for the library's records,
    /// while the player's status is the current session's.
    fn observe(&mut self) {
        if !self.sessions.theirs() {
            return;
        }
        let Some(session) = self.sessions.current() else {
            return;
        };
        let status = self.status();
        self.recorder
            .observe(session, status.position, status.duration);
    }

    /// A record of the file playing, for the library's worker.
    fn record(&mut self, save: Save) {
        if let Some(lib) = &self.library {
            lib.save(save);
        }
    }

    /// A UI's library request: a `Play` of an item the loop knows opened at once; a `Scan`
    /// to the scanner; the rest to the worker (`Busy` when its queue is full), whose answers
    /// come back as news. Without a library, every one is answered `NoLibrary`.
    fn library_request(&mut self, r: LibraryRequest, now: Duration) {
        let Some(lib) = &self.library else {
            return self.library_refused(r, LibraryError::NoLibrary);
        };
        match r {
            LibraryRequest::Scan => {
                log!("library: a scan of every place (asked by the UI)");
                lib.scan();
            }
            LibraryRequest::Play { session, item } => match self.items.get(&item).cloned() {
                Some((path, playing)) => {
                    self.play_when_there((session, item), path, playing, Vec::new(), now);
                }
                None => {
                    log!("library: item {} not seen in this run: looked up", item.0);
                    match lib.ask(r.clone()) {
                        Ok(()) => {
                            // an earlier look-up is replaced: its `Play` is refused when its
                            // answer comes, the requests waiting for it now
                            self.give_up_lookup();
                            self.looking_up = Some(ToPlay {
                                session,
                                item,
                                waiting: Vec::new(),
                                found: None,
                            });
                        }
                        Err(e) => self.library_refused(r, e),
                    }
                }
            },
            LibraryRequest::SetPlace { .. } => {
                let asked = lib.ask(r.clone());
                match asked {
                    // recognised again by the next scan, at once
                    Ok(()) => lib.scan(),
                    Err(e) => self.library_refused(r, e),
                }
            }
            LibraryRequest::RepairStore => {
                // with a file open or opening, or the program ending already, not now
                let busy = self.sessions.current_open().is_some()
                    || self.looking_up.is_some()
                    || self.backup_job.is_some()
                    || self.repairing.is_some()
                    || self.restart.is_some()
                    || self.powering.is_some();
                let asked = if busy {
                    Err(LibraryError::Busy)
                } else {
                    lib.ask(r.clone())
                };
                match asked {
                    Ok(()) => self.repairing = Some(Repairing::Asked),
                    Err(e) => self.library_refused(r, e),
                }
            }
            LibraryRequest::CheckStore => match lib.ask(r.clone()) {
                Ok(()) => self.checking = true,
                Err(e) => self.library_refused(r, e),
            },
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
            | LibraryRequest::Places { .. }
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
                if let Err(e) = lib.ask(r.clone()) {
                    self.library_refused(r, e);
                }
            }
        }
    }

    /// A library request answered at once with `refusal`: a query's answer, else refused.
    fn library_refused(&mut self, r: LibraryRequest, refusal: LibraryError) {
        let event = match r {
            LibraryRequest::Row { id, row, kind, .. } => LibraryEvent::Row {
                id,
                row,
                kind,
                items: Err(refusal),
            },
            LibraryRequest::All { id, kind, sort } => LibraryEvent::All {
                id,
                kind,
                sort,
                list: Err(refusal),
            },
            LibraryRequest::Places { id } => LibraryEvent::Places {
                id,
                places: Err(refusal),
            },
            LibraryRequest::Picture { id, picture, .. } => LibraryEvent::Picture {
                id,
                picture,
                image: Err(refusal),
            },
            LibraryRequest::Episodes { id, show } => LibraryEvent::Episodes {
                id,
                show,
                episodes: Err(refusal),
            },
            LibraryRequest::Details { id, item } => LibraryEvent::Details {
                id,
                item,
                details: Err(refusal),
            },
            LibraryRequest::Artwork { item } => LibraryEvent::Artwork {
                item,
                choices: Err(refusal),
            },
            LibraryRequest::Explore { id, list } => LibraryEvent::Explore {
                id,
                list,
                explore: Err(tern_api::library::ExploreError::Library(refusal)),
            },
            LibraryRequest::ExploreDetails { id, kind, tmdb_id } => LibraryEvent::ExploreDetails {
                id,
                kind,
                tmdb_id,
                details: Err(tern_api::library::ExploreError::Library(refusal)),
            },
            LibraryRequest::FileInfo { id, item } => LibraryEvent::FileInfo {
                id,
                item,
                info: Err(refusal),
            },
            LibraryRequest::Search { id, .. } => LibraryEvent::Search {
                id,
                results: Err(refusal),
            },
            LibraryRequest::RequestTitle { id, kind, tmdb_id } => {
                crate::library::arr::refused(id, kind, tmdb_id, refusal)
            }
            LibraryRequest::RequestSeasons { id, tmdb_id, .. } => {
                crate::library::arr::refused(id, tern_api::library::Kind::Shows, tmdb_id, refusal)
            }
            LibraryRequest::ArrHookPreview { .. }
            | LibraryRequest::ArrHookInstall { .. }
            | LibraryRequest::ArrHookRemove { .. } => {
                match crate::library::arr::hook_refused(&r, refusal) {
                    Some(e) => e,
                    None => return,
                }
            }
            LibraryRequest::ArrTitleState { .. } | LibraryRequest::ArrChoices { .. } => {
                match crate::library::arr::state_refused(&r, refusal) {
                    Some(e) => e,
                    None => return,
                }
            }
            LibraryRequest::Play { .. }
            | LibraryRequest::SetWatched { .. }
            | LibraryRequest::ClearResume { .. }
            | LibraryRequest::Remove { .. }
            | LibraryRequest::SetSeasonWatched { .. }
            | LibraryRequest::RemoveSeason { .. }
            | LibraryRequest::SetArtwork { .. }
            | LibraryRequest::ResetArtwork
            | LibraryRequest::CheckStore
            | LibraryRequest::RepairStore
            | LibraryRequest::Scan
            | LibraryRequest::SetPlace { .. }
            | LibraryRequest::ArrStatus { .. } => LibraryEvent::Refused {
                request: r,
                refusal,
            },
        };
        self.send(event.into());
    }

    /// A library item played: its file opened as the UI's session (as an `Open` is, its
    /// refusal the `Play`'s), then sought to its resume point less `RESUME_BACK`.
    fn play_item(
        &mut self,
        session: SessionId,
        item: ItemId,
        path: PathBuf,
        playing: tern_api::library::Item,
        now: Duration,
    ) {
        if playing.id == item {
            log!("library: playing item {}", item.0);
        } else {
            log!(
                "library: playing item {} (of item {})",
                playing.id.0,
                item.0
            );
        }
        let before = self.sessions.current_open();
        let resume = playing.state.resume;
        let episode =
            matches!(playing.title, tern_api::library::Title::Episode { .. }).then_some(playing.id);
        self.library_open = Some((session, item));
        self.library_playing = Some((session, playing));
        self.playback(PlaybackRequest::Open { session, path }, now);
        self.library_open = None;
        self.library_playing = None;
        let start = resume.map(start_at).filter(|s| !s.is_zero());
        // a new open began under the session (not refused, as a `Play` under the session that
        // plays is, nor failed at once by the stand-in for a player)
        let opened =
            self.sessions.current_open() != before && self.sessions.current() == Some(session);
        if opened && let Some(episode) = episode {
            self.gather_marks(session, episode);
        }
        let Some(start) = start.filter(|_| opened) else {
            return;
        };
        let Some(player) = self.player.as_mut().filter(|p| p.stand_in().is_none()) else {
            return;
        };
        log!(
            "command: seek to {} s (the item's resume point)",
            start.as_secs()
        );
        player.seek(start.as_secs_f64(), false);
        match player.dropped() {
            None => self.recorder.seeking(session),
            Some(Dropped::Busy) => log!("the player is busy: the item plays from its start"),
            Some(Dropped::Stopped) => self.player_gone(),
        }
    }

    /// An episode opened under `session`: its marks are put together from now on, with the
    /// settings as they are now. What the library knows of it is asked of the worker; asked
    /// in vain, the file alone says them.
    fn gather_marks(&mut self, session: SessionId, episode: ItemId) {
        let (Some(open), Some(lib)) = (self.sessions.current_open(), &self.library) else {
            return;
        };
        let on = |key| self.settings.prefs().bool_value(key);
        let mut g = Gathering::new(session, open, on(PLAYER_UP_NEXT), on(PLAYER_SKIP_INTRO));
        if let Err(e) = lib.follow(open, episode) {
            log!(
                "library: item {}'s marks from its file alone ({e:?})",
                episode.0
            );
            g.facts(Facts::default());
        }
        self.marks = Some(g);
    }

    /// The marks of the episode playing, said once both the player and the library have told
    /// what they know; for a session that isn't current any more, never. The episode that
    /// follows is kept, so its `Play` opens at once.
    fn say_marks(&mut self) {
        let current = self.sessions.current_open();
        self.marks.take_if(|g| Some(g.open) != current);
        let Some((marks, path)) = self.marks.as_ref().and_then(Gathering::marks) else {
            return;
        };
        let Some(session) = self.marks.take().map(|g| g.session) else {
            return;
        };
        if let Some(at) = marks.credits {
            self.recorder.credits(session, at);
        }
        if let (Some(next), Some(path)) = (&marks.next, path) {
            self.items.insert(next.id, (path, next.clone()));
            // the next one likely opens as this one ends: the screen waits for it a moment
            // before it goes back to the UI mode
            if let Some(p) = self.player.as_mut() {
                p.set_followed(true);
                match p.dropped() {
                    None => {}
                    Some(Dropped::Busy) => {
                        log!("the player is busy: the UI mode comes back before the next episode")
                    }
                    Some(Dropped::Stopped) => self.player_gone(),
                }
            }
        }
        let marks = Box::new(marks);
        self.send(LibraryEvent::Marks { session, marks }.into());
    }

    /// The item being looked up for a `Play` is given up (another file opens first): the
    /// requests waiting for its session are refused `NotCurrent`, as the session never
    /// began (its `Play` is refused when the look-up's answer comes, or now if it came and the
    /// item waited for its share).
    fn give_up_lookup(&mut self) {
        let Some(p) = self.looking_up.take() else {
            return;
        };
        if p.found.is_some() {
            let (session, item) = (p.session, p.item);
            self.library_refused(
                LibraryRequest::Play { session, item },
                LibraryError::Playback(Refusal::NotCurrent),
            );
        }
        for request in p.waiting {
            self.tell(PlaybackEvent::Refused {
                request,
                refusal: Refusal::NotCurrent,
            });
        }
    }

    /// News from the library's threads: an answer or a change for the UI (the items in it
    /// kept, so a `Play` of one opens at once; all forgotten when a list changed), or an item
    /// looked up for a `Play`.
    fn library_note(&mut self, n: LibraryNote) {
        match n {
            LibraryNote::Event(e, files) => {
                if self.setup_helper_told(&e) {
                    return;
                }
                let files: HashMap<ItemId, PathBuf> = files.into_iter().collect();
                self.learn(&e, &files);
                if let LibraryEvent::Scanned { counts } = &e {
                    log!(
                        "library: scan done: {} of {} places ({} offline), {} files, {} new, {} missing",
                        counts.places_done,
                        counts.places,
                        counts.offline,
                        counts.files,
                        counts.new,
                        counts.missing
                    );
                }
                match &e {
                    LibraryEvent::StoreRepairing => {
                        self.repairing = Some(Repairing::At(self.clock + REPAIR_AFTER));
                    }
                    LibraryEvent::Refused {
                        request: LibraryRequest::RepairStore,
                        ..
                    } => self.repairing = None,
                    LibraryEvent::StoreChecked { .. }
                    | LibraryEvent::Refused {
                        request: LibraryRequest::CheckStore,
                        ..
                    } => self.checking = false,
                    _ => {}
                }
                self.send(e.into());
            }
            LibraryNote::Follows { open, facts } => {
                if let Some(g) = self.marks.as_mut().filter(|g| g.open == open) {
                    g.facts(facts);
                    self.say_marks();
                }
            }
            LibraryNote::Resolved {
                session,
                item,
                found,
            } => {
                let waiting = match self.looking_up.take() {
                    Some(p) if p.session == session && p.item == item && p.found.is_none() => {
                        p.waiting
                    }
                    other => {
                        // replaced by another file meanwhile (or the program is ending)
                        self.looking_up = other;
                        let refusal = LibraryError::Playback(Refusal::NotCurrent);
                        return self
                            .library_refused(LibraryRequest::Play { session, item }, refusal);
                    }
                };
                let now = self.clock;
                match found {
                    Ok((path, playing)) => {
                        // a show's item plays its next episode, a collection's one of its films: looked
                        // up each time
                        if !crate::api::library::looked_up_each_time(item) {
                            self.items.insert(item, (path.clone(), playing.clone()));
                        }
                        self.play_when_there((session, item), path, playing, waiting, now);
                    }
                    Err(refusal) => {
                        self.library_refused(LibraryRequest::Play { session, item }, refusal);
                        // refused `NotCurrent`
                        for r in waiting {
                            self.playback(r, now);
                        }
                    }
                }
            }
        }
    }

    /// What the loop keeps of the items the UI is told of (`files`: the files of those in
    /// `e`).
    fn learn(&mut self, e: &LibraryEvent, files: &HashMap<ItemId, PathBuf>) {
        match e {
            LibraryEvent::Row {
                items: Ok(items), ..
            } => self.keep(items, files),
            LibraryEvent::All { list: Ok(list), .. } => self.keep(&list.items, files),
            LibraryEvent::Item { item } | LibraryEvent::ItemChanged { item } => {
                self.keep(std::slice::from_ref(item), files)
            }
            LibraryEvent::Details {
                details: Ok(item), ..
            } => self.keep(std::slice::from_ref(item), files),
            LibraryEvent::Episodes {
                episodes: Ok(show), ..
            } => {
                for s in &show.seasons {
                    self.keep(&s.episodes, files);
                }
            }
            // files came, went or moved: what was kept may be stale
            LibraryEvent::ListChanged { .. } => self.items.clear(),
            LibraryEvent::Search {
                results: Ok(found), ..
            } => {
                for e in &found.entries {
                    if let tern_api::library::SearchEntry::Local(item) = e {
                        self.keep(std::slice::from_ref(item), files);
                    }
                }
            }
            LibraryEvent::Row { items: Err(_), .. }
            | LibraryEvent::All { list: Err(_), .. }
            | LibraryEvent::Details {
                details: Err(_), ..
            }
            | LibraryEvent::Episodes {
                episodes: Err(_), ..
            }
            | LibraryEvent::Picture { .. }
            | LibraryEvent::PictureReady { .. }
            | LibraryEvent::Artwork { .. }
            | LibraryEvent::ArtworkReset { .. }
            | LibraryEvent::StoreChecked { .. }
            | LibraryEvent::StoreRepairing
            | LibraryEvent::StoreRepaired { .. }
            | LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::RowChanged { .. }
            | LibraryEvent::Scanning { .. }
            | LibraryEvent::Scanned { .. }
            | LibraryEvent::Matching { .. }
            | LibraryEvent::RatingsChanged { .. }
            | LibraryEvent::EpisodesChanged { .. }
            | LibraryEvent::Explore { .. }
            | LibraryEvent::ExploreChanged { .. }
            | LibraryEvent::ExploreDetails { .. }
            | LibraryEvent::Search {
                results: Err(_), ..
            }
            | LibraryEvent::Playing { .. }
            | LibraryEvent::Marks { .. }
            | LibraryEvent::Refused { .. }
            | LibraryEvent::TitleRequested { .. }
            | LibraryEvent::ArrStatus { .. }
            | LibraryEvent::ArrHookPreview { .. }
            | LibraryEvent::ArrHookDone { .. }
            | LibraryEvent::ArrTitleState { .. }
            | LibraryEvent::ArrChoices { .. }
            | LibraryEvent::ArrTitleGone { .. }
            | LibraryEvent::ArrTitleChanged { .. }
            | LibraryEvent::FileInfo { .. }
            // its item is played by its id (looked up by the worker if not kept)
            | LibraryEvent::Arrived { .. } => {}
        }
    }

    /// Keeps `items` as they are now, with their files (those that came with them, else
    /// those kept).
    fn keep(&mut self, items: &[tern_api::library::Item], files: &HashMap<ItemId, PathBuf>) {
        for item in items {
            if let Some(path) = files.get(&item.id) {
                self.items.insert(item.id, (path.clone(), item.clone()));
            } else if let Some(entry) = self.items.get_mut(&item.id) {
                entry.1 = item.clone();
            }
        }
    }

    /// What the screen thread has done, once it has handled what was sent so far.
    #[cfg(test)]
    pub(crate) fn screen_report(&self, timeout: Duration) -> Option<crate::screen::ScreenReport> {
        self.screen.as_ref()?.report(timeout)
    }

    /// The player's mode changes the loop has heard.
    #[cfg(test)]
    pub(crate) fn mode_changes(&self) -> u64 {
        self.mode_changes
    }

    /// The settings as the core holds them.
    #[cfg(test)]
    pub(crate) fn prefs(&self) -> &Prefs {
        self.settings.prefs()
    }

    /// The front end's link (the core's end).
    #[cfg(test)]
    pub(crate) fn link(&self) -> Option<&tern_api::ui::Link> {
        self.front.as_ref().map(|f| f.link())
    }

    /// What the UI's plane has done.
    #[cfg(test)]
    pub(crate) fn plane_counts(&self) -> crate::plane::PlaneCounts {
        *self.plane_counts.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Why the loop ends, if it does.
    #[cfg(test)]
    pub(crate) fn ending(&self) -> Option<ExitCode> {
        self.ending
    }

    pub(crate) fn status(&self) -> PlayerStatus {
        self.player.as_ref().map(|p| p.status()).unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn display_ready(&self) -> bool {
        self.display.is_some()
    }

    /// Whether the real player has taken the stand-in's place.
    #[cfg(test)]
    pub(crate) fn player_ready(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.real)
    }

    /// The sessions' events told to the front end so far.
    #[cfg(test)]
    pub(crate) fn told(&self) -> &[PlaybackEvent] {
        &self.told
    }

    /// A request as a front end asks it.
    #[cfg(test)]
    pub(crate) fn ask(&mut self, r: Request, now: Duration) {
        self.request(r, now)
    }

    /// In this order: the current session ended (the UI told), the UI stopped (its thread
    /// joined, or left after [`FrontConfig::stop_within`]: what is returned) and its plane
    /// taken back, playback stopped and its threads joined (the player puts the display back
    /// in the UI mode in SDR), the screen thread stopped, the player events' forwarder
    /// joined (or left after [`FORWARDER_PATIENCE`], held by a thread the player left
    /// behind), the display closed (SDR once more if anything left it otherwise), listings
    /// done or left, the settings that wait written, the input closed (the keyboards' grabs
    /// go with their descriptors).
    fn shutdown(&mut self) -> Option<Stopped> {
        if self.stopped {
            return None;
        }
        self.stopped = true;
        // the core's end ends the current session before the UI goes (where it is recorded)
        self.observe();
        for e in self.sessions.end(End::Stopped) {
            log!("the session ends with the program");
            self.tell(e);
        }
        // one that isn't on the card yet: what is made of it in the time left is seen in the
        // list at the next start
        if let Some(r @ BackupRequest::Make { .. }) = self.backup_job.take() {
            self.send(r.refused(BackupError::Busy).into());
        }
        let stopped = self.front.as_mut().map(|f| f.stop());
        // a UI left running draws no more: its plane is NotReady from now on
        self.plane.clear();
        if let Some(slot) = self.player.take() {
            if slot.real {
                log!(
                    "stopping the player ({})",
                    state_name(&slot.player.status().state)
                );
            }
            drop(slot);
        }
        if let Some(screen) = self.screen.take() {
            drop(screen);
        }
        // news not taken: a player made as the loop stopped goes with it
        if let Some(rx) = self.notes.take() {
            for note in rx.try_iter() {
                if let Note::Ready { player: Ok(p), .. } = note {
                    log!("stopping a player made as the loop stopped");
                    drop(p);
                }
            }
        }
        // the setup page closed, its threads joined (they never wait on the loop now), and
        // SSH's and WireGuard's helper threads
        if let Some(s) = self.setup.take() {
            log!("setup: the page closes with the program");
            drop(s);
        }
        self.setup_ending.clear();
        drop(self.ssh.take());
        drop(self.wireguard.take());
        // a part being restored is whole or as it was, a backup being made there or not
        drop(self.backups.take());
        if let Some(t) = self.forwarder.take() {
            // it ends once every player is gone, unless a thread a player left behind still
            // holds the events' channel: then it is left to end with the process
            let end = std::time::Instant::now() + FORWARDER_PATIENCE;
            while !t.is_finished() && std::time::Instant::now() < end {
                std::thread::sleep(Duration::from_millis(2));
            }
            if !t.is_finished() {
                log!(
                    "the player events' thread is left: a thread the player left behind holds its channel"
                );
            } else if t.join().is_err() {
                log!("the player events' thread panicked");
            }
        }
        if let Some(d) = self.display.take() {
            let others = Arc::strong_count(&d) - 1;
            if others > 0 {
                log!("the display is still held {others} time(s) elsewhere");
            }
            drop(d);
        }
        drop(self.lister.take());
        // what waits is written before the program goes
        drop(self.saver.take());
        // a search under way is given up
        drop(self.online.take());
        // the library's last records written, its threads stopped
        drop(self.library.take());
        // a run of tern-timezone under way stopped, its thread joined
        drop(self.time_zone.take());
        if self.input.take().is_some() {
            log!("input closed");
        }
        log!("stopped");
        // the link goes last: a UI left running reads its stop and nothing more
        drop(self.front.take());
        stopped
    }
}

impl<S: EventSource> Drop for Shell<S> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
pub(crate) mod tests;
