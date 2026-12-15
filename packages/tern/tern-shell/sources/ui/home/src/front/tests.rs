// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The front as the loop drives it, against the API's fake core and fake display, with a
//! painter that records what it is asked to draw (no GL on the build machine).

use std::cell::RefCell;
use std::rc::Rc;

use tern_api::Request;
use tern_api::browse::EntryKind;
use tern_api::display::Mode;
use tern_api::fake::{FakeCore, FakeDisplay};
use tern_api::input::{Key, KeyEvent};
use tern_api::plane::fake::{BUFFERS, fence, output};
use tern_api::plane::gpu::BufferSet;
use tern_api::playback::PlaybackRequest;
use tern_api::settings::Lock;

use crate::library::Shelf;

use super::*;
use crate::paint::Rendered;
use crate::scene::Scene;

#[derive(Default)]
struct Log {
    imports: usize,
    drops: usize,
    frames: Vec<(BufferId, Transfer, bool)>,
    frosts: Vec<f32>,
}

struct Recorder(Rc<RefCell<Log>>);

impl Painter for Recorder {
    fn can_draw(&self) -> bool {
        true
    }

    fn import_set(&mut self, set: BufferSet) -> Result<(), String> {
        assert_eq!(set.buffers.len(), BUFFERS as usize);
        self.0.borrow_mut().imports += 1;
        Ok(())
    }

    fn drop_set(&mut self) {
        self.0.borrow_mut().drops += 1;
    }

    fn render(&mut self, buffer: BufferId, scene: &Scene) -> Result<Rendered, String> {
        let clear = scene.backdrop == crate::scene::Backdrop::Clear;
        let mut log = self.0.borrow_mut();
        log.frames.push((buffer, scene.transfer, clear));
        log.frosts.push(scene.frost);
        drop(log);
        Ok(Rendered {
            fence: fence().ok(),
            cpu_ms: 1.0,
            gl_error: None,
        })
    }

    fn gpu_times(&mut self) -> Vec<f64> {
        vec![2.0]
    }
}

const HZ60: Mode = Mode {
    width: 1920,
    height: 1080,
    millihertz: 60_000,
};

struct Rig {
    display: FakeDisplay,
    plane: Box<dyn Plane>,
    front: Front,
    log: Rc<RefCell<Log>>,
    core: FakeCore,
}

impl Rig {
    fn new() -> Rig {
        Rig::with(FakeCore::new().settings())
    }

    /// A rig whose core starts with these settings.
    fn with(settings: tern_api::settings::Snapshot) -> Rig {
        let display = FakeDisplay::new(output(HZ60, Transfer::Sdr));
        let plane: Box<dyn Plane> = Box::new(display.plane());
        let log = Rc::new(RefCell::new(Log::default()));
        let start = Start {
            roots: FakeCore::roots(),
            settings,
        };
        let fonts = Fonts::load().expect("the baked fonts");
        let front = Front::new(&start, Box::new(Recorder(log.clone())), fonts);
        let mut r = Rig {
            display,
            plane,
            front,
            log,
            core: FakeCore::new(),
        };
        r.next(Next::Plane(PlaneEvent::Ready));
        r
    }

    fn now(&self) -> Duration {
        self.display.now()
    }

    fn next(&mut self, n: Next) {
        let now = self.now();
        self.front.on_next(n, now, &mut *self.plane);
    }

    /// What the loop does once: the plane's events read, a tick, the requests carried to
    /// the fake core and its answers given at once back.
    fn turn(&mut self) {
        let now = self.now();
        if let Some(gpu) = self.plane.gpu() {
            while let Some(e) = gpu.next(Some(Duration::ZERO)) {
                self.front.on_gpu(e, now, gpu);
            }
        }
        self.front.tick(now, &mut *self.plane);
        for r in self.front.take_requests() {
            self.core.send(r);
        }
        for e in self.core.take_ready() {
            self.next(Next::Event(e));
        }
    }

    /// One refresh: a turn, the display flips, a turn.
    fn frame(&mut self) {
        self.turn();
        self.display.advance(Duration::from_micros(16_667));
        self.turn();
    }

    fn frames(&self) -> usize {
        self.log.borrow().frames.len()
    }

    fn key(&mut self, key: Key) {
        self.next(Next::Event(CoreEvent::Input(InputEvent::Key(KeyEvent {
            key,
            state: KeyState::Pressed,
        }))));
    }

    fn events(&mut self, events: Vec<CoreEvent>) {
        for e in events {
            self.next(Next::Event(e));
        }
    }

    /// The places answered: the shares hold two folders, the first with videos.
    fn stock(&mut self) {
        self.turn();
        let e = self.core.answer::<&str>(&[]);
        self.events(e);
        let e = self.core.answer::<&str>(&[]);
        self.events(e);
        let e = self
            .core
            .answer(&[("films", EntryKind::Folder), ("series", EntryKind::Folder)]);
        self.events(e);
        self.turn();
        let e = self.core.answer(&[("Show", EntryKind::Folder)]);
        self.events(e);
        let names: Vec<(String, EntryKind)> = (0..12)
            .map(|i| (format!("Film {i}.mkv"), EntryKind::Video))
            .collect();
        let e = self.core.answer(&names);
        self.events(e);
    }
}

/// From Home: the gear, Settings, Interface, onto its first row (the glass frost).
const TO_FROST: [Key; 9] = [
    Key::Up,
    Key::Right,
    Key::Right,
    Key::Right,
    Key::Select,
    Key::Down,
    Key::Down,
    Key::Down,
    Key::Right,
];

#[test]
fn it_lends_on_ready_draws_once_and_rests() {
    let mut r = Rig::new();
    assert_eq!(r.front.set(), Some(r.display.set()));
    assert_eq!(r.front.buffers().len(), BUFFERS as usize);
    r.frame();
    assert_eq!(r.frames(), 1);
    assert_eq!(r.display.on_screen(), Some(r.log.borrow().frames[0].0));
    assert!(r.front.in_flight().is_none(), "shown");
    for _ in 0..30 {
        r.frame();
    }
    assert_eq!(r.frames(), 1, "nothing changes, nothing is drawn");
}

#[test]
fn a_key_animates_at_one_frame_a_flip_and_then_rests() {
    let mut r = Rig::new();
    r.frame();
    r.key(Key::Right);
    let before = r.frames();
    let mut n = 0;
    while n < 200 {
        r.frame();
        n += 1;
        if !r.front.busy() {
            break;
        }
    }
    let drawn = r.frames() - before;
    assert!(drawn > 8 && drawn <= n, "{drawn} frames in {n} flips");
    assert_eq!(r.front.home.tab, crate::home::Tab::Tv);
    // never two in flight: every frame was shown before the next was drawn
    assert_eq!(r.display.waiting(), None);
    let more = r.frames();
    for _ in 0..10 {
        r.frame();
    }
    assert_eq!(r.frames(), more);
}

#[test]
fn a_frame_waits_for_a_late_fence_without_drawing_another() {
    let mut r = Rig::new();
    r.display.set_fence_delay(None);
    r.frame();
    r.key(Key::Right);
    for _ in 0..5 {
        r.frame();
    }
    // the first frame's fence never signalled: it waits, nothing more is drawn over it
    assert_eq!(r.frames(), 1);
    r.display.signal_fences();
    for _ in 0..3 {
        r.frame();
    }
    assert!(r.frames() > 1);
}

#[test]
fn a_mode_change_revokes_and_the_set_is_lent_again() {
    let mut r = Rig::new();
    r.frame();
    let first = r.front.set();
    r.display.set_mode(output(
        Mode {
            millihertz: 23_976,
            ..HZ60
        },
        Transfer::Sdr,
    ));
    r.frame();
    assert_ne!(r.front.set(), first);
    assert_eq!(r.front.set(), Some(r.display.set()));
    assert_eq!(r.log.borrow().imports, 2);
    assert_eq!(r.log.borrow().drops, 1);
    r.display.advance(Duration::from_millis(50));
    r.turn();
    assert!(r.frames() >= 2, "drawn again into the new set");
}

#[test]
fn a_closed_display_waits_for_ready() {
    let mut r = Rig::new();
    r.frame();
    r.display.close();
    r.frame();
    assert_eq!(r.front.set(), None);
    let n = r.frames();
    r.key(Key::Right);
    for _ in 0..5 {
        r.frame();
    }
    assert_eq!(r.frames(), n, "nothing to draw into");
    r.display.open();
    r.next(Next::Plane(PlaneEvent::Ready));
    r.frame();
    assert_eq!(r.front.set(), Some(r.display.set()));
    assert!(r.frames() > n);
}

#[test]
fn an_hdr_output_redraws_through_its_curve() {
    let mut r = Rig::new();
    r.frame();
    r.display.set_transfer(Transfer::Pq);
    r.frame();
    assert_eq!(r.front.current_transfer(), Transfer::Pq);
    let last = r.log.borrow().frames.last().map(|f| f.1);
    assert_eq!(last, Some(Transfer::Pq));
}

#[test]
fn the_places_fill_the_tabs_ok_plays_and_back_stops() {
    let mut r = Rig::new();
    r.stock();
    r.turn();
    let rows = &r.front.home.content[0].rows;
    assert_eq!(rows.len(), crate::home::ROWS);
    assert_eq!(rows[0].entries.len(), 12);
    assert!(matches!(
        r.front.home.content[1].shelf,
        crate::library::Shelf::Ready(_)
    ));
    // Down to the first row, OK: the core is asked to open the tile's file
    r.key(Key::Down);
    r.key(Key::Select);
    r.turn();
    let opened = r.core.requests().iter().any(|q| {
        matches!(
            q,
            Request::Playback(PlaybackRequest::Open { path, .. }) if path.ends_with("Film 0.mkv")
        )
    });
    assert!(opened);
    let e = r.core.started();
    r.events(e);
    // the overlay over the video: drawn over clear, then the plane taken off when it goes
    r.frame();
    assert_eq!(r.log.borrow().frames.last().map(|f| f.2), Some(true));
    r.display
        .advance(crate::player::OVERLAY_FOR + Duration::from_secs(1));
    for _ in 0..40 {
        r.frame();
    }
    assert!(r.front.hidden());
    // Back: stop asked, and after the end Home is back, drawn on its background
    r.key(Key::Back);
    r.turn();
    assert!(
        r.core
            .requests()
            .iter()
            .any(|q| matches!(q, Request::Playback(PlaybackRequest::Stop { .. })))
    );
    r.frame();
    assert!(r.front.home.playing.is_none(), "the core ended the session");
    for _ in 0..3 {
        r.frame();
    }
    assert!(!r.front.hidden());
    assert_eq!(r.log.borrow().frames.last().map(|f| f.2), Some(false));
}

#[test]
fn a_folder_tile_plays_its_first_video() {
    let mut r = Rig::new();
    r.stock();
    // to the TV tab: its one folder
    r.key(Key::Up);
    r.key(Key::Right);
    r.key(Key::Down);
    r.key(Key::Select);
    r.turn();
    assert!(r.front.home.playing.is_none());
    let e = r.core.answer(&[
        ("notes.txt", EntryKind::Video),
        ("E01.mkv", EntryKind::Video),
    ]);
    r.events(e);
    assert!(r.front.home.playing.is_some());
}

#[test]
fn a_folder_opens_in_the_browser_its_video_plays_and_the_end_returns_there() {
    let mut r = Rig::new();
    r.stock();
    // the TV tab's folder tile (Down past the hero to the first row), OK: listed
    r.key(Key::Up);
    r.key(Key::Right);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Select);
    r.turn();
    assert!(r.front.home.playing.is_none());
    assert_eq!(
        r.core.waiting().last().map(|d| d.ends_with("Show")),
        Some(true)
    );
    let e = r.core.answer(&[
        ("Season 1", EntryKind::Folder),
        ("Pilot.mkv", EntryKind::Video),
    ]);
    r.events(e);
    let b = r.front.home.browser.as_ref().expect("the browser");
    assert_eq!(b.crumbs(), vec!["TV", "Show"]);
    assert_eq!(b.level().map(|l| l.entries.len()), Some(2));
    // into the season: listed, then a video plays
    r.key(Key::Select);
    r.turn();
    let e = r.core.answer(&[("E01.mkv", EntryKind::Video)]);
    r.events(e);
    r.frame();
    r.key(Key::Select);
    r.turn();
    assert!(r.front.home.playing.is_some());
    let e = r.core.started();
    r.events(e);
    // the TV goes to standby: the core stops the file; Home is back in the browser, saying why
    let e = r.core.tv_standby();
    r.events(e);
    assert!(r.front.home.playing.is_none());
    assert!(
        r.front
            .home
            .toast
            .as_ref()
            .is_some_and(|t| t.text.contains("standby"))
    );
    assert_eq!(
        r.front.home.browser.as_ref().map(|b| b.crumbs()),
        Some(vec!["TV", "Show", "Season 1"])
    );
    for _ in 0..3 {
        r.frame();
    }
    assert!(!r.front.hidden());
    assert_eq!(r.log.borrow().frames.last().map(|f| f.2), Some(false));
    // Back up the folders and out to where the browser opened
    r.key(Key::Back);
    r.key(Key::Back);
    assert!(r.front.home.browser.is_none());
    assert_eq!(
        r.front.home.focus,
        crate::home::Focus::Row { row: 0, col: 0 }
    );
}

#[test]
fn explore_shows_the_places_and_each_opens_in_the_browser() {
    let mut r = Rig::new();
    r.stock();
    r.key(Key::Up);
    for _ in 0..2 {
        r.key(Key::Right);
    }
    assert_eq!(r.front.home.tab, crate::home::Tab::Explore);
    r.key(Key::Down);
    assert_eq!(r.front.home.focus, crate::home::Focus::Place(0));
    r.key(Key::Select);
    r.turn();
    let root = FakeCore::roots()[0].path.clone();
    assert_eq!(r.core.waiting().last(), Some(&root));
    let e = r.core.answer(&[("films", EntryKind::Folder)]);
    r.events(e);
    assert_eq!(
        r.front
            .home
            .browser
            .as_ref()
            .and_then(|b| b.level())
            .map(|l| l.entries.len()),
        Some(1)
    );
    r.frame();
    r.key(Key::Back);
    assert!(r.front.home.browser.is_none());
    assert_eq!(r.front.home.focus, crate::home::Focus::Place(0));
}

#[test]
fn ok_pauses_with_the_overlay_drawn_and_a_skip_draws_only_the_bar() {
    let mut r = Rig::new();
    r.stock();
    r.key(Key::Down);
    r.key(Key::Select);
    r.turn();
    let e = r.core.started();
    r.events(e);
    r.display
        .advance(crate::player::OVERLAY_FOR + Duration::from_secs(1));
    for _ in 0..40 {
        r.frame();
    }
    assert!(r.front.hidden(), "nothing over the video");
    // a skip: drawn again (the bar), no pause asked
    r.key(Key::Right);
    r.turn();
    assert!(!r.front.hidden());
    assert!(r.front.home.player_shows(r.now()));
    assert!(
        !r.core
            .requests()
            .iter()
            .any(|q| matches!(q, Request::Playback(PlaybackRequest::Pause { .. })))
    );
    assert!(r.core.requests().iter().any(|q| matches!(
        q,
        Request::Playback(PlaybackRequest::SeekBy { millis: 10_000, .. })
    )));
    // OK: paused at once, the overlay up and staying
    r.key(Key::Select);
    r.turn();
    assert!(
        r.core
            .requests()
            .iter()
            .any(|q| matches!(q, Request::Playback(PlaybackRequest::Pause { .. })))
    );
    r.display.advance(Duration::from_secs(30));
    for _ in 0..5 {
        r.frame();
    }
    assert!(!r.front.hidden());
    assert!(
        r.front
            .home
            .playing
            .as_ref()
            .is_some_and(|p| p.overlay_visible(r.now()))
    );
}

#[test]
fn a_refused_power_request_is_said_and_the_smoothness_line_comes_every_ten_seconds() {
    let mut r = Rig::new();
    r.core
        .refuse_power(Some(tern_api::power::PowerRefusal::Unavailable {
            errno: None,
        }));
    r.frame();
    r.front.take_lines();
    r.key(Key::Up);
    for k in [
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Select,
    ] {
        r.key(k);
    }
    r.turn();
    let lines = r.front.take_lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("home-ui: power: Reboot asked")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("Refused")), "{lines:?}");
    assert!(
        r.front
            .home
            .toast
            .as_ref()
            .is_some_and(|t| t.text == "Tern can't reboot this box")
    );
    // frames for ten seconds, a line at the end
    let mut stats = Vec::new();
    for i in 0..700 {
        if i % 20 == 0 {
            r.key(if i % 40 == 0 { Key::Left } else { Key::Right });
        }
        r.frame();
        stats.extend(
            r.front
                .take_lines()
                .into_iter()
                .filter(|l| l.starts_with("gpu-home:")),
        );
    }
    assert_eq!(stats.len(), 1, "{stats:?}");
    assert!(stats[0].contains("gpu avg 2.00, p99 2.00"), "{}", stats[0]);
    assert!(stats[0].contains("0 flips missed"), "{}", stats[0]);
    // no file name or path in any line
    assert!(!stats[0].contains('/'));
}

#[test]
fn the_frost_starts_at_the_default_and_settings_changes_it_live() {
    let mut r = Rig::new();
    for _ in 0..40 {
        r.frame();
    }
    assert_eq!(r.log.borrow().frosts.last(), Some(&0.5));
    for k in TO_FROST {
        r.key(k);
        r.frame();
    }
    // OK on its row: adjusted, drawn so
    for _ in 0..60 {
        r.frame();
    }
    let rested = r.frames();
    r.key(Key::Select);
    r.frame();
    assert!(r.front.home.settings.adjust);
    assert!(r.frames() > rested, "a frame for the cue");
    for _ in 0..60 {
        r.frame();
    }
    let rested = r.frames();
    r.key(Key::Right);
    r.frame();
    assert!(r.frames() > rested, "a frame for the change");
    assert_eq!(r.log.borrow().frosts.last(), Some(&0.6));
    for _ in 0..3 {
        r.key(Key::Left);
        r.frame();
    }
    assert_eq!(r.log.borrow().frosts.last(), Some(&0.3));
    // the core keeps it
    let kept = |r: &Rig| {
        let snap = r.core.settings();
        if let Some(Value::Number(n)) = snap.get(frost::KEY).map(|s| &s.value) {
            *n
        } else {
            -1
        }
    };
    assert_eq!(kept(&r), 30);
    // a held key: two changes asked before the first answer; the first answer doesn't
    // step the glass back
    let before = r.frames();
    r.key(Key::Right);
    r.key(Key::Right);
    r.frame();
    r.frame();
    assert_eq!((kept(&r), r.front.home.frost_percent), (50, 50));
    let since: Vec<f32> = r.log.borrow().frosts[before..].to_vec();
    assert!(
        !since.is_empty() && since.iter().all(|f| *f == 0.5),
        "{since:?}"
    );
    // changed elsewhere (another front end, a reset): followed
    r.core.send(Request::Settings(SettingsRequest::Set {
        id: SettingsId(900),
        key: SettingKey::new(frost::KEY),
        value: Value::Number(90),
    }));
    let e = r.core.take_ready();
    r.events(e);
    r.frame();
    assert_eq!(r.front.home.frost_percent, 90);
    assert_eq!(r.log.borrow().frosts.last(), Some(&0.9));
    // nothing changes at rest: nothing drawn
    for _ in 0..60 {
        r.frame();
    }
    let rested = r.frames();
    for _ in 0..30 {
        r.frame();
    }
    assert_eq!(r.frames(), rested);
}

#[test]
fn a_frost_fixed_by_the_configuration_is_shown_and_never_asked() {
    let mut snap = FakeCore::new().settings();
    if let Some(s) = snap
        .settings
        .iter_mut()
        .find(|s| s.key.as_str() == frost::KEY)
    {
        s.value = Value::Number(20);
        s.lock = Lock::Fixed {
            variable: "TERN_UI_GLASS_FROST".to_string(),
            value: "20".to_string(),
        };
    }
    let mut r = Rig::with(snap);
    assert_eq!(
        (r.front.home.frost_percent, r.front.home.frost_fixed),
        (20, true)
    );
    for k in TO_FROST
        .into_iter()
        .chain([Key::Right, Key::Left, Key::Select])
    {
        r.key(k);
        r.frame();
    }
    assert!(!r.front.home.settings.adjust);
    assert!(
        !r.core
            .requests()
            .iter()
            .any(|q| matches!(q, Request::Settings(_)))
    );
    assert_eq!(r.log.borrow().frosts.last(), Some(&0.2));
}

#[test]
fn a_refused_frost_goes_back_and_says_why() {
    let mut r = Rig::new();
    for k in TO_FROST {
        r.key(k);
        r.frame();
    }
    // asked, and refused before the fake core sees it: the configuration fixed it meanwhile
    r.key(Key::Select);
    r.key(Key::Right);
    assert_eq!(r.front.home.frost_percent, 60);
    let asked: Vec<Request> = r.front.take_requests();
    let id = asked
        .iter()
        .find_map(|q| {
            if let Request::Settings(s) = q {
                Some(s.id())
            } else {
                None
            }
        })
        .expect("the change asked");
    r.events(vec![CoreEvent::Settings(SettingsEvent::Refused {
        id,
        refusal: Refusal::Fixed {
            variable: "TERN_UI_GLASS_FROST".to_string(),
        },
    })]);
    r.frame();
    let h = &r.front.home;
    assert_eq!((h.frost_percent, h.frost_fixed), (50, true));
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("configuration"))
    );
    assert_eq!(r.log.borrow().frosts.last(), Some(&0.5));
    // an answer to someone else's request is none of Home's
    r.events(vec![CoreEvent::Settings(SettingsEvent::Refused {
        id: SettingsId(4242),
        refusal: Refusal::Backlog,
    })]);
    assert_eq!(r.front.home.frost_percent, 50);
}

#[test]
fn a_power_request_taken_draws_its_state_once_and_takes_no_more_keys() {
    use tern_api::power::PowerRequest;
    let mut r = Rig::new();
    r.frame();
    for k in [
        Key::Up,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Down,
        Key::Select,
    ] {
        r.key(k);
        r.frame();
    }
    assert_eq!(
        r.core.requests().last(),
        Some(&Request::Power(PowerRequest::ShutDown))
    );
    assert_eq!(
        r.front.home.going_down,
        Some(crate::home::PowerItem::ShutDown)
    );
    for _ in 0..60 {
        r.frame();
    }
    let rested = r.frames();
    let asked = r.core.requests().len();
    for k in [Key::Left, Key::Select, Key::Back] {
        r.key(k);
        r.frame();
    }
    assert_eq!(r.frames(), rested, "nothing moves, nothing is drawn");
    assert_eq!(r.core.requests().len(), asked, "nothing more asked");
}

#[test]
fn a_share_not_mounted_at_boot_is_asked_again_and_its_tab_fills_in() {
    use tern_api::browse::{ListError, ListErrorKind, Place};
    let mut r = Rig::new();
    r.turn();
    for _ in 0..2 {
        let e = r.core.answer::<&str>(&[]);
        r.events(e);
    }
    let e = r
        .core
        .answer(&[("films", EntryKind::Folder), ("series", EntryKind::Folder)]);
    r.events(e);
    r.turn();
    // both shares' mounts fail: the network isn't up yet
    let fail = || ListError {
        place: Place::Share,
        kind: ListErrorKind::NotMounted,
    };
    for _ in 0..2 {
        let e = r.core.fail(fail());
        r.events(e);
    }
    r.frame();
    assert_eq!(
        r.front.home.content[0].shelf,
        Shelf::Failed(ListErrorKind::NotMounted)
    );
    assert!(r.core.waiting().is_empty());
    // the loop wakes for the retry
    assert!(r.front.wait(r.now()) <= Duration::from_secs(2));
    r.display.advance(Duration::from_secs(2));
    r.turn();
    assert_eq!(r.core.waiting().len(), 2, "both asked again");
    let names: Vec<(String, EntryKind)> = (0..3)
        .map(|i| (format!("Film {i}.mkv"), EntryKind::Video))
        .collect();
    // the TV share still fails; the Movies one answers: its tab fills in
    let e = r.core.fail(fail());
    r.events(e);
    let e = r.core.answer(&names);
    r.events(e);
    r.frame();
    assert!(!r.front.home.content[0].rows.is_empty());
    // moving onto TV asks it at once, before its 4 s are up
    for k in [Key::Up, Key::Right] {
        r.key(k);
    }
    r.turn();
    assert_eq!(r.core.waiting().len(), 1);
    let e = r.core.answer(&[("Show", EntryKind::Folder)]);
    r.events(e);
    assert!(!r.front.home.content[1].rows.is_empty());
    let lines = r.front.take_lines();
    assert!(lines.iter().any(|l| l.contains("asked again")), "{lines:?}");
    assert!(
        lines
            .iter()
            .all(|l| !l.contains("films") && !l.contains("series"))
    );
}

#[test]
fn the_waits_are_short_while_drawing_and_long_at_rest() {
    let mut r = Rig::new();
    r.frame();
    for _ in 0..3 {
        r.frame();
    }
    assert!(r.front.wait(r.now()) >= Duration::from_millis(100));
    r.key(Key::Right);
    assert!(r.front.wait(r.now()) <= Duration::from_millis(4));
}

#[test]
fn statistics_read_as_people_expect() {
    assert_eq!(stats(&[]), "n/a");
    let v: Vec<f64> = (1..=100).map(f64::from).collect();
    assert_eq!(stats(&v), "avg 50.50, p99 99.00");
}
