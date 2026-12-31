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
use tern_api::library::{ItemId, Kind, LibraryRequest, Row as LibRow, ScanCounts};
use tern_api::plane::fake::{BUFFERS, fence, output};
use tern_api::plane::gpu::BufferSet;
use tern_api::playback::PlaybackRequest;
use tern_api::settings::Lock;

use super::*;
use crate::paint::Rendered;
use crate::scene::Scene;

#[derive(Default)]
struct Log {
    imports: usize,
    drops: usize,
    frames: Vec<(BufferId, Transfer, bool)>,
    frosts: Vec<f32>,
    /// Pictures uploaded (texture, width, height), textures freed; the last frame's scene.
    uploads: Vec<(u32, u32, u32)>,
    freed: Vec<u32>,
    scene: Option<Scene>,
    /// The programs the painter still has to make at rest, and after how many frames each
    /// call for one came.
    to_warm: usize,
    warmed_after: Vec<usize>,
    /// Each `at_rest`: the frames drawn by then, and whether its scene was the last drawn.
    rests: Vec<(usize, bool)>,
    last: Option<Scene>,
    /// What the painter has to say.
    says: Vec<String>,
    /// Each frame's turn as its scene says it (`scene::Turn`): none, there (no `s`), or
    /// how far it is.
    turns: Vec<Option<Option<f32>>>,
    /// Each `turn_ahead`: the frames drawn by then and whether its scene was the last
    /// drawn; and how many more of them the painter still wants.
    aheads: Vec<(usize, bool)>,
    ahead_parts: usize,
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

    fn at_rest(&mut self, scene: &Scene) -> Result<(), String> {
        let mut log = self.0.borrow_mut();
        let rest = (log.frames.len(), log.last.as_ref() == Some(scene));
        log.rests.push(rest);
        Ok(())
    }

    fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.0.borrow_mut().says)
    }

    fn turn_ahead(&mut self, scene: &Scene) -> Result<bool, String> {
        let mut log = self.0.borrow_mut();
        let ahead = (log.frames.len(), log.last.as_ref() == Some(scene));
        log.aheads.push(ahead);
        log.ahead_parts = log.ahead_parts.saturating_sub(1);
        Ok(log.ahead_parts > 0)
    }

    fn warm_more(&mut self) -> bool {
        let mut log = self.0.borrow_mut();
        let frames = log.frames.len();
        log.warmed_after.push(frames);
        log.to_warm = log.to_warm.saturating_sub(1);
        log.to_warm > 0
    }

    fn render(&mut self, buffer: BufferId, scene: &mut Scene) -> Result<Rendered, String> {
        let clear = scene.backdrop == crate::scene::Backdrop::Clear;
        let mut log = self.0.borrow_mut();
        log.last = Some(scene.clone());
        log.frames.push((buffer, scene.transfer, clear));
        log.frosts.push(scene.frost);
        log.turns
            .push(scene.turn.as_ref().map(|t| t.now.map(|n| n.s)));
        log.scene = Some(scene.clone());
        drop(log);
        Ok(Rendered {
            fence: fence().ok(),
            cpu_ms: 1.0,
            gl_error: None,
            stats: crate::paint::FrameStats::default(),
        })
    }

    fn gpu_times(&mut self) -> Vec<crate::paint::GpuTime> {
        vec![crate::paint::GpuTime {
            total: 2.0,
            cpu: 0.0,
            passes: None,
        }]
    }

    fn upload(
        &mut self,
        tex: u32,
        image: &tern_api::library::Image,
        _: &crate::prepare::Prepared,
    ) -> Result<(), String> {
        let mut log = self.0.borrow_mut();
        log.uploads.push((tex, image.width, image.height));
        Ok(())
    }

    fn free(&mut self, tex: u32) {
        self.0.borrow_mut().freed.push(tex);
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

    /// A rig whose core starts with these settings, the box set up (no wizard).
    fn with(mut settings: tern_api::settings::Snapshot) -> Rig {
        for s in &mut settings.settings {
            if s.key.as_str() == tern_api::setup::SETUP_DONE {
                s.value = Value::Switch(true);
            }
        }
        Rig::starting(settings)
    }

    /// A rig on a box not set up yet: the wizard shows.
    fn first_start() -> Rig {
        Rig::starting(FakeCore::new().settings())
    }

    /// A rig whose core starts with exactly these settings.
    fn starting(settings: tern_api::settings::Snapshot) -> Rig {
        let display = FakeDisplay::new(output(HZ60, Transfer::Sdr));
        let plane: Box<dyn Plane> = Box::new(display.plane());
        let log = Rc::new(RefCell::new(Log::default()));
        let mut r = Rig::assemble(display, plane, Box::new(Recorder(log.clone())), settings);
        r.log = log;
        r
    }

    /// A rig of these parts (a test's own plane and painter), the display ready.
    fn assemble(
        display: FakeDisplay,
        plane: Box<dyn Plane>,
        painter: Box<dyn Painter>,
        settings: tern_api::settings::Snapshot,
    ) -> Rig {
        let start = Start {
            roots: FakeCore::roots(),
            settings,
        };
        let fonts = Fonts::load().expect("the baked fonts");
        let front = Front::new(&start, painter, fonts, crate::clock::Clock::fixed(None));
        let mut r = Rig {
            display,
            plane,
            front,
            log: Rc::new(RefCell::new(Log::default())),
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

    /// The library's rows asked and answered (the fake core's library).
    fn stock(&mut self) {
        self.turn();
    }

    /// Frames until nothing moves and the painter was told of the rest, a moment after
    /// the move (the library's answers taken in at the start).
    fn rest(&mut self) {
        for _ in 0..200 {
            self.frame();
            if !self.front.busy() && !self.front.owes_rest() {
                break;
            }
        }
    }

    /// Whether the core was asked to play this library item.
    fn asked_to_play(&self, item: ItemId) -> bool {
        self.core.requests().iter().any(|q| {
            matches!(
                q,
                Request::Library(LibraryRequest::Play { item: i, .. }) if *i == item
            )
        })
    }
}

/// The fake core's frost at the start (Home's default without the setting).
fn core_frost() -> u8 {
    frost::frost(&FakeCore::new().settings()).map_or(frost::DEFAULT_PERCENT, |f| f.percent)
}

/// From Home: the gear, Settings, Interface, onto its first row (the glass frost).
const TO_FROST: [Key; 12] = [
    Key::Up,
    Key::Right,
    Key::Right,
    Key::Right,
    Key::Select,
    Key::Down,
    Key::Down,
    Key::Down,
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
    assert!(r.frames() >= 1);
    assert_eq!(r.display.on_screen(), Some(r.log.borrow().frames[0].0));
    // the library's rows come in, the focus glides onto the hero; then all rests
    r.rest();
    assert!(r.front.in_flight().is_none(), "shown");
    let n = r.frames();
    for _ in 0..30 {
        r.frame();
    }
    assert_eq!(r.frames(), n, "nothing changes, nothing is drawn");
}

#[test]
fn a_key_animates_at_one_frame_a_flip_and_then_rests() {
    let mut r = Rig::new();
    r.rest();
    r.key(Key::Up);
    r.rest();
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
fn the_library_fills_the_tabs_play_plays_an_item_and_back_stops() {
    let mut r = Rig::new();
    r.stock();
    let rows = &r.front.home.content[0].rows;
    let which: Vec<LibRow> = rows.iter().map(|r| r.which).collect();
    // "Top rated" with nothing of its window rated: there, for its chooser
    assert_eq!(
        which,
        vec![
            LibRow::RecentlyAdded,
            LibRow::TopRated(crate::library::DEFAULT_TOP)
        ]
    );
    assert!(rows[1].items.is_empty());
    assert_eq!(rows[0].lead, 2);
    // the last played first; the films' items, the last added first, without those two
    let ids = |row: &crate::home::Row| row.items.iter().map(|i| i.id.0).collect::<Vec<_>>();
    assert_eq!(ids(&rows[0]), vec![4, 1, 8, 3, 2]);
    assert!(!r.front.home.content[1].rows.is_empty());
    assert!(r.front.home.hero().is_some());
    // Down past the hero to Resume, the Play key: the core plays the item from where it stopped
    assert_eq!(
        r.front.home.focus,
        crate::home::Focus::Bar(crate::home::Item::Movies)
    );
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Play);
    r.turn();
    assert!(r.asked_to_play(ItemId(4)));
    assert!(
        r.core
            .requests()
            .iter()
            .any(|q| matches!(q, Request::Playback(PlaybackRequest::Play { .. })))
    );
    assert_eq!(
        r.front.home.playing.as_ref().map(|p| p.title.as_str()),
        Some("Orbit Station 2049 (2019)")
    );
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
fn an_item_played_to_its_end_leaves_resume_and_is_marked_watched() {
    let mut r = Rig::new();
    r.stock();
    // Down past the hero to Resume (Orbit Station), Right: Ten Lanterns, at 40:00
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Right);
    r.key(Key::Play);
    r.turn();
    assert!(r.asked_to_play(ItemId(1)));
    r.core.advance(tern_api::fake::OPEN_TIME);
    let e = r.core.started();
    r.events(e);
    // to its end: the core records it watched, and says the Resume row changed
    let e = r.core.advance(Duration::from_secs(4 * 3600));
    r.events(e);
    r.turn();
    r.frame();
    let c = &r.front.home.content[0];
    let resume: Vec<u64> = c
        .rows
        .iter()
        .find(|row| row.which == LibRow::RecentlyAdded)
        .map(|row| row.items.iter().take(row.lead).map(|i| i.id.0).collect())
        .unwrap_or_default();
    assert_eq!(resume, vec![4], "gone from Resume");
    let recent = c.rows.iter().find(|row| row.which == LibRow::RecentlyAdded);
    let ten = recent.and_then(|row| row.items.iter().skip(row.lead).find(|i| i.id == ItemId(1)));
    assert!(ten.is_some_and(|i| i.state.watched && i.state.resume.is_none()));
}

#[test]
fn a_refused_play_says_why_and_home_is_back() {
    let mut r = Rig::new();
    r.stock();
    r.frame();
    // the item vanishes from the library before the play reaches the core
    let session = tern_api::playback::SessionId(1);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Play);
    let refused = tern_api::library::LibraryEvent::Refused {
        request: LibraryRequest::Play {
            session,
            item: ItemId(4),
        },
        refusal: tern_api::library::LibraryError::Missing,
    };
    r.next(Next::Event(CoreEvent::Library(refused)));
    assert!(r.front.home.playing.is_none());
    assert!(
        r.front.home.toast.as_ref().is_some_and(|t| t
            .text
            .starts_with("Couldn't play Orbit Station 2049 (2019)")),
        "{:?}",
        r.front.home.toast
    );
}

#[test]
fn the_full_list_opens_from_the_icon_sorts_and_follows_the_core() {
    let mut r = Rig::new();
    r.stock();
    r.key(Key::Up);
    r.key(Key::Select);
    r.turn();
    let all = r.front.home.all.as_ref().expect("the full list");
    let names: Vec<u64> = all.items.iter().map(|i| i.id.0).collect();
    // by title: [Grp], Orbit Station, Paper Boat, Quiet Meadow, Ten Lanterns
    assert_eq!(names, vec![8, 4, 3, 2, 1]);
    // the chooser: Year
    for k in [Key::Up, Key::Right, Key::Select] {
        r.key(k);
    }
    r.turn();
    let all = r.front.home.all.as_ref().expect("the full list");
    assert_eq!(all.sort, tern_api::library::Sort::Year);
    assert_eq!(all.items.first().map(|i| i.id), Some(ItemId(4)));
    // the core says the films' list changed: asked again
    let asked = r.core.requests().len();
    r.next(Next::Event(CoreEvent::Library(
        tern_api::library::LibraryEvent::ListChanged { kind: Kind::Films },
    )));
    r.turn();
    assert_eq!(r.core.requests().len(), asked + 1);
    // the TV's list changing asks nothing
    r.next(Next::Event(CoreEvent::Library(
        tern_api::library::LibraryEvent::ListChanged { kind: Kind::Shows },
    )));
    r.turn();
    assert_eq!(r.core.requests().len(), asked + 1);
    // Back: Home, the bar's Movies
    r.key(Key::Back);
    assert!(r.front.home.all.is_none());
    assert_eq!(
        r.front.home.focus,
        crate::home::Focus::Bar(crate::home::Item::Movies)
    );
}

#[test]
fn update_library_scans_and_says_its_counts_once_done() {
    let mut r = Rig::new();
    r.stock();
    for k in [Key::Up, Key::Right, Key::Right, Key::Right, Key::Right] {
        r.key(k);
    }
    r.key(Key::Select);
    r.key(Key::Select);
    r.turn();
    assert_eq!(r.core.library().scans(), 1);
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("Library updated: 8 videos")
    );
    // a scan of the core's own: nothing said
    r.front.home.toast = None;
    r.next(Next::Event(CoreEvent::Library(
        tern_api::library::LibraryEvent::Scanned {
            counts: ScanCounts::default(),
        },
    )));
    assert!(r.front.home.toast.is_none());
}

#[test]
fn the_database_is_checked_and_repaired_through_the_core_and_its_end_said_and_logged() {
    use crate::settings::{Pane, RowId};
    use tern_api::library::{LibraryEvent, MarksLost, StoreHealth, StoreRepair};
    let mut r = Rig::new();
    r.stock();
    let mut keys = TO_FROST.to_vec();
    // the column alone
    keys.truncate(5);
    for k in keys {
        r.key(k);
    }
    // onto the row
    let s = &mut r.front.home.settings;
    s.section = s
        .sections()
        .iter()
        .position(|x| x.name == "Media")
        .expect("Media");
    s.pane = Pane::Rows;
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    r.front.home.settings.row = rows
        .iter()
        .position(|x| x.id == RowId::Store)
        .expect("the database's row");
    let label = |r: &Rig| r.front.home.settings.store.row().0;
    r.front.take_lines();
    r.core
        .library_mut()
        .set_store_health(StoreHealth::Damaged { marks: false });
    r.key(Key::Select);
    assert_eq!(label(&r), crate::store::CHECKING);
    r.turn();
    assert_eq!(label(&r), crate::store::REPAIR);
    assert_eq!(
        r.front.take_lines(),
        vec!["home-ui: library: database checked, damaged, the marks too"]
    );
    r.key(Key::Select);
    r.key(Key::Select);
    // the core says it repairs, then ends the program (the fake goes on at once)
    r.next(Next::Event(CoreEvent::Library(
        LibraryEvent::StoreRepairing,
    )));
    assert_eq!(label(&r), crate::store::REPAIRING);
    r.turn();
    let toast = |r: &Rig| r.front.home.toast.as_ref().map(|t| t.text.clone());
    assert_eq!(
        toast(&r).as_deref(),
        Some(
            "Library database repaired, but the watched marks or resume points of 2 files \
             couldn't be saved"
        )
    );
    let lines = r.front.take_lines();
    assert_eq!(
        lines.last().map(String::as_str),
        Some(
            "home-ui: library: database repaired, 41 entries to fetch again, marks lost: Files(2)"
        )
    );
    // nothing of the old one read; one that couldn't be done
    for (repair, starts, line) in [
        (
            Some(StoreRepair {
                refetched: 0,
                marks_lost: MarksLost::Anew,
            }),
            "The library database couldn't be read, so Tern started a new one.",
            "home-ui: library: database not readable, a new one started",
        ),
        (
            None,
            "The library database couldn't be repaired.",
            "home-ui: library: database not repaired, left as it was",
        ),
    ] {
        r.next(Next::Event(CoreEvent::Library(
            LibraryEvent::StoreRepaired { repair },
        )));
        assert!(toast(&r).is_some_and(|t| t.starts_with(starts)));
        assert_eq!(r.front.take_lines(), vec![line]);
    }
}

#[test]
fn explore_s_tv_half_asks_the_show_lists_and_its_shows_open_as_the_tv_tab_s() {
    use crate::explore::POPULAR;
    use crate::home::{ExploreAt, Focus};
    use tern_api::library::{ExploreList, Kind, Window};
    let mut r = Rig::new();
    r.stock();
    r.key(Key::Up);
    for _ in 0..2 {
        r.key(Key::Right);
    }
    r.turn();
    r.turn();
    r.core.take_requests();
    // Down from the quad-bar: the switch; Right: TV, its lists asked
    r.key(Key::Down);
    assert_eq!(r.front.home.focus, Focus::Explore(ExploreAt::Switch));
    r.key(Key::Right);
    r.turn();
    let asked: Vec<ExploreList> = r
        .core
        .take_requests()
        .into_iter()
        .filter_map(|q| {
            if let Request::Library(LibraryRequest::Explore { list, .. }) = q {
                Some(list)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        asked,
        vec![
            ExploreList::PopularShows,
            ExploreList::TopRatedShows(Window::Year)
        ]
    );
    r.turn();
    r.turn();
    let home = &r.front.home;
    assert_eq!(home.explore.kind(), Kind::Shows);
    assert!(
        home.explore
            .items(POPULAR)
            .iter()
            .all(|e| e.kind == Kind::Shows)
    );
    // the library's show behind the list: the TV tab's show item
    let show = tern_api::library::fake::show_item();
    assert_eq!(home.explore.library_ids(Kind::Shows), vec![show]);
    let ours = home
        .explore
        .items(POPULAR)
        .iter()
        .position(|e| e.in_library == Some(show))
        .expect("the library's show");
    let other = home
        .explore
        .items(POPULAR)
        .iter()
        .position(|e| e.in_library.is_none())
        .expect("a show not in the library");
    // OK on the library's show: its series view, its episodes asked of the core
    r.key(Key::Down);
    r.key(Key::Down);
    for _ in 0..ours {
        r.key(Key::Right);
    }
    r.key(Key::Select);
    assert!(r.front.home.show.is_some(), "the series view");
    r.turn();
    r.turn();
    assert!(
        r.front
            .home
            .show
            .as_ref()
            .is_some_and(|v| !v.seasons.is_empty()),
        "its seasons answered"
    );
    // a season marked or removed: the open show's episodes asked again, another's not
    use tern_api::library::{LibraryEvent, ShowId, fake::SHOW};
    let episodes = |r: &mut Rig| {
        r.turn();
        r.core
            .take_requests()
            .into_iter()
            .filter(|q| matches!(q, Request::Library(LibraryRequest::Episodes { .. })))
            .count()
    };
    episodes(&mut r);
    r.events(vec![CoreEvent::Library(LibraryEvent::EpisodesChanged {
        show: ShowId(SHOW.0 + 7),
    })]);
    assert_eq!(episodes(&mut r), 0);
    r.events(vec![CoreEvent::Library(LibraryEvent::EpisodesChanged {
        show: SHOW,
    })]);
    assert_eq!(episodes(&mut r), 1);
    r.key(Key::Back);
    r.turn();
    assert!(r.front.home.show.is_none());
    // OK on one the library hasn't: its own screen, a show's details (seasons, years)
    let focus = Focus::Explore(ExploreAt::Tile {
        row: POPULAR,
        col: other,
    });
    while r.front.home.focus != focus {
        r.key(if other < ours { Key::Left } else { Key::Right });
    }
    r.key(Key::Select);
    r.turn();
    r.turn();
    let d = r.front.home.explore_detail.as_ref().expect("its screen");
    assert_eq!(d.item.kind, Kind::Shows);
    let details = d.details.as_deref().expect("its details answered");
    assert!(details.seasons.is_some());
    r.key(Key::Back);
    // the Movies half kept its own lists
    r.key(Key::Up);
    r.key(Key::Up);
    r.key(Key::Left);
    assert_eq!(r.front.home.explore.kind(), Kind::Films);
    assert!(!r.front.home.explore.items(POPULAR).is_empty());
}

/// From wherever the focus is to Settings' Media sources, the fake's sources listed, the
/// focus on the first.
fn to_sources(r: &mut Rig) {
    r.key(Key::Up);
    for _ in 0..6 {
        if r.front.home.focus == crate::home::Focus::Bar(crate::home::Item::Settings) {
            break;
        }
        r.key(Key::Right);
    }
    r.key(Key::Select);
    while !r.front.home.settings.on_sources() {
        r.key(Key::Down);
    }
    r.turn();
    assert_eq!(r.front.home.settings.sources.sources().len(), 4);
    r.key(Key::Right);
}

/// The sources' list requests the core has seen.
fn lists_asked(r: &Rig) -> usize {
    r.core
        .requests()
        .iter()
        .filter(|q| {
            matches!(
                q,
                Request::Sources(tern_api::sources::SourcesRequest::List { .. })
            )
        })
        .count()
}

#[test]
fn the_browser_opens_from_a_source_its_video_plays_and_the_end_returns_there() {
    let mut r = Rig::new();
    r.stock();
    to_sources(&mut r);
    // films' editor: Type, Host, Path, Save, Browse
    r.key(Key::Select);
    for _ in 0..4 {
        r.key(Key::Down);
    }
    r.key(Key::Select);
    r.turn();
    assert_eq!(
        r.core.waiting().last().map(|d| d.as_path()),
        Some(std::path::Path::new("/storage/network/films"))
    );
    let e = r.core.answer(&[("Show", EntryKind::Folder)]);
    r.events(e);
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
    assert_eq!(b.crumbs(), vec!["Settings", "films", "Show"]);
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
        Some(vec!["Settings", "films", "Show", "Season 1"])
    );
    for _ in 0..3 {
        r.frame();
    }
    assert!(!r.front.hidden());
    assert_eq!(r.log.borrow().frames.last().map(|f| f.2), Some(false));
    // Back up the folders and out to the source's editor
    for _ in 0..3 {
        r.key(Key::Back);
    }
    assert!(r.front.home.browser.is_none());
    assert_eq!(r.front.home.overlay, Some(crate::home::Overlay::Settings));
    assert!(r.front.home.settings.sources.editor.is_some());
}

#[test]
fn the_sources_are_followed_while_their_page_shows_and_not_once_it_closes() {
    let mut r = Rig::new();
    r.stock();
    assert_eq!(lists_asked(&r), 0);
    to_sources(&mut r);
    assert_eq!(lists_asked(&r), 1);
    // the loop wakes for the next poll on its own; an answer like the last draws nothing
    r.rest();
    let drawn = r.frames();
    assert!(r.front.wait(r.now()) <= poll());
    r.display.advance(poll());
    r.turn();
    r.frame();
    assert_eq!(lists_asked(&r), 2);
    assert_eq!(r.frames(), drawn, "no frame for an unchanged list");
    // a state moves on the box: the next poll shows it
    r.core
        .sources_mut()
        .set_state("old", tern_api::sources::SourceState::Mounted);
    r.display.advance(poll());
    r.turn();
    assert_eq!(lists_asked(&r), 3);
    assert_eq!(
        r.front.home.settings.sources.sources()[3].state,
        tern_api::sources::SourceState::Mounted
    );
    // Settings closed: no more asking, however long
    r.key(Key::Back);
    r.key(Key::Back);
    assert_eq!(r.front.home.overlay, None);
    for _ in 0..4 {
        r.display.advance(poll());
        r.turn();
    }
    assert_eq!(lists_asked(&r), 3);
}

fn poll() -> Duration {
    crate::sources::POLL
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
    // asked once its delay is over, though nothing is drawn by then: the loop wakes for it
    let sought = |r: &Rig| {
        let skip = |q: &&Request| {
            matches!(
                q,
                Request::Playback(PlaybackRequest::SeekBy { millis: 10_000, .. })
            )
        };
        r.core.requests().iter().filter(skip).count()
    };
    let due = r.now() + Duration::from_millis(750);
    while r.now() < due {
        assert_eq!(sought(&r), 0);
        let wait = r.front.wait(r.now());
        assert!(wait <= due - r.now(), "it sleeps past the skip");
        r.display.advance(wait);
        r.turn();
    }
    assert_eq!(sought(&r), 1);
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
fn a_subtitle_is_got_online_from_the_player_and_its_language_kept_for_the_next_file() {
    use tern_api::settings::{SettingKey, SettingsId, SettingsRequest};
    use tern_api::subtitles::{Language, Match, SubtitlesRequest, Timing};
    let mut r = Rig::new();
    r.core.send(
        SettingsRequest::Set {
            id: SettingsId(1),
            key: SettingKey::new("library.opensubtitles_key"),
            value: Value::Text("invented-key-123".into()),
        }
        .into(),
    );
    r.core.take_ready();
    r.stock();
    r.key(Key::Down);
    r.key(Key::Select);
    r.turn();
    let e = r.core.started();
    r.events(e);
    let online = |r: &Rig| {
        r.core
            .requests()
            .iter()
            .filter(|q| matches!(q, Request::Subtitles(SubtitlesRequest::Find { .. })))
            .count()
    };
    // the list (the opening's overlay is up still), Get more subs…, the languages, French:
    // only then is anything asked online
    r.key(Key::Right);
    r.key(Key::Select);
    r.turn();
    let to = |r: &mut Rig, name: &str| {
        for _ in 0..80 {
            let p = r.front.home.playing.as_ref().expect("playing");
            let q = p.popup.expect("a list");
            if p.items(q.kind)[q.focus].label == name {
                return;
            }
            r.key(Key::Down);
        }
        panic!("no {name}");
    };
    for _ in 0..8 {
        r.key(Key::Up);
    }
    to(&mut r, "Get more subs\u{2026}");
    r.key(Key::Select);
    to(&mut r, "French");
    r.turn();
    assert_eq!(online(&r), 0);
    r.key(Key::Select);
    r.turn();
    assert_eq!(online(&r), 1);
    let e = r
        .core
        .subtitles_found(Match::ThisFile, Timing::InTime, Some(4));
    r.events(e);
    r.turn();
    let home = &r.front.home;
    assert!(
        home.toast
            .as_ref()
            .is_some_and(|t| t.text.starts_with("Subtitles on"))
    );
    assert!(home.playing.as_ref().is_some_and(|p| p.popup.is_none()));
    // stopped and played again: French is the likeliest now
    r.key(Key::Stop);
    r.turn();
    assert!(r.front.home.playing.is_none());
    r.key(Key::Select);
    r.turn();
    let wanted = r.front.home.playing.as_ref().map(|p| &p.online.wanted);
    assert_eq!(
        wanted.and_then(|w| w.last.clone()),
        Some(Language::new("fra", None))
    );
    assert_eq!(wanted.map(|w| w.titles.as_str()), Some("en-US"));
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
        Key::Down,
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
    // the core's own default, whatever it is
    let start = core_frost();
    let at = |p: u8| f32::from(p) / 100.0;
    assert!(start >= 20, "the steps below need room under it");
    assert_eq!(r.log.borrow().frosts.last(), Some(&at(start)));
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
    assert_eq!(r.log.borrow().frosts.last(), Some(&at(start + 10)));
    for _ in 0..3 {
        r.key(Key::Left);
        r.frame();
    }
    assert_eq!(r.log.borrow().frosts.last(), Some(&at(start - 20)));
    // the core keeps it
    let kept = |r: &Rig| {
        let snap = r.core.settings();
        if let Some(Value::Number(n)) = snap.get(frost::KEY).map(|s| &s.value) {
            *n
        } else {
            -1
        }
    };
    assert_eq!(kept(&r), i64::from(start) - 20);
    // a held key: two changes asked before the first answer; the first answer doesn't
    // step the glass back
    let before = r.frames();
    r.key(Key::Right);
    r.key(Key::Right);
    r.frame();
    r.frame();
    assert_eq!(
        (kept(&r), r.front.home.frost_percent),
        (i64::from(start), start)
    );
    let since: Vec<f32> = r.log.borrow().frosts[before..].to_vec();
    assert!(
        !since.is_empty() && since.iter().all(|f| *f == at(start)),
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
    let start = core_frost();
    r.key(Key::Select);
    r.key(Key::Right);
    assert_eq!(r.front.home.frost_percent, start + 10);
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
    assert_eq!((h.frost_percent, h.frost_fixed), (start, true));
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("configuration"))
    );
    assert_eq!(
        r.log.borrow().frosts.last(),
        Some(&(f32::from(start) / 100.0))
    );
    // an answer to someone else's request is none of Home's
    r.events(vec![CoreEvent::Settings(SettingsEvent::Refused {
        id: SettingsId(4242),
        refusal: Refusal::Backlog,
    })]);
    assert_eq!(r.front.home.frost_percent, start);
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
fn a_busy_library_is_asked_again_and_the_loop_wakes_for_it() {
    let mut r = Rig::new();
    r.stock();
    r.frame();
    for _ in 0..40 {
        r.frame();
    }
    let asked = r.core.requests().len();
    // the core says Resume changed; its answer: busy
    r.next(Next::Event(CoreEvent::Library(
        tern_api::library::LibraryEvent::RowChanged {
            row: LibRow::Resume,
            kind: Kind::Films,
        },
    )));
    let q = r.front.take_requests();
    let [Request::Library(LibraryRequest::Row { id, row, kind, .. })] = q.as_slice() else {
        panic!("{q:?}");
    };
    r.next(Next::Event(CoreEvent::Library(
        tern_api::library::LibraryEvent::Row {
            id: *id,
            row: *row,
            kind: *kind,
            items: Err(tern_api::library::LibraryError::Busy),
        },
    )));
    assert!(r.front.wait(r.now()) <= crate::library::RETRY_AFTER);
    assert!(!r.front.home.content[0].rows.is_empty(), "what shows stays");
    r.display.advance(crate::library::RETRY_AFTER);
    r.turn();
    assert_eq!(r.core.requests().len(), asked + 1, "asked again");
    let lines = r.front.take_lines();
    assert!(lines.iter().any(|l| l.contains("asked again")), "{lines:?}");
}

#[test]
fn the_waits_are_short_while_drawing_and_long_at_rest() {
    let mut r = Rig::new();
    r.rest();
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

#[test]
fn the_library_s_pictures_are_asked_uploaded_two_a_frame_faded_in_and_then_rest() {
    let mut r = Rig::new();
    r.rest();
    // Right on Details steps the hero on: to one with a backdrop (the fake's are random)
    let backdrop = |r: &Rig| {
        r.front
            .home
            .hero()
            .and_then(|i| i.artwork.as_deref())
            .and_then(|a| a.backdrop)
    };
    r.key(Key::Right);
    for _ in 0..10 {
        if backdrop(&r).is_some() {
            break;
        }
        r.key(Key::Right);
    }
    assert!(backdrop(&r).is_some(), "a hero with a backdrop");
    r.rest();
    // the fake's posters, backdrop and logo were asked at the buffers' size and came
    let asked: Vec<(u16, u16)> = r
        .core
        .requests()
        .iter()
        .filter_map(|q| {
            if let Request::Library(LibraryRequest::Picture {
                max_width,
                max_height,
                ..
            }) = q
            {
                Some((*max_width, *max_height))
            } else {
                None
            }
        })
        .collect();
    assert!(!asked.is_empty());
    assert!(
        asked.contains(&(1920, 1080)),
        "the hero's backdrop: {asked:?}"
    );
    let log = r.log.borrow();
    assert!(!log.uploads.is_empty());
    // never more than two a frame: as many frames as uploads, halved, at least
    assert!(log.frames.len() * 2 >= log.uploads.len());
    // the last frame draws them: the backdrop behind, posters in the rows
    let scene = log.scene.as_ref().expect("a frame");
    assert!(
        scene
            .background
            .iter()
            .any(|s| s.pic.is_some_and(|p| p.tex != 0))
    );
    let posters = scene
        .layers
        .iter()
        .flat_map(|l| &l.shapes)
        .filter(|s| s.pic.is_some())
        .count();
    assert!(posters >= 2, "{posters}");
    drop(log);
    // resting: no frame drawn for nothing
    let n = r.frames();
    for _ in 0..30 {
        r.frame();
    }
    assert_eq!(r.frames(), n);
    // the smoothness line says what was uploaded
    r.display.advance(Duration::from_secs(11));
    r.key(Key::Down);
    r.rest();
    let lines = r.front.take_lines();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("pictures") && l.contains("uploaded") && l.contains("MB")),
        "{lines:?}"
    );
}

#[test]
fn explore_asks_its_lists_on_the_tab_its_films_open_and_a_new_order_is_asked_again() {
    use crate::explore::{POPULAR, TOP};
    use crate::home::{ExploreAt, Focus};
    use tern_api::library::{ExploreList, RatingSource, Window};
    let mut r = Rig::new();
    r.stock();
    r.core.take_requests();
    r.key(Key::Up);
    for _ in 0..2 {
        r.key(Key::Right);
    }
    r.turn();
    let asked: Vec<ExploreList> = r
        .core
        .take_requests()
        .into_iter()
        .filter_map(|q| {
            if let Request::Library(LibraryRequest::Explore { list, .. }) = q {
                Some(list)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        asked,
        vec![ExploreList::Popular, ExploreList::TopRated(Window::Year)]
    );
    r.turn();
    let home = &r.front.home;
    assert!(!home.explore.items(POPULAR).is_empty());
    assert!(!home.explore.items(TOP).is_empty());
    assert_eq!(home.explore.by(), Some(RatingSource::Imdb));
    // the library's films behind the lists asked and kept
    assert!(
        !home
            .explore
            .library_ids(tern_api::library::Kind::Films)
            .is_empty()
    );
    // a film the library hasn't: its own screen, its details from the core
    let col = home
        .explore
        .items(POPULAR)
        .iter()
        .position(|e| e.in_library.is_none())
        .expect("a film not in the library");
    // past the switch and the hero to Popular
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Down);
    for _ in 0..col {
        r.key(Key::Right);
    }
    assert_eq!(
        r.front.home.focus,
        Focus::Explore(ExploreAt::Tile { row: POPULAR, col })
    );
    r.key(Key::Select);
    r.turn();
    r.turn();
    let d = r.front.home.explore_detail.as_ref().expect("its screen");
    assert!(d.details.is_some(), "its details answered");
    r.key(Key::Back);
    assert!(r.front.home.explore_detail.is_none());
    // Top rated ordered by another score: the core says the lists changed; asked again
    r.core.send(Request::Settings(
        tern_api::settings::SettingsRequest::Set {
            id: tern_api::settings::SettingsId(9),
            key: tern_api::settings::SettingKey::new("explore.top_rated_by"),
            value: tern_api::settings::Value::Choice("rt_critics".to_string()),
        },
    ));
    for e in r.core.take_ready() {
        r.next(Next::Event(e));
    }
    r.turn();
    r.turn();
    assert_eq!(r.front.home.explore.by(), Some(RatingSource::RtCritics));
}

#[test]
fn search_asks_as_it_is_typed_shows_both_halves_and_opens_a_result_s_screen() {
    use crate::home::{Focus, Tab};
    use crate::search::At;
    use tern_api::library::{SearchEntry, TmdbSearch};
    let mut r = Rig::new();
    r.stock();
    r.rest();
    // the quad-bar's Search, OK: its keyboard; "h", then "a"
    r.key(Key::Up);
    r.key(Key::Left);
    r.key(Key::Select);
    assert_eq!(
        (r.front.home.tab, r.front.home.focus),
        (Tab::Search, Focus::Search)
    );
    for k in [
        Key::Down,
        Key::Right,
        Key::Select,
        Key::Up,
        Key::Left,
        Key::Select,
    ] {
        r.key(k);
    }
    r.turn();
    r.turn();
    let searches = r
        .core
        .requests()
        .iter()
        .filter(|q| matches!(q, Request::Library(LibraryRequest::Search { .. })))
        .count();
    assert_eq!(searches, 2, "one search a key typed");
    let s = &r.front.home.search;
    assert_eq!(s.tmdb, Some(TmdbSearch::Done));
    let names: Vec<(bool, String)> = s
        .entries
        .iter()
        .map(|e| {
            (
                matches!(e, SearchEntry::Local(_)),
                crate::search::entry_title(e),
            )
        })
        .collect();
    assert!(
        names.contains(&(true, "Harbour Lights".to_string())),
        "{names:?}"
    );
    assert!(
        names.contains(&(false, "Glass Harbour".to_string())),
        "{names:?}"
    );
    // the library's first
    let first_remote = names.iter().position(|(l, _)| !l).unwrap_or(names.len());
    assert!(names[first_remote..].iter().all(|(l, _)| !l), "{names:?}");
    r.rest();
    // over to the results; OK on the library's show: its seasons, nothing played
    for _ in 0..6 {
        r.key(Key::Right);
    }
    assert_eq!(r.front.home.search.at, At::Result(0));
    let show = names
        .iter()
        .position(|n| n.1 == "Harbour Lights")
        .expect("the show");
    assert!(show < crate::search::COLUMNS, "on the first row");
    for _ in 0..show {
        r.key(Key::Right);
    }
    assert_eq!(r.front.home.search.at, At::Result(show));
    r.key(Key::Select);
    r.turn();
    assert!(r.front.home.show.is_some());
    assert!(r.front.home.playing.is_none());
    r.key(Key::Back);
    r.turn();
    assert!(r.front.home.show.is_none());
    assert_eq!(r.front.home.tab, Tab::Search);
    assert_eq!(r.front.home.search.text(), "ha");
    // Back: the tab before, the query cleared
    r.key(Key::Back);
    assert_eq!(r.front.home.tab, Tab::Movies);
    assert!(r.front.home.search.entries.is_empty());
    r.rest();
}

/// A made-up TMDB title of `kind` not in the library.
fn not_ours(kind: Kind, tmdb: u64) -> tern_api::library::ExploreItem {
    tern_api::library::ExploreItem {
        kind,
        tmdb_id: tmdb,
        title: format!("Explored {tmdb}"),
        year: Some(2026),
        overview: None,
        poster: None,
        backdrop: None,
        ratings: tern_api::library::Ratings::default(),
        rank: 1,
        in_library: None,
    }
}

/// The titles asked of Radarr or Sonarr so far.
fn titles_asked(r: &Rig) -> Vec<(Kind, u64)> {
    r.core
        .requests()
        .iter()
        .filter_map(|q| {
            if let Request::Library(LibraryRequest::RequestTitle { kind, tmdb_id, .. }) = q {
                Some((*kind, *tmdb_id))
            } else {
                None
            }
        })
        .collect()
}

/// The Request button of the title on screen.
fn request_button(r: &Rig) -> crate::requests::Button {
    let d = r.front.home.explore_detail.as_ref().expect("its screen");
    r.front.home.requests.button(d.item.kind, d.item.tmdb_id)
}

/// How often titles' states were asked of their instance.
fn states_asked(r: &Rig) -> usize {
    r.core
        .requests()
        .iter()
        .filter(|q| matches!(q, Request::Library(LibraryRequest::ArrTitleState { .. })))
        .count()
}

#[test]
fn the_request_button_shows_the_instances_state_and_follows_it() {
    use crate::requests::{DOWNLOAD_EVERY, REQUEST, REQUESTED, REQUESTING};
    use tern_api::library::TitleState;
    use tern_api::library::fake::REQUEST_THERE;
    let mut r = Rig::new();
    r.stock();
    let open = |r: &mut Rig, kind, tmdb| {
        r.front.home.explore_detail =
            Some(crate::explore::ExploreDetail::open(not_ours(kind, tmdb)));
    };
    // a film Radarr hasn't: asked as the screen shows, Request
    open(&mut r, Kind::Films, 910_001);
    r.turn();
    assert_eq!(states_asked(&r), 1);
    assert_eq!(request_button(&r).label, REQUEST);
    assert!(request_button(&r).active);
    assert!(request_button(&r).hint.contains("Radarr"));
    r.turn();
    assert_eq!(states_asked(&r), 1, "once, nothing downloading");
    // OK twice before the core answers asks once, the button inactive meanwhile
    r.key(Key::Select);
    assert_eq!(request_button(&r).label, REQUESTING);
    assert!(!request_button(&r).active);
    r.key(Key::Select);
    r.turn();
    assert_eq!(titles_asked(&r), vec![(Kind::Films, 910_001)]);
    // added: its state asked again, and the instance's answer shows
    let b = request_button(&r);
    assert_eq!((b.label.as_str(), b.active), (REQUESTED, false));
    r.turn();
    assert_eq!(states_asked(&r), 2, "again after the request");
    let b = request_button(&r);
    assert_eq!(
        (b.label.as_str(), b.active, b.hint.as_str()),
        (REQUESTED, false, "Radarr is looking for it")
    );
    r.key(Key::Select);
    r.turn();
    assert_eq!(titles_asked(&r).len(), 1, "never asked again");
    // Back and in again: asked again, the instance's word
    r.key(Key::Back);
    assert!(r.front.home.explore_detail.is_none());
    r.turn();
    open(&mut r, Kind::Films, 910_001);
    r.turn();
    assert_eq!(states_asked(&r), 3);
    assert_eq!(request_button(&r).label, REQUESTED);
    // one Radarr downloads: its progress, asked again every 5 seconds while it shows
    open(&mut r, Kind::Films, REQUEST_THERE);
    r.turn();
    let b = request_button(&r);
    assert_eq!(
        (b.label.as_str(), b.active, b.hint.as_str()),
        ("Downloading 42%", false, "About 25 min left")
    );
    assert_eq!(states_asked(&r), 4);
    assert!(r.front.wait(r.now()) <= DOWNLOAD_EVERY);
    r.display.advance(DOWNLOAD_EVERY);
    r.turn();
    assert_eq!(states_asked(&r), 5, "followed while downloading");
    // taken out of Radarr while downloading: the core's news, asked again, Request
    let news = r
        .core
        .library_mut()
        .arr_news(Kind::Films, REQUEST_THERE, TitleState::NotThere);
    r.events(news);
    r.turn();
    assert_eq!(states_asked(&r), 6, "asked again on the news");
    let b = request_button(&r);
    assert_eq!((b.label.as_str(), b.active), (REQUEST, true));
    // news of another title asks nothing
    let news = r
        .core
        .library_mut()
        .arr_news(Kind::Films, 910_009, TitleState::Wanted);
    r.events(news);
    r.turn();
    assert_eq!(states_asked(&r), 6);
    // a show, no Sonarr set up: how to, and OK asks again (once set up, it may answer)
    open(&mut r, Kind::Shows, 920_001);
    r.turn();
    let b = request_button(&r);
    assert_eq!(
        (b.label.as_str(), b.active, b.hint.as_str()),
        (
            REQUEST,
            true,
            "Set up Sonarr in Settings > Radarr and Sonarr"
        )
    );
    r.key(Key::Select);
    r.turn();
    assert_eq!(request_button(&r).label, REQUEST);
    assert_eq!(
        titles_asked(&r),
        vec![(Kind::Films, 910_001), (Kind::Shows, 920_001)]
    );
    // an answer for a title not waited for changes nothing
    assert!(!r.front.home.title_requested(
        Kind::Films,
        1,
        Ok(tern_api::library::RequestOutcome::Added)
    ));
}

#[test]
fn a_titles_state_is_asked_only_while_its_screen_shows() {
    use crate::requests::DOWNLOAD_EVERY;
    use tern_api::library::fake::REQUEST_THERE;
    let mut r = Rig::new();
    r.stock();
    r.front.home.explore_detail = Some(crate::explore::ExploreDetail::open(not_ours(
        Kind::Films,
        REQUEST_THERE,
    )));
    r.front.home.overlay = Some(crate::home::Overlay::Settings);
    r.turn();
    assert_eq!(states_asked(&r), 0, "covered by Settings");
    r.front.home.overlay = None;
    r.turn();
    assert_eq!(states_asked(&r), 1);
    // downloading, then Back: nothing more, however long
    r.key(Key::Back);
    for _ in 0..3 {
        r.display.advance(DOWNLOAD_EVERY);
        r.turn();
    }
    assert_eq!(states_asked(&r), 1);
}

#[test]
fn a_busy_core_asks_a_titles_state_again_shortly() {
    use crate::requests::BUSY_AGAIN;
    let mut r = Rig::new();
    r.stock();
    r.front.home.explore_detail = Some(crate::explore::ExploreDetail::open(not_ours(
        Kind::Films,
        910_013,
    )));
    r.front.tick(r.now(), &mut *r.plane);
    let asked = r.front.take_requests();
    let Some(Request::Library(q @ LibraryRequest::ArrTitleState { .. })) = asked
        .iter()
        .find(|q| matches!(q, Request::Library(LibraryRequest::ArrTitleState { .. })))
        .cloned()
    else {
        panic!("asked: {asked:?}");
    };
    r.events(vec![CoreEvent::Library(
        tern_api::library::LibraryEvent::Refused {
            request: q,
            refusal: tern_api::library::LibraryError::Busy,
        },
    )]);
    // not known yet: Request, taking no OK, as before any answer
    let b = request_button(&r);
    assert_eq!((b.label.as_str(), b.active), ("Request", false));
    r.turn();
    assert_eq!(states_asked(&r), 0, "not at once");
    r.display.advance(BUSY_AGAIN);
    r.turn();
    assert_eq!(states_asked(&r), 1);
    assert!(request_button(&r).active, "waited for long enough");
}

#[test]
fn a_request_the_core_refused_says_try_again_and_can_be_asked_again() {
    let mut r = Rig::new();
    r.stock();
    r.front.home.explore_detail = Some(crate::explore::ExploreDetail::open(not_ours(
        Kind::Films,
        910_002,
    )));
    // its state not had: Request once it has been waited for
    r.turn();
    r.display.advance(crate::requests::ANSWER_WAIT);
    r.turn();
    r.front.take_requests();
    r.key(Key::Select);
    let asked = r.front.take_requests();
    let Some(Request::Library(q @ LibraryRequest::RequestTitle { .. })) = asked
        .iter()
        .find(|q| matches!(q, Request::Library(LibraryRequest::RequestTitle { .. })))
        .cloned()
    else {
        panic!("asked: {asked:?}");
    };
    r.events(vec![CoreEvent::Library(
        tern_api::library::LibraryEvent::Refused {
            request: q,
            refusal: tern_api::library::LibraryError::Backlog,
        },
    )]);
    let b = request_button(&r);
    assert_eq!(
        (b.label.as_str(), b.active, b.hint.as_str()),
        ("Request", true, "Try again in a moment")
    );
}

/// How often an instance's choices were asked.
fn choices_asked(r: &Rig) -> usize {
    r.core
        .requests()
        .iter()
        .filter(|q| matches!(q, Request::Library(LibraryRequest::ArrChoices { .. })))
        .count()
}

/// Settings open on Radarr and Sonarr's rows, the focus on `key`'s.
fn on_arr_row(r: &mut Rig, key: &str) {
    for k in [Key::Up, Key::Right, Key::Right, Key::Right, Key::Select] {
        r.key(k);
    }
    r.key(Key::Down);
    r.key(Key::Down);
    assert!(r.front.home.settings.on_requests());
    r.key(Key::Right);
    let live = r.front.home.frost_now();
    let row = crate::settings::RowId::Setting(key.to_string());
    let rows = r.front.home.settings.rows(live);
    r.front.home.settings.row = rows.iter().position(|x| x.id == row).expect("its row");
    r.turn();
}

#[test]
fn a_profile_is_picked_from_the_instances_list_fetched_when_it_opens() {
    use crate::settings::ItemKind;
    use tern_api::settings::{SettingsRequest, Value};
    let mut r = Rig::new();
    r.stock();
    on_arr_row(&mut r, "radarr.quality_profile");
    r.rest();
    assert_eq!(choices_asked(&r), 0, "nothing before the row opens");
    r.key(Key::Select);
    let list = r.front.home.settings.popup_list().expect("the list");
    assert_eq!(list.title, "Radarr quality profile");
    assert_eq!(list.items.len(), 1);
    assert_eq!(
        (list.items[0].label.as_str(), list.items[0].kind),
        ("Loading\u{2026}", ItemKind::Note)
    );
    r.turn();
    assert_eq!(choices_asked(&r), 1);
    let list = r.front.home.settings.popup_list().expect("the list");
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(
        labels,
        vec!["The instance's default", "Any", "HD-1080p", "Ultra-HD"]
    );
    assert_eq!(list.focus, 0, "on the value set: empty, the default");
    assert!(list.items[0].on);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Select);
    assert!(r.front.home.settings.popup_list().is_none());
    r.turn();
    assert!(r.core.requests().iter().any(|q| matches!(
        q,
        Request::Settings(SettingsRequest::Set { key, value, .. })
            if key.as_str() == "radarr.quality_profile"
                && *value == Value::Text("HD-1080p".into())
    )));
    // opened again: fetched again, the focus on the profile set
    r.key(Key::Select);
    r.turn();
    assert_eq!(choices_asked(&r), 2);
    let list = r.front.home.settings.popup_list().expect("the list");
    assert_eq!(list.focus, 2);
    // closed: nothing more asked, a late answer dropped
    r.key(Key::Back);
    r.rest();
    assert_eq!(choices_asked(&r), 2);
    assert!(r.front.home.settings.pick.is_none());
}

#[test]
fn an_instance_that_cant_answer_says_why_and_offers_typing() {
    use crate::settings::ItemKind;
    let mut r = Rig::new();
    r.stock();
    on_arr_row(&mut r, "sonarr.root_folder");
    r.key(Key::Select);
    r.turn();
    let list = r.front.home.settings.popup_list().expect("the list");
    assert_eq!(
        list.items
            .iter()
            .map(|i| (i.label.as_str(), i.kind))
            .collect::<Vec<_>>(),
        vec![
            ("Set Sonarr's URL and API key first", ItemKind::Warn),
            ("Type it instead", ItemKind::Choice),
        ]
    );
    assert_eq!(list.focus, 1);
    r.key(Key::Up);
    assert_eq!(
        r.front.home.settings.popup_list().map(|l| l.focus),
        Some(1),
        "the reason takes no focus"
    );
    r.key(Key::Select);
    assert!(r.front.home.settings.popup_list().is_none());
    assert!(r.front.home.settings.typing().is_some(), "the keyboard");
}

/// How often the instances' states were asked.
fn statuses_asked(r: &Rig) -> usize {
    r.core
        .requests()
        .iter()
        .filter(|q| matches!(q, Request::Library(LibraryRequest::ArrStatus { .. })))
        .count()
}

#[test]
fn requests_status_is_asked_on_open_every_ten_seconds_after_a_change_and_stops_on_close() {
    use crate::requests::{Arr, POLL, SETTLE};
    use tern_api::settings::{SettingKey, SettingsId, SettingsRequest, Value};
    let mut r = Rig::new();
    r.stock();
    assert_eq!(statuses_asked(&r), 0);
    // the gear, Settings, down the column to Requests (after Media sources)
    for k in [Key::Up, Key::Right, Key::Right, Key::Right, Key::Select] {
        r.key(k);
    }
    r.turn();
    assert_eq!(statuses_asked(&r), 0, "not on Player");
    r.key(Key::Down);
    r.key(Key::Down);
    assert!(r.front.home.settings.on_requests());
    r.turn();
    assert_eq!(statuses_asked(&r), 1, "asked as it shows");
    r.turn();
    let arr = &r.front.home.settings.arr;
    assert_eq!(
        arr.state(Arr::Radarr),
        Some(&tern_api::library::ArrState::Connected {
            version: tern_api::library::fake::RADARR_VERSION.into()
        })
    );
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    let status = |a| {
        rows.iter()
            .find(|x| x.id == crate::settings::RowId::ArrState(a))
            .map(|x| x.value.clone())
    };
    assert_eq!(
        status(Arr::Radarr).as_deref(),
        Some("Connected (Radarr 5.0.0.1)")
    );
    assert_eq!(status(Arr::Sonarr).as_deref(), Some("Off"));
    // every ten seconds while it shows; the loop wakes for it
    r.rest();
    assert!(r.front.wait(r.now()) <= POLL);
    r.display.advance(POLL);
    r.turn();
    assert_eq!(statuses_asked(&r), 2);
    // a URL changed (here, elsewhere): asked a second later
    r.core.send(Request::Settings(SettingsRequest::Set {
        id: SettingsId(77),
        key: SettingKey::new("sonarr.url"),
        value: Value::Text("http://192.0.2.10:8989".to_string()),
    }));
    for e in r.core.take_ready() {
        r.next(Next::Event(e));
    }
    r.turn();
    assert_eq!(statuses_asked(&r), 2);
    r.display.advance(SETTLE);
    r.turn();
    assert_eq!(statuses_asked(&r), 3, "a second after the change");
    // closed: never again, however long
    r.key(Key::Back);
    assert_eq!(r.front.home.overlay, None);
    for _ in 0..4 {
        r.display.advance(POLL);
        r.turn();
    }
    assert_eq!(statuses_asked(&r), 3);
    assert!(!r.front.home.settings.arr.polling());
}

/// The hook requests carried to the fake core: previews, installs, removals.
fn hooks_asked(r: &Rig) -> (usize, usize, usize) {
    let n = |f: fn(&LibraryRequest) -> bool| {
        r.core
            .requests()
            .iter()
            .filter(|q| matches!(q, Request::Library(l) if f(l)))
            .count()
    };
    (
        n(|l| matches!(l, LibraryRequest::ArrHookPreview { .. })),
        n(|l| matches!(l, LibraryRequest::ArrHookInstall { .. })),
        n(|l| matches!(l, LibraryRequest::ArrHookRemove { .. })),
    )
}

#[test]
fn terns_entry_is_added_and_removed_only_at_the_users_word() {
    use crate::requests::{Arr, HookButton, Stage};
    use crate::settings::RowId;
    let mut r = Rig::new();
    r.stock();
    for k in [Key::Up, Key::Right, Key::Right, Key::Right, Key::Select] {
        r.key(k);
    }
    r.key(Key::Down);
    r.key(Key::Down);
    assert!(r.front.home.settings.on_requests());
    r.turn();
    r.turn();
    let row = |r: &Rig| {
        let live = r.front.home.frost_now();
        r.front
            .home
            .settings
            .rows(live)
            .into_iter()
            .find(|x| x.id == RowId::Hook(Arr::Radarr))
    };
    // connected, not set up: the row shows, Sonarr's (off) doesn't; nothing asked of it
    assert_eq!(
        row(&r).map(|x| x.value).as_deref(),
        Some("Not set up"),
        "Radarr's entry's row"
    );
    let live = r.front.home.frost_now();
    assert!(
        !r.front
            .home
            .settings
            .rows(live)
            .iter()
            .any(|x| x.id == RowId::Hook(Arr::Sonarr))
    );
    assert_eq!(
        hooks_asked(&r),
        (0, 0, 0),
        "no dialog, nothing asked by itself"
    );
    // into the rows, down to the entry's row
    r.key(Key::Right);
    while r
        .front
        .home
        .settings
        .rows(live)
        .get(r.front.home.settings.row)
        .map(|x| &x.id)
        != Some(&RowId::Hook(Arr::Radarr))
    {
        r.key(Key::Down);
    }
    // OK: the preview only, then the confirmation, Cancel focused
    r.key(Key::Select);
    r.turn();
    assert_eq!(hooks_asked(&r), (1, 0, 0));
    let d = r.front.home.settings.hook.clone().expect("the dialog");
    assert!(matches!(d.stage, Stage::Confirm(_)), "{:?}", d.stage);
    assert_eq!(d.buttons(), vec![HookButton::Cancel, HookButton::Add]);
    assert_eq!(d.focus, 0);
    assert_eq!(d.title(), "Add Tern's entry to Radarr?");
    let lines: Vec<String> = d.lines().into_iter().map(|l| l.text).collect();
    assert!(lines.contains(&"Tern changes nothing else in Radarr.".to_string()));
    assert!(lines.contains(&tern_api::library::fake::hook_preview(false).url));
    // OK on Cancel: closed, nothing written
    r.key(Key::Select);
    r.turn();
    assert!(r.front.home.settings.hook.is_none());
    assert_eq!(hooks_asked(&r), (1, 0, 0));
    // again, Back: closed, nothing written
    r.key(Key::Select);
    r.turn();
    r.key(Key::Back);
    r.turn();
    assert!(r.front.home.settings.hook.is_none());
    assert_eq!(hooks_asked(&r), (2, 0, 0));
    assert!(
        r.front.home.settings.on_requests(),
        "Back closed the dialog only"
    );
    // again, Add: installed, Done, and the row follows
    r.key(Key::Select);
    r.turn();
    r.key(Key::Down);
    r.key(Key::Select);
    r.turn();
    assert_eq!(hooks_asked(&r), (3, 1, 0));
    let d = r.front.home.settings.hook.clone().expect("the dialog");
    assert_eq!(
        d.stage,
        Stage::Done(tern_api::library::HookAction::Install, false)
    );
    r.turn();
    r.turn();
    assert_eq!(row(&r).map(|x| x.value).as_deref(), Some("On"));
    r.key(Key::Select);
    assert!(r.front.home.settings.hook.is_none(), "Close");
    // On: OK asks to remove, Cancel focused, nothing asked before Remove
    r.key(Key::Select);
    r.turn();
    let d = r.front.home.settings.hook.clone().expect("the dialog");
    assert_eq!(d.title(), "Remove Tern's entry from Radarr?");
    assert_eq!(d.buttons(), vec![HookButton::Cancel, HookButton::Remove]);
    assert_eq!(hooks_asked(&r), (3, 1, 0));
    r.key(Key::Right);
    r.key(Key::Select);
    r.turn();
    r.turn();
    r.turn();
    assert_eq!(hooks_asked(&r), (3, 1, 1));
    assert_eq!(
        r.front.home.settings.hook.as_ref().map(|d| d.stage.clone()),
        Some(Stage::Done(tern_api::library::HookAction::Remove, false))
    );
    assert_eq!(row(&r).map(|x| x.value).as_deref(), Some("Not set up"));
    // the section left: the dialog with it
    r.key(Key::Back);
    assert!(r.front.home.settings.hook.is_none());
}

#[test]
fn a_collection_and_a_film_s_versions_through_the_core() {
    use crate::home::{Focus, HeroButton};
    use tern_api::library::fake::loft_item;
    let mut r = Rig::new();
    r.core.library_mut().add_versions_and_collections();
    r.stock();
    r.rest();
    // the collection's card: its view, its films asked and answered by the core
    let (row, col) = r.front.home.content[0]
        .rows
        .iter()
        .enumerate()
        .find_map(|(n, row)| {
            row.items
                .iter()
                .position(|i| i.id == loft_item())
                .map(|c| (n, c))
        })
        .expect("the collection's card");
    r.front.home.focus = Focus::Row { row, col };
    r.key(Key::Select);
    r.turn();
    r.turn();
    let films = r.front.home.collection.as_ref().map(|v| v.films().len());
    assert_eq!(films, Some(2));
    r.rest();
    // its second film's hero, then back to the view, then to Movies
    for k in [Key::Down, Key::Right, Key::Select] {
        r.key(k);
    }
    r.turn();
    assert!(r.front.home.detail.is_some());
    r.rest();
    r.key(Key::Back);
    r.rest();
    assert!(r.front.home.detail.is_none() && r.front.home.collection.is_some());
    r.key(Key::Back);
    r.rest();
    assert!(r.front.home.collection.is_none());
    // a film of two versions from the hero's Details: its Play unfolds them; the first
    // chosen is the one the core plays
    let bay = r.front.home.content[0]
        .rows
        .iter()
        .flat_map(|row| &row.items)
        .find(|i| i.versions().len() == 2)
        .cloned()
        .expect("the film of two versions");
    let plain = bay.versions()[0].item;
    assert_ne!(plain, bay.id, "the Extended, in progress, stands for it");
    r.front.home.content[0].hero = Some(bay.id);
    r.front.home.focus = Focus::Hero(HeroButton::Details);
    r.key(Key::Select);
    r.rest();
    r.key(Key::Left);
    r.key(Key::Select);
    assert!(r.front.home.versions.is_some());
    r.rest();
    r.key(Key::Up);
    r.key(Key::Select);
    r.turn();
    assert!(r.asked_to_play(plain));
    assert!(!r.asked_to_play(bay.id));
}

#[test]
fn pictures_with_their_thread_are_looked_for_shortly_and_drawn_once_back() {
    let mut r = Rig::new();
    // as the program has it: pictures prepared on their own thread
    r.front.pictures = crate::pictures::Pictures::threaded();
    // up to 20 s of the machine's time for the thread; the display's clock is the test's
    let mut waited = false;
    for _ in 0..10_000 {
        r.frame();
        if r.front.pictures.preparing() {
            // nothing wakes the loop for the thread: it looks again within milliseconds
            let wait = r.front.wait(r.now());
            assert!(wait <= Duration::from_millis(16), "{wait:?}");
            waited = true;
            std::thread::sleep(Duration::from_millis(2));
        } else if !r.front.busy() {
            break;
        }
    }
    assert!(waited, "no picture went to the thread");
    assert!(!r.front.pictures.preparing());
    let log = r.log.borrow();
    assert!(!log.uploads.is_empty());
    assert!(log.frames.len() * 2 >= log.uploads.len());
    let scene = log.scene.as_ref().expect("a frame");
    let posters = scene
        .layers
        .iter()
        .flat_map(|l| &l.shapes)
        .filter(|s| s.pic.is_some_and(|p| p.tex != 0))
        .count();
    assert!(posters >= 2, "{posters}");
}

mod ahead;
mod backup;
mod pacing;
mod series;
mod sleep;
mod upnext;
mod wireguard;
mod wizard;

#[test]
fn the_painter_is_told_once_when_a_move_is_over_with_the_scene_it_drew_last() {
    let mut r = Rig::new();
    r.rest();
    let frames = r.frames();
    assert!(frames > 0);
    // once, after the last frame, with that frame's scene
    assert_eq!(r.log.borrow().rests, [(frames, true)]);
    // not again while nothing is drawn
    for _ in 0..20 {
        r.turn();
        r.display.advance(Duration::from_millis(16));
    }
    assert_eq!(r.log.borrow().rests.len(), 1);
    assert!(r.front.wait(r.now()) >= Duration::from_millis(100));
    // a move: never between its frames, and not as it ends either but a moment after;
    // the front is not busy meanwhile, and waits no longer than until then
    r.key(Key::Right);
    let (mut turns, mut idle) = (0, 0);
    let mut drawn_at = r.now();
    while r.front.busy() || r.front.owes_rest() {
        let (told, drawn) = (r.log.borrow().rests.len(), r.frames());
        if !r.front.busy() {
            idle += 1;
            let left = (drawn_at + REST_AFTER).saturating_sub(r.now());
            assert!(r.front.wait(r.now()) <= left.max(Duration::from_millis(1)));
        }
        r.turn();
        if r.frames() > drawn {
            drawn_at = r.now();
        }
        if r.log.borrow().rests.len() > told {
            assert_eq!(r.frames(), drawn, "told in a turn that drew");
            assert!(r.now() >= drawn_at + REST_AFTER, "told as the move ended");
        }
        r.display.advance(Duration::from_millis(4));
        turns += 1;
        assert!(turns < 2000, "the move never ended");
    }
    assert!(
        idle > 20,
        "it waited for the link {idle} turns of the moment"
    );
    let after = r.frames();
    assert!(
        after > frames + 5,
        "the move drew {} frames",
        after - frames
    );
    assert_eq!(r.log.borrow().rests, [(frames, true), (after, true)]);
    // keys in quick succession, each as the move before it ends: no rest between them
    for key in [Key::Left, Key::Right, Key::Left] {
        r.key(key);
        for _ in 0..200 {
            r.frame();
            if !r.front.busy() {
                break;
            }
        }
        assert!(
            r.front.owes_rest(),
            "the move is over, the rest not told yet"
        );
        assert_eq!(r.log.borrow().rests.len(), 2);
    }
    r.rest();
    let last = r.frames();
    assert_eq!(
        r.log.borrow().rests,
        [(frames, true), (after, true), (last, true)]
    );
}

/// Turns of the loop with a frame wanted and no set to draw it into, past the moment after
/// the last frame: each waits as an idle loop does, never a millisecond.
fn waits_without_a_set(r: &mut Rig) {
    assert_eq!(r.front.set(), None);
    r.display.advance(Duration::from_millis(300));
    for _ in 0..20 {
        r.turn();
        assert!(!r.front.busy());
        assert!(!r.front.owes_rest(), "a frame is wanted");
        let wait = r.front.wait(r.now());
        assert!(wait > FRAME_WAIT, "{wait:?}");
        r.display.advance(wait);
    }
}

#[test]
fn a_display_closed_in_a_move_leaves_the_loop_waiting_for_it_not_turning() {
    let mut r = Rig::new();
    r.rest();
    r.key(Key::Right);
    r.frame();
    assert!(r.front.busy(), "the move is on");
    r.display.close();
    r.turn();
    waits_without_a_set(&mut r);
    // back: the move is drawn on
    let n = r.frames();
    r.display.open();
    r.next(Next::Plane(PlaneEvent::Ready));
    r.rest();
    assert!(r.frames() > n);
}

#[test]
fn a_refused_submit_in_a_move_leaves_the_loop_waiting_not_turning() {
    let mut r = Rig::new();
    r.rest();
    let n = r.frames();
    r.key(Key::Right);
    // the frame is drawn before the plane's revoke is read: its submit is refused
    r.display.close();
    let now = r.now();
    r.front.tick(now, &mut *r.plane);
    assert_eq!(r.frames(), n + 1, "drawn");
    waits_without_a_set(&mut r);
}

#[test]
fn a_file_playing_with_the_plane_off_costs_no_turns() {
    let mut r = Rig::new();
    r.stock();
    r.rest();
    let idle = r.front.wait(r.now());
    assert!(!r.front.busy() && idle >= Duration::from_millis(100));
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Play);
    r.turn();
    let e = r.core.started();
    r.events(e);
    r.display
        .advance(crate::player::OVERLAY_FOR + Duration::from_secs(1));
    for _ in 0..40 {
        r.frame();
    }
    assert!(r.front.hidden(), "nothing over the video");
    // the overlay's last frame was no rest to tell the painter of, and nothing waits for
    // one: the loop is as idle as it was before the file
    let told = r.log.borrow().rests.len();
    for _ in 0..20 {
        assert!(!r.front.busy());
        assert!(r.front.wait(r.now()) >= Duration::from_millis(100));
        r.turn();
        r.display.advance(Duration::from_millis(250));
    }
    assert_eq!(r.log.borrow().rests.len(), told);
}

#[test]
fn a_file_started_before_the_programs_are_made_costs_no_turns_and_they_are_made_after() {
    let mut r = Rig::new();
    // more than the turns before the file could make
    r.log.borrow_mut().to_warm = 1000;
    r.stock();
    // a file at once: none is made before it, some while its overlay is up at rest
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Play);
    r.turn();
    assert_eq!(r.log.borrow().warmed_after, [], "before the file");
    let e = r.core.started();
    r.events(e);
    // the first frame is the overlay's, over the video
    r.frame();
    assert_eq!(r.log.borrow().frames.last().map(|f| f.2), Some(true));
    r.display
        .advance(crate::player::OVERLAY_FOR + Duration::from_secs(1));
    for _ in 0..40 {
        r.frame();
    }
    assert!(r.front.hidden(), "nothing over the video");
    let made = r.log.borrow().warmed_after.len();
    assert!(
        made < 1000,
        "all were made before the file: nothing to hold"
    );
    // while it plays with the plane off: none is made, and the loop does not turn for them
    for _ in 0..20 {
        assert!(!r.front.busy());
        assert!(r.front.wait(r.now()) >= Duration::from_millis(100));
        r.turn();
        r.display.advance(Duration::from_millis(250));
    }
    assert_eq!(r.log.borrow().warmed_after.len(), made);
    // the file stopped, Home back and at rest: the rest of them
    r.key(Key::Back);
    r.turn();
    r.frame();
    assert!(r.front.home.playing.is_none(), "the core ended the session");
    r.log.borrow_mut().to_warm = 3;
    r.rest();
    assert_eq!(r.log.borrow().warmed_after.len(), made + 3);
    assert_eq!(r.log.borrow().to_warm, 0);
    assert!(!r.front.busy());
    assert!(r.front.wait(r.now()) >= Duration::from_millis(100));
}

#[test]
fn what_the_painter_says_goes_to_the_journal_as_home_s_own_lines() {
    let mut r = Rig::new();
    r.front.take_lines();
    r.log
        .borrow_mut()
        .says
        .push("frame 1 made 8 programs itself".to_string());
    assert_eq!(
        r.front.take_lines(),
        ["home-ui: frame 1 made 8 programs itself"]
    );
    assert!(r.front.take_lines().is_empty(), "said once");
}

#[test]
fn the_painter_s_other_programs_are_made_after_the_first_frame_while_nothing_moves() {
    let mut r = Rig::new();
    r.log.borrow_mut().to_warm = 5;
    // up to the first frame: none is asked for, the first picture is not kept waiting
    let mut turns = 0;
    while r.frames() == 0 {
        r.turn();
        r.display.advance(Duration::from_millis(1));
        turns += 1;
        assert!(turns < 500, "no first frame");
    }
    assert_eq!(
        r.log.borrow().warmed_after,
        [],
        "before or with the first frame"
    );
    // then one a turn, only in turns that draw nothing. The loop turns again at once only
    // before a turn that makes one: while frames are drawn or one is on its way it waits
    // as it always did (the first pictures going up are no time to spin)
    let mut drew_and_warmed = false;
    let (mut turns, mut waited) = (0, 0);
    while r.log.borrow().to_warm > 0 {
        let (frames, calls) = (r.frames(), r.log.borrow().warmed_after.len());
        assert!(r.front.busy());
        let at_once = r.front.wait(r.now()) == Duration::ZERO;
        r.turn();
        let warmed = r.log.borrow().warmed_after.len() - calls;
        assert!(warmed <= 1, "one program a turn");
        assert_eq!(at_once, warmed == 1, "no wait before a turn that made none");
        waited += usize::from(!at_once);
        drew_and_warmed |= warmed == 1 && r.frames() > frames;
        r.display.advance(Duration::from_millis(4));
        turns += 1;
        assert!(turns < 500, "the programs were never made");
    }
    assert!(
        waited > 0,
        "the loop never waited between the first frame and the first rest"
    );
    assert!(!drew_and_warmed, "a program was made in a turn that drew");
    assert_eq!(r.log.borrow().warmed_after.len(), 5);
    // none left: the painter is not asked again, moving or at rest
    r.rest();
    r.key(Key::Right);
    r.rest();
    assert_eq!(r.log.borrow().warmed_after.len(), 5);
    assert!(r.front.wait(r.now()) >= Duration::from_millis(100));
}

/// Onto Settings' entry in the bar, at rest.
fn to_the_entry(r: &mut Rig) {
    r.key(Key::Up);
    for _ in 0..6 {
        if r.front.home.focus == crate::home::Focus::Bar(crate::home::Item::Settings) {
            break;
        }
        r.key(Key::Right);
    }
    r.rest();
    assert_eq!(
        r.front.home.focus,
        crate::home::Focus::Bar(crate::home::Item::Settings)
    );
}

#[test]
fn a_turn_is_made_ready_only_once_the_move_has_been_over_for_a_moment() {
    let mut r = Rig::new();
    r.stock();
    r.rest();
    r.log.borrow_mut().ahead_parts = 3;
    // onto the entry, turn by turn: nothing made ready between the move's frames nor as it
    // ends, and the loop not busy for it meanwhile
    r.key(Key::Up);
    for _ in 0..6 {
        if r.front.home.focus == crate::home::Focus::Bar(crate::home::Item::Settings) {
            break;
        }
        r.key(Key::Right);
    }
    let mut drawn_at = r.now();
    let mut turns = 0;
    while r.log.borrow().aheads.len() < 3 {
        let (made, drawn) = (r.log.borrow().aheads.len(), r.frames());
        if !r.front.busy() {
            let left = (drawn_at + REST_AFTER).saturating_sub(r.now());
            assert!(r.front.wait(r.now()) <= left.max(Duration::from_millis(1)));
        }
        r.turn();
        if r.frames() > drawn {
            drawn_at = r.now();
        }
        if r.log.borrow().aheads.len() > made {
            assert_eq!(r.frames(), drawn, "made ready in a turn that drew");
            assert!(
                r.now() >= drawn_at + REST_AFTER,
                "made ready as the move ended"
            );
        }
        r.display.advance(Duration::from_millis(4));
        turns += 1;
        assert!(turns < 2000, "never made ready");
    }
    assert_eq!(r.log.borrow().aheads, vec![(r.frames(), true); 3]);
}

/// The frame without what it says of a turn or whether its glass is blurred, and without its
/// pictures' texture names (the order they went up in, which is not the same once turns of
/// the loop go to a turn made ready).
fn unnamed(mut scene: Scene) -> Scene {
    scene.turn = None;
    scene.blur = true;
    let shapes = scene
        .background
        .iter_mut()
        .chain(scene.layers.iter_mut().flat_map(|l| l.shapes.iter_mut()));
    for s in shapes {
        if let Some(p) = s.pic.as_mut() {
            p.tex = 0;
        }
    }
    scene
}

/// A rig with the glass's blur off: every frame of it is drawn whole.
fn blur_off() -> Rig {
    let mut settings = FakeCore::new().settings();
    for s in &mut settings.settings {
        if s.key.as_str() == crate::frost::BLUR_KEY {
            s.value = Value::Switch(false);
        }
    }
    Rig::with(settings)
}

#[test]
fn with_the_blur_off_no_turn_is_said_and_the_painter_is_asked_for_none() {
    let mut r = blur_off();
    r.log.borrow_mut().ahead_parts = 3;
    r.stock();
    r.rest();
    to_the_entry(&mut r);
    r.key(Key::Select);
    r.rest();
    r.key(Key::Back);
    r.rest();
    let log = r.log.borrow();
    assert!(log.turns.iter().all(Option::is_none));
    assert!(log.aheads.is_empty());
}

#[test]
fn settings_turn_is_prepared_at_rest_its_frames_are_marked_and_it_rests_on_a_frame_drawn_whole() {
    // with the blur off first, where no turn is said: how many frames Settings takes to come
    // in and to go
    let mut whole = blur_off();
    whole.stock();
    whole.rest();
    to_the_entry(&mut whole);
    let before = whole.frames();
    whole.key(Key::Select);
    whole.rest();
    let opening = whole.frames() - before;
    let open = whole.log.borrow().scene.clone().expect("a frame");
    whole.key(Key::Back);
    whole.rest();
    let closing = whole.frames() - before - opening;
    let closed = whole.log.borrow().scene.clone().expect("a frame");

    let mut r = Rig::new();
    r.stock();
    r.rest();
    assert!(r.log.borrow().aheads.is_empty(), "no turn can begin here");
    // on the entry: the painter makes ready, three things, a turn of the loop each, the
    // frame that shows being the one it is told
    r.log.borrow_mut().ahead_parts = 3;
    to_the_entry(&mut r);
    let before = r.frames();
    {
        let log = r.log.borrow();
        assert_eq!(log.aheads, vec![(before, true); 3]);
        assert_eq!(
            log.turns.last(),
            Some(&Some(None)),
            "a turn may begin: not yet"
        );
        // told of the rest all the same, after that
        assert_eq!(log.rests.last(), Some(&(before, true)));
    }
    // coming in: every frame of the motion says how far it is, the last at 1; then one
    // frame more, drawn whole, which stays
    r.key(Key::Select);
    r.rest();
    {
        let log = r.log.borrow();
        let turns = &log.turns[before..];
        assert_eq!(turns.len(), opening + 1);
        let (last, moving) = turns.split_last().expect("frames");
        let far: Vec<f32> = moving
            .iter()
            .map(|t| t.flatten().expect("a turn"))
            .collect();
        assert!(far.windows(2).all(|w| w[0] < w[1]), "{far:?}");
        assert_eq!(far.last(), Some(&1.0));
        assert_eq!(last, &Some(None), "at rest: no turn said");
        let rest = log.scene.clone().expect("a frame");
        assert!(rest.turn.is_some());
        assert_eq!(
            unnamed(rest),
            unnamed(open),
            "Settings at rest: the frame drawn whole"
        );
        // made ready again for the way back, on that frame
        assert_eq!(log.aheads.last(), Some(&(log.frames.len(), true)));
    }
    // going: the same, and Home's own frame is the last (it says no turn at 0)
    let before = r.frames();
    r.key(Key::Back);
    r.rest();
    let log = r.log.borrow();
    let turns = &log.turns[before..];
    assert_eq!(turns.len(), closing);
    let (last, moving) = turns.split_last().expect("frames");
    let far: Vec<f32> = moving
        .iter()
        .map(|t| t.flatten().expect("a turn"))
        .collect();
    assert!(far.windows(2).all(|w| w[0] > w[1]), "{far:?}");
    assert_eq!(last, &Some(None));
    let rest = log.scene.clone().expect("a frame");
    assert!(rest.turn.is_some());
    assert_eq!(
        unnamed(rest),
        unnamed(closed),
        "Home at rest: the frame drawn whole"
    );
}

#[test]
fn nothing_of_a_turn_is_made_ready_while_a_file_plays() {
    let mut r = Rig::new();
    // more than there will ever be time for: always one more thing to make ready
    r.log.borrow_mut().ahead_parts = usize::MAX;
    r.stock();
    r.rest();
    to_the_entry(&mut r);
    assert!(!r.log.borrow().aheads.is_empty(), "on the entry");
    // back along the bar to the films, down to their hero, and its film played
    use crate::home::{Focus, HeroButton, Tab};
    for _ in 0..6 {
        if r.front.home.tab == Tab::Movies {
            break;
        }
        r.key(Key::Left);
    }
    r.key(Key::Down);
    r.rest();
    assert_eq!(r.front.home.focus, Focus::Hero(HeroButton::Play));
    r.key(Key::Select);
    r.turn();
    let e = r.core.started();
    r.events(e);
    assert!(r.front.home.playing.is_some());
    let made = r.log.borrow().aheads.len();
    // the overlay over the video, moving and at rest; then nothing over it
    for _ in 0..60 {
        r.frame();
    }
    r.display
        .advance(crate::player::OVERLAY_FOR + Duration::from_secs(1));
    for _ in 0..40 {
        r.frame();
    }
    assert!(r.front.hidden(), "nothing over the video");
    r.key(Key::Select);
    r.rest();
    assert!(!r.front.hidden(), "the overlay again");
    assert_eq!(r.log.borrow().aheads.len(), made);
    assert!(r.log.borrow().turns.last().is_some_and(Option::is_none));
}

#[test]
fn a_key_during_the_turn_turns_it_back_from_where_it_is() {
    let mut r = Rig::new();
    r.stock();
    r.rest();
    to_the_entry(&mut r);
    r.key(Key::Select);
    for _ in 0..6 {
        r.frame();
    }
    let at = r.log.borrow().turns.last().copied().flatten().flatten();
    let at = at.expect("in the turn");
    assert!(at > 0.2 && at < 0.9, "{at}");
    let before = r.frames();
    r.key(Key::Back);
    r.rest();
    let log = r.log.borrow();
    let far: Vec<Option<f32>> = log.turns[before..].iter().map(|t| t.flatten()).collect();
    let (last, moving) = far.split_last().expect("frames");
    // every frame of the way back is a turn's, from where it was (it runs on a little
    // before it turns); Home's own frame last
    assert!(moving.iter().all(Option::is_some), "{far:?}");
    assert!(moving[0].is_some_and(|s| (s - at).abs() < 0.2), "{far:?}");
    assert!(
        moving.last().is_some_and(|s| s.is_some_and(|s| s < 0.1)),
        "{far:?}"
    );
    assert_eq!(*last, None);
    assert_eq!(r.front.home.overlay, None);
}
