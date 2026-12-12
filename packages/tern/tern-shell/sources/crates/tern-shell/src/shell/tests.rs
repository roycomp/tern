// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The whole loop on this machine: media-dev's fake display device (the Pi 5's planes and
//! properties, a virtual clock), the real player on its fake backend (numbered HEVC frames,
//! no audio), scripted input, and a stand-in file tree. The loop's clock (`now`) is the
//! test's, so the overlay's timing is exact; the player and the screen run on their threads
//! in real time, so the tests turn the loop until what they wait for holds.

use super::*;

use std::collections::VecDeque;
use std::io::{PipeReader, PipeWriter};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use tern_core::key::{Key, KeyState};
use tern_core::mode::{FrameRate, ModeTiming, TYPE_PREFERRED};
use tern_core::settings::Settings;
use tern_core::status::Dynamic;
use tern_display::fake::{CONNECTOR, FakeDevice, FakeState, OVERLAY, PRIMARY, prop};
use tern_display::{DisplayConfig, DisplayError, modeinfo_bytes};
use tern_media::Player;
use tern_media::fake::FakeBackend;
use tern_ui::media::{Entry, Listing};
use tern_ui::transfer::Transfer;
use tern_ui::view::FilesView;

use crate::screen::ScreenReport;
use crate::signals::{StopSignals, raise_here};

fn mode(w: u16, h: u16, clock_khz: u32, htotal: u16, vtotal: u16, preferred: bool) -> ModeTiming {
    let mut m = ModeTiming {
        clock_khz,
        hdisplay: w,
        hsync_start: w + 8,
        hsync_end: w + 16,
        htotal,
        vdisplay: h,
        vsync_start: h + 4,
        vsync_end: h + 9,
        vtotal,
        type_: if preferred {
            TYPE_PREFERRED | 0x40
        } else {
            0x40
        },
        name: format!("{w}x{h}"),
        ..Default::default()
    };
    m.vrefresh = (m.refresh_millihertz() + 500) / 1000;
    m
}

/// A TV's modes: 1080p at 60, 59.94, 24 and 23.976 Hz; 2160p at 60 and 23.976 Hz. The first
/// is the UI mode.
pub fn modes() -> Vec<ModeTiming> {
    vec![
        mode(1920, 1080, 148500, 2200, 1125, true),
        mode(1920, 1080, 148352, 2200, 1125, false),
        mode(1920, 1080, 74250, 2750, 1125, false),
        mode(1920, 1080, 74176, 2750, 1125, false),
        mode(3840, 2160, 594000, 4400, 2250, false),
        mode(3840, 2160, 296703, 5500, 2250, false),
    ]
}

fn entry(name: &str, is_dir: bool) -> Entry {
    Entry {
        name: name.into(),
        is_dir,
    }
}

/// The stand-in file tree. `bad.broken` is a file the fake backend can't open.
fn tree(dir: &Path) -> Listing {
    match dir.to_str() {
        Some("/media/videos") => Ok(vec![entry("Films", true), entry("clip.mkv", false)]),
        Some("/media/videos/Films") => Ok(vec![
            entry("a.mkv", false),
            entry("b.mkv", false),
            entry("bad.broken", false),
        ]),
        _ => Err("No such file or directory (os error 2)".into()),
    }
}

/// Events the test scripts, and what the loop told the input (Deck Status).
#[derive(Clone, Default)]
struct Script {
    events: Arc<Mutex<VecDeque<Event>>>,
    decks: Arc<Mutex<Vec<PlayerState>>>,
    released: Arc<AtomicBool>,
}

impl Script {
    fn push(&self, e: Event) {
        self.events.lock().expect("script").push_back(e);
    }
    fn decks(&self) -> Vec<PlayerState> {
        self.decks.lock().expect("script").clone()
    }
}

struct FakeInput {
    script: Script,
    /// Never written: the scripted events are taken on every pass anyway.
    idle: PipeReader,
    _idle_w: PipeWriter,
}

impl EventSource for FakeInput {
    fn fd(&self) -> BorrowedFd<'_> {
        self.idle.as_fd()
    }
    fn next_event(&mut self) -> Option<Event> {
        self.script.events.lock().expect("script").pop_front()
    }
    fn set_player_state(&mut self, state: &PlayerState) {
        let mut decks = self.script.decks.lock().expect("script");
        if decks.last() != Some(state) {
            decks.push(state.clone());
        }
    }
}

impl Drop for FakeInput {
    fn drop(&mut self) {
        self.script.released.store(true, Ordering::SeqCst);
    }
}

struct Options {
    dynamic: Dynamic,
    /// Attempts to open the display that fail ("no TV") before one succeeds.
    open_failures: Arc<AtomicU32>,
    retry: Vec<Duration>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            dynamic: Dynamic::Sdr,
            open_failures: Arc::new(AtomicU32::new(0)),
            retry: vec![Duration::from_millis(20)],
        }
    }
}

struct Rig {
    shell: Shell<FakeInput>,
    script: Script,
    fake: Arc<Mutex<FakeState>>,
    decoders: Arc<AtomicU32>,
    now: Duration,
    /// Holds the dead share's listings until the rig goes.
    _share_gate: mpsc::Sender<()>,
}

impl Rig {
    fn new(o: Options) -> Rig {
        let settings = Settings {
            settle: Duration::ZERO,
            ..Settings::default()
        };
        let (dev, fake) = FakeDevice::pi5(modes(), 0, None);
        let mut dev = Some(dev);
        let failures = o.open_failures.clone();
        let cfg = DisplayConfig::from_settings(&settings);
        let open: OpenDisplay = Box::new(move || {
            if failures.load(Ordering::SeqCst) > 0 {
                failures.fetch_sub(1, Ordering::SeqCst);
                return Err(DisplayError::Unsupported(
                    "connector HDMI-A-1 lists no modes (Disconnected)".into(),
                ));
            }
            let dev = dev
                .take()
                .ok_or_else(|| DisplayError::Unsupported("opened already".into()))?;
            Display::with_device(Box::new(dev), cfg.clone())
        });
        let mut backend = FakeBackend::new(24 * 3600 * 10, FrameRate::new(24000, 1001));
        backend.dynamic = o.dynamic;
        let decoders = backend.decoders.clone();
        let backend = Arc::new(backend);
        let make: PlayerMaker = Box::new(move |display, events| {
            Player::new(backend, display, settings, events)
                .map(|p| Box::new(p) as Box<dyn PlayerControl + Send>)
                .map_err(|e| e.to_string())
        });
        // a share that doesn't answer: its listings wait until the rig goes
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate = Mutex::new(gate_rx);
        let list: ListFn = Arc::new(move |dir: &Path| {
            if dir.starts_with("/media/share") {
                let _ = gate
                    .lock()
                    .map(|rx| rx.recv_timeout(Duration::from_secs(20)));
                return Err("Host is down (os error 112)".into());
            }
            tree(dir)
        });
        let script = Script::default();
        let (idle, idle_w) = std::io::pipe().expect("pipe");
        let input = FakeInput {
            script: script.clone(),
            idle,
            _idle_w: idle_w,
        };
        let cfg = ShellConfig {
            roots: vec![
                Root {
                    label: "Videos".into(),
                    path: PathBuf::from("/media/videos"),
                },
                Root {
                    label: "Network share".into(),
                    path: PathBuf::from("/media/share"),
                },
            ],
            display_retry: o.retry,
            display_min_gap: Duration::ZERO,
            on_display: None,
            list: Some((list, Duration::from_secs(10))),
        };
        let shell = Shell::start(input, open, make, cfg).expect("the shell starts");
        Rig {
            shell,
            script,
            fake,
            decoders,
            now: Duration::from_secs(1000),
            _share_gate: gate_tx,
        }
    }

    fn turn(&mut self) -> Option<Duration> {
        self.shell.turn(self.now)
    }

    /// Turns the loop until `what` holds, at most 10 s of real time.
    fn until(&mut self, why: &str, what: impl Fn(&Rig) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            self.turn();
            if what(self) {
                return;
            }
            assert!(
                Instant::now() < end,
                "timed out waiting for {why}: player {:?}, view {:?}",
                self.shell.status().state,
                self.shell.view()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn event(&mut self, e: Event) {
        self.script.push(e);
        self.turn();
    }

    fn key(&mut self, key: Key) {
        self.script.push(Event::Key {
            key,
            state: KeyState::Pressed,
        });
        self.script.push(Event::Key {
            key,
            state: KeyState::Released,
        });
        self.turn();
    }

    /// The loop's clock moves on by `dt`.
    fn wait(&mut self, dt: Duration) {
        self.now += dt;
        self.turn();
    }

    /// What the screen shows once it has handled every view sent so far.
    fn shown(&self) -> ScreenReport {
        self.shell
            .screen_report(Duration::from_secs(10))
            .expect("the screen thread answers")
    }

    fn files(&self) -> FilesView {
        match self.shown().last {
            Some(View::Files(f)) => f,
            other => panic!("not the file list: {other:?}"),
        }
    }

    fn focused(&self) -> String {
        self.files()
            .rows
            .iter()
            .find(|r| r.focused)
            .map(|r| r.label.clone())
            .unwrap_or_default()
    }

    fn listed(&self, rows: usize) -> bool {
        matches!(self.shell.view(), Some(View::Files(f)) if f.notice.is_none() && f.rows.len() == rows)
    }

    fn state(&self) -> PlayerState {
        self.shell.status().state
    }

    fn last(&self, obj: u32, prop: u32) -> Option<u64> {
        self.fake.lock().expect("fake").last_value(obj, prop)
    }

    /// The UI plane's framebuffer as last committed: 0 when it is off.
    fn ui_plane(&self) -> Option<u64> {
        self.last(OVERLAY, prop::OVERLAY_BASE + prop::FB_ID)
    }

    fn video_plane(&self) -> Option<u64> {
        self.last(PRIMARY, prop::PRIMARY_BASE + prop::FB_ID)
    }

    /// The mode last committed, as `modes()` index.
    fn mode_index(&self) -> Option<usize> {
        let fake = self.fake.lock().expect("fake");
        let blob = fake.last_value(tern_display::fake::CRTC, prop::MODE_ID)?;
        let bytes = fake.blobs.get(&(blob as u32))?;
        modes()
            .iter()
            .position(|m| modeinfo_bytes(m).as_slice() == bytes.as_slice())
    }

    /// Up to the folder of films, from the top.
    fn open_films(&mut self) {
        self.until("the display", |r| r.shell.display_ready());
        self.key(Key::Select);
        self.until("Videos listed", |r| r.listed(2));
        self.key(Key::Select);
        self.until("Films listed", |r| r.listed(3));
    }

    fn play(&mut self, downs: usize) {
        self.open_films();
        for _ in 0..downs {
            self.key(Key::Down);
        }
        self.key(Key::Select);
        assert_eq!(self.shell.app().screen(), Page::Playback);
        self.until("playing", |r| r.state() == PlayerState::Playing);
    }
}

fn overlay_state(r: &ScreenReport) -> Option<String> {
    match &r.last {
        Some(View::Playback(Some(o))) => Some(o.state.clone()),
        _ => None,
    }
}

#[test]
fn from_the_list_to_playback_and_back_at_the_same_entry() {
    let mut r = Rig::new(Options::default());
    r.until("the display", |r| r.shell.display_ready());
    // the places, on the UI plane, for an SDR output
    let shown = r.shown();
    assert!(shown.display_open);
    assert_eq!(shown.transfer, Some(Transfer::Sdr));
    assert_eq!(r.files().title, "Tern");
    assert_eq!(r.focused(), "Videos");
    assert!(r.ui_plane().is_some_and(|fb| fb != 0), "the list is shown");
    // a still list: nothing to wake for, nothing drawn again
    assert_eq!(r.turn(), None);
    let frames = r.shown().frames;
    r.wait(Duration::from_secs(300));
    assert_eq!(r.shown().frames, frames, "an unchanged list isn't redrawn");

    // into a folder
    r.key(Key::Select);
    r.until("Videos listed", |r| r.listed(2));
    assert_eq!(r.files().title, "Videos");
    r.key(Key::Select);
    r.until("Films listed", |r| r.listed(3));
    assert_eq!(r.files().title, "Videos › Films");
    r.key(Key::Down);
    assert_eq!(r.focused(), "b.mkv");

    // play: the overlay shows over the video, in the file's mode
    r.key(Key::Select);
    assert_eq!(r.shell.app().screen(), Page::Playback);
    r.until("playing", |r| r.state() == PlayerState::Playing);
    r.turn();
    let shown = r.shown();
    assert_eq!(overlay_state(&shown).as_deref(), Some("Playing"));
    match &shown.last {
        Some(View::Playback(Some(o))) => assert_eq!(o.title, "b.mkv"),
        other => panic!("no overlay: {other:?}"),
    }
    assert!(
        r.video_plane().is_some_and(|fb| fb != 0),
        "the video plane is on"
    );
    assert_eq!(
        r.mode_index(),
        Some(3),
        "1080p at 23.976 Hz for a 23.976 film"
    );
    assert!(
        r.script.decks().contains(&PlayerState::Playing),
        "Deck Status"
    );

    // redrawn by the second, not by the frame: real time passes, the loop's clock doesn't
    let frames = r.shown().frames;
    for _ in 0..40 {
        r.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(r.shown().frames, frames, "no redraw per video frame");
    r.wait(Duration::from_secs(1));
    assert!(r.shown().frames > frames, "the clock moved: one more frame");

    // 5 s without a key: the overlay goes, the UI plane with it
    r.wait(Duration::from_secs(5));
    assert_eq!(r.shown().last, Some(View::Playback(None)));
    r.until("the UI plane off", |r| r.ui_plane() == Some(0));

    // seek: Right with the overlay closed seeks +10 s (the fake reopens its decoder) and
    // shows the overlay
    assert_eq!(r.decoders.load(Ordering::SeqCst), 1);
    r.key(Key::Right);
    r.until("the seek", |r| r.decoders.load(Ordering::SeqCst) == 2);
    assert!(overlay_state(&r.shown()).is_some(), "the overlay shows");

    // pause: OK on the overlay's play/pause; it stays while paused
    r.key(Key::Select);
    r.until("paused", |r| r.state() == PlayerState::Paused);
    r.turn();
    r.wait(Duration::from_secs(120));
    assert_eq!(overlay_state(&r.shown()).as_deref(), Some("Paused"));
    assert!(r.script.decks().contains(&PlayerState::Paused));

    // stop: back to the list at the same entry, the display in the UI mode, video off
    r.key(Key::Stop);
    assert_eq!(r.shell.app().screen(), Page::Files);
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    r.until("the video plane off", |r| r.video_plane() == Some(0));
    assert_eq!(r.mode_index(), Some(0), "the UI mode again");
    r.turn();
    assert_eq!(r.focused(), "b.mkv");
    assert_eq!(r.files().title, "Videos › Films");
    r.until("the list on the UI plane", |r| {
        r.ui_plane().is_some_and(|fb| fb != 0)
    });
    assert_eq!(r.shown().failures, 0);
    assert_eq!(r.script.decks().last(), Some(&PlayerState::Idle));
}

#[test]
fn a_file_that_fails_says_so_on_the_list_every_time() {
    let mut r = Rig::new(Options::default());
    r.open_films();
    r.key(Key::Down);
    r.key(Key::Down);
    assert_eq!(r.focused(), "bad.broken");
    for attempt in 0..2 {
        r.key(Key::Select);
        r.until("back on the list", |r| {
            r.shell.app().screen() == Page::Files
                && matches!(r.shell.view(), Some(View::Files(f)) if f.message.is_some())
        });
        let message = r.files().message.unwrap_or_default();
        assert!(
            message.starts_with("Could not play bad.broken: "),
            "attempt {attempt}: {message}"
        );
        assert!(message.contains("invalid data"), "{message}");
        assert_eq!(r.focused(), "bad.broken");
    }
    // the list still works; a key clears the message
    r.key(Key::Up);
    assert_eq!(r.focused(), "b.mkv");
    assert_eq!(r.files().message, None);
    assert!(
        matches!(r.mode_index(), None | Some(0)),
        "the screen never left the UI mode"
    );
}

#[test]
fn the_tv_going_to_standby_pauses_and_shows_the_overlay() {
    let mut r = Rig::new(Options::default());
    // on the list it changes nothing
    r.until("the display", |r| r.shell.display_ready());
    r.event(Event::TvStandby);
    assert_eq!(r.state(), PlayerState::Idle);
    r.play(0);
    r.wait(Duration::from_secs(6));
    assert_eq!(r.shown().last, Some(View::Playback(None)));
    r.event(Event::TvStandby);
    r.until("paused", |r| r.state() == PlayerState::Paused);
    r.turn();
    assert_eq!(overlay_state(&r.shown()).as_deref(), Some("Paused"));
    assert!(r.script.decks().contains(&PlayerState::Paused));
}

#[test]
fn sigterm_stops_playback_restores_sdr_and_releases_the_input() {
    // before the shell's threads start: they inherit the mask
    let stop = StopSignals::block().expect("signal mask");
    let signals = stop.fd().expect("signalfd");
    let mut r = Rig::new(Options {
        dynamic: Dynamic::Hdr10,
        ..Options::default()
    });
    r.play(0);
    let hdr = r.last(CONNECTOR, prop::HDR_OUTPUT_METADATA);
    assert!(hdr.is_some_and(|b| b != 0), "HDR on for an HDR10 file");
    assert_eq!(r.mode_index(), Some(3));
    // the overlay (still up since the file started) is drawn for PQ over HDR video
    r.turn();
    let shown = r.shown();
    assert!(overlay_state(&shown).is_some());
    assert_eq!(shown.transfer, Some(Transfer::Pq));

    let Rig {
        shell,
        script,
        fake,
        _share_gate,
        ..
    } = r;
    raise_here(libc::SIGTERM);
    let t0 = Instant::now();
    let code = shell.run(&signals);
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(t0.elapsed() < Duration::from_secs(5), "stopped promptly");
    assert!(script.released.load(Ordering::SeqCst), "the input closed");
    let fake = fake.lock().expect("fake");
    assert_eq!(
        fake.last_value(CONNECTOR, prop::HDR_OUTPUT_METADATA),
        Some(0),
        "no HDR infoframe"
    );
    assert_eq!(fake.last_value(CONNECTOR, prop::COLORSPACE), Some(0));
    assert_eq!(fake.last_value(CONNECTOR, prop::MAX_BPC), Some(8));
    assert_eq!(
        fake.last_value(PRIMARY, prop::PRIMARY_BASE + prop::FB_ID),
        Some(0),
        "video off"
    );
}

#[test]
fn without_a_tv_the_loop_runs_and_tries_again_when_the_tv_comes_on() {
    let failures = Arc::new(AtomicU32::new(u32::MAX));
    let mut r = Rig::new(Options {
        open_failures: failures.clone(),
        // only the TV coming on makes it try again within the test
        retry: vec![Duration::from_secs(600)],
        ..Options::default()
    });
    r.until("a first attempt", |r| r.shown().display_attempts == 1);
    assert!(!r.shell.display_ready());
    // the model runs meanwhile; a file can't be played and says why
    r.key(Key::Select);
    r.until("Videos listed", |r| r.listed(2));
    r.key(Key::Down);
    r.key(Key::Select);
    r.until("back on the list", |r| {
        r.shell.app().screen() == Page::Files
    });
    let message = match r.shell.view() {
        Some(View::Files(f)) => f.message.clone().unwrap_or_default(),
        other => panic!("{other:?}"),
    };
    assert!(message.contains("no display yet"), "{message}");
    // each key asked for an early attempt too (someone is there; maybe the TV is on now)
    let before = r.shown().display_attempts;
    assert!(before > 1, "keys ask for attempts: {before}");
    // the TV comes on
    failures.store(0, Ordering::SeqCst);
    r.event(Event::TvOn);
    r.until("the display", |r| r.shell.display_ready());
    let shown = r.shown();
    assert_eq!(shown.display_attempts, before + 1);
    assert_eq!(r.files().title, "Videos", "the list as it was left");
    // and files play now
    r.key(Key::Up);
    r.key(Key::Select);
    r.until("Films listed", |r| r.listed(3));
    r.key(Key::Select);
    r.until("playing", |r| r.state() == PlayerState::Playing);
}

#[test]
fn the_display_is_tried_again_with_a_delay_until_it_opens() {
    let mut r = Rig::new(Options {
        open_failures: Arc::new(AtomicU32::new(3)),
        retry: vec![Duration::from_millis(10), Duration::from_millis(30)],
        ..Options::default()
    });
    r.until("the display", |r| r.shell.display_ready());
    assert_eq!(r.shown().display_attempts, 4);
    assert_eq!(r.files().title, "Tern");
}

#[test]
fn a_share_that_does_not_answer_doesn_t_hold_the_loop() {
    let mut r = Rig::new(Options::default());
    r.until("the display", |r| r.shell.display_ready());
    r.key(Key::Down);
    assert_eq!(r.focused(), "Network share");
    let t0 = Instant::now();
    r.key(Key::Select);
    let timeout = r.turn();
    assert!(
        t0.elapsed() < Duration::from_millis(200),
        "the loop goes on"
    );
    assert_eq!(timeout, Some(Duration::from_secs(10)), "until its deadline");
    assert_eq!(r.files().notice.as_deref(), Some("Loading…"));
    // the deadline passes on the loop's clock
    r.wait(Duration::from_secs(10));
    assert_eq!(
        r.files().notice.as_deref(),
        Some("Not available (no answer within 10 s)")
    );
    // Back and another place still work
    r.key(Key::Back);
    r.key(Key::Up);
    r.key(Key::Select);
    r.until("Videos listed", |r| r.listed(2));
}

#[test]
fn the_stand_in_player_counts_on_into_the_real_one() {
    let mut slot = PlayerSlot::none("no display yet");
    slot.open(Path::new("/x/a.mkv"));
    slot.open(Path::new("/x/a.mkv"));
    let s = slot.status();
    assert_eq!(s.opened, 2);
    assert_eq!(s.name, "a.mkv");
    assert!(matches!(s.state, PlayerState::Failed(ref m) if m == "no display yet"));
    let mut fake = tern_ui::fake::FakePlayer::new();
    fake.open(Path::new("/x/b.mkv"));
    slot.replace(Box::new(fake), true);
    assert_eq!(slot.status().opened, 3, "the count goes on");
}
