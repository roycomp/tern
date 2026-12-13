// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The normal mode: the file list, the remote and the keyboard, the player and the overlay,
//! driven by one main loop on the program's first thread.
//!
//! The loop waits (poll) on four descriptors and a deadline:
//! - the input (`tern_input::Input`'s epoll: keyboards, CEC, device hot-plug, key timers);
//! - the stop signals (a signalfd);
//! - the kernel's display hot-plug events (a uevent socket: the TV coming on or going to
//!   standby, a new EDID), passed to the screen thread, which follows the TV;
//! - a wake-up pipe the other threads write after putting news on a bounded channel: the
//!   screen thread (the display is open, the player made, the TV found at a connection),
//!   the player's events (a small forwarding thread, as the player reports on an mpsc
//!   channel), a listing that is done;
//! - the deadline: the overlay's timeout and its once-a-second clock, a listing's deadline,
//!   and a look at the player's state every 50 ms for a second after each command.
//!
//! Each pass ([`Shell::turn`]) takes what is there, gives it to the front end, the text UI
//! (`tern_text_ui::App`), as the API's events (`tern_api::CoreEvent`, turned from the core's
//! own types in `api`), carries out what it asks (`tern_api::Request`): the player its
//! commands (none blocks: they go on the player's queue), the lister its folders (each on a
//! thread of its own), the settings' keeper its changes (`settings`: the store's new text then
//! goes to the saver, a thread of its own, and the UI mode to the screen thread). The settings
//! are the core's: the loop gives the player a file's settings before its open, follows the
//! TV's detection, and tells the UI of every change as the API's events. Then it hands a
//! changed view to the screen thread. The loop never waits on the display, a share, the SD
//! card or the player, so the TV's CEC messages are answered at once whatever else happens.

use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tern_api::browse::BrowseRequest;
use tern_api::display::DisplayEvent;
use tern_api::playback::{ChapterStep as ApiChapterStep, PlaybackRequest};
use tern_api::settings::{SettingsEvent, SettingsRequest};
use tern_api::{CoreEvent, Request};
use tern_core::browse::{ListError, NETWORK_SHARE, Root, RootKind};
use tern_core::chapters::ChapterStep;
use tern_core::event::Event;
use tern_core::mode::UiModeOutcome;
use tern_core::prefs::{Detected, Prefs};
use tern_core::settings::Settings;
use tern_core::status::{PlayerControl, PlayerEvent, PlayerState, PlayerStatus};
use tern_display::{Display, DrmHotplug, Hotplug, HotplugMonitor};
use tern_input::{Input, monotonic_now, wait_readable};
use tern_text_ui::app::{App, Screen as Page};
use tern_text_ui::view::View;

use crate::api;
use crate::lister::{ListFn, Lister, Notify};
use crate::persist::{SaveFn, Saver};
use crate::screen::{MakePlayer, OnDisplay, OpenDisplay, Screen, ScreenConfig};
use crate::settings::{Keeper, Outcome};
use crate::signals::SignalFd;
use crate::wake::{self, WakeReader, Waker};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// After a command, the loop looks at the player's state this often for [`LOOK_FOR`], so a
/// pause or a stop shows (and reaches the TV's Deck Status) at once though the player sends
/// no event for it.
const LOOK_EVERY: Duration = Duration::from_millis(50);
const LOOK_FOR: Duration = Duration::from_secs(1);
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
}

/// Stands in for the player while there is none: before the display is open, or when the
/// player couldn't be made. Every file it is given fails with the reason.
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
    fn status(&self) -> PlayerStatus {
        self.status.clone()
    }
}

/// The player the loop uses: the stand-in, then the real one. The count of opens carries on
/// across the change, as the model compares it.
struct PlayerSlot {
    player: Box<dyn PlayerControl + Send>,
    base: u64,
    real: bool,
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
        }
    }

    fn replace(&mut self, player: Box<dyn PlayerControl + Send>, real: bool) {
        self.base += self.player.status().opened;
        self.player = player;
        self.real = real;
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
    }
}

fn page_name(p: Page) -> &'static str {
    match p {
        Page::Files => "file list",
        Page::Playback => "playback",
        Page::Settings => "settings",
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

pub(crate) struct Shell<S: EventSource> {
    app: App,
    /// The settings, the core's: the UI asks for changes and is told of them.
    settings: Keeper,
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
    /// What the loop last saw and sent, for the log and to send only changes.
    sent_view: Option<View>,
    seen_state: PlayerState,
    seen_page: Page,
    /// The player's mode changes heard (each redraws the screen).
    mode_changes: u64,
    look_until: Option<Duration>,
    stopped: bool,
}

impl<S: EventSource> Shell<S> {
    /// Starts the screen thread (which opens the display and makes the player) and the
    /// player events' forwarder; the loop itself runs in [`Shell::run`] or [`Shell::turn`].
    pub(crate) fn start(
        input: S,
        open: OpenDisplay,
        make_player: PlayerMaker,
        cfg: ShellConfig,
    ) -> std::io::Result<Shell<S>> {
        let (wake, waker) = wake::pipe()?;
        let (tx, notes) = mpsc::sync_channel(NOTES);
        let notifier = Notifier {
            tx,
            waker: waker.clone(),
        };
        // the player reports on an mpsc channel; this thread turns each report into news
        // and a wake-up. It ends when the player (the channel's only sender) is gone.
        let (events_tx, events_rx) = mpsc::channel::<PlayerEvent>();
        let fwd = notifier.clone();
        let forwarder = thread::Builder::new()
            .name("player-events".into())
            .spawn(move || {
                while let Ok(ev) = events_rx.recv() {
                    fwd.send(Note::Player(ev));
                }
            })?;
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
        )?;
        let notify_waker = waker.clone();
        let notify: Notify = Arc::new(move || notify_waker.wake());
        let lister = match cfg.list {
            Some((list, timeout)) => {
                let shares = cfg.roots.iter().find(|r| r.kind == RootKind::Shares);
                let shares = shares.map_or(Path::new(NETWORK_SHARE), |r| r.path.as_path());
                Lister::with(list, shares, timeout, notify)
            }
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
        let settings = Keeper::new(cfg.prefs);
        screen.set_ui_mode(settings.ui_mode());
        let app = App::new(
            cfg.roots.iter().map(api::root).collect(),
            settings.snapshot(),
        );
        let saver = match cfg.save {
            Some(save) => Some(Saver::start(save)?),
            None => {
                log!("no settings store: changes last until the program stops");
                None
            }
        };
        log!("normal mode: places {places}");
        Ok(Shell {
            app,
            settings,
            input: Some(input),
            player: Some(PlayerSlot::none(
                "no display yet (is the TV on and connected to HDMI0?)",
            )),
            lister: Some(lister),
            saver,
            screen: Some(screen),
            display: None,
            hotplug: cfg.hotplug,
            notes: Some(notes),
            wake,
            forwarder: Some(forwarder),
            sent_view: None,
            seen_state: PlayerState::Idle,
            seen_page: Page::Files,
            mode_changes: 0,
            look_until: None,
            stopped: false,
        })
    }

    /// Runs the loop until a stop signal: then stops playback (the display back in SDR),
    /// stops the threads, releases the input, and returns success.
    pub(crate) fn run(mut self, stop: &SignalFd) -> ExitCode {
        let code = loop {
            let timeout = self.turn(monotonic_now());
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
        self.shutdown();
        code
    }

    /// One pass of the loop at `now` (the monotonic clock): takes what is there and hands on
    /// what changed. Returns how long the loop may sleep without input.
    pub(crate) fn turn(&mut self, now: Duration) -> Option<Duration> {
        self.wake.drain();
        let notes: Vec<Note> = match &self.notes {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        for note in notes {
            self.note(note, now);
        }
        self.hotplugs();
        let mut status = self.status();
        while let Some(event) = self.input.as_mut().and_then(|i| i.next_event()) {
            if self.display.is_none()
                && wakes_the_display(&event)
                && let Some(s) = &self.screen
            {
                s.retry_display();
            }
            match api::event(&event) {
                Some(e) => self.deliver(e, &status, now),
                None => log!("{event}: not a key the UI can take"),
            }
            status = self.player.as_ref().map(|p| p.status()).unwrap_or_default();
        }
        let done = match self.lister.as_mut() {
            Some(lister) => lister.poll(now),
            None => Vec::new(),
        };
        for (ids, dir, listing) in done {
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
                self.deliver(event, &status, now);
            }
        }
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
            if let Some(s) = &self.screen {
                s.redraw();
            }
        }
        self.app.update(&status, now);
        if self.app.screen() != self.seen_page {
            log!(
                "page: {} -> {}",
                page_name(self.seen_page),
                page_name(self.app.screen())
            );
            self.seen_page = self.app.screen();
        }
        if let Some(input) = self.input.as_mut() {
            input.set_player_state(&status.state);
        }
        let view = View::build(&self.app, &status, now);
        if self.sent_view.as_ref() != Some(&view) {
            if let Some(s) = &self.screen {
                s.show(view.clone());
            }
            self.sent_view = Some(view);
        }

        let mut next = self.app.next_deadline(&status, now);
        let mut consider = |t: Duration| next = Some(next.map_or(t, |n: Duration| n.min(t)));
        if let Some(t) = self.lister.as_ref().and_then(|l| l.next_deadline()) {
            consider(t);
        }
        match self.look_until {
            Some(until) if now < until => consider(now + LOOK_EVERY),
            Some(_) => self.look_until = None,
            None => {}
        }
        next.map(|t| t.saturating_sub(now))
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

    fn note(&mut self, note: Note, now: Duration) {
        match note {
            Note::Display(Hotplug::PlayingModeGone { playing, ui }) => {
                log!(
                    "the TV no longer takes {playing}: stopping the file; the list comes back in {ui}"
                );
                let status = self.status();
                self.deliver(DisplayEvent::PlayingModeGone.into(), &status, now);
            }
            Note::Display(_) => {}
            Note::SinkGone => {
                let out = self.settings.sink_lost();
                log!("settings: no TV now; the last detection stands in");
                self.settings_outcome(out, now);
            }
            Note::Sink(d) => {
                let out = self.settings.sink_detected(d);
                log!("settings: {}", self.settings.prefs().describe());
                self.settings_outcome(out, now);
            }
            Note::UiMode(outcome) => {
                log!("UI mode: {outcome}");
                let out = self.settings.ui_mode_applied(outcome);
                self.settings_outcome(out, now);
            }
            Note::Ready { display, player } => {
                // kept only to close it last; the loop itself never calls the display (its
                // lock can be held through a modeset)
                self.display = Some(display);
                if let Some(slot) = self.player.as_mut() {
                    match player {
                        Ok(p) => {
                            log!("player ready");
                            slot.replace(p, true);
                            // made with the settings at start: what they are now
                            slot.configure(&self.settings.reconfigure());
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
                        }
                    }
                }
            }
            Note::Player(ev) => {
                log!("player event: {ev:?}");
                if ev == PlayerEvent::ModeChanged {
                    self.mode_changes += 1;
                    if let Some(s) = &self.screen {
                        // the overlay's curve may have changed with the output
                        s.redraw();
                    }
                }
            }
        }
    }

    /// An event to the front end, and what it asks carried out, in order.
    fn deliver(&mut self, event: CoreEvent, status: &PlayerStatus, now: Duration) {
        for request in self.app.handle_event(event, status, now) {
            self.request(request, now);
        }
    }

    /// A settings request: the keeper's answer carried out, then given to the front end.
    fn settings_request(&mut self, r: &SettingsRequest, now: Duration) {
        let out = self.settings.request(r);
        if let Some(SettingsEvent::Refused { refusal, .. }) = &out.event {
            log!("settings: {r:?} refused: {refusal:?}");
        }
        self.settings_outcome(out, now);
    }

    /// What follows from a change of the settings: the store's text to the saver, the UI
    /// mode to the screen thread (the loop never calls the display), the event to the front
    /// end.
    fn settings_outcome(&mut self, out: Outcome, now: Duration) {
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
            let status = self.status();
            self.deliver(event.into(), &status, now);
        }
    }

    /// One request from the front end: a folder to the lister, the player's to the player
    /// (a file's settings before its open), the settings' to the keeper.
    fn request(&mut self, request: Request, now: Duration) {
        match request {
            Request::Browse(BrowseRequest::List { id, dir }) => {
                if let Some(lister) = self.lister.as_mut() {
                    log!("listing {}", dir.display());
                    lister.request(id, &dir, now);
                }
            }
            Request::Settings(r) => self.settings_request(&r, now),
            Request::Playback(r) => {
                let Some(player) = self.player.as_mut() else {
                    return;
                };
                // the sessions aren't kept yet: every request goes to the player (step 7's next
                // commit)
                // the settings changed since the player was last given them: before the open
                if matches!(r, PlaybackRequest::Open { .. })
                    && let Some(settings) = self.settings.for_open()
                {
                    log!(
                        "command: settings for the next file{}",
                        if player.real { "" } else { " (no player)" }
                    );
                    player.configure(&settings);
                }
                log!(
                    "command: {}{}",
                    playback_text(&r),
                    if player.real { "" } else { " (no player)" }
                );
                self.look_until = Some(now + LOOK_FOR);
                match r {
                    PlaybackRequest::Open { path, .. } => player.open(&path),
                    PlaybackRequest::Play { .. } => player.play(),
                    PlaybackRequest::Pause { .. } => player.pause(),
                    PlaybackRequest::SeekBy { millis, .. } => player.seek(seconds(millis), true),
                    PlaybackRequest::Chapter { step, .. } => {
                        player.chapter(api::chapter_step(step))
                    }
                    PlaybackRequest::Stop { .. } => player.stop(),
                    PlaybackRequest::CycleSubtitles { .. } => player.cycle_subtitles(),
                    PlaybackRequest::CycleAudio { .. } => player.cycle_audio(),
                }
            }
        }
    }

    /// What the screen thread has done, once it has handled the views sent so far.
    #[cfg(test)]
    pub(crate) fn screen_report(&self, timeout: Duration) -> Option<crate::screen::ScreenReport> {
        self.screen.as_ref()?.report(timeout)
    }

    /// The player's mode changes the loop has heard.
    #[cfg(test)]
    pub(crate) fn mode_changes(&self) -> u64 {
        self.mode_changes
    }

    #[cfg(test)]
    pub(crate) fn app(&self) -> &App {
        &self.app
    }

    /// The settings as the core holds them.
    #[cfg(test)]
    pub(crate) fn prefs(&self) -> &Prefs {
        self.settings.prefs()
    }

    /// The view last handed to the screen.
    #[cfg(test)]
    pub(crate) fn view(&self) -> Option<&View> {
        self.sent_view.as_ref()
    }

    pub(crate) fn status(&self) -> PlayerStatus {
        self.player.as_ref().map(|p| p.status()).unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn display_ready(&self) -> bool {
        self.display.is_some()
    }

    /// In this order: playback stopped and its threads joined (the player puts the display
    /// back in the UI mode in SDR), the screen thread stopped, the player events' forwarder
    /// joined, the display closed (SDR once more if anything left it otherwise), listings
    /// done or left, the input closed (the keyboards' grabs go with their descriptors).
    fn shutdown(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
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
        if let Some(t) = self.forwarder.take()
            && t.join().is_err()
        {
            log!("the player events' thread panicked");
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
        if self.input.take().is_some() {
            log!("input closed");
        }
        log!("stopped");
    }
}

impl<S: EventSource> Drop for Shell<S> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
pub(crate) mod tests;
