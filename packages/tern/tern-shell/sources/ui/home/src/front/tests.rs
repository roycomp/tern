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

use super::*;
use crate::paint::Rendered;
use crate::scene::Scene;

#[derive(Default)]
struct Log {
    imports: usize,
    drops: usize,
    frames: Vec<(BufferId, Transfer, bool)>,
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
        self.0
            .borrow_mut()
            .frames
            .push((buffer, scene.transfer, clear));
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
        let display = FakeDisplay::new(output(HZ60, Transfer::Sdr));
        let plane: Box<dyn Plane> = Box::new(display.plane());
        let log = Rc::new(RefCell::new(Log::default()));
        let start = Start {
            roots: FakeCore::roots(),
            settings: FakeCore::new().settings(),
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
    // the pill over the video: drawn over clear, then the plane taken off when it goes
    r.frame();
    assert_eq!(r.log.borrow().frames.last().map(|f| f.2), Some(true));
    r.display
        .advance(crate::home::PILL_FOR + Duration::from_secs(1));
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
fn power_is_said_not_done_and_the_smoothness_line_comes_every_ten_seconds() {
    let mut r = Rig::new();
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
    let lines = r.front.take_lines();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("home-ui: power: Reboot"))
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
