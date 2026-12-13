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

use tern_core::browse::{Entry, ListErrorKind, Listing, Place};
use tern_core::key::{Key, KeyState};
use tern_core::mode::{FrameRate, ModeTiming, TYPE_PREFERRED};
use tern_core::settings::Settings;
use tern_core::status::Dynamic;
use tern_display::fake::{CONNECTOR, FakeDevice, FakeSink, FakeState, OVERLAY, PRIMARY, prop};
use tern_display::{Connection, DisplayConfig, DisplayError, modeinfo_bytes};
use tern_input::CecConfig;
use tern_input::cec::adapter::CecPort;
use tern_input::cec::fake::{FakeAdapter, FakeKernel};
use tern_input::cec::msg;
use tern_media::Player;
use tern_media::fake::FakeBackend;
use tern_text_ui::transfer::Transfer;
use tern_text_ui::view::FilesView;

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
pub(crate) fn modes() -> Vec<ModeTiming> {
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
        _ => Err(ListError {
            place: Place::Local,
            kind: ListErrorKind::NotFound,
        }),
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

/// A commit's flag: only tested, not made (drm_mode.h).
const DRM_MODE_ATOMIC_TEST_ONLY: u32 = 0x0100;

/// The modes the kernel lists for HDMI with no EDID (`drm_add_modes_noedid` up to 1024x768,
/// none preferred): what the Pi had after a boot with the TV in standby.
fn no_edid_modes() -> Vec<ModeTiming> {
    vec![
        mode(1024, 768, 65000, 1344, 806, false),
        mode(800, 600, 40000, 1056, 628, false),
        mode(640, 480, 25175, 800, 525, false),
    ]
}

/// A 4K TV's EDID block 0: the header, a maker, and a byte telling one sink from another.
fn edid(which: u8) -> Vec<u8> {
    let mut e = vec![0u8; 128];
    e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    e[8..10].copy_from_slice(&[0x4c, 0x2d]);
    e[12] = which;
    e
}

/// A 4K TV whose preferred mode is 2160p60, last in its list.
fn tv_4k() -> Vec<ModeTiming> {
    let mut m = modes();
    for x in &mut m {
        x.type_ = 0x40;
    }
    m.push(mode(3840, 2160, 594000, 4400, 2250, true));
    m
}

/// The kernel's display hot-plug events, scripted.
#[derive(Clone, Default)]
struct Hotplugs(Arc<Mutex<Vec<DrmHotplug>>>);

impl Hotplugs {
    fn push(&self, connector: Option<u32>) {
        self.0.lock().expect("hotplugs").push(DrmHotplug {
            devname: Some("dri/card1".into()),
            connector,
        });
    }
}

struct FakeHotplug {
    events: Hotplugs,
    idle: PipeReader,
    _idle_w: PipeWriter,
}

impl HotplugSource for FakeHotplug {
    fn fd(&self) -> BorrowedFd<'_> {
        self.idle.as_fd()
    }
    fn take(&mut self) -> std::io::Result<Vec<DrmHotplug>> {
        Ok(std::mem::take(
            &mut *self.events.0.lock().expect("hotplugs"),
        ))
    }
}

struct FakeInput {
    script: Script,
    /// The CEC port over a fake adapter, read on every pass (the real one is polled).
    cec: Option<CecPort>,
    cec_events: VecDeque<Event>,
    /// Never written: the scripted events are taken on every pass anyway.
    idle: PipeReader,
    _idle_w: PipeWriter,
}

impl EventSource for FakeInput {
    fn fd(&self) -> BorrowedFd<'_> {
        self.idle.as_fd()
    }
    fn next_event(&mut self) -> Option<Event> {
        if let Some(e) = self.script.events.lock().expect("script").pop_front() {
            return Some(e);
        }
        if let Some(port) = self.cec.as_mut() {
            port.handle_all(tern_input::monotonic_now(), &mut self.cec_events);
        }
        self.cec_events.pop_front()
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
    /// The connector at start: its modes, the mode running, its EDID.
    start: (Vec<ModeTiming>, usize, Option<Vec<u8>>),
    /// The display's hot-plug events (none: the loop has no source).
    hotplug: Option<Hotplugs>,
    /// A CEC adapter with this physical address at start.
    cec: Option<u16>,
    /// How often the display looks for a TV while there is no EDID (zero: never).
    edid_recheck: Duration,
    /// The settings store as it was saved before.
    store: tern_core::store::Store,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            dynamic: Dynamic::Sdr,
            open_failures: Arc::new(AtomicU32::new(0)),
            retry: vec![Duration::from_millis(20)],
            start: (modes(), 0, None),
            hotplug: None,
            cec: None,
            edid_recheck: Duration::ZERO,
            store: tern_core::store::Store::new(),
        }
    }
}

struct Rig {
    shell: Shell<FakeInput>,
    script: Script,
    fake: Arc<Mutex<FakeState>>,
    hotplugs: Hotplugs,
    cec: Option<Arc<Mutex<FakeKernel>>>,
    decoders: Arc<AtomicU32>,
    /// The settings store's texts, as the saver wrote them.
    saved: Arc<Mutex<Vec<String>>>,
    now: Duration,
    /// Holds the dead share's listings until the rig goes.
    _share_gate: mpsc::Sender<()>,
}

impl Rig {
    fn new(o: Options) -> Rig {
        let settings = Settings {
            settle: Duration::ZERO,
            edid_recheck: o.edid_recheck,
            ..Settings::default()
        };
        let settings_for_prefs = settings.clone();
        let saved = Arc::new(Mutex::new(Vec::<String>::new()));
        let saved_by_saver = saved.clone();
        let (start_modes, running, start_edid) = o.start.clone();
        let (dev, fake) = FakeDevice::pi5(start_modes, running, start_edid);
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
                return Err(ListError {
                    place: Place::of(dir, Path::new("/media/share")),
                    kind: ListErrorKind::Unreachable {
                        errno: libc::EHOSTDOWN,
                    },
                });
            }
            tree(dir)
        });
        let script = Script::default();
        let (idle, idle_w) = std::io::pipe().expect("pipe");
        let (port, cec) = match o.cec {
            Some(pa) => {
                let (adapter, kernel) = FakeAdapter::new(pa);
                let port = CecPort::with_device(
                    CecConfig::default(),
                    Path::new("/dev/cec0"),
                    Box::new(adapter),
                    tern_input::monotonic_now(),
                );
                (Some(port), Some(kernel))
            }
            None => (None, None),
        };
        let input = FakeInput {
            script: script.clone(),
            cec: port,
            cec_events: VecDeque::new(),
            idle,
            _idle_w: idle_w,
        };
        let hotplugs = o.hotplug.clone().unwrap_or_default();
        let hotplug = o.hotplug.as_ref().map(|events| {
            let (idle, idle_w) = std::io::pipe().expect("pipe");
            Box::new(FakeHotplug {
                events: events.clone(),
                idle,
                _idle_w: idle_w,
            }) as Box<dyn HotplugSource>
        });
        let cfg = ShellConfig {
            roots: vec![
                Root {
                    kind: RootKind::Videos,
                    path: PathBuf::from("/media/videos"),
                },
                Root {
                    kind: RootKind::Shares,
                    path: PathBuf::from("/media/share"),
                },
            ],
            display_retry: o.retry,
            display_min_gap: Duration::ZERO,
            on_display: None,
            list: Some((list, Duration::from_secs(10))),
            hotplug,
            prefs: tern_core::prefs::Prefs::new(
                settings_for_prefs.clone(),
                &|_| None,
                tern_core::store::Store::new(),
                o.store.clone(),
            )
            .0,
            save: Some(Box::new(move |text: &str| {
                saved_by_saver.lock().expect("saved").push(text.to_string());
                Ok(())
            })),
        };
        let shell = Shell::start(input, open, make, cfg).expect("the shell starts");
        Rig {
            shell,
            script,
            fake,
            hotplugs,
            cec,
            decoders,
            saved,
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

    /// The mode the screen runs in, as the display has it.
    fn output_mode(&self) -> Option<ModeTiming> {
        self.shell.display.as_ref().map(|d| d.output().mode)
    }

    /// Modesets committed (not tests), and the last one's mode.
    fn modesets(&self) -> (usize, Option<Vec<u8>>) {
        let fake = self.fake.lock().expect("fake");
        let mode_id = |c: &Vec<(u32, u32, u64)>| {
            c.iter()
                .rev()
                .find(|(o, p, _)| *o == tern_display::fake::CRTC && *p == prop::MODE_ID)
                .map(|(_, _, v)| *v)
        };
        let sets: Vec<u64> = fake
            .commits
            .iter()
            .filter(|(_, flags)| *flags & DRM_MODE_ATOMIC_TEST_ONLY == 0)
            .filter_map(|(c, _)| mode_id(c))
            .collect();
        let last = sets
            .last()
            .and_then(|b| fake.blobs.get(&(*b as u32)).cloned());
        (sets.len(), last)
    }

    fn cec(&self) -> std::sync::MutexGuard<'_, FakeKernel> {
        self.cec
            .as_ref()
            .expect("a CEC adapter")
            .lock()
            .expect("cec")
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

    // redrawn by the second, not by the frame: real time passes, the loop's clock doesn't.
    // The player's mode change (sent before it plays, through the events' forwarder) may
    // reach the loop after the state does; its redraw comes first.
    r.until("the mode change heard", |r| r.shell.mode_changes() >= 1);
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
    let mut fake = tern_text_ui::fake::FakePlayer::new();
    fake.open(Path::new("/x/b.mkv"));
    slot.replace(Box::new(fake), true);
    assert_eq!(slot.status().opened, 3, "the count goes on");
}

// --- the TV in standby at start, then waking (the Pi's second boot) ---

#[test]
fn the_tv_waking_after_a_boot_in_standby_brings_its_mode_and_the_remote() {
    // the boot: the TV in standby, its EDID unread (0 bytes), the kernel's 1024x768 running;
    // CEC with no physical address
    let mut r = Rig::new(Options {
        start: (no_edid_modes(), 0, None),
        hotplug: Some(Hotplugs::default()),
        cec: Some(msg::PHYS_ADDR_INVALID),
        ..Options::default()
    });
    r.until("the display", |r| r.shell.display_ready());
    assert_eq!(r.output_mode(), Some(no_edid_modes()[0].clone()));
    assert_eq!(r.files().title, "Tern");
    // the UI's 1920x1080 buffers fitted into 1024x768
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(1024)
    );
    {
        let k = r.cec();
        assert_eq!(k.las.num_log_addrs, 1, "the claim is stored");
        assert_eq!(k.logical_address(), None);
    }
    let (sets, _) = r.modesets();

    // the TV wakes: the kernel reads its EDID (and gives CEC its physical address), and the
    // hot-plug interrupt sends a uevent for the connector
    {
        let mut f = r.fake.lock().expect("fake");
        f.sink = FakeSink {
            connection: Connection::Connected,
            modes: tv_4k(),
            edid: Some(edid(1)),
        };
    }
    r.cec().set_phys_addr(0x1000);
    r.hotplugs.push(Some(CONNECTOR));
    let preferred = tv_4k()[6].clone();
    r.until("the TV's mode", |r| {
        r.shown().hotplugs == 1 && r.output_mode().as_ref() == Some(&preferred)
    });
    assert_eq!(
        r.modesets(),
        (sets + 1, Some(modeinfo_bytes(&preferred).to_vec()))
    );
    assert!(matches!(
        r.shown().last_hotplug,
        Some(Hotplug::NewSink { switched: true, .. })
    ));
    // the same buffers, the plane fitted to the new mode, the list on it
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(3840)
    );
    assert!(r.ui_plane().unwrap_or(0) > 0);
    // CEC: the kernel claimed the stored address, the loop heard it
    r.until("a logical address", |r| {
        r.shell
            .input
            .as_ref()
            .and_then(|i| i.cec.as_ref())
            .is_some_and(|p| p.state().logical_address == Some(4))
    });
    assert_eq!(r.cec().logical_address(), Some(4), "Playback 1");
    // the TV's remote works now
    r.cec().bus(&[0x04, 0x44, 0x02]); // Down pressed
    r.cec().bus(&[0x04, 0x45]);
    r.until("Down from the TV", |r| {
        r.files().rows.iter().position(|x| x.focused) == Some(1)
    });
    // a file picks its mode from the TV's list
    r.key(Key::Up);
    r.play(0);
    r.key(Key::Back);
    r.until("back on the list", |r| {
        r.shell.app().screen() == Page::Files
    });
    r.until("stopped", |r| r.state() != PlayerState::Playing);
    r.until("the UI mode again", |r| {
        r.output_mode().as_ref() == Some(&preferred)
    });

    // standby: the EDID and the physical address go; another uevent
    let (sets, last) = r.modesets();
    {
        let mut f = r.fake.lock().expect("fake");
        f.sink = FakeSink {
            connection: Connection::Connected,
            modes: no_edid_modes(),
            edid: None,
        };
    }
    r.cec().set_phys_addr(msg::PHYS_ADDR_INVALID);
    r.hotplugs.push(Some(CONNECTOR));
    r.until("the hot-plug handled", |r| r.shown().hotplugs == 2);
    assert!(matches!(
        r.shown().last_hotplug,
        Some(Hotplug::NoSink { .. })
    ));
    // the settings show the last detection as such
    r.until("the TV gone from the settings", |r| {
        matches!(
            r.shell.app().prefs().detection(),
            tern_core::prefs::Detection::Cached(_)
        )
    });
    // the mode is kept, nothing committed for it, the list still works
    assert_eq!(r.output_mode(), Some(preferred.clone()));
    assert_eq!(r.modesets(), (sets, last));
    r.key(Key::Select);
    r.until("Films listed", |r| r.listed(3));
    assert_eq!(r.cec().logical_address(), None);
    // a hot-plug for another connector is not probed
    r.hotplugs.push(Some(CONNECTOR + 100));
    r.turn();
    assert_eq!(r.shown().hotplugs, 2);

    // the box followed the TV and never woke it or took its input
    let k = r.cec();
    for op in [msg::IMAGE_VIEW_ON, msg::TEXT_VIEW_ON, msg::ACTIVE_SOURCE] {
        assert!(!k.sent_opcode(op), "sent 0x{op:02x}: {:?}", k.sent);
    }
}

#[test]
fn a_hotplug_before_the_display_opens_tries_at_once() {
    let failures = Arc::new(AtomicU32::new(1));
    let mut r = Rig::new(Options {
        open_failures: failures.clone(),
        // only the hot-plug makes it try again within the test
        retry: vec![Duration::from_secs(600)],
        hotplug: Some(Hotplugs::default()),
        ..Options::default()
    });
    r.until("a first attempt", |r| r.shown().display_attempts == 1);
    r.hotplugs.push(Some(CONNECTOR));
    r.until("the display", |r| r.shell.display_ready());
    assert_eq!(r.shown().display_attempts, 2);
    assert_eq!(
        r.shown().hotplugs,
        0,
        "nothing to follow: it opened on what is there"
    );
}

#[test]
fn a_file_whose_mode_the_tv_no_longer_takes_stops() {
    let mut r = Rig::new(Options {
        start: (modes(), 0, Some(edid(1))),
        hotplug: Some(Hotplugs::default()),
        ..Options::default()
    });
    // b.mkv plays at 23.976 Hz in 1080p
    r.play(1);
    let film = r.output_mode().expect("a mode");
    assert_eq!(film.refresh_millihertz(), 23976);
    // a receiver comes in between: a new EDID with 1080p60 only. The kernel still runs the
    // old mode; the file can't stay in it.
    let only60 = vec![modes()[0].clone()];
    {
        let mut f = r.fake.lock().expect("fake");
        f.sink = FakeSink {
            connection: Connection::Connected,
            modes: only60.clone(),
            edid: Some(edid(2)),
        };
    }
    r.hotplugs.push(None);
    r.until("back on the list", |r| {
        r.shell.app().screen() == Page::Files
    });
    r.until("stopped", |r| r.state() != PlayerState::Playing);
    r.until("the receiver's UI mode", |r| {
        r.output_mode().as_ref() == Some(&only60[0])
    });
    let message = match r.shell.view() {
        Some(View::Files(f)) => f.message.clone().unwrap_or_default(),
        other => panic!("{other:?}"),
    };
    assert!(
        message.contains("the TV no longer takes its mode"),
        "{message}"
    );
    assert_eq!(r.focused(), "b.mkv", "at the same entry");
    assert!(matches!(
        r.shown().last_hotplug,
        Some(Hotplug::PlayingModeGone { .. })
    ));
}

#[test]
fn a_tv_that_wakes_without_a_hotplug_is_found_within_one_look() {
    // the standby boot, and a TV that won't pulse hot plug when it wakes: no event at all
    let every = Duration::from_millis(250);
    let mut r = Rig::new(Options {
        start: (no_edid_modes(), 0, None),
        cec: Some(msg::PHYS_ADDR_INVALID),
        edid_recheck: every,
        ..Options::default()
    });
    r.until("the display", |r| r.shell.display_ready());
    r.until("two looks", |r| r.shown().rechecks >= 2);
    {
        let f = r.fake.lock().expect("fake");
        assert!(f.ddc_checks >= 2);
        assert_eq!(f.probes, 0, "looks on the DDC bus only: no kernel log line");
    }
    assert_eq!(r.output_mode(), Some(no_edid_modes()[0].clone()));

    // the TV wakes. The kernel's probe that reads the EDID also gives CEC its physical
    // address (drm_atomic_helper_connector_hdmi_update → cec_s_phys_addr); the fakes are
    // apart, so the test does both.
    {
        let mut f = r.fake.lock().expect("fake");
        f.sink = FakeSink {
            connection: Connection::Connected,
            modes: tv_4k(),
            edid: Some(edid(1)),
        };
    }
    r.cec().set_phys_addr(0x1000);
    let woke = Instant::now();
    let looks = r.shown().rechecks;
    let preferred = tv_4k()[6].clone();
    r.until("the TV's mode", |r| {
        r.output_mode().as_ref() == Some(&preferred)
    });
    let took = woke.elapsed();
    let after = r.shown();
    assert!(
        after.rechecks - looks <= 1,
        "{} looks",
        after.rechecks - looks
    );
    assert!(took < every + Duration::from_secs(2), "{took:?}");
    assert!(matches!(
        after.last_hotplug,
        Some(Hotplug::NewSink { switched: true, .. })
    ));
    assert_eq!(after.hotplugs, 0, "no hot-plug event came");
    assert_eq!(
        r.fake.lock().expect("fake").probes,
        1,
        "one probe: the one that found it"
    );
    r.until("a logical address", |r| {
        r.cec().logical_address() == Some(4)
    });
    // found: no more looks
    let done = r.shown().rechecks;
    std::thread::sleep(every * 3);
    r.turn();
    assert_eq!(r.shown().rechecks, done);
    let k = r.cec();
    for op in [msg::IMAGE_VIEW_ON, msg::TEXT_VIEW_ON, msg::ACTIVE_SOURCE] {
        assert!(!k.sent_opcode(op), "sent 0x{op:02x}");
    }
}

#[test]
fn the_tv_is_detected_and_a_setting_changed_on_screen_reaches_the_next_file() {
    let mut r = Rig::new(Options {
        start: (modes(), 0, Some(edid(1))),
        ..Options::default()
    });
    r.until("the display", |r| r.shell.display_ready());
    r.until("the TV detected", |r| {
        matches!(
            r.shell.app().prefs().detection(),
            tern_core::prefs::Detection::Live(_)
        )
    });
    let saved = |r: &Rig, what: &str| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.contains(what))
    };
    r.until("its cache saved", |r| {
        saved(r, "cache.modes=3840x2160@60.000,")
    });
    // Settings, below the two places
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Select);
    assert_eq!(r.shell.app().screen(), Page::Settings);
    for _ in 0..4 {
        r.key(Key::Down); // to System
    }
    r.key(Key::Select);
    r.key(Key::Select); // Display
    assert!(
        matches!(r.shell.view(), Some(View::Settings(v)) if v.title == "Settings › System › Display")
    );
    r.key(Key::Select); // the Video group's Auto off
    for _ in 0..6 {
        r.key(Key::Down); // to "Adjust refresh rate to the video"
    }
    r.key(Key::Select); // off
    r.until("the store saved", |r| {
        saved(r, "video.auto=off") && saved(r, "video.adjust_refresh_rate=off")
    });
    for _ in 0..3 {
        r.key(Key::Back);
    }
    assert_eq!(r.shell.app().screen(), Page::Files);
    assert_eq!(r.focused(), "Settings");
    r.key(Key::Up);
    r.key(Key::Up);
    // a 23.976 fps file stays in the UI mode (1080p60) instead of 1080p23.976
    r.play(0);
    assert_eq!(r.mode_index(), Some(0));
}

// --- the settings' UI mode ---

/// A store with the Video group's Auto off and this UI mode chosen.
fn chosen(size: &str, rate: &str) -> tern_core::store::Store {
    let mut st = tern_core::store::Store::new();
    st.set(tern_core::prefs::VIDEO_AUTO, "off");
    st.set(tern_core::prefs::VIDEO_RESOLUTION, size);
    st.set(tern_core::prefs::VIDEO_REFRESH, rate);
    st
}

/// `edid(which)` with a CTA-861 block listing HDR static metadata (PQ and HLG).
fn hdr_edid(which: u8) -> Vec<u8> {
    let mut e = edid(which);
    e[126] = 1;
    let mut cta = vec![0u8; 128];
    cta[..4].copy_from_slice(&[0x02, 3, 11, 0]);
    cta[4..11].copy_from_slice(&[(7 << 5) | 6, 0x06, 0x0d, 0x01, 0x78, 0x5a, 0x10]);
    e.extend(cta);
    e
}

fn key_of(m: &ModeTiming) -> tern_core::mode::ModeKey {
    tern_core::mode::ModeKey::of(m).expect("a mode key")
}

impl Rig {
    fn ui_outcome(&self) -> Option<tern_core::mode::UiModeOutcome> {
        self.shell.app().prefs().ui_mode_outcome()
    }

    /// Commits the kernel refused.
    fn refused(&self) -> usize {
        self.fake
            .lock()
            .expect("fake")
            .commits
            .iter()
            .filter(|(_, f)| *f & 0x8000_0000 != 0)
            .count()
    }
}

#[test]
fn the_chosen_ui_mode_holds_at_start_after_a_film_and_across_tvs() {
    use tern_core::mode::UiModeOutcome;
    let hotplugs = Hotplugs::default();
    let mut r = Rig::new(Options {
        dynamic: Dynamic::Hdr10,
        start: (modes(), 0, Some(hdr_edid(1))),
        hotplug: Some(hotplugs.clone()),
        store: chosen("3840x2160", "60.000"),
        ..Options::default()
    });
    let uhd = modes()[4].clone();
    r.until("the chosen mode at start", |r| {
        r.output_mode().as_ref() == Some(&uhd)
    });
    r.until("its outcome on the page", |r| {
        r.ui_outcome() == Some(UiModeOutcome::Applied(key_of(&uhd)))
    });
    r.until("the list on the UI plane", |r| {
        r.ui_plane().is_some_and(|fb| fb != 0)
    });
    // the UI drawn at 1080p fills the 2160p screen
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(3840)
    );
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_H),
        Some(2160)
    );
    // an HDR10 film at 23.976 in 1080p: its own mode, from the chosen one
    r.play(0);
    assert_eq!(r.output_mode(), Some(modes()[3].clone()));
    assert!(
        r.last(CONNECTOR, prop::HDR_OUTPUT_METADATA)
            .is_some_and(|b| b != 0)
    );
    // its end: the chosen mode in SDR again
    r.key(Key::Stop);
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    r.until("the chosen mode again", |r| {
        r.output_mode().as_ref() == Some(&uhd)
    });
    assert_eq!(r.last(CONNECTOR, prop::HDR_OUTPUT_METADATA), Some(0));
    r.until("the list on the UI plane", |r| {
        r.ui_plane().is_some_and(|fb| fb != 0)
    });
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(3840)
    );

    // a TV without 2160p: its preferred mode, and the page says why
    let hd_only: Vec<ModeTiming> = modes()[..4].to_vec();
    {
        let mut f = r.fake.lock().expect("fake");
        f.sink = FakeSink {
            connection: Connection::Connected,
            modes: hd_only.clone(),
            edid: Some(edid(2)),
        };
    }
    hotplugs.push(Some(CONNECTOR));
    r.until("the other TV's preferred mode", |r| {
        r.output_mode().as_ref() == Some(&hd_only[0])
    });
    r.until("the outcome", |r| {
        matches!(r.ui_outcome(), Some(UiModeOutcome::NotOffered { .. }))
    });
    // the UI plane fitted to 1080p
    r.until("the UI plane refitted", |r| {
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W) == Some(1920)
    });
    // the first TV back: the chosen mode again
    {
        let mut f = r.fake.lock().expect("fake");
        f.sink = FakeSink {
            connection: Connection::Connected,
            modes: modes(),
            edid: Some(hdr_edid(1)),
        };
    }
    hotplugs.push(Some(CONNECTOR));
    r.until("the chosen mode with the first TV", |r| {
        r.output_mode().as_ref() == Some(&uhd)
            && r.ui_outcome() == Some(UiModeOutcome::Applied(key_of(&uhd)))
    });
    // the store still has the choice: nothing was written over it
    assert!(
        r.saved
            .lock()
            .expect("saved")
            .iter()
            .all(|t| !t.contains("video.resolution=") || t.contains("video.resolution=3840x2160"))
    );
}

#[test]
fn a_ui_mode_changed_on_screen_applies_at_once_and_a_refusal_shows_on_the_page() {
    use tern_core::mode::UiModeOutcome;
    let mut r = Rig::new(Options {
        start: (modes(), 0, Some(edid(1))),
        ..Options::default()
    });
    r.until("the display", |r| r.shell.display_ready());
    r.until("the TV detected", |r| {
        matches!(
            r.shell.app().prefs().detection(),
            tern_core::prefs::Detection::Live(_)
        )
    });
    let saved = |r: &Rig, what: &str| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.contains(what))
    };
    // Settings › System › Display
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Select);
    for _ in 0..4 {
        r.key(Key::Down);
    }
    r.key(Key::Select);
    r.key(Key::Select);
    let (sets, _) = r.modesets();
    r.key(Key::Select); // the Video group's Auto off: its mode, the one on screen
    r.until("the store saved", |r| saved(r, "video.auto=off"));
    let p1080 = key_of(&modes()[0]);
    r.until("the outcome", |r| {
        r.ui_outcome() == Some(UiModeOutcome::Applied(p1080))
    });
    assert_eq!(r.modesets().0, sets, "already on screen: no modeset");
    // Resolution, one step up (the largest is first): 2160p, at 60 Hz as before, at once
    r.key(Key::Down);
    r.key(Key::Left);
    r.until("the store saved", |r| {
        saved(r, "video.resolution=3840x2160")
    });
    let uhd = modes()[4].clone();
    r.until("the new UI mode", |r| {
        r.output_mode().as_ref() == Some(&uhd)
    });
    r.until("its outcome", |r| {
        r.ui_outcome() == Some(UiModeOutcome::Applied(key_of(&uhd)))
    });
    assert_eq!(r.modesets().0, sets + 1);
    // back to 1080p, which the kernel now refuses: the screen stays, the store keeps the
    // choice, the page says so, and it isn't tried again
    r.fake
        .lock()
        .expect("fake")
        .refuse_modes
        .push((1920, 1080, 148500));
    r.key(Key::Right);
    r.until("the store saved", |r| {
        saved(r, "video.resolution=1920x1080")
    });
    r.until("the refusal", |r| {
        matches!(r.ui_outcome(), Some(UiModeOutcome::Refused { .. }))
    });
    assert_eq!(r.output_mode(), Some(uhd.clone()));
    r.turn();
    match r.shell.view() {
        Some(View::Settings(v)) => assert!(
            v.note.starts_with("The switch to 1920×1080") && v.note.contains("failed"),
            "{}",
            v.note
        ),
        other => panic!("not the settings: {other:?}"),
    }
    let refusals = r.refused();
    assert!(refusals > 0);
    for _ in 0..5 {
        r.wait(Duration::from_millis(50));
    }
    let _ = r.shown();
    assert_eq!(r.refused(), refusals, "no retry");
    assert_eq!(r.output_mode(), Some(uhd));
}
