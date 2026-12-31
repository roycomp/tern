// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The whole loop on this machine: media-dev's fake display device (the Pi 5's planes and
//! properties, a virtual clock), the real player on its fake backend (numbered HEVC frames,
//! no audio), scripted input, a stand-in file tree, and a front end of the test's on the UI's
//! thread ([`TestUi`]: it reads and keeps what the core sends; the test asks and draws through
//! it, as a UI would). The loop's clock (`now`) is the test's, so the deadlines are exact; the
//! player, the screen and the UI run on their threads in real time, so the tests turn the loop
//! until what they wait for holds.

use super::*;

use std::collections::VecDeque;
use std::io::{PipeReader, PipeWriter};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use tern_api::browse::{BrowseEvent, ListId, Listing as ApiListing};
use tern_api::fake::FakeSessions;
use tern_api::input::{InputEvent, Key as ApiKey, KeyEvent, KeyState as ApiKeyState};
use tern_api::plane::{Frame, Plane, PlaneError, PlaneEvent, PlaneInfo, Presented, Transfer};
use tern_api::playback::{Failure as ApiFailure, FailureKind as ApiKind, SessionId};
use tern_api::settings::{
    AutoGroup, SettingKey, SettingsId, SettingsRequest as ApiSettingsRequest, Snapshot, Value,
};
use tern_api::tv::TvEvent;
use tern_api::ui::{Core as UiCore, Next};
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
use tern_media::fake::{FakeBackend, FakeHang};

use crate::front::{UI_ENDED, UI_HUNG};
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
    Entry::new(name, is_dir)
}

/// The stand-in file tree. `bad.broken` is a file the fake backend can't open.
fn tree(dir: &Path) -> Listing {
    match dir.to_str() {
        Some("/media/videos") => Ok(vec![entry("Films", true), entry("clip.mkv", false)].into()),
        Some("/media/videos/Films") => Ok(vec![
            entry("a.mkv", false),
            entry("b.mkv", false),
            entry("bad.broken", false),
        ]
        .into()),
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
    /// How often the loop told it of a wake, and asked the TV whether it is on.
    wakes: Arc<AtomicU32>,
    asked: Arc<AtomicU32>,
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
    fn woke(&mut self) {
        self.script.wakes.fetch_add(1, Ordering::SeqCst);
        if let Some(port) = self.cec.as_mut() {
            port.woke(tern_input::monotonic_now(), &mut self.cec_events);
        }
    }
    fn ask_tv_power(&mut self) -> bool {
        self.script.asked.fetch_add(1, Ordering::SeqCst);
        self.cec.as_mut().is_none_or(CecPort::ask_tv_power)
    }
}

impl Drop for FakeInput {
    fn drop(&mut self) {
        self.script.released.store(true, Ordering::SeqCst);
    }
}

/// What the test's front end does on its thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Behave {
    /// Reads and keeps everything, and returns at the stop.
    #[default]
    Read,
    /// Reads nothing until told otherwise.
    Freeze,
    /// Returns at once, as a front end that gave up.
    Return,
    /// Panics.
    Panic,
    /// Reads, but stays a while after the stop.
    IgnoreStop,
}

#[derive(Default)]
struct UiSide {
    start: Option<Start>,
    core: Option<Arc<UiCore>>,
    plane: Option<Box<dyn Plane>>,
    seen: Vec<Next>,
    behave: Behave,
    /// Its thread has left `run`.
    gone: bool,
}

/// The test's front end: on the UI's thread it reads what the core sends and keeps it; the
/// test asks the core and draws on the plane through it, from its own thread, as a UI's logic
/// would.
#[derive(Clone, Default)]
struct TestUi(Arc<Mutex<UiSide>>);

/// Its drawing: a frame of one grey, shown.
const GREY: u8 = 0x80;

impl TestUi {
    fn lock(&self) -> MutexGuard<'_, UiSide> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn behave(&self, b: Behave) {
        self.lock().behave = b;
    }

    fn core(&self) -> Arc<UiCore> {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(c) = self.lock().core.clone() {
                return c;
            }
            assert!(Instant::now() < end, "the UI never started");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn start(&self) -> Start {
        self.core();
        self.lock().start.clone().expect("the start")
    }

    fn with_plane<T>(&self, f: impl FnOnce(&mut dyn Plane) -> T) -> T {
        self.core();
        let mut side = self.lock();
        let plane = side.plane.as_mut().expect("the plane");
        f(plane.as_mut())
    }

    fn gone(&self) -> bool {
        self.lock().gone
    }
}

/// Says the UI's thread has left `run`, however it left.
struct Leaving(TestUi);

impl Drop for Leaving {
    fn drop(&mut self) {
        self.0.lock().gone = true;
    }
}

impl Ui for TestUi {
    fn name(&self) -> &'static str {
        "test"
    }

    fn run(self: Box<Self>, start: Start, core: UiCore, plane: Box<dyn Plane>) {
        let _leaving = Leaving((*self).clone());
        let core = Arc::new(core);
        {
            let mut side = self.lock();
            side.start = Some(start);
            side.core = Some(core.clone());
            side.plane = Some(plane);
        }
        loop {
            let behave = self.lock().behave;
            match behave {
                Behave::Return => return,
                Behave::Panic => panic!("the test's front end panics (as asked)"),
                Behave::Freeze => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Behave::Read | Behave::IgnoreStop => {}
            }
            let Some(next) = core.next(Some(Duration::from_millis(2))) else {
                continue;
            };
            let stop = next == Next::Stop;
            self.lock().seen.push(next);
            if stop {
                // as it is now: the test may have changed it while this waited
                if self.lock().behave == Behave::IgnoreStop {
                    std::thread::sleep(Duration::from_secs(3));
                }
                return;
            }
        }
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
    /// What a playing file does when the TV goes to standby or to another source.
    tv: TvPolicy,
    /// The bounds the UI is held to.
    front: FrontConfig,
    /// The player's fake backend, once made: whoever holds it (the player maker, each player).
    backend: Arc<Mutex<std::sync::Weak<FakeBackend>>>,
    /// Set once the player is made.
    made: Arc<AtomicBool>,
    /// A decoder of the fake's that gets stuck (`FakeHang`).
    hang: Option<Arc<FakeHang>>,
    /// How the box is rebooted or shut down (a recorder: [`power_recorder`]); none by default.
    power: Option<PowerFn>,
    /// How the box sleeps (a stand-in for the system); none by default. And a kernel that
    /// can't.
    sleep: Option<crate::sleep::SleepConfig>,
    no_suspend: bool,
    /// The library (a scratch store, a fake file system); none by default.
    library: Option<crate::library::LibraryConfig>,
    /// The media sources' keeper (scratch files); none by default.
    sources: Option<crate::sources::SourcesKeeper>,
    /// How setup sessions are made; none by default.
    setup: Option<crate::setup::SetupConfig>,
    /// SSH's helper (a fake); none by default.
    ssh: Option<Arc<crate::ssh::SshGate>>,
    /// WireGuard's helper (a fake); none by default.
    wireguard: Option<Arc<crate::wireguard::WireGuardGate>>,
    /// The search for subtitles online (a fake provider); none by default.
    online: Option<crate::subtitles::OnlineConfig>,
    /// Where the player finds the subtitles got online, with a text renderer to show them; none
    /// by default.
    kept: Option<PathBuf>,
    /// The backups (a scratch folder); none by default.
    backups: Option<crate::backup::BackupsConfig>,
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
            tv: TvPolicy::default(),
            // the test's UI reads as the test turns the loop; only the tests of a hanging UI
            // hold it to the real bound, or a shorter one
            front: FrontConfig {
                hang_after: Duration::from_secs(3600),
                stop_within: tern_api::ui::STOP_WITHIN,
            },
            backend: Arc::new(Mutex::new(std::sync::Weak::new())),
            made: Arc::new(AtomicBool::new(false)),
            hang: None,
            power: None,
            sleep: None,
            no_suspend: false,
            library: None,
            sources: None,
            setup: None,
            ssh: None,
            wireguard: None,
            online: None,
            kept: None,
            backups: None,
        }
    }
}

/// The TV policies that pause at the standby and do nothing for another source (no longer the
/// defaults, which stop: the paths of a pause at the standby and its release of the audio kept
/// alive, which a UI may still choose).
fn pausing() -> Options {
    Options {
        tv: TvPolicy {
            standby: OnTv::Pause,
            source_lost: OnTv::Nothing,
        },
        ..Options::default()
    }
}

struct Rig {
    shell: Shell<FakeInput>,
    script: Script,
    ui: TestUi,
    fake: Arc<Mutex<FakeState>>,
    hotplugs: Hotplugs,
    cec: Option<Arc<Mutex<FakeKernel>>>,
    decoders: Arc<AtomicU32>,
    /// The settings store's texts, as the saver wrote them.
    saved: Arc<Mutex<Vec<String>>>,
    now: Duration,
    /// The last session and settings request ids the test minted.
    sessions: u64,
    settings_ids: u64,
    lists: u64,
    /// Holds the dead share's listings until the rig goes.
    _share_gate: mpsc::Sender<()>,
}

impl Rig {
    fn new(o: Options) -> Rig {
        Rig::try_new(o).unwrap_or_else(|(e, _)| panic!("the shell starts: {e}"))
    }

    /// The rig, or why its shell didn't start and the display's fake state.
    fn try_new(o: Options) -> Result<Rig, (StartError, Arc<Mutex<FakeState>>)> {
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
        backend.hang = o.hang.clone();
        if let Some(dir) = o.kept {
            backend.kept = dir;
            backend.text = Some(Arc::default());
        }
        let decoders = backend.decoders.clone();
        let backend = Arc::new(backend);
        *o.backend.lock().expect("backend") = Arc::downgrade(&backend);
        let made = o.made.clone();
        let make: PlayerMaker = Box::new(move |display, events| {
            let player = Player::new(backend, display, settings, events)
                .map(|p| Box::new(p) as Box<dyn PlayerControl + Send>)
                .map_err(|e| e.to_string());
            made.store(true, Ordering::SeqCst);
            player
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
            .0
            .with_suspend(!o.no_suspend),
            save: Some(Box::new(move |text: &str| {
                saved_by_saver.lock().expect("saved").push(text.to_string());
                Ok(())
            })),
            tv: o.tv,
            front: o.front,
            power: o.power,
            sleep: o.sleep,
            library: o.library,
            time_zone: None,
            network_wait: None,
            sources: o.sources,
            setup: o.setup,
            ssh: o.ssh,
            wireguard: o.wireguard,
            online: o.online,
            backups: o.backups,
        };
        let ui = TestUi::default();
        let shell = match Shell::start(input, open, make, Box::new(ui.clone()), cfg) {
            Ok(shell) => shell,
            Err(e) => return Err((e, fake)),
        };
        Ok(Rig {
            shell,
            script,
            ui,
            fake,
            hotplugs,
            cec,
            decoders,
            saved,
            now: Duration::from_secs(1000),
            sessions: 0,
            settings_ids: 0,
            lists: 0,
            _share_gate: gate_tx,
        })
    }

    /// Waits until the UI has read and kept all the core sent (not while it reads nothing).
    fn sync(&self) {
        if self.ui.lock().behave != Behave::Read {
            return;
        }
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            // in this order: nothing waiting, then the count read, then what the UI kept. Read
            // first, an entry taken between the two looks would be neither waiting nor counted
            // while the UI hasn't kept it yet (it takes one, then keeps it)
            let waiting = self.shell.link().map_or(0, |l| l.waiting());
            let read = self.shell.link().map_or(0, |l| l.read());
            if waiting == 0 && read == self.ui.lock().seen.len() as u64 {
                return;
            }
            assert!(Instant::now() < end, "the UI didn't read what waits");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn turn(&mut self) -> Option<Duration> {
        self.sync();
        self.shell.turn(self.now)
    }

    /// Turns the loop until `what` holds, at most 10 s of real time.
    fn until(&mut self, why: &str, what: impl Fn(&Rig) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            self.turn();
            self.sync();
            if what(self) {
                return;
            }
            assert!(
                Instant::now() < end,
                "timed out waiting for {why}: player {:?}, last events {:?}",
                self.shell.status().state,
                self.events().iter().rev().take(3).collect::<Vec<_>>()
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

    /// What the screen thread has done, once it has handled what was sent so far.
    fn shown(&self) -> ScreenReport {
        self.shell
            .screen_report(Duration::from_secs(10))
            .expect("the screen thread answers")
    }

    /// Everything the UI has read, in order.
    fn events(&self) -> Vec<Next> {
        self.sync();
        self.ui.lock().seen.clone()
    }

    /// The core's events the UI has read.
    fn core_events(&self) -> Vec<CoreEvent> {
        self.events()
            .into_iter()
            .filter_map(|n| match n {
                Next::Event(e) => Some(e),
                Next::Plane(_) | Next::Stop => None,
            })
            .collect()
    }

    /// The plane's news the UI has read.
    fn plane_news(&self) -> Vec<PlaneEvent> {
        self.events()
            .into_iter()
            .filter_map(|n| match n {
                Next::Plane(p) => Some(p),
                Next::Event(_) | Next::Stop => None,
            })
            .collect()
    }

    /// The keys the UI has read.
    fn keys(&self) -> Vec<KeyEvent> {
        self.core_events()
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Input(InputEvent::Key(k)) => Some(k),
                _ => None,
            })
            .collect()
    }

    /// The settings as the UI was last told them (the start's, or the last change's).
    fn ui_settings(&self) -> Snapshot {
        let mut snap = self.ui.start().settings;
        for e in self.core_events() {
            if let CoreEvent::Settings(SettingsEvent::Changed { settings, .. }) = e {
                snap = settings;
            }
        }
        snap
    }

    /// Asks the core through the UI's link, as the UI does, and turns the loop once.
    fn ask(&mut self, r: impl Into<Request>) {
        self.ui.core().ask(r.into());
        self.turn();
    }

    /// Lists `dir` through the UI's link; the id it asked with.
    fn list(&mut self, dir: &str) -> ListId {
        self.lists += 1;
        let id = ListId(self.lists);
        self.ask(BrowseRequest::List {
            id,
            dir: PathBuf::from(dir),
        });
        id
    }

    /// The answer to the listing `id`, once it came.
    fn listing(&self, id: ListId) -> Option<Result<ApiListing, tern_api::browse::ListError>> {
        self.core_events().into_iter().rev().find_map(|e| match e {
            CoreEvent::Browse(BrowseEvent::Listed { id: i, listing, .. }) if i == id => {
                Some(listing)
            }
            _ => None,
        })
    }

    /// Lists `dir` and waits for its `rows` entries.
    fn listed(&mut self, dir: &str, rows: usize) -> ApiListing {
        let id = self.list(dir);
        self.until(&format!("{dir} listed"), |r| r.listing(id).is_some());
        let listing = self.listing(id).expect("an answer").expect("a listing");
        assert_eq!(listing.len(), rows, "{dir}: {listing:?}");
        listing
    }

    /// Asks a settings change through the UI's link; the id it asked with.
    fn set(&mut self, make: impl FnOnce(SettingsId) -> ApiSettingsRequest) -> SettingsId {
        self.settings_ids += 1;
        let id = SettingsId(self.settings_ids);
        self.ask(make(id));
        id
    }

    /// Opens `path` and plays it, as the text UI does (one session, `Open` then `Play`).
    fn open(&mut self, path: PathBuf) -> SessionId {
        self.sessions += 1;
        let session = SessionId(self.sessions);
        let core = self.ui.core();
        core.ask(PlaybackRequest::Open { session, path }.into());
        core.ask(PlaybackRequest::Play { session }.into());
        self.turn();
        session
    }

    /// The current session's request, through the UI's link.
    fn command(&mut self, make: impl FnOnce(SessionId) -> PlaybackRequest) {
        let session = SessionId(self.sessions);
        self.ask(make(session));
    }

    /// Draws a frame on the plane, as the UI does.
    fn show(&self) -> Result<Presented, PlaneError> {
        self.ui.with_plane(|plane| {
            plane.present(&mut |frame: &mut Frame<'_>| {
                frame.pixels().fill(GREY);
                true
            })
        })
    }

    /// Takes the plane off, as the UI does with nothing to show over the video.
    fn hide(&self) -> Result<(), PlaneError> {
        self.ui.with_plane(|plane| plane.hide())
    }

    fn plane_info(&self) -> Option<PlaneInfo> {
        self.ui.with_plane(|plane| plane.info())
    }

    /// Whether the UI was told its plane can be drawn on.
    fn plane_ready(&self) -> bool {
        self.plane_news().contains(&PlaneEvent::Ready)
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

    /// The display open and the UI told so.
    fn ready(&mut self) {
        self.until("the display", |r| r.shell.display_ready());
        self.until("the plane ready told", |r| r.plane_ready());
    }

    /// The folder of films listed, as the UI goes there from the top.
    fn open_films(&mut self) {
        self.ready();
        self.listed("/media/videos", 2);
        self.listed("/media/videos/Films", 3);
    }

    /// The `index`th film (a.mkv, b.mkv, bad.broken) opened and playing.
    fn play(&mut self, index: usize) -> SessionId {
        self.open_films();
        let name = ["a.mkv", "b.mkv", "bad.broken"][index];
        let session = self.open(film(name));
        // the start's event comes just after the state: the core's policies go by it
        self.until("playing", |r| {
            r.state() == PlayerState::Playing && r.shell.sessions.playing()
        });
        session
    }

    /// Whether the UI was told `e` of its sessions.
    fn heard(&self, e: &PlaybackEvent) -> bool {
        self.core_events()
            .iter()
            .any(|x| matches!(x, CoreEvent::Playback(p) if p == e))
    }
}

/// The key event `key` in `state`, as the UI reads it.
fn api_key(key: ApiKey, state: ApiKeyState) -> KeyEvent {
    KeyEvent::new(key, state)
}

#[test]
fn from_the_list_to_playback_and_back_at_the_same_entry() {
    let mut r = Rig::new(Options::default());
    r.ready();
    // the UI's plane, for an SDR output, at the UI's size; drawn on, it shows
    assert_eq!(
        r.plane_info(),
        Some(PlaneInfo {
            width: 1920,
            height: 1080,
            transfer: Transfer::Sdr
        })
    );
    let before = monotonic_now();
    let presented = r.show().expect("a frame shown");
    assert!(presented.shown, "the plane says it took the frame");
    assert!(presented.at >= before, "and when, on the link's clock");
    assert!(r.ui_plane().is_some_and(|fb| fb != 0), "the list is shown");
    // a still list: nothing to wake for, nothing sent
    assert_eq!(r.turn(), None);
    let seen = r.events().len();
    r.wait(Duration::from_secs(300));
    assert_eq!(r.events().len(), seen, "nothing sent at idle");

    // into a folder; a key reaches the UI as the core maps it (the UI moves its focus)
    r.listed("/media/videos", 2);
    r.listed("/media/videos/Films", 3);
    r.key(Key::Down);
    assert_eq!(
        r.keys()[r.keys().len() - 2..],
        [
            api_key(ApiKey::Down, ApiKeyState::Pressed),
            api_key(ApiKey::Down, ApiKeyState::Released)
        ]
    );

    // play: the file's mode, the video plane on
    let s = r.open(film("b.mkv"));
    r.until("playing", |r| r.state() == PlayerState::Playing);
    r.until("the start told", |r| {
        r.heard(&PlaybackEvent::Started { session: s })
    });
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

    // the mode changed: the UI is asked to draw again, once; not by the video frame
    r.until("the mode change heard", |r| r.shell.mode_changes() >= 1);
    r.until("a redraw asked", |r| {
        r.plane_news().contains(&PlaneEvent::Redraw)
    });
    let news = r.plane_news().len();
    for _ in 0..40 {
        r.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(r.plane_news().len(), news, "no redraw per video frame");
    r.show().expect("the overlay over the video");
    // the overlay goes: the UI takes the plane off
    r.hide().expect("the plane off");
    r.until("the UI plane off", |r| r.ui_plane() == Some(0));

    // seek +10 s (the fake reopens its decoder)
    assert_eq!(r.decoders.load(Ordering::SeqCst), 1);
    r.command(|session| PlaybackRequest::SeekBy {
        session,
        millis: 10_000,
    });
    r.until("the seek", |r| r.decoders.load(Ordering::SeqCst) == 2);

    // pause
    r.command(|session| PlaybackRequest::Pause { session });
    r.until("paused", |r| r.state() == PlayerState::Paused);
    r.until("the pause told", |r| {
        r.heard(&PlaybackEvent::Paused { session: s })
    });
    r.wait(Duration::from_secs(120));
    assert!(r.script.decks().contains(&PlayerState::Paused));

    // stop: the session ends, the display back in the UI mode, video off; the UI draws its
    // list again on its plane
    r.command(|session| PlaybackRequest::Stop { session });
    r.until("the end told", |r| {
        r.heard(&PlaybackEvent::Ended {
            session: s,
            end: End::Stopped,
        })
    });
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    r.until("the video plane off", |r| r.video_plane() == Some(0));
    assert_eq!(r.mode_index(), Some(0), "the UI mode again");
    r.show().expect("the list again");
    r.until("the list on the UI plane", |r| {
        r.ui_plane().is_some_and(|fb| fb != 0)
    });
    let counts = r.shell.plane_counts();
    assert_eq!((counts.frames, counts.hides), (3, 1));
    assert_eq!(r.script.decks().last(), Some(&PlayerState::Idle));
}

#[test]
fn a_file_that_fails_says_so_on_the_list_every_time() {
    let mut r = Rig::new(Options::default());
    r.open_films();
    for attempt in 0..2 {
        let s = r.open(film("bad.broken"));
        // the failure's kind, which the UI words (the player's own words are in the journal)
        r.until("its end", |r| {
            r.heard(&PlaybackEvent::Ended {
                session: s,
                end: End::Failed(ApiFailure {
                    kind: ApiKind::NotMedia,
                    errno: None,
                }),
            })
        });
        assert_eq!(r.shell.sessions.current(), None, "attempt {attempt}");
    }
    // the list still works
    r.listed("/media/videos/Films", 3);
    assert!(
        matches!(r.mode_index(), None | Some(0)),
        "the screen never left the UI mode"
    );
}

/// Under a policy that pauses at the standby, the UI hears the standby before the pause it
/// made.
#[test]
fn the_tv_going_to_standby_pauses_under_a_policy_that_pauses() {
    let mut r = Rig::new(pausing());
    // on the list it changes nothing; the UI hears of it (the UI mode's outcome, from the
    // screen thread, may come after it)
    r.ready();
    r.event(Event::TvStandby);
    assert_eq!(r.state(), PlayerState::Idle);
    let tv = r
        .core_events()
        .into_iter()
        .rfind(|e| matches!(e, CoreEvent::Tv(_)));
    assert_eq!(tv, Some(CoreEvent::Tv(TvEvent::Standby)));
    let s = r.play(0);
    r.wait(Duration::from_secs(6));
    r.event(Event::TvStandby);
    r.until("paused", |r| r.state() == PlayerState::Paused);
    // the TV's standby, then the pause it made: the UI opens its overlay for the pause
    r.until("the pause told", |r| {
        r.heard(&PlaybackEvent::Paused { session: s })
    });
    let events = r.core_events();
    let standby = events
        .iter()
        .rposition(|e| *e == CoreEvent::Tv(TvEvent::Standby));
    let paused = events
        .iter()
        .rposition(|e| *e == CoreEvent::Playback(PlaybackEvent::Paused { session: s }));
    assert!(standby < paused, "{standby:?} {paused:?}");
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
    let s = r.play(0);
    let hdr = r.last(CONNECTOR, prop::HDR_OUTPUT_METADATA);
    assert!(hdr.is_some_and(|b| b != 0), "HDR on for an HDR10 file");
    assert_eq!(r.mode_index(), Some(3));
    // the UI draws for PQ over HDR video
    r.until("PQ", |r| {
        r.plane_info().is_some_and(|i| i.transfer == Transfer::Pq)
    });
    let mut drawn_for = None;
    r.ui.with_plane(|plane| {
        plane.present(&mut |frame: &mut Frame<'_>| {
            drawn_for = Some(frame.transfer());
            true
        })
    })
    .expect("shown");
    assert_eq!(drawn_for, Some(Transfer::Pq));

    let Rig {
        shell,
        script,
        fake,
        ui,
        _share_gate,
        ..
    } = r;
    raise_here(libc::SIGTERM);
    let t0 = Instant::now();
    let code = shell.run(&signals);
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(t0.elapsed() < Duration::from_secs(5), "stopped promptly");
    // the session ended, then the UI stopped, and went
    assert!(ui.gone(), "the UI's thread ended");
    let seen = ui.lock().seen.clone();
    assert_eq!(
        seen[seen.len() - 2..],
        [
            Next::Event(
                PlaybackEvent::Ended {
                    session: s,
                    end: End::Stopped
                }
                .into()
            ),
            Next::Stop
        ]
    );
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
    // the UI runs meanwhile: it lists, its keys come, its plane isn't there yet
    r.listed("/media/videos", 2);
    r.key(Key::Down);
    assert_eq!(r.show(), Err(PlaneError::NotReady));
    assert_eq!(r.plane_info(), None);
    // a file can't be played, and says why
    let s = r.open(film("clip.mkv"));
    r.until("its end", |r| {
        r.heard(&PlaybackEvent::Ended {
            session: s,
            end: End::Failed(ApiFailure {
                kind: ApiKind::NoDisplay,
                errno: None,
            }),
        })
    });
    // each key asked for an early attempt too (someone is there; maybe the TV is on now)
    let before = r.shown().display_attempts;
    assert!(before > 1, "keys ask for attempts: {before}");
    // the TV comes on
    failures.store(0, Ordering::SeqCst);
    r.event(Event::TvOn);
    r.ready();
    let shown = r.shown();
    assert_eq!(shown.display_attempts, before + 1);
    r.show().expect("drawn now");
    // and files play now
    r.listed("/media/videos/Films", 3);
    r.open(film("a.mkv"));
    r.until("playing", |r| r.state() == PlayerState::Playing);
}

#[test]
fn the_display_is_tried_again_with_a_delay_until_it_opens() {
    let mut r = Rig::new(Options {
        open_failures: Arc::new(AtomicU32::new(3)),
        retry: vec![Duration::from_millis(10), Duration::from_millis(30)],
        ..Options::default()
    });
    r.ready();
    assert_eq!(r.shown().display_attempts, 4);
    assert_eq!(
        r.plane_news()
            .iter()
            .filter(|p| **p == PlaneEvent::Ready)
            .count(),
        1
    );
}

#[test]
fn a_share_that_does_not_answer_doesn_t_hold_the_loop() {
    let mut r = Rig::new(Options::default());
    r.ready();
    let t0 = Instant::now();
    let id = r.list("/media/share");
    let timeout = r.turn();
    assert!(
        t0.elapsed() < Duration::from_millis(200),
        "the loop goes on"
    );
    assert_eq!(timeout, Some(Duration::from_secs(10)), "until its deadline");
    assert_eq!(r.listing(id), None, "no answer yet");
    // the deadline passes on the loop's clock
    r.wait(Duration::from_secs(10));
    assert_eq!(
        r.listing(id),
        Some(Err(tern_api::browse::ListError {
            place: tern_api::browse::Place::Shares,
            kind: tern_api::browse::ListErrorKind::TimedOut {
                after: Duration::from_secs(10)
            }
        }))
    );
    // another place still works
    r.listed("/media/videos", 2);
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
    let mut player = Counting::default();
    player.open(Path::new("/x/b.mkv"));
    slot.replace(Box::new(player), true);
    assert_eq!(slot.status().opened, 3, "the count goes on");
}

/// A player that only counts its opens.
#[derive(Default)]
struct Counting {
    opened: u64,
}

impl PlayerControl for Counting {
    fn open(&mut self, _path: &Path) {
        self.opened += 1;
    }
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, _seconds: f64, _relative: bool) {}
    fn chapter(&mut self, _step: ChapterStep) {}
    fn stop(&mut self) {}
    fn release_audio(&mut self) {}
    fn set_followed(&mut self, _followed: bool) {}
    fn status(&self) -> PlayerStatus {
        PlayerStatus {
            opened: self.opened,
            ..PlayerStatus::default()
        }
    }
    fn cycle_subtitles(&mut self) {}
    fn cycle_audio(&mut self) {}
    fn select_audio(&mut self, _index: usize) {}
    fn select_subtitles(&mut self, _index: usize) {}
    fn set_subtitle_mode(&mut self, _mode: SubtitleMode) {}
    fn add_subtitle(&mut self, _path: &Path) {}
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
    r.ready();
    assert_eq!(r.output_mode(), Some(no_edid_modes()[0].clone()));
    r.show().expect("the list shown");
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
    // Auto's mode: 1080p60, not the preferred 2160p60
    let preferred = tv_4k()[0].clone();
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
    // the same buffers, the plane fitted to the new mode, the list on it: nothing for the
    // UI to draw again
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(1920)
    );
    assert!(r.ui_plane().unwrap_or(0) > 0);
    assert_eq!(r.shell.plane_counts().frames, 1);
    // CEC: the kernel claimed the stored address, the loop heard it
    r.until("a logical address", |r| {
        r.shell
            .input
            .as_ref()
            .and_then(|i| i.cec.as_ref())
            .is_some_and(|p| p.state().logical_address == Some(4))
    });
    assert_eq!(r.cec().logical_address(), Some(4), "Playback 1");
    // the TV's remote works now: its keys reach the UI
    r.cec().bus(&[0x04, 0x44, 0x02]); // Down pressed
    r.cec().bus(&[0x04, 0x45]);
    r.until("Down from the TV", |r| {
        r.keys()
            .contains(&api_key(ApiKey::Down, ApiKeyState::Pressed))
    });
    // a file picks its mode from the TV's list
    r.play(0);
    r.command(|session| PlaybackRequest::Stop { session });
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
            r.shell.prefs().detection(),
            tern_core::prefs::Detection::Cached(_)
        )
    });
    // the mode is kept, nothing committed for it, the list still works
    assert_eq!(r.output_mode(), Some(preferred.clone()));
    assert_eq!(r.modesets(), (sets, last));
    r.listed("/media/videos/Films", 3);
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
    let s = r.play(1);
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
    // the UI is told why, and words it
    r.until("its end told", |r| {
        r.heard(&PlaybackEvent::Ended {
            session: s,
            end: End::ModeGone,
        })
    });
    r.until("stopped", |r| r.state() != PlayerState::Playing);
    r.until("the receiver's UI mode", |r| {
        r.output_mode().as_ref() == Some(&only60[0])
    });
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
    // Auto's mode: 1080p60, not the preferred 2160p60
    let preferred = tv_4k()[0].clone();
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

/// Whether the UI was told its settings request `id` changed them.
fn changed_by(r: &Rig, id: SettingsId) -> bool {
    r.core_events().iter().any(|e| {
        matches!(e, CoreEvent::Settings(SettingsEvent::Changed { by: Some(b), .. }) if *b == id)
    })
}

#[test]
fn the_tv_is_detected_and_a_setting_changed_on_screen_reaches_the_next_file() {
    let mut r = Rig::new(Options {
        start: (modes(), 0, Some(edid(1))),
        ..Options::default()
    });
    r.ready();
    r.until("the TV detected", |r| {
        matches!(
            r.shell.prefs().detection(),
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
    // as the settings page asks: the Video group's Auto off, then "Adjust refresh rate to
    // the video" off
    let auto = r.set(|id| ApiSettingsRequest::Auto {
        id,
        group: AutoGroup::Video,
        on: false,
    });
    let adjust = r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("video.adjust_refresh_rate"),
        value: Value::Switch(false),
    });
    r.until("both told", |r| {
        changed_by(r, auto) && changed_by(r, adjust)
    });
    r.until("the store saved", |r| {
        saved(r, "video.auto=off") && saved(r, "video.adjust_refresh_rate=off")
    });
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
        self.shell.prefs().ui_mode_outcome()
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
    r.ready();
    r.show().expect("the list shown");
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
    r.command(|session| PlaybackRequest::Stop { session });
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    r.until("the chosen mode again", |r| {
        r.output_mode().as_ref() == Some(&uhd)
    });
    assert_eq!(r.last(CONNECTOR, prop::HDR_OUTPUT_METADATA), Some(0));
    r.show().expect("the list again");
    r.until("the list on the UI plane", |r| {
        r.ui_plane().is_some_and(|fb| fb != 0)
    });
    assert_eq!(
        r.last(OVERLAY, prop::OVERLAY_BASE + prop::CRTC_W),
        Some(3840)
    );

    // a TV without 2160p: Auto's mode, and the page says why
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
    r.until("the other TV's Auto mode", |r| {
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
            r.shell.prefs().detection(),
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
    let (sets, _) = r.modesets();
    // as the settings page asks: the Video group's Auto off: its mode, the one on screen
    r.set(|id| ApiSettingsRequest::Auto {
        id,
        group: AutoGroup::Video,
        on: false,
    });
    r.until("the store saved", |r| saved(r, "video.auto=off"));
    let p1080 = key_of(&modes()[0]);
    r.until("the outcome", |r| {
        r.ui_outcome() == Some(UiModeOutcome::Applied(p1080))
    });
    assert_eq!(r.modesets().0, sets, "already on screen: no modeset");
    // Resolution 2160p, at 60 Hz as before, at once
    r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("video.resolution"),
        value: Value::Choice("3840x2160".into()),
    });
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
    r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("video.resolution"),
        value: Value::Choice("1920x1080".into()),
    });
    r.until("the store saved", |r| {
        saved(r, "video.resolution=1920x1080")
    });
    r.until("the refusal", |r| {
        matches!(r.ui_outcome(), Some(UiModeOutcome::Refused { .. }))
    });
    assert_eq!(r.output_mode(), Some(uhd.clone()));
    // the UI is told, and words it on the page
    r.until("the refusal told", |r| {
        matches!(
            r.ui_settings().ui_mode_outcome,
            Some(tern_api::display::UiModeOutcome::Refused { .. })
        )
    });
    let refusals = r.refused();
    assert!(refusals > 0);
    for _ in 0..5 {
        r.wait(Duration::from_millis(50));
    }
    let _ = r.shown();
    assert_eq!(r.refused(), refusals, "no retry");
    assert_eq!(r.output_mode(), Some(uhd));
}

// --- playback sessions (ADR-0011, step 7) ---

fn film(name: &str) -> PathBuf {
    PathBuf::from("/media/videos/Films").join(name)
}

impl Rig {
    /// Asks `requests` as a front end would, then waits until the front end has been told
    /// `want` (all of it, in order) and a little longer, so that nothing more comes.
    fn ask_and_hear(&mut self, requests: &[PlaybackRequest], want: &[PlaybackEvent]) {
        for r in requests {
            self.shell.ask(r.clone().into(), self.now);
        }
        self.until("the sessions' events", |r| r.news().len() >= want.len());
        for _ in 0..10 {
            self.turn();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(self.news(), want);
    }

    /// What the front end was told of its sessions' states and its requests: all but the
    /// file's facts and the progress it asked for.
    fn news(&self) -> Vec<PlaybackEvent> {
        self.shell
            .told()
            .iter()
            .filter(|e| fact(e).is_none())
            .cloned()
            .collect()
    }
}

/// Which of a file's facts `e` tells (the progress counted as one), or none for the news of
/// a session's state or a request.
fn fact(e: &PlaybackEvent) -> Option<&'static str> {
    match e {
        PlaybackEvent::Media { .. } => Some("media"),
        PlaybackEvent::Decoding { .. } => Some("decoding"),
        PlaybackEvent::Output { .. } => Some("output"),
        PlaybackEvent::Audio { .. } => Some("audio"),
        PlaybackEvent::Subtitles { .. } => Some("subtitles"),
        PlaybackEvent::SubtitleTracks { .. } => Some("subtitle tracks"),
        PlaybackEvent::Progress { .. } => Some("progress"),
        PlaybackEvent::Opening { .. }
        | PlaybackEvent::Started { .. }
        | PlaybackEvent::Paused { .. }
        | PlaybackEvent::Resumed { .. }
        | PlaybackEvent::Seeking { .. }
        | PlaybackEvent::Seeked { .. }
        | PlaybackEvent::Fallback { .. }
        | PlaybackEvent::Ended { .. }
        | PlaybackEvent::Refused { .. } => None,
    }
}

/// Each session's facts as told, by kind: which kinds, and whether its file's media came
/// before its start.
fn facts_by_session(
    told: &[PlaybackEvent],
) -> std::collections::BTreeMap<u64, (std::collections::BTreeSet<&'static str>, bool)> {
    let mut out: std::collections::BTreeMap<u64, (std::collections::BTreeSet<_>, bool)> =
        Default::default();
    for e in told {
        let entry = out.entry(e.session().0).or_default();
        match (fact(e), e) {
            (Some(kind), _) => {
                entry.0.insert(kind);
            }
            (None, PlaybackEvent::Started { .. }) => entry.1 = entry.0.contains("media"),
            (None, _) => {}
        }
    }
    out
}

/// The fake core's sessions (tern-api's, for the UIs' tests) answer as the core does, with
/// the real player on its fake backend: the same requests, and the same moves of the
/// player, give the same news in the same order, and the same kinds of facts for each
/// session, its media before its start (the facts' values are each player's file's).
#[test]
fn the_fake_core_s_sessions_are_the_core_s() {
    let (a, b, c, d, e) = (
        SessionId(11),
        SessionId(12),
        SessionId(13),
        SessionId(14),
        SessionId(15),
    );
    let mut r = Rig::new(Options::default());
    r.until("the player", |r| r.shell.player_ready());
    let mut fake = FakeSessions::new();
    let mut want: Vec<PlaybackEvent> = Vec::new();
    let mut theirs: Vec<PlaybackEvent> = Vec::new();
    let mut step = |r: &mut Rig,
                    fake: &mut FakeSessions,
                    requests: Vec<PlaybackRequest>,
                    player: &dyn Fn(&mut FakeSessions) -> Vec<PlaybackEvent>| {
        for q in &requests {
            theirs.extend(fake.request(q));
        }
        theirs.extend(player(fake));
        want = theirs
            .iter()
            .filter(|e| fact(e).is_none())
            .cloned()
            .collect();
        r.ask_and_hear(&requests, &want);
        assert_eq!(
            facts_by_session(r.shell.told()),
            facts_by_session(&theirs),
            "the facts told"
        );
    };
    let none = |_: &mut FakeSessions| Vec::new();
    let open = |session, name: &str| PlaybackRequest::Open {
        session,
        path: film(name),
    };
    // open and play at once: carried out once the file has opened
    step(
        &mut r,
        &mut fake,
        vec![open(a, "a.mkv"), PlaybackRequest::Play { session: a }],
        &|f| f.started(),
    );
    assert_eq!(r.state(), PlayerState::Playing);
    let seek = PlaybackRequest::SeekBy {
        session: a,
        millis: 10_000,
    };
    step(&mut r, &mut fake, vec![seek], &none);
    let chapter = PlaybackRequest::Chapter {
        session: a,
        step: ApiChapterStep::Next,
    };
    step(&mut r, &mut fake, vec![chapter], &none);
    step(
        &mut r,
        &mut fake,
        vec![PlaybackRequest::Pause { session: a }],
        &none,
    );
    step(
        &mut r,
        &mut fake,
        vec![PlaybackRequest::Play { session: a }],
        &none,
    );
    // refused: a session never opened, and the current one opened again
    step(
        &mut r,
        &mut fake,
        vec![PlaybackRequest::Pause { session: c }, open(a, "a.mkv")],
        &none,
    );
    step(
        &mut r,
        &mut fake,
        vec![PlaybackRequest::CycleAudio { session: a }],
        &none,
    );
    // another file replaces it, and a seek asked at once waits for its start
    step(
        &mut r,
        &mut fake,
        vec![
            open(b, "b.mkv"),
            PlaybackRequest::SeekBy {
                session: b,
                millis: 60_000,
            },
        ],
        &|f| f.started(),
    );
    // the TV's standby stops the file (the core's default), paused or playing: paused here
    step(
        &mut r,
        &mut fake,
        vec![PlaybackRequest::Pause { session: b }],
        &none,
    );
    r.until("paused", |r| r.state() == PlayerState::Paused);
    r.event(Event::TvStandby);
    step(&mut r, &mut fake, vec![], &|f| f.tv_standby());
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    // opened and stopped at once: ended at once; the player's news of it goes nowhere
    step(
        &mut r,
        &mut fake,
        vec![open(c, "a.mkv"), PlaybackRequest::Stop { session: c }],
        &none,
    );
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    step(
        &mut r,
        &mut fake,
        vec![PlaybackRequest::Play { session: c }],
        &none,
    );
    // can't open: not media (under an ended session's id, minted again), and no video
    step(
        &mut r,
        &mut fake,
        vec![open(c, "bad.broken"), PlaybackRequest::Play { session: c }],
        &|f| {
            f.failed(ApiFailure {
                kind: ApiKind::NotMedia,
                errno: None,
            })
        },
    );
    step(&mut r, &mut fake, vec![open(d, "film.sup")], &|f| {
        f.failed(ApiFailure {
            kind: ApiKind::NoVideo,
            errno: None,
        })
    });
    assert_eq!(fake.current(), None);
    // the TV's standby while a file plays: stopped too; with no file, nothing
    step(
        &mut r,
        &mut fake,
        vec![open(e, "b.mkv"), PlaybackRequest::Play { session: e }],
        &|f| f.started(),
    );
    r.event(Event::TvStandby);
    step(&mut r, &mut fake, vec![], &|f| f.tv_standby());
    r.event(Event::TvStandby);
    step(&mut r, &mut fake, vec![], &|f| f.tv_standby());
    assert_eq!(fake.current(), None);
}

/// The track requests go to the player and come back as its answer: a track it hasn't is
/// refused for that, a subtitle mode is told as the subtitles' new state, chosen by the
/// request; another session's is refused by the sessions; the progress is answered at once,
/// in the session's state (ADR-0011's step 9).
#[test]
fn track_requests_are_answered_by_the_player() {
    use tern_api::playback::status::PlayState;
    use tern_api::playback::tracks::{ChosenBy, SubtitleMode, SubtitleSelection, TrackId};
    let mut r = Rig::new(Options::default());
    r.until("the player", |r| r.shell.player_ready());
    let (s, other) = (SessionId(21), SessionId(22));
    let mut want = vec![
        PlaybackEvent::Opening { session: s },
        PlaybackEvent::Started { session: s },
        PlaybackEvent::Resumed { session: s },
    ];
    r.ask_and_hear(
        &[
            PlaybackRequest::Open {
                session: s,
                path: film("a.mkv"),
            },
            PlaybackRequest::Play { session: s },
        ],
        &want,
    );
    // the fake file has a video stream only
    for request in [
        PlaybackRequest::SelectAudio {
            session: s,
            track: TrackId(1),
        },
        PlaybackRequest::SelectSubtitles {
            session: s,
            track: TrackId(2),
        },
    ] {
        want.push(PlaybackEvent::Refused {
            request: request.clone(),
            refusal: Refusal::NoSuchTrack,
        });
        r.ask_and_hear(&[request], &want);
    }
    let other_s = PlaybackRequest::SelectAudio {
        session: other,
        track: TrackId(1),
    };
    want.push(PlaybackEvent::Refused {
        request: other_s.clone(),
        refusal: Refusal::NotCurrent,
    });
    r.ask_and_hear(&[other_s], &want);
    // a mode: the subtitles' state, told at once even when it doesn't change what shows
    let told = r.shell.told().len();
    r.ask_and_hear(
        &[PlaybackRequest::SetSubtitles {
            session: s,
            mode: SubtitleMode::On,
        }],
        &want,
    );
    let subtitles: Vec<_> = r.shell.told()[told..]
        .iter()
        .filter_map(|e| {
            if let PlaybackEvent::Subtitles { subtitles, .. } = e {
                Some(*subtitles)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(subtitles.len(), 1, "{:?}", &r.shell.told()[told..]);
    assert_eq!(
        subtitles[0].selection,
        SubtitleSelection::Off,
        "none to show"
    );
    assert_eq!(subtitles[0].chosen_by, ChosenBy::Request);
    // the progress: at once, in the session's state, not as news
    let told = r.shell.told().len();
    r.shell
        .ask(PlaybackRequest::Progress { session: s }.into(), r.now);
    match &r.shell.told()[told..] {
        [PlaybackEvent::Progress { session, progress }] => {
            assert_eq!((*session, progress.state), (s, PlayState::Playing));
            assert!(progress.position > Duration::ZERO, "{progress:?}");
        }
        other => panic!("not one progress: {other:?}"),
    }
    assert_eq!(r.news(), want);
}

/// Before the display (and so the player) is there, a file's session opens and fails at
/// once, for the reason the stand-in has.
#[test]
fn a_file_asked_for_before_the_display_fails_at_once() {
    let mut r = Rig::new(Options {
        open_failures: Arc::new(AtomicU32::new(u32::MAX)),
        retry: vec![Duration::from_secs(3600)],
        ..Options::default()
    });
    let s = SessionId(1);
    r.ask_and_hear(
        &[
            PlaybackRequest::Open {
                session: s,
                path: film("a.mkv"),
            },
            PlaybackRequest::Play { session: s },
        ],
        &[
            PlaybackEvent::Opening { session: s },
            PlaybackEvent::Ended {
                session: s,
                end: End::Failed(ApiFailure {
                    kind: ApiKind::NoDisplay,
                    errno: None,
                }),
            },
            PlaybackEvent::Refused {
                request: PlaybackRequest::Play { session: s },
                refusal: Refusal::NotCurrent,
            },
        ],
    );
}

/// A player that takes no command: busy, or gone.
struct Dropping(Dropped);

impl PlayerControl for Dropping {
    fn open(&mut self, _path: &Path) {}
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, _seconds: f64, _relative: bool) {}
    fn chapter(&mut self, _step: ChapterStep) {}
    fn stop(&mut self) {}
    fn release_audio(&mut self) {}
    fn set_followed(&mut self, _followed: bool) {}
    fn status(&self) -> PlayerStatus {
        PlayerStatus::default()
    }
    fn cycle_subtitles(&mut self) {}
    fn cycle_audio(&mut self) {}
    fn select_audio(&mut self, _index: usize) {}
    fn select_subtitles(&mut self, _index: usize) {}
    fn set_subtitle_mode(&mut self, _mode: SubtitleMode) {}
    fn add_subtitle(&mut self, _path: &Path) {}
    fn dropped(&mut self) -> Option<Dropped> {
        Some(self.0)
    }
}

/// A request the player couldn't take is refused with why, and opens no session.
#[test]
fn a_request_the_player_drops_is_refused() {
    let mut r = Rig::new(Options::default());
    r.until("the player", |r| r.shell.player_ready());
    let s = SessionId(1);
    let open = PlaybackRequest::Open {
        session: s,
        path: film("a.mkv"),
    };
    let mut want = Vec::new();
    for (dropped, refusal) in [
        (Dropped::Busy, Refusal::Busy),
        (Dropped::Stopped, Refusal::NoPlayer),
    ] {
        if let Some(slot) = r.shell.player.as_mut() {
            slot.replace(Box::new(Dropping(dropped)), true);
        }
        want.push(PlaybackEvent::Refused {
            request: open.clone(),
            refusal,
        });
        r.ask_and_hear(std::slice::from_ref(&open), &want);
    }
}

/// The core's defaults (the user's word, 2026-12-14): the TV's standby stops the file at
/// once, another source once the TV has stayed there for `SOURCE_SETTLE`, a file playing or
/// paused alike; each session ends with its cause, and the UI hears what the TV did, then the
/// end it caused (which it words). The stop closes the audio as any stop does: no release of
/// the audio kept alive is asked for (`the_standby_releases_a_paused_file_s_audio_only`).
#[test]
fn the_tv_s_standby_and_another_source_stop_the_file_by_default() {
    let mut r = Rig::new(Options::default());
    r.open_films();
    let cases = [
        (Event::TvStandby, End::TvStandby, TvEvent::Standby),
        (Event::SourceLost, End::SourceLost, TvEvent::SourceLost),
    ];
    for (event, end, heard) in cases {
        for paused in [false, true] {
            let how = format!("{end:?}, paused {paused}");
            let s = r.open(film("a.mkv"));
            r.until("playing", |r| {
                r.state() == PlayerState::Playing && r.shell.sessions.playing()
            });
            if paused {
                r.ask(PlaybackRequest::Pause { session: s });
                r.until("paused", |r| {
                    r.state() == PlayerState::Paused
                        && r.shell.sessions.state() == Some(PlayState::Paused)
                });
            }
            let ended = PlaybackEvent::Ended { session: s, end };
            r.event(event);
            if end == End::SourceLost {
                // the file goes on while the loss settles
                r.wait(SOURCE_SETTLE - Duration::from_millis(1));
                assert!(!r.shell.told().contains(&ended), "{how}: not yet");
                assert_eq!(r.shell.sessions.current(), Some(s), "{how}");
                r.wait(Duration::from_millis(1));
            }
            assert_eq!(r.news().last(), Some(&ended), "{how}");
            r.until("stopped", |r| r.state() == PlayerState::Idle);
            r.turn();
            let events = r.core_events();
            let told = events.iter().rposition(|e| *e == CoreEvent::Tv(heard));
            let over = events
                .iter()
                .rposition(|e| *e == CoreEvent::Playback(ended.clone()));
            assert!(told.is_some() && told < over, "{how}: {told:?} {over:?}");
        }
    }
}

/// Another source: the core's stop waits for `SOURCE_SETTLE`, on the loop's own deadline.
/// The TV back on the box sooner (a route's flicker: a receiver re-routing, the TV passing
/// over the box's input) leaves the file playing, and so does a loss whose file ended
/// meanwhile (the next file plays on). The TV's standby meanwhile stops the file at once,
/// for the standby, as when the follower tells the loss and the standby together.
#[test]
fn another_source_stops_the_file_once_it_has_settled() {
    let s = SessionId(1);
    let ended = |end| PlaybackEvent::Ended { session: s, end };
    let rig = || {
        let mut r = Rig::new(Options::default());
        let queue = r.queue();
        r.playing_on(&queue, s);
        queue.room(10);
        (r, queue)
    };
    // the TV stays away
    let (mut r, queue) = rig();
    r.event(Event::SourceLost);
    assert_eq!(queue.taken(), ["open"]);
    assert_eq!(r.turn(), Some(SOURCE_SETTLE), "the loop wakes for it");
    r.wait(SOURCE_SETTLE - Duration::from_millis(1));
    assert_eq!(queue.taken(), ["open"], "not yet");
    assert_eq!(r.shell.sessions.current(), Some(s));
    r.wait(Duration::from_millis(1));
    assert_eq!(queue.taken(), ["open", "stop"]);
    assert_eq!(r.news().last(), Some(&ended(End::SourceLost)));
    assert_eq!(r.shell.source_lost, None);
    // a flicker
    let (mut r, queue) = rig();
    r.event(Event::SourceLost);
    r.wait(SOURCE_SETTLE / 2);
    r.event(Event::SourceSelected);
    assert_eq!(r.shell.source_lost, None);
    r.wait(SOURCE_SETTLE * 2);
    assert_eq!(queue.taken(), ["open"], "the file goes on");
    assert!(r.shell.sessions.playing());
    // the standby meanwhile, or with the loss in one pass (the follower's order)
    for together in [false, true] {
        let (mut r, queue) = rig();
        if together {
            r.script.push(Event::SourceLost);
            r.script.push(Event::TvStandby);
            r.turn();
        } else {
            r.event(Event::SourceLost);
            r.wait(SOURCE_SETTLE / 2);
            r.event(Event::TvStandby);
        }
        assert_eq!(queue.taken(), ["open", "stop"], "together {together}");
        assert_eq!(r.news().last(), Some(&ended(End::TvStandby)));
        r.wait(SOURCE_SETTLE * 2);
        assert_eq!(queue.taken(), ["open", "stop"], "together {together}: once");
    }
    // the file ends meanwhile, and the next opens: it plays on
    let (mut r, queue) = rig();
    r.event(Event::SourceLost);
    r.player_says(&[PlayerEvent::Ended]);
    r.shell.ask(
        PlaybackRequest::Open {
            session: SessionId(2),
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    r.player_says(&[PlayerEvent::Opening, PlayerEvent::Started]);
    r.wait(SOURCE_SETTLE * 2);
    assert_eq!(queue.taken(), ["open", "open"]);
    assert!(r.shell.sessions.playing());
    assert_eq!(r.shell.source_lost, None);
}

/// Through the CEC adapter (the kernel's fake) and the follower: the box selected by the TV
/// and playing, a hot-plug pulse (the physical address gone and back, as a TV or a receiver
/// may give at the mode change of every file's start) tells nothing and leaves the file
/// playing; the TV's route to another input stops it once settled; the TV's standby stops the
/// next file at once, for the standby (the follower tells the source lost first).
#[test]
fn the_tv_s_cec_messages_stop_the_file_for_their_cause() {
    let mut r = Rig::new(Options {
        cec: Some(0x1000),
        ..Options::default()
    });
    let claimed = |r: &Rig| {
        r.shell
            .input
            .as_ref()
            .and_then(|i| i.cec.as_ref())
            .is_some_and(|p| p.state().logical_address == Some(4))
    };
    let told = |r: &Rig, tv: TvEvent| {
        r.core_events()
            .iter()
            .filter(|e| **e == CoreEvent::Tv(tv))
            .count()
    };
    r.until("a logical address", claimed);
    r.cec().bus(&[0x0f, 0x86, 0x10, 0x00]); // the TV selects the box
    r.until("selected", |r| told(r, TvEvent::SourceSelected) == 1);
    let s = r.play(0);
    // the pulse
    r.cec().set_phys_addr(msg::PHYS_ADDR_INVALID);
    r.turn();
    r.cec().set_phys_addr(0x1000);
    r.until("claimed again", claimed);
    r.wait(SOURCE_SETTLE * 2);
    assert_eq!(told(&r, TvEvent::SourceLost), 0);
    assert_eq!(r.state(), PlayerState::Playing);
    assert_eq!(r.shell.sessions.current(), Some(s));
    // the TV to its input 2
    r.cec().bus(&[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00]);
    r.until("the loss told", |r| told(r, TvEvent::SourceLost) == 1);
    assert_eq!(r.shell.sessions.current(), Some(s), "settling");
    r.wait(SOURCE_SETTLE);
    assert_eq!(
        r.news().last(),
        Some(&PlaybackEvent::Ended {
            session: s,
            end: End::SourceLost
        })
    );
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    // back on the box, the next file, and the TV's standby
    r.cec().bus(&[0x0f, 0x86, 0x10, 0x00]);
    r.until("selected again", |r| told(r, TvEvent::SourceSelected) == 2);
    let t = r.open(film("b.mkv"));
    r.until("playing", |r| {
        r.state() == PlayerState::Playing && r.shell.sessions.playing()
    });
    r.cec().bus(&[0x0f, 0x36]);
    let standby = PlaybackEvent::Ended {
        session: t,
        end: End::TvStandby,
    };
    r.until("the standby's stop", |r| r.heard(&standby));
    assert_eq!(told(&r, TvEvent::SourceLost), 2, "the follower's, first");
    r.wait(SOURCE_SETTLE * 2);
    assert_eq!(
        r.news()
            .iter()
            .filter(|e| matches!(e, PlaybackEvent::Ended { session, .. } if *session == t))
            .count(),
        1,
        "one end"
    );
}

/// With no file, the TV's standby and another source ask nothing of the player and leave
/// nothing waiting.
#[test]
fn the_tv_s_policies_do_nothing_without_a_file() {
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    queue.room(10);
    r.event(Event::SourceLost);
    r.event(Event::TvStandby);
    r.wait(SOURCE_SETTLE * 2);
    assert!(queue.taken().is_empty());
    assert_eq!(r.shell.pending, None);
    assert_eq!(r.shell.source_lost, None);
    assert!(r.news().is_empty());
}

/// A player whose command queue has as much room as the test gives it: each command takes a
/// place, and with none left it is dropped as the player's full queue drops it.
#[derive(Clone, Default)]
struct Queue(Arc<Mutex<QueueState>>);

#[derive(Default)]
struct QueueState {
    room: usize,
    taken: Vec<&'static str>,
    /// The settings each `configure` taken gave.
    configured: Vec<Settings>,
    /// The player has stopped: its queue takes nothing.
    gone: bool,
}

impl Queue {
    fn room(&self, room: usize) {
        self.0.lock().expect("queue").room = room;
    }

    fn taken(&self) -> Vec<&'static str> {
        self.0.lock().expect("queue").taken.clone()
    }

    fn configured(&self) -> Vec<Settings> {
        self.0.lock().expect("queue").configured.clone()
    }

    fn gone(&self) {
        self.0.lock().expect("queue").gone = true;
    }
}

struct QueuePlayer {
    queue: Queue,
    dropped: Option<Dropped>,
}

impl QueuePlayer {
    fn send(&mut self, what: &'static str) {
        let mut q = self.queue.0.lock().expect("queue");
        self.dropped = if q.gone {
            Some(Dropped::Stopped)
        } else if q.room == 0 {
            Some(Dropped::Busy)
        } else {
            q.room -= 1;
            q.taken.push(what);
            None
        };
    }
}

impl PlayerControl for QueuePlayer {
    fn open(&mut self, _path: &Path) {
        self.send("open")
    }
    fn play(&mut self) {
        self.send("play")
    }
    fn pause(&mut self) {
        self.send("pause")
    }
    fn seek(&mut self, _seconds: f64, _relative: bool) {
        self.send("seek")
    }
    fn chapter(&mut self, _step: ChapterStep) {
        self.send("chapter")
    }
    fn stop(&mut self) {
        self.send("stop")
    }
    fn release_audio(&mut self) {
        self.send("release audio")
    }
    fn set_followed(&mut self, followed: bool) {
        self.send(if followed { "followed" } else { "not followed" })
    }
    fn status(&self) -> PlayerStatus {
        PlayerStatus::default()
    }
    fn configure(&mut self, settings: &Settings) {
        self.send("configure");
        if self.dropped.is_none() {
            let mut q = self.queue.0.lock().expect("queue");
            q.configured.push(settings.clone());
        }
    }
    fn cycle_subtitles(&mut self) {
        self.send("cycle subtitles")
    }
    fn cycle_audio(&mut self) {
        self.send("cycle audio")
    }
    fn select_audio(&mut self, _index: usize) {
        self.send("select audio")
    }
    fn select_subtitles(&mut self, _index: usize) {
        self.send("select subtitles")
    }
    fn set_subtitle_mode(&mut self, _mode: SubtitleMode) {
        self.send("subtitle mode")
    }
    fn add_subtitle(&mut self, _path: &Path) {
        self.send("add a subtitle")
    }
    fn dropped(&mut self) -> Option<Dropped> {
        self.dropped.take()
    }
}

impl Rig {
    /// The real player swapped for a queue the test sizes.
    fn queue(&mut self) -> Queue {
        self.until("the player", |r| r.shell.player_ready());
        let queue = Queue::default();
        if let Some(slot) = self.shell.player.as_mut() {
            slot.replace(
                Box::new(QueuePlayer {
                    queue: queue.clone(),
                    dropped: None,
                }),
                true,
            );
        }
        queue
    }

    /// The player's news, as its events' thread brings it.
    fn player_says(&mut self, events: &[PlayerEvent]) {
        for e in events {
            self.shell.note(Note::Player(e.clone()));
        }
    }

    /// `session` opened and playing on the queue's player.
    fn playing_on(&mut self, queue: &Queue, session: SessionId) {
        queue.room(1);
        self.shell.ask(
            PlaybackRequest::Open {
                session,
                path: film("a.mkv"),
            }
            .into(),
            self.now,
        );
        self.player_says(&[PlayerEvent::Opening, PlayerEvent::Started]);
        assert!(self.shell.sessions.playing());
    }
}

/// A file's settings and its open go to the player together or not at all: with no room for
/// the settings the open is refused and no session starts, and the settings go with the next
/// open; with room for the settings but not the open, the open is refused and the settings,
/// taken, aren't given again.
#[test]
fn a_file_s_settings_and_its_open_go_together_or_not_at_all() {
    use tern_api::settings::{SettingKey, SettingsId, SettingsRequest, Value};
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.shell.ask(
        SettingsRequest::Set {
            id: SettingsId(1),
            key: SettingKey::new("audio.offset_ms"),
            value: Value::Number(50),
        }
        .into(),
        r.now,
    );
    let s = SessionId(1);
    let open = PlaybackRequest::Open {
        session: s,
        path: film("a.mkv"),
    };
    let busy = PlaybackEvent::Refused {
        request: open.clone(),
        refusal: Refusal::Busy,
    };
    // no room: neither
    r.shell.ask(open.clone().into(), r.now);
    assert_eq!(r.news(), std::slice::from_ref(&busy));
    assert!(queue.taken().is_empty());
    assert_eq!(r.shell.sessions.current(), None);
    // room for the settings only: they went, the open didn't
    queue.room(1);
    r.shell.ask(open.clone().into(), r.now);
    assert_eq!(r.news(), [busy.clone(), busy.clone()]);
    assert_eq!(queue.taken(), ["configure"]);
    assert_eq!(r.shell.sessions.current(), None);
    // room: the open, the settings already with the player
    queue.room(1);
    r.shell.ask(open.into(), r.now);
    assert_eq!(
        r.news().last(),
        Some(&PlaybackEvent::Opening { session: s })
    );
    assert_eq!(queue.taken(), ["configure", "open"]);
    assert_eq!(r.shell.sessions.current(), Some(s));
}

/// Keep audio device alive changed while a file plays: saved at once, given to the player
/// with the next file's open, and not to the file playing (it keeps what it opened with).
#[test]
fn keep_alive_changed_during_a_file_reaches_the_next_file() {
    use tern_core::settings::KeepAlive;
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.playing_on(&queue, SessionId(1));
    let id = r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("audio.keep_alive"),
        value: Value::Choice("60".into()),
    });
    r.until("told", |r| changed_by(r, id));
    r.until("saved", |r| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.lines().any(|l| l == "audio.keep_alive=60"))
    });
    assert_eq!(queue.taken(), ["open"], "nothing for the file playing");
    // the next file: its settings, then its open
    queue.room(2);
    r.shell.ask(
        PlaybackRequest::Open {
            session: SessionId(2),
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    assert_eq!(queue.taken(), ["open", "configure", "open"]);
    let given: Vec<KeepAlive> = queue
        .configured()
        .iter()
        .map(|s| s.audio_keep_alive)
        .collect();
    assert_eq!(given, [KeepAlive::Minutes(60)]);
}

/// Idle signal for PCM changed while a file plays: saved at once, given to the player with the
/// next file's open, not to the file playing (its sink took its idle fill when it opened).
#[test]
fn the_pcm_idle_signal_changed_during_a_file_reaches_the_next_file() {
    use tern_core::settings::PcmIdle;
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.playing_on(&queue, SessionId(1));
    let id = r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("audio.idle_pcm"),
        value: Value::Choice("zeros".into()),
    });
    r.until("told", |r| changed_by(r, id));
    r.until("saved", |r| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.lines().any(|l| l == "audio.idle_pcm=zeros"))
    });
    assert_eq!(queue.taken(), ["open"], "nothing for the file playing");
    queue.room(2);
    r.shell.ask(
        PlaybackRequest::Open {
            session: SessionId(2),
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    assert_eq!(queue.taken(), ["open", "configure", "open"]);
    let given: Vec<PcmIdle> = queue
        .configured()
        .iter()
        .map(|s| s.audio_idle_pcm)
        .collect();
    assert_eq!(given, [PcmIdle::Zeros]);
}

/// Idle signal for TrueHD changed while a file plays: saved at once, given to the player with
/// the next file's open, not to the file playing (its sink took its idle fill when it opened).
#[test]
fn the_truehd_idle_signal_changed_during_a_file_reaches_the_next_file() {
    use tern_core::settings::IdleFill;
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.playing_on(&queue, SessionId(1));
    let id = r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("audio.idle_truehd"),
        value: Value::Choice("zeros".into()),
    });
    r.until("told", |r| changed_by(r, id));
    r.until("saved", |r| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.lines().any(|l| l == "audio.idle_truehd=zeros"))
    });
    assert_eq!(queue.taken(), ["open"], "nothing for the file playing");
    queue.room(2);
    r.shell.ask(
        PlaybackRequest::Open {
            session: SessionId(2),
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    assert_eq!(queue.taken(), ["open", "configure", "open"]);
    let given: Vec<(IdleFill, IdleFill)> = queue
        .configured()
        .iter()
        .map(|s| (s.audio_idle_truehd, s.audio_idle))
        .collect();
    assert_eq!(given, [(IdleFill::Zeros, IdleFill::PauseBursts)]);
}

/// The core's own pause at the TV's standby, and its stops (a TV policy's, at the standby or
/// once another source has settled; a mode the TV no longer takes), wait for room in the
/// player's queue: tried on every pass of the loop until the player takes them, never lost.
#[test]
fn the_core_s_own_pause_and_stops_wait_for_room_in_the_queue() {
    for (policy, end) in [
        (OnTv::Pause, None),
        (OnTv::Stop, Some(End::TvStandby)),
        (OnTv::Stop, Some(End::SourceLost)),
        (OnTv::Nothing, Some(End::ModeGone)),
    ] {
        let mut r = Rig::new(Options {
            tv: TvPolicy {
                standby: policy,
                source_lost: policy,
            },
            ..Options::default()
        });
        let queue = r.queue();
        let s = SessionId(1);
        r.playing_on(&queue, s);
        let told = r.news().len();
        match end {
            Some(End::ModeGone) => r.shell.note(Note::Display(Hotplug::PlayingModeGone {
                playing: modes()[3].clone(),
                ui: modes()[0].clone(),
            })),
            Some(End::SourceLost) => {
                r.event(Event::SourceLost);
                r.wait(SOURCE_SETTLE);
            }
            _ => r.event(Event::TvStandby),
        }
        // the queue is full: it waits, and the loop comes back for it soon
        for _ in 0..3 {
            let next = r.turn().expect("a deadline");
            assert!(next <= PENDING_RETRY, "{policy:?} {end:?}: {next:?}");
            r.wait(next);
        }
        assert_eq!(queue.taken(), ["open"], "{policy:?} {end:?}");
        assert_eq!(r.news().len(), told, "{policy:?} {end:?}: nothing yet");
        assert_eq!(r.shell.sessions.current(), Some(s));
        // room: taken once, and the session ends when it was a stop; the standby's pause is
        // followed by its release
        queue.room(5);
        r.wait(PENDING_RETRY);
        r.wait(PENDING_RETRY);
        let taken: &[&str] = if end.is_some() {
            &["open", "stop"]
        } else {
            &["open", "pause", "release audio"]
        };
        assert_eq!(queue.taken(), taken, "{policy:?} {end:?}");
        match end {
            Some(end) => {
                assert_eq!(r.news()[told..], [PlaybackEvent::Ended { session: s, end }]);
                assert_eq!(r.shell.sessions.current(), None);
            }
            None => {
                r.player_says(&[PlayerEvent::Paused]);
                assert_eq!(r.news()[told..], [PlaybackEvent::Paused { session: s }]);
            }
        }
    }
}

/// Under a policy that pauses at the standby: a pending standby pause gives way to the person
/// (their own play or pause of the file, once taken, replaces it; a stop of theirs takes its
/// place) and to the TV coming on again. After the person's pause the standby's release still
/// follows; after their play it doesn't.
#[test]
fn a_pending_pause_gives_way_to_the_person_and_to_the_tv() {
    let s = SessionId(1);
    let play = PlaybackRequest::Play { session: s };
    let pause = PlaybackRequest::Pause { session: s };
    for asked in [Some(play), Some(pause), None] {
        let mut r = Rig::new(pausing());
        let queue = r.queue();
        r.playing_on(&queue, s);
        let open = r.shell.sessions.current_open().expect("an open");
        r.event(Event::TvStandby);
        let standby = Pending::Pause {
            open,
            release: true,
        };
        assert_eq!(r.shell.pending, Some(standby));
        let Some(asked) = asked else {
            // the TV is back before the player had room: no pause after it
            r.event(Event::TvOn);
            assert_eq!(r.shell.pending, None);
            queue.room(5);
            r.wait(PENDING_RETRY);
            assert_eq!(queue.taken(), ["open"]);
            continue;
        };
        // the person's own request, dropped too: refused, the pause still waits
        r.shell.ask(asked.clone().into(), r.now);
        assert_eq!(
            r.news().last(),
            Some(&PlaybackEvent::Refused {
                request: asked.clone(),
                refusal: Refusal::Busy
            })
        );
        assert_eq!(r.shell.pending, Some(standby));
        // taken: the pause goes; the release stays after a pause, not after a play
        queue.room(1);
        r.shell.ask(asked.clone().into(), r.now);
        let play = matches!(asked, PlaybackRequest::Play { .. });
        let left = (!play).then_some(Pending::Release(open));
        assert_eq!(r.shell.pending, left, "{asked:?}");
        queue.room(5);
        r.wait(PENDING_RETRY);
        r.wait(PENDING_RETRY);
        let taken = queue.taken();
        let after: &[&str] = if play { &[] } else { &["release audio"] };
        assert_eq!(
            taken[2..],
            *after,
            "{asked:?}: no pause after it: {taken:?}"
        );
    }
}

/// Under a policy that pauses at the standby, the TV's standby while a file plays: its pause,
/// then the release of the audio kept alive through it, each once and in that order (the fake
/// player records them); the TV on again adds nothing, and the person's play is the next
/// command (the player reopens the audio at play). Each standby releases again.
#[test]
fn the_tv_s_standby_releases_the_audio_once_after_its_pause() {
    let s = SessionId(1);
    let mut r = Rig::new(pausing());
    let queue = r.queue();
    r.playing_on(&queue, s);
    queue.room(10);
    r.event(Event::TvStandby);
    assert_eq!(queue.taken(), ["open", "pause", "release audio"]);
    assert_eq!(r.shell.pending, None);
    r.player_says(&[PlayerEvent::Paused]);
    for _ in 0..3 {
        r.wait(PENDING_RETRY);
    }
    assert_eq!(queue.taken(), ["open", "pause", "release audio"], "once");
    // the TV on again: nothing; then the person's play
    r.event(Event::TvOn);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken().len(), 3);
    r.shell
        .ask(PlaybackRequest::Play { session: s }.into(), r.now);
    r.player_says(&[PlayerEvent::Resumed]);
    r.wait(PENDING_RETRY);
    assert_eq!(
        queue.taken(),
        ["open", "pause", "release audio", "play"],
        "nothing after the play"
    );
    assert!(r.shell.sessions.playing());
    // the next standby: the same again
    r.event(Event::TvStandby);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken()[4..], ["pause", "release audio"]);
}

/// At the TV's standby a paused file's audio is released whatever the policy, except a stop
/// (which closes it anyway); a file the policy leaves playing keeps its sound; another source
/// releases nothing; with no file nothing is asked of the player.
#[test]
fn the_standby_releases_a_paused_file_s_audio_only() {
    let s = SessionId(1);
    let rig = |standby: OnTv, source_lost: OnTv| {
        let mut r = Rig::new(Options {
            tv: TvPolicy {
                standby,
                source_lost,
            },
            ..Options::default()
        });
        let queue = r.queue();
        (r, queue)
    };
    // paused by the person before the standby
    for (policy, after) in [
        (OnTv::Pause, &["release audio"][..]),
        (OnTv::Nothing, &["release audio"][..]),
        (OnTv::Stop, &["stop"][..]),
    ] {
        let (mut r, queue) = rig(policy, OnTv::Nothing);
        r.playing_on(&queue, s);
        queue.room(10);
        r.shell
            .ask(PlaybackRequest::Pause { session: s }.into(), r.now);
        r.player_says(&[PlayerEvent::Paused]);
        r.event(Event::TvStandby);
        r.wait(PENDING_RETRY);
        assert_eq!(queue.taken()[..2], ["open", "pause"], "{policy:?}");
        assert_eq!(queue.taken()[2..], *after, "{policy:?}");
    }
    // playing, and the policy does nothing: no pause, no release
    let (mut r, queue) = rig(OnTv::Nothing, OnTv::Nothing);
    r.playing_on(&queue, s);
    queue.room(10);
    r.event(Event::TvStandby);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open"]);
    // another source, with a policy that pauses: the pause only, once settled (the TV
    // stays on)
    let (mut r, queue) = rig(OnTv::Pause, OnTv::Pause);
    r.playing_on(&queue, s);
    queue.room(10);
    r.event(Event::SourceLost);
    r.wait(SOURCE_SETTLE);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "pause"]);
    // no file: the player is asked nothing
    let (mut r, queue) = rig(OnTv::Pause, OnTv::Nothing);
    queue.room(10);
    r.event(Event::TvStandby);
    r.wait(PENDING_RETRY);
    assert!(queue.taken().is_empty());
    assert_eq!(r.shell.pending, None);
}

/// Under a policy that pauses at the standby, the standby's release waits for room like its
/// pause, keyed by the session's open: tried on every pass until the player takes it, once,
/// and always after the pause. Given up when the TV is on again, at the person's play (it
/// reopens the audio) and at the file's end; the person's pause keeps it.
#[test]
fn the_standby_s_release_waits_for_room_after_its_pause() {
    let s = SessionId(1);
    let mut r = Rig::new(pausing());
    let queue = r.queue();
    r.playing_on(&queue, s);
    let open = r.shell.sessions.current_open().expect("an open");
    // room for the pause only: the release waits, and the loop comes back for it soon
    queue.room(1);
    r.event(Event::TvStandby);
    assert_eq!(queue.taken(), ["open", "pause"]);
    assert_eq!(r.shell.pending, Some(Pending::Release(open)));
    r.player_says(&[PlayerEvent::Paused]);
    for _ in 0..3 {
        let next = r.turn().expect("a deadline");
        assert!(next <= PENDING_RETRY, "{next:?}");
        r.wait(next);
    }
    assert_eq!(queue.taken(), ["open", "pause"]);
    queue.room(10);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "pause", "release audio"]);
    assert_eq!(r.shell.pending, None);
    for _ in 0..3 {
        r.wait(PENDING_RETRY);
    }
    assert_eq!(queue.taken(), ["open", "pause", "release audio"], "once");
    // no room for either: the pause first, then the release
    let mut r = Rig::new(pausing());
    let queue = r.queue();
    r.playing_on(&queue, s);
    r.event(Event::TvStandby);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open"]);
    queue.room(10);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "pause", "release audio"]);
    // given up, or kept, as the TV and the person do
    for how in ["the TV on", "play", "pause", "the file's end"] {
        let mut r = Rig::new(pausing());
        let queue = r.queue();
        r.playing_on(&queue, s);
        let open = r.shell.sessions.current_open().expect("an open");
        queue.room(1);
        r.event(Event::TvStandby);
        r.player_says(&[PlayerEvent::Paused]);
        assert_eq!(r.shell.pending, Some(Pending::Release(open)), "{how}");
        match how {
            "the TV on" => r.event(Event::TvOn),
            "play" | "pause" => {
                queue.room(1);
                let request = if how == "play" {
                    PlaybackRequest::Play { session: s }
                } else {
                    PlaybackRequest::Pause { session: s }
                };
                r.shell.ask(request.into(), r.now);
            }
            _ => r.player_says(&[PlayerEvent::Ended]),
        }
        let kept = how == "pause";
        assert_eq!(
            r.shell.pending,
            kept.then_some(Pending::Release(open)),
            "{how}"
        );
        queue.room(10);
        r.wait(PENDING_RETRY);
        r.wait(PENDING_RETRY);
        let releases = queue
            .taken()
            .iter()
            .filter(|t| **t == "release audio")
            .count();
        assert_eq!(releases, usize::from(kept), "{how}: {:?}", queue.taken());
    }
}

/// Under a policy that pauses at the standby: the TV's standby, the TV on again and the
/// person's play, with the real player: the file pauses (its audio released) and plays on
/// from where it stood.
#[test]
fn after_the_standby_the_person_s_play_plays_on() {
    let mut r = Rig::new(pausing());
    r.ready();
    let s = r.play(0);
    r.wait(Duration::from_secs(2));
    r.event(Event::TvStandby);
    r.until("paused", |r| r.state() == PlayerState::Paused);
    let at = r.shell.status().position;
    r.event(Event::TvOn);
    r.ask(PlaybackRequest::Play { session: s });
    r.until("playing on", |r| {
        r.state() == PlayerState::Playing && r.shell.status().position > at
    });
    assert!(r.heard(&PlaybackEvent::Resumed { session: s }));
}

/// A stop waiting for room keeps the cause it was asked with: a second stop of the same file
/// (a UI's, a TV policy's, a mode the TV no longer takes) changes nothing, the player is given
/// one stop, and the session ends for what stopped it first.
#[test]
fn a_waiting_stop_keeps_its_first_cause() {
    let s = SessionId(1);
    let ui_stop = |r: &mut Rig| {
        let session = SessionId(1);
        r.shell.ask(PlaybackRequest::Stop { session }.into(), r.now)
    };
    let standby = |r: &mut Rig| r.event(Event::TvStandby);
    let source_lost = |r: &mut Rig| {
        r.event(Event::SourceLost);
        r.wait(SOURCE_SETTLE);
    };
    let mode_gone = |r: &mut Rig| {
        r.shell.note(Note::Display(Hotplug::PlayingModeGone {
            playing: modes()[3].clone(),
            ui: modes()[0].clone(),
        }))
    };
    type Cause = fn(&mut Rig);
    let cases: [(&str, Cause, Cause, End); 5] = [
        ("the UI's, then the standby", ui_stop, standby, End::Stopped),
        (
            "the standby, then the UI's",
            standby,
            ui_stop,
            End::TvStandby,
        ),
        (
            "another source, then the standby",
            source_lost,
            standby,
            End::SourceLost,
        ),
        (
            "the standby, then another source",
            standby,
            source_lost,
            End::TvStandby,
        ),
        (
            "the mode gone, then the UI's",
            mode_gone,
            ui_stop,
            End::ModeGone,
        ),
    ];
    for (case, first, second, end) in cases {
        let mut r = Rig::new(Options::default());
        let queue = r.queue();
        r.playing_on(&queue, s);
        let open = r.shell.sessions.current_open().expect("an open");
        let told = r.news().len();
        first(&mut r);
        assert_eq!(r.shell.pending, Some(Pending::Stop(open, end)), "{case}");
        second(&mut r);
        assert_eq!(r.shell.pending, Some(Pending::Stop(open, end)), "{case}");
        assert_eq!(r.news().len(), told, "{case}: nothing yet");
        queue.room(5);
        r.wait(PENDING_RETRY);
        r.wait(PENDING_RETRY);
        assert_eq!(queue.taken(), ["open", "stop"], "{case}: one stop");
        assert_eq!(
            r.news()[told..],
            [PlaybackEvent::Ended { session: s, end }],
            "{case}"
        );
    }
}

/// A `Stop` is never refused for a busy player nor lost: it waits for room (in place of a
/// pending standby pause, under a policy that pauses), and the session ends when the player
/// has taken it.
#[test]
fn a_stop_waits_for_room_and_is_never_refused() {
    let s = SessionId(1);
    let mut r = Rig::new(pausing());
    let queue = r.queue();
    r.playing_on(&queue, s);
    let open = r.shell.sessions.current_open().expect("an open");
    r.event(Event::TvStandby);
    let told = r.news().len();
    r.shell
        .ask(PlaybackRequest::Stop { session: s }.into(), r.now);
    assert_eq!(r.news().len(), told, "no refusal, no end yet");
    assert_eq!(r.shell.pending, Some(Pending::Stop(open, End::Stopped)));
    assert_eq!(r.shell.sessions.current(), Some(s));
    for _ in 0..3 {
        r.wait(PENDING_RETRY);
    }
    assert_eq!(queue.taken(), ["open"]);
    queue.room(5);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "stop"], "the stop only, no pause");
    assert_eq!(
        r.news()[told..],
        [PlaybackEvent::Ended {
            session: s,
            end: End::Stopped
        }]
    );
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "stop"], "once");
    // the file ends by itself (played out, or failed) while the stop waits: that end, and
    // the stop goes with it
    let failed = Failure::new(FailureKind::Decoder, Some(5), "broken");
    for (said, end) in [
        (PlayerEvent::Ended, End::Finished),
        (
            PlayerEvent::Failed(failed.clone()),
            End::Failed(api::failure(&failed)),
        ),
    ] {
        let mut r = Rig::new(Options::default());
        let queue = r.queue();
        r.playing_on(&queue, s);
        r.shell
            .ask(PlaybackRequest::Stop { session: s }.into(), r.now);
        let told = r.news().len();
        r.player_says(&[said]);
        assert_eq!(r.news()[told..], [PlaybackEvent::Ended { session: s, end }]);
        assert_eq!(r.shell.pending, None);
        queue.room(5);
        r.wait(PENDING_RETRY);
        assert_eq!(queue.taken(), ["open"], "no stop after the end");
    }
    // a file opened while the stop waits: the stopped session ends as asked, not replaced
    let t = SessionId(2);
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.playing_on(&queue, s);
    r.shell
        .ask(PlaybackRequest::Stop { session: s }.into(), r.now);
    let told = r.news().len();
    queue.room(1);
    r.shell.ask(
        PlaybackRequest::Open {
            session: t,
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    assert_eq!(
        r.news()[told..],
        [
            PlaybackEvent::Ended {
                session: s,
                end: End::Stopped
            },
            PlaybackEvent::Opening { session: t }
        ]
    );
    assert_eq!(r.shell.pending, None);
    assert_eq!(queue.taken(), ["open", "open"]);
}

/// A pending stop or standby pause (under a policy that pauses) goes with its session: when
/// the file ends while it waits and the UI opens a file under the same id at once (allowed
/// once the session has ended), the new file plays on.
#[test]
fn a_pending_command_goes_with_its_session() {
    let s = SessionId(1);
    for stop in [true, false] {
        let mut r = Rig::new(pausing());
        let queue = r.queue();
        r.playing_on(&queue, s);
        if stop {
            r.shell
                .ask(PlaybackRequest::Stop { session: s }.into(), r.now);
        } else {
            r.event(Event::TvStandby);
        }
        assert!(r.shell.pending.is_some(), "stop {stop}: waiting");
        // the file plays out; the UI answers its end with the same id, before the loop's
        // next retry
        r.player_says(&[PlayerEvent::Ended]);
        assert_eq!(r.shell.pending, None, "stop {stop}");
        queue.room(1);
        r.shell.ask(
            PlaybackRequest::Open {
                session: s,
                path: film("b.mkv"),
            }
            .into(),
            r.now,
        );
        r.player_says(&[PlayerEvent::Opening, PlayerEvent::Started]);
        let told = r.news().len();
        queue.room(5);
        r.wait(PENDING_RETRY);
        r.wait(PENDING_RETRY);
        assert_eq!(
            queue.taken(),
            ["open", "open"],
            "stop {stop}: nothing after"
        );
        assert!(r.news()[told..].is_empty(), "stop {stop}");
        assert!(
            r.shell.sessions.playing(),
            "stop {stop}: the new file plays"
        );
    }
}

/// The player gone (its queue disconnected): the request is refused `NoPlayer`, the current
/// session ends `Failed(NoPlayer)` (once), and the stand-in fails every file after.
#[test]
fn the_player_gone_ends_the_session_once() {
    let (s, t) = (SessionId(1), SessionId(2));
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.playing_on(&queue, s);
    let told = r.news().len();
    queue.gone();
    let pause = PlaybackRequest::Pause { session: s };
    r.shell.ask(pause.clone().into(), r.now);
    let no_player = End::Failed(ApiFailure {
        kind: ApiKind::NoPlayer,
        errno: None,
    });
    assert_eq!(
        r.news()[told..],
        [
            PlaybackEvent::Refused {
                request: pause,
                refusal: Refusal::NoPlayer
            },
            PlaybackEvent::Ended {
                session: s,
                end: no_player
            }
        ]
    );
    assert!(!r.shell.player_ready(), "the stand-in");
    let told = r.news().len();
    r.shell.ask(
        PlaybackRequest::Open {
            session: t,
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    assert_eq!(
        r.news()[told..],
        [
            PlaybackEvent::Opening { session: t },
            PlaybackEvent::Ended {
                session: t,
                end: no_player
            }
        ]
    );
    // a pending stop meets the gone player the same way
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    r.playing_on(&queue, s);
    r.shell
        .ask(PlaybackRequest::Stop { session: s }.into(), r.now);
    queue.gone();
    r.wait(PENDING_RETRY);
    assert_eq!(
        r.news().last(),
        Some(&PlaybackEvent::Ended {
            session: s,
            end: no_player
        })
    );
    assert_eq!(r.shell.pending, None);
}

/// The program's end ends the current session `Stopped` before the UI goes; with none
/// current, nothing.
#[test]
fn quitting_ends_the_current_session() {
    let mut r = Rig::new(Options::default());
    r.play(0);
    let told = r.news().len();
    r.shell.shutdown();
    assert_eq!(
        r.news()[told..],
        [PlaybackEvent::Ended {
            session: SessionId(1),
            end: End::Stopped
        }]
    );
    // the UI read it, then its stop, and went
    let seen = r.ui.lock().seen.clone();
    assert_eq!(
        seen[seen.len() - 2..],
        [
            Next::Event(
                PlaybackEvent::Ended {
                    session: SessionId(1),
                    end: End::Stopped
                }
                .into()
            ),
            Next::Stop
        ]
    );
    assert!(r.ui.gone());
    // nothing begins after it: a request is refused
    let told = r.news().len();
    let open = PlaybackRequest::Open {
        session: SessionId(9),
        path: film("b.mkv"),
    };
    r.shell.ask(open.clone().into(), r.now);
    assert_eq!(
        r.news()[told..],
        [PlaybackEvent::Refused {
            request: open,
            refusal: Refusal::NoPlayer
        }]
    );
    assert_eq!(r.shell.sessions.current(), None);
    let mut r = Rig::new(Options::default());
    r.until("the display", |r| r.shell.display_ready());
    r.shell.shutdown();
    assert!(r.news().is_empty());
}

// --- the front end's contract (ADR-0011, step 8) ---

/// A loop run with a stop signal's descriptor that none is sent to, for the tests of a UI
/// that ends the program.
fn run_until_the_ui_ends(r: Rig) -> (ExitCode, Duration, TestUi) {
    let stop = StopSignals::block().expect("signal mask");
    let signals = stop.fd().expect("signalfd");
    let Rig { shell, ui, .. } = r;
    let t0 = Instant::now();
    let code = shell.run(&signals);
    (code, t0.elapsed(), ui)
}

/// The UI starts with the places and the settings, then reads the core's events of every
/// kind in the order they were sent, the plane's news among them, and the stop last.
#[test]
fn the_ui_starts_with_the_places_and_the_settings_and_hears_each_kind_in_order() {
    let mut r = Rig::new(Options {
        start: (modes(), 0, Some(edid(1))),
        ..Options::default()
    });
    let start = r.ui.start();
    let root = |kind, path: &str| tern_api::browse::Root {
        kind,
        path: PathBuf::from(path),
    };
    assert_eq!(
        start.roots,
        [
            root(tern_api::browse::RootKind::Videos, "/media/videos"),
            root(tern_api::browse::RootKind::Shares, "/media/share")
        ],
        "the places, as the core has them"
    );
    assert_eq!(start.settings, r.shell.settings.snapshot());
    r.ready();
    r.key(Key::Select);
    r.event(Event::TvStandby);
    let listed = r.list("/media/videos");
    // a listing is answered from the lister's thread, when it is done: waited for, so the
    // change asked next is told after it
    r.until("listed", |r| r.listing(listed).is_some());
    let set = r.set(|id| ApiSettingsRequest::Auto {
        id,
        group: AutoGroup::Video,
        on: false,
    });
    let s = r.open(film("clip.mkv"));
    r.until("changed, playing", |r| {
        changed_by(r, set) && r.heard(&PlaybackEvent::Started { session: s })
    });
    let kind = |n: &Next| match n {
        Next::Event(CoreEvent::Input(_)) => "input",
        Next::Event(CoreEvent::Tv(_)) => "tv",
        Next::Event(CoreEvent::Browse(_)) => "browse",
        Next::Event(CoreEvent::Settings(_)) => "settings",
        Next::Event(CoreEvent::Playback(_)) => "playback",
        Next::Event(CoreEvent::Power(_)) => "power",
        Next::Event(CoreEvent::Library(_)) => "library",
        Next::Event(CoreEvent::Sources(_)) => "sources",
        Next::Event(CoreEvent::Setup(_)) => "setup",
        Next::Event(CoreEvent::Backup(_)) => "backup",
        Next::Event(CoreEvent::Subtitles(_)) => "subtitles",
        Next::Plane(PlaneEvent::Ready) => "ready",
        Next::Plane(PlaneEvent::Redraw) => "redraw",
        Next::Stop => "stop",
    };
    let mut kinds: Vec<&str> = r.events().iter().map(kind).collect();
    kinds.dedup();
    // the TV's settings come as it is detected, around the plane's start; then in the
    // order the test made them
    let first = |k: &str| kinds.iter().position(|x| *x == k).expect(k);
    assert!(first("ready") < first("input"), "{kinds:?}");
    assert!(first("input") < first("tv"), "{kinds:?}");
    assert!(first("tv") < first("browse"), "{kinds:?}");
    assert!(
        first("browse")
            < kinds
                .iter()
                .rposition(|x| *x == "settings")
                .expect("settings")
    );
    assert!(first("browse") < first("playback"), "{kinds:?}");
    assert!(first("playback") < kinds.iter().rposition(|x| *x == "redraw").expect("redraw"));
    assert!(!kinds.contains(&"stop"));
    // the settings' change was asked after the listing: told after it
    let events = r.core_events();
    let changed = events
        .iter()
        .position(|e| {
            matches!(e, CoreEvent::Settings(SettingsEvent::Changed { by: Some(b), .. }) if *b == set)
        })
        .expect("the change");
    let listing = events
        .iter()
        .position(
            |e| matches!(e, CoreEvent::Browse(BrowseEvent::Listed { id, .. }) if *id == listed),
        )
        .expect("the listing");
    assert!(listing < changed);
    // the stop comes last, after the session's end
    r.shell.shutdown();
    let seen = r.ui.lock().seen.clone();
    assert_eq!(seen.last(), Some(&Next::Stop));
    assert_eq!(
        seen[seen.len() - 2],
        Next::Event(
            PlaybackEvent::Ended {
                session: s,
                end: End::Stopped
            }
            .into()
        )
    );
    assert!(r.ui.gone());
}

/// A UI's requests come through its link and are carried out in order; with the core's
/// queue full (more asked than the loop has taken), one more is refused at once with its
/// area's refusal, `Backlog`, and nothing is lost.
#[test]
fn the_ui_s_requests_come_through_its_link_and_one_with_no_room_is_refused() {
    let mut r = Rig::new(Options::default());
    r.ready();
    let core = r.ui.core();
    // the loop doesn't turn while the UI asks
    for i in 0..tern_api::ui::REQUESTS {
        core.ask(
            BrowseRequest::List {
                id: ListId(100 + i as u64),
                dir: PathBuf::from("/media/videos"),
            }
            .into(),
        );
    }
    let s = SessionId(7);
    core.ask(PlaybackRequest::Play { session: s }.into());
    r.sync();
    assert_eq!(
        r.core_events().last(),
        Some(&CoreEvent::Playback(PlaybackEvent::Refused {
            request: PlaybackRequest::Play { session: s },
            refusal: Refusal::Backlog
        }))
    );
    // the loop turns: every one taken, in order, each answered
    r.until("all listed", |r| {
        (0..tern_api::ui::REQUESTS as u64).all(|i| r.listing(ListId(100 + i)).is_some())
    });
    let ids: Vec<u64> = r
        .core_events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Browse(BrowseEvent::Listed { id, .. }) => Some(id.0),
            _ => None,
        })
        .collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "in the order asked");
}

/// A `Stop` is never lost: with the core's queue full the link still takes it, the session
/// ends `Stopped` once the loop turns, and the same stop asked again is the same request
/// (one answer, no `NotCurrent` after the end).
#[test]
fn a_stop_past_a_full_queue_is_taken_and_ends_the_session() {
    let mut r = Rig::new(Options::default());
    let s = r.play(0);
    let core = r.ui.core();
    // the loop doesn't turn while the UI asks
    for i in 0..tern_api::ui::REQUESTS {
        core.ask(
            BrowseRequest::List {
                id: ListId(100 + i as u64),
                dir: PathBuf::from("/media/videos"),
            }
            .into(),
        );
    }
    core.ask(PlaybackRequest::Stop { session: s }.into());
    core.ask(PlaybackRequest::Stop { session: s }.into());
    let ended = PlaybackEvent::Ended {
        session: s,
        end: End::Stopped,
    };
    r.until("the session's end and every listing", |r| {
        r.heard(&ended)
            && (0..tern_api::ui::REQUESTS as u64).all(|i| r.listing(ListId(100 + i)).is_some())
    });
    r.turn();
    let about_s: Vec<CoreEvent> = r
        .core_events()
        .into_iter()
        .filter(|e| matches!(e, CoreEvent::Playback(p) if p.session() == s))
        .collect();
    assert_eq!(
        about_s
            .iter()
            .filter(|e| **e == CoreEvent::Playback(ended.clone()))
            .count(),
        1
    );
    assert!(
        !about_s
            .iter()
            .any(|e| matches!(e, CoreEvent::Playback(PlaybackEvent::Refused { .. }))),
        "{about_s:?}"
    );
    assert_eq!(r.shell.sessions.current(), None);
    assert_eq!(r.state(), PlayerState::Idle, "the file stopped");
}

/// A UI whose `run` returns before the stop ends the program: playback stops, its session
/// ends, and the program exits with [`UI_ENDED`] for systemd to start it again.
#[test]
fn a_ui_that_returns_early_ends_the_program() {
    let mut r = Rig::new(Options::default());
    let s = r.play(0);
    r.ui.behave(Behave::Return);
    r.until("the UI gone", |r| r.ui.gone());
    r.until("the loop ending", |r| r.shell.ending().is_some());
    assert_eq!(r.shell.ending(), Some(ExitCode::from(UI_ENDED)));
    assert_eq!(r.shell.sessions.current(), Some(s), "until the end");
    let script = r.script.clone();
    let fake = r.fake.clone();
    let (code, took, _) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(UI_ENDED));
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(script.released.load(Ordering::SeqCst), "the input closed");
    assert_eq!(
        fake.lock()
            .expect("fake")
            .last_value(PRIMARY, prop::PRIMARY_BASE + prop::FB_ID),
        Some(0),
        "playback stopped"
    );
}

/// A UI whose thread panics (in a build that unwinds; the release build aborts at once)
/// ends the program the same way.
#[test]
fn a_ui_that_panics_ends_the_program() {
    let mut r = Rig::new(Options::default());
    r.ready();
    r.ui.behave(Behave::Panic);
    r.until("the UI gone", |r| r.ui.gone());
    let (code, took, ui) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(UI_ENDED));
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(ui.gone());
}

/// A UI that reads nothing for a while holds nothing up: the core turns on, a file plays and
/// ends, keys come, and once it reads again it finds everything in order, the end among it.
/// One that goes on reading nothing is found hung once an event of an earlier pass has
/// waited the bound, and ends the program with [`UI_HUNG`].
#[test]
fn a_ui_that_reads_nothing_holds_nothing_up_and_loses_no_end() {
    let mut r = Rig::new(Options::default());
    r.open_films();
    r.ui.behave(Behave::Freeze);
    let read = r.events().len();
    let s = r.open(film("a.mkv"));
    r.until("playing", |r| r.state() == PlayerState::Playing);
    let t0 = Instant::now();
    for _ in 0..20 {
        r.key(Key::Down);
    }
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "the loop never waits"
    );
    r.ui.core().ask(PlaybackRequest::Stop { session: s }.into());
    r.until("stopped", |r| r.state() == PlayerState::Idle);
    assert!(r.shell.link().is_some_and(|l| l.waiting() > 0));
    assert_eq!(r.shell.ending(), None, "within the bound");
    r.ui.behave(Behave::Read);
    r.sync();
    let after: Vec<Next> = r.events()[read..].to_vec();
    let session: Vec<&PlaybackEvent> = after
        .iter()
        .filter_map(|n| match n {
            Next::Event(CoreEvent::Playback(e)) if fact(e).is_none() => Some(e),
            _ => None,
        })
        .collect();
    assert_eq!(
        session.first(),
        Some(&&PlaybackEvent::Opening { session: s })
    );
    assert_eq!(
        session.last(),
        Some(&&PlaybackEvent::Ended {
            session: s,
            end: End::Stopped
        })
    );
    let downs = after
        .iter()
        .filter(|n| {
            **n == Next::Event(InputEvent::Key(api_key(ApiKey::Down, ApiKeyState::Pressed)).into())
        })
        .count();
    assert_eq!(downs, 20, "every key");

    // reading nothing for good: found once an event of an earlier pass waited the bound
    let mut r = Rig::new(Options {
        front: FrontConfig {
            hang_after: Duration::from_millis(200),
            stop_within: Duration::from_millis(200),
        },
        ..Options::default()
    });
    r.ready();
    r.ui.behave(Behave::Freeze);
    r.key(Key::Down);
    let wait = r.turn().expect("a deadline: an event waits unread");
    assert!(wait <= Duration::from_millis(200), "{wait:?}");
    assert_eq!(r.shell.ending(), None);
    std::thread::sleep(Duration::from_millis(250));
    r.turn();
    assert_eq!(r.shell.ending(), Some(ExitCode::from(UI_HUNG)));
    let (code, took, ui) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(UI_HUNG));
    assert!(took < Duration::from_secs(2), "{took:?}");
    ui.behave(Behave::Return);
}

/// A UI that has stopped reading fills its queue; the send that finds it full ends the
/// program as for a hang, without waiting for the bound.
#[test]
fn a_ui_whose_queue_is_full_ends_the_program() {
    let mut r = Rig::new(Options::default());
    r.ready();
    r.ui.behave(Behave::Freeze);
    for _ in 0..tern_api::ui::EVENTS / 2 + 1 {
        r.script.push(Event::Key {
            key: Key::Down,
            state: KeyState::Pressed,
        });
        r.script.push(Event::Key {
            key: Key::Down,
            state: KeyState::Released,
        });
    }
    r.turn();
    assert_eq!(r.shell.ending(), Some(ExitCode::from(UI_HUNG)));
    assert_eq!(
        r.shell.link().map(|l| l.waiting()),
        Some(tern_api::ui::EVENTS)
    );
    r.ui.behave(Behave::Return);
}

/// A UI that doesn't return after the stop is left to end with the program, after the bound:
/// the shutdown goes on, and the exit says it hung.
#[test]
fn a_ui_that_does_not_stop_is_left_after_the_bound() {
    let stop = StopSignals::block().expect("signal mask");
    let signals = stop.fd().expect("signalfd");
    let mut r = Rig::new(Options {
        front: FrontConfig {
            hang_after: Duration::from_secs(3600),
            stop_within: Duration::from_millis(300),
        },
        ..Options::default()
    });
    r.ready();
    r.ui.behave(Behave::IgnoreStop);
    let Rig {
        shell,
        script,
        ui,
        _share_gate,
        ..
    } = r;
    raise_here(libc::SIGTERM);
    let t0 = Instant::now();
    let code = shell.run(&signals);
    assert_eq!(code, ExitCode::from(UI_HUNG));
    let took = t0.elapsed();
    assert!(
        took >= Duration::from_millis(300) && took < Duration::from_secs(2),
        "{took:?}"
    );
    assert!(
        script.released.load(Ordering::SeqCst),
        "the shutdown went on"
    );
    assert!(!ui.gone(), "still in its run");
    assert_eq!(ui.lock().seen.last(), Some(&Next::Stop));
}

/// A part of the normal mode that can't start (no thread to be had: `EAGAIN`) fails the start
/// with its name and the system's number, and what started before it is stopped again: every
/// thread joined, a player the screen thread made dropped, the display's device closed. The
/// front end, the last part, fails once the player is made, so the stop meets it in the news.
#[test]
fn a_part_that_cannot_start_stops_what_started_before_it() {
    for (thread, what, before) in [
        ("player-events", "the player-events thread", 0),
        ("screen", "the screen thread", 1),
        ("settings-saver", "the settings-saver thread", 2),
        ("ui", "the ui thread", 3),
    ] {
        let o = Options::default();
        let backend = o.backend.clone();
        let made = o.made.clone();
        let waits = o.made.clone();
        let counts = threads::probe::install(thread, move || {
            let end = Instant::now() + Duration::from_secs(10);
            while thread == "ui" && !waits.load(Ordering::SeqCst) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let result = Rig::try_new(o);
        threads::probe::remove();
        let Err((e, display)) = result else {
            panic!("{thread}: the start should fail");
        };
        if thread == "ui" {
            assert!(
                made.load(Ordering::SeqCst),
                "a player was made before the ui thread failed, so the stop met it in the news"
            );
        }
        assert_eq!(e.what, what);
        assert_eq!(e.error.raw_os_error(), Some(libc::EAGAIN), "{thread}");
        assert!(e.to_string().ends_with("(os error 11)"), "{e}");
        assert_eq!(
            counts.started(),
            before,
            "{thread}: the threads started before it"
        );
        assert_eq!(counts.live(), 0, "{thread}: every thread started is joined");
        assert!(
            backend.lock().expect("backend").upgrade().is_none(),
            "{thread}: the player maker and every player are gone"
        );
        assert_eq!(
            Arc::strong_count(&display),
            1,
            "{thread}: the display's device is closed"
        );
    }
}

// --- a thread the player left behind: the program restarts ---

/// The end the core gives a session when a thread of the player was left behind.
fn left_behind(session: SessionId) -> PlaybackEvent {
    PlaybackEvent::Ended {
        session,
        end: End::Failed(ApiFailure {
            kind: ApiKind::LeftBehind,
            errno: None,
        }),
    }
}

/// The player's failure for a file whose thread it left behind, as `tern-media` words it.
fn failed_left_behind() -> PlayerEvent {
    PlayerEvent::Failed(Failure::new(
        FailureKind::LeftBehind,
        None,
        "no frame within 10 s of the seek; its decode thread didn't stop and was left behind",
    ))
}

/// The file playing fails with a thread left behind: its end is told as it is, the UI reads
/// it, and [`RESTART_AFTER`] later (not before) the loop ends with [`PLAYER_LEFT_BEHIND`],
/// once: another thread left behind moves nothing. An open meanwhile is refused; a setting
/// changed meanwhile is saved before the program goes, and the UI is stopped after the end.
#[test]
fn a_thread_left_behind_restarts_the_program_once_the_ui_heard_the_end() {
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    let s = SessionId(1);
    r.playing_on(&queue, s);
    r.player_says(&[PlayerEvent::LeftBehind, failed_left_behind()]);
    assert_eq!(r.news().last(), Some(&left_behind(s)));
    assert_eq!(r.shell.sessions.current(), None);
    assert_eq!(r.turn(), Some(RESTART_AFTER), "woken for the restart");
    assert_eq!(r.shell.ending(), None, "not at once");
    assert!(r.heard(&left_behind(s)), "the UI read the end");
    // meanwhile: nothing begins, a setting is kept, another left-behind changes nothing
    queue.room(2);
    let open = PlaybackRequest::Open {
        session: SessionId(2),
        path: film("b.mkv"),
    };
    r.shell.ask(open.clone().into(), r.now);
    assert_eq!(
        r.news().last(),
        Some(&PlaybackEvent::Refused {
            request: open,
            refusal: Refusal::NoPlayer
        })
    );
    assert_eq!(queue.taken(), ["open"], "nothing given to the player");
    let id = r.set(|id| ApiSettingsRequest::Set {
        id,
        key: SettingKey::new("audio.offset_ms"),
        value: Value::Number(40),
    });
    r.until("told", |r| changed_by(r, id));
    r.wait(RESTART_AFTER / 2);
    r.player_says(&[PlayerEvent::LeftBehind]);
    r.wait(RESTART_AFTER / 2 - Duration::from_millis(1));
    assert_eq!(r.shell.ending(), None);
    r.wait(Duration::from_millis(1));
    assert_eq!(
        r.shell.ending(),
        Some(ExitCode::from(PLAYER_LEFT_BEHIND)),
        "{RESTART_AFTER:?} after"
    );
    assert_eq!(r.turn(), None, "nothing more to wake for");
    let ends = r.news().iter().filter(|e| **e == left_behind(s)).count();
    assert_eq!(ends, 1, "the end told once");
    // the program goes: the end read before the UI's stop, the setting saved
    let saved = r.saved.clone();
    let (code, took, ui) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(PLAYER_LEFT_BEHIND));
    assert!(took < Duration::from_secs(5), "{took:?}");
    let seen = ui.lock().seen.clone();
    let end = seen
        .iter()
        .position(|n| *n == Next::Event(left_behind(s).into()))
        .expect("the end read");
    assert_eq!(seen.last(), Some(&Next::Stop));
    assert!(end < seen.len() - 1);
    assert!(
        saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.lines().any(|l| l == "audio.offset_ms=40")),
        "the settings saved"
    );
}

/// After a stop the UI asked, the player's left-behind comes with its `Stopped` only: the
/// session's end was told at the stop, and is told no other way; the program restarts all
/// the same, [`RESTART_AFTER`] after. A second stop for that session is refused as for any
/// session that is over.
#[test]
fn a_thread_left_behind_after_a_stop_restarts_the_program_too() {
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    let s = SessionId(1);
    r.playing_on(&queue, s);
    queue.room(1);
    r.shell
        .ask(PlaybackRequest::Stop { session: s }.into(), r.now);
    let stopped = PlaybackEvent::Ended {
        session: s,
        end: End::Stopped,
    };
    assert_eq!(r.news().last(), Some(&stopped));
    let told = r.news().len();
    r.player_says(&[PlayerEvent::LeftBehind, PlayerEvent::Stopped]);
    r.turn();
    assert_eq!(r.news().len(), told, "nothing more told");
    queue.room(1);
    let stop = PlaybackRequest::Stop { session: s };
    r.shell.ask(stop.clone().into(), r.now);
    assert_eq!(
        r.news().last(),
        Some(&PlaybackEvent::Refused {
            request: stop,
            refusal: Refusal::NotCurrent
        })
    );
    assert_eq!(queue.taken(), ["open", "stop"]);
    r.wait(RESTART_AFTER);
    assert_eq!(r.shell.ending(), Some(ExitCode::from(PLAYER_LEFT_BEHIND)));
}

/// A file opened after the one whose thread was left behind (the player hears of it before
/// that open begins) is stopped by the core at once, typed: never a file playing as the
/// program goes. The stop waits for room in the player's queue like any of the core's; a
/// UI's stop meanwhile leaves the first cause; the restart comes [`RESTART_AFTER`] after
/// that session's end.
#[test]
fn a_file_opened_after_a_thread_left_behind_is_stopped_first() {
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    let (a, b) = (SessionId(1), SessionId(2));
    r.playing_on(&queue, a);
    queue.room(1);
    r.shell.ask(
        PlaybackRequest::Open {
            session: b,
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    assert_eq!(
        r.news().last(),
        Some(&PlaybackEvent::Opening { session: b })
    );
    // a's teardown: its thread left behind, before b's open begins; no room for the stop
    r.player_says(&[PlayerEvent::LeftBehind]);
    r.turn();
    assert_eq!(queue.taken(), ["open", "open"]);
    assert!(matches!(
        r.shell.pending,
        Some(Pending::Stop(_, End::Failed(_)))
    ));
    assert_eq!(r.shell.sessions.current(), Some(b));
    // the UI's own stop meanwhile: the core's waits already
    r.shell
        .ask(PlaybackRequest::Stop { session: b }.into(), r.now);
    r.wait(RESTART_AFTER * 2);
    assert_eq!(r.shell.ending(), None, "not while b is current");
    queue.room(1);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "open", "stop"]);
    assert_eq!(r.news().last(), Some(&left_behind(b)));
    let ends = r
        .news()
        .iter()
        .filter(|e| matches!(e, PlaybackEvent::Ended { session, .. } if *session == b))
        .count();
    assert_eq!(ends, 1, "b ended once");
    // b's events from the player tell nothing more
    let told = r.news().len();
    r.player_says(&[PlayerEvent::Opening, PlayerEvent::Stopped]);
    assert_eq!(r.news().len(), told);
    r.wait(RESTART_AFTER - Duration::from_millis(1));
    assert_eq!(r.shell.ending(), None);
    r.wait(Duration::from_millis(1));
    assert_eq!(r.shell.ending(), Some(ExitCode::from(PLAYER_LEFT_BEHIND)));
}

/// The UI's stop of the file opened after, on the pass that hears the left-behind: its stop
/// is taken first, the session ends `Stopped`, once, and no second stop goes.
#[test]
fn a_stop_racing_the_left_behind_ends_the_session_once() {
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    let (a, b) = (SessionId(1), SessionId(2));
    r.playing_on(&queue, a);
    queue.room(1);
    r.shell.ask(
        PlaybackRequest::Open {
            session: b,
            path: film("b.mkv"),
        }
        .into(),
        r.now,
    );
    queue.room(2);
    r.shell.note(Note::Player(PlayerEvent::LeftBehind));
    r.ui.core().ask(PlaybackRequest::Stop { session: b }.into());
    r.turn();
    assert_eq!(queue.taken(), ["open", "open", "stop"], "one stop");
    let ends: Vec<PlaybackEvent> = r
        .news()
        .into_iter()
        .filter(|e| matches!(e, PlaybackEvent::Ended { session, .. } if *session == b))
        .collect();
    assert_eq!(
        ends,
        [PlaybackEvent::Ended {
            session: b,
            end: End::Stopped
        }]
    );
    r.wait(RESTART_AFTER);
    assert_eq!(r.shell.ending(), Some(ExitCode::from(PLAYER_LEFT_BEHIND)));
}

/// The file whose thread was left behind, its end not come from the player within
/// [`RESTART_AFTER`]: the core ends it, typed. One whose stop the player never takes holds
/// the restart up for [`RESTART_AT_THE_LATEST`] at most.
#[test]
fn a_file_whose_end_doesn_t_come_doesn_t_hold_the_restart_up() {
    let mut r = Rig::new(Options::default());
    let queue = r.queue();
    let s = SessionId(1);
    r.playing_on(&queue, s);
    r.player_says(&[PlayerEvent::LeftBehind]);
    r.turn();
    assert_eq!(queue.taken(), ["open"], "its end comes from the player");
    assert_eq!(r.shell.pending, None);
    r.wait(RESTART_AFTER - Duration::from_millis(1));
    assert_eq!(r.shell.pending, None);
    r.wait(Duration::from_millis(1));
    assert!(matches!(
        r.shell.pending,
        Some(Pending::Stop(_, End::Failed(_)))
    ));
    // the player takes nothing more: the restart all the same, at the latest
    r.wait(RESTART_AT_THE_LATEST - RESTART_AFTER - Duration::from_millis(1));
    assert_eq!(r.shell.ending(), None);
    assert_eq!(r.shell.sessions.current(), Some(s));
    r.wait(Duration::from_millis(1));
    assert_eq!(r.shell.ending(), Some(ExitCode::from(PLAYER_LEFT_BEHIND)));
    // its end comes with the program's, as at any quit
    let (code, _, ui) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(PLAYER_LEFT_BEHIND));
    let stopped = PlaybackEvent::Ended {
        session: s,
        end: End::Stopped,
    };
    assert!(ui.lock().seen.contains(&Next::Event(stopped.into())));
}

/// With the real player: a decoder stuck at a seek, the UI's stop, the player's bounded wait,
/// then its left-behind: the program restarts, and its end isn't held up by the stuck thread
/// (which holds the player events' channel: [`FORWARDER_PATIENCE`]).
#[test]
fn a_decoder_stuck_at_a_seek_restarts_the_program() {
    let hang = Arc::new(FakeHang::new(2));
    let mut r = Rig::new(Options {
        hang: Some(hang.clone()),
        ..Options::default()
    });
    let s = r.play(0);
    r.command(|session| PlaybackRequest::SeekBy {
        session,
        millis: 30_000,
    });
    r.until("the decoder stuck", |_| hang.entered.load(Ordering::SeqCst));
    r.command(|session| PlaybackRequest::Stop { session });
    r.until("the stop told", |r| {
        r.heard(&PlaybackEvent::Ended {
            session: s,
            end: End::Stopped,
        })
    });
    r.until("the left-behind heard", |r| r.shell.restart.is_some());
    assert_eq!(r.shell.ending(), None);
    r.wait(RESTART_AFTER);
    assert_eq!(r.shell.ending(), Some(ExitCode::from(PLAYER_LEFT_BEHIND)));
    let (code, took, _) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(PLAYER_LEFT_BEHIND));
    assert!(took < Duration::from_secs(5), "{took:?}");
    hang.release();
}

/// What the system was asked for (nothing ever really runs): each request, in order.
type Asked = Arc<Mutex<Vec<PowerRequest>>>;

/// A stand-in for `systemctl`: records each request and gives `answer`.
fn power_recorder(answer: Result<(), PowerRefusal>) -> (PowerFn, Asked) {
    let asked = Asked::default();
    let theirs = asked.clone();
    let power: PowerFn = Box::new(move |r| {
        theirs.lock().expect("asked").push(r);
        answer
    });
    (power, asked)
}

impl Rig {
    /// The power answers the UI has read, in order.
    fn power_told(&self) -> Vec<PowerEvent> {
        self.core_events()
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Power(p) => Some(p),
                _ => None,
            })
            .collect()
    }
}

/// A UI's reboot: the playing file stops as at a `Stop` (waiting for a busy player to take
/// it), no file opens meanwhile, then the system is asked once and the UI told `Accepted`
/// after the file's end; every later request is `Busy`.
#[test]
fn a_power_request_stops_the_file_then_asks_the_system_once() {
    let (power, asked) = power_recorder(Ok(()));
    let mut r = Rig::new(Options {
        power: Some(power),
        ..Options::default()
    });
    let queue = r.queue();
    let s = SessionId(1);
    r.playing_on(&queue, s);
    let open = r.shell.sessions.current_open().expect("an open");
    let reboot = PowerRequest::Reboot;
    r.shell.ask(reboot.into(), r.now);
    assert_eq!(r.shell.pending, Some(Pending::Stop(open, End::Stopped)));
    assert!(
        asked.lock().expect("asked").is_empty(),
        "not before the stop"
    );
    // nothing opens while the box is going down, and a second request is Busy
    let told = r.news().len();
    let t = SessionId(2);
    let open_t = PlaybackRequest::Open {
        session: t,
        path: film("b.mkv"),
    };
    r.shell.ask(open_t.clone().into(), r.now);
    assert_eq!(
        r.news()[told..],
        [PlaybackEvent::Refused {
            request: open_t,
            refusal: Refusal::NoPlayer
        }]
    );
    r.shell.ask(PowerRequest::ShutDown.into(), r.now);
    assert_eq!(
        r.power_told(),
        [PowerEvent::Refused {
            request: PowerRequest::ShutDown,
            refusal: PowerRefusal::Busy
        }]
    );
    // the player takes the stop: the session ends, then the system is asked
    queue.room(5);
    r.wait(PENDING_RETRY);
    assert_eq!(queue.taken(), ["open", "stop"]);
    assert_eq!(*asked.lock().expect("asked"), [reboot]);
    let events = r.core_events();
    let ended = events.iter().position(|e| {
        *e == CoreEvent::Playback(PlaybackEvent::Ended {
            session: s,
            end: End::Stopped,
        })
    });
    let accepted = events
        .iter()
        .position(|e| *e == CoreEvent::Power(PowerEvent::Accepted { request: reboot }));
    assert!(
        matches!((ended, accepted), (Some(e), Some(a)) if e < a),
        "{events:?}"
    );
    // asked once, and never again
    r.wait(POWER_STOP_WAIT * 2);
    r.shell.ask(reboot.into(), r.now);
    assert_eq!(*asked.lock().expect("asked"), [reboot]);
    assert_eq!(
        r.power_told().last(),
        Some(&PowerEvent::Refused {
            request: reboot,
            refusal: PowerRefusal::Busy
        })
    );
}

/// A stop the player never takes holds the request back [`POWER_STOP_WAIT`] at most.
#[test]
fn a_power_request_waits_for_a_stuck_stop_a_while_only() {
    let (power, asked) = power_recorder(Ok(()));
    let mut r = Rig::new(Options {
        power: Some(power),
        ..Options::default()
    });
    let queue = r.queue();
    r.playing_on(&queue, SessionId(1));
    r.shell.ask(PowerRequest::ShutDown.into(), r.now);
    let next = r.turn().expect("a deadline");
    assert!(next <= POWER_STOP_WAIT, "{next:?}");
    r.wait(POWER_STOP_WAIT - Duration::from_millis(1));
    assert!(asked.lock().expect("asked").is_empty());
    r.wait(Duration::from_millis(1));
    assert_eq!(*asked.lock().expect("asked"), [PowerRequest::ShutDown]);
    assert_eq!(
        r.power_told(),
        [PowerEvent::Accepted {
            request: PowerRequest::ShutDown
        }]
    );
}

/// The system's refusal is the UI's, typed, and the request may be asked again; with no way
/// to ask, `Unavailable`. Nothing but a UI's request asks: not the TV's standby, not the
/// program's end.
#[test]
fn a_power_request_refused_is_told_and_nothing_else_asks() {
    let failed = PowerRefusal::Failed { status: Some(1) };
    let (power, asked) = power_recorder(Err(failed));
    let mut r = Rig::new(Options {
        power: Some(power),
        ..Options::default()
    });
    r.event(Event::TvStandby);
    r.wait(SOURCE_SETTLE * 2);
    assert!(asked.lock().expect("asked").is_empty());
    let off = PowerRequest::ShutDown;
    r.shell.ask(off.into(), r.now);
    assert_eq!(r.shell.powering, None, "refused: nothing under way");
    r.shell.ask(off.into(), r.now);
    assert_eq!(*asked.lock().expect("asked"), [off, off]);
    let refused = PowerEvent::Refused {
        request: off,
        refusal: failed,
    };
    assert_eq!(r.power_told(), [refused, refused]);
    drop(r);
    assert_eq!(asked.lock().expect("asked").len(), 2, "not at the end");

    let mut r = Rig::new(Options::default());
    r.shell.ask(PowerRequest::Reboot.into(), r.now);
    assert_eq!(
        r.power_told(),
        [PowerEvent::Refused {
            request: PowerRequest::Reboot,
            refusal: PowerRefusal::Unavailable { errno: None }
        }]
    );
}

mod backup;
mod library;
mod online;
mod setup;
mod sleep;

/// A refused setting reaches the journal by its name and the refusal, never by the value
/// asked for: a key's text refused (TMDB's header form pasted whole) is not in the line.
#[test]
fn a_refused_key_is_logged_by_its_name_only() {
    let pasted = "Bearer eyJhbGciOiJIUzI1NiJ9.invented-SECRET";
    let r = ApiSettingsRequest::Set {
        id: SettingsId(9),
        key: "library.tmdb_key".into(),
        value: Value::Text(pasted.into()),
    };
    let line = settings_refused_text(&r, &SettingsRefusal::Invalid);
    assert_eq!(line, "settings: #9 set library.tmdb_key refused: Invalid");
    let reset = ApiSettingsRequest::Reset {
        id: SettingsId(10),
        key: "audio.dts".into(),
    };
    assert_eq!(
        settings_refused_text(&reset, &SettingsRefusal::UnknownKey),
        "settings: #10 reset audio.dts refused: UnknownKey"
    );
    // and the keeper's answer the line is drawn from carries nothing of it either
    let (prefs, _) = tern_core::prefs::Prefs::new(
        Settings::default(),
        &|_| None,
        tern_core::store::Store::new(),
        tern_core::store::Store::new(),
    );
    let mut keeper = crate::settings::Keeper::new(prefs);
    let out = keeper.request(&r);
    let Some(SettingsEvent::Refused { refusal, .. }) = &out.event else {
        panic!("not refused: {:?}", out.event);
    };
    let line = settings_refused_text(&r, refusal);
    assert!(!line.contains("SECRET") && !line.contains("eyJ"), "{line}");
    assert!(!format!("{r:?}").contains("SECRET"));
}
