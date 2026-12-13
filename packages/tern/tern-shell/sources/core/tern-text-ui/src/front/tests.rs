// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The front end over the real link: the fake core (`tern_api::fake::FakeCore`) answering on
//! a thread of its own as the core's loop would, a plane in memory, the test's clock.

use super::*;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tern_api::CoreEvent;
use tern_api::browse::EntryKind;
use tern_api::fake::FakeCore;
use tern_api::input::{InputEvent, Key, KeyEvent, KeyState};
use tern_api::plane::{PlaneInfo, Presented, Transfer as PlaneTransfer};
use tern_api::playback::PlaybackRequest;
use tern_api::ui::{Link, STOP_WITHIN, channel};
use tern_api::{BrowseRequest, Request};

/// Small, so a frame is quick to draw in a debug build.
const W: u32 = 480;
const H: u32 = 270;

#[derive(Default)]
struct Shown {
    ready: bool,
    busy: bool,
    failing: bool,
    transfer: Option<PlaneTransfer>,
    frames: Vec<Vec<u8>>,
    hides: u64,
}

/// A plane in memory: not ready until the test says so.
#[derive(Clone, Default)]
struct MemoryPlane(Arc<Mutex<Shown>>);

impl MemoryPlane {
    fn with<T>(&self, f: impl FnOnce(&mut Shown) -> T) -> T {
        f(&mut self.0.lock().expect("plane"))
    }
    fn frames(&self) -> usize {
        self.with(|s| s.frames.len())
    }
}

impl Plane for MemoryPlane {
    fn info(&self) -> Option<PlaneInfo> {
        self.with(|s| {
            s.ready.then(|| PlaneInfo {
                width: W,
                height: H,
                transfer: s.transfer.unwrap_or(PlaneTransfer::Sdr),
            })
        })
    }

    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError> {
        let Some(info) = self.info() else {
            return Err(PlaneError::NotReady);
        };
        if self.with(|s| s.busy) {
            return Err(PlaneError::Busy);
        }
        let stride = W * 4 + 64;
        let mut bytes = vec![0xaa; (stride * H) as usize];
        let shown = {
            let mut frame = Frame::new(&mut bytes, W, H, stride, info.transfer).expect("a frame");
            draw(&mut frame)
        };
        if self.with(|s| s.failing) {
            return Err(PlaneError::Failed { errno: Some(22) });
        }
        if shown {
            self.with(|s| s.frames.push(bytes));
        }
        Ok(Presented::new(shown, Duration::ZERO))
    }

    fn hide(&mut self) -> Result<(), PlaneError> {
        self.with(|s| s.hides += 1);
        Ok(())
    }
}

/// The fake core's loop: woken by the UI's requests, it takes them, answers what it
/// answers at once, and says they are carried out.
struct FakeLoop {
    link: Arc<Link>,
    fake: Arc<Mutex<FakeCore>>,
    clock: Arc<AtomicU64>,
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeLoop {
    fn new() -> (FakeLoop, Core) {
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let c = clock.clone();
        let (wake_tx, wake_rx) = mpsc::channel::<()>();
        let (link, core) = channel(
            Arc::new(move || Duration::from_millis(c.load(Ordering::SeqCst))),
            Arc::new(move || {
                let _ = wake_tx.send(());
            }),
            Some(PathBuf::from("/storage/network")),
        );
        let link = Arc::new(link);
        let fake = Arc::new(Mutex::new(FakeCore::new()));
        let quit = Arc::new(AtomicBool::new(false));
        let (l, f, q) = (link.clone(), fake.clone(), quit.clone());
        let thread = std::thread::spawn(move || {
            while !q.load(Ordering::SeqCst) {
                let _ = wake_rx.recv_timeout(Duration::from_millis(5));
                for r in l.take_requests() {
                    let mut fake = f.lock().expect("fake");
                    fake.send(r);
                    for e in fake.take_ready() {
                        l.send(e).expect("room");
                    }
                }
                l.answered();
            }
        });
        (
            FakeLoop {
                link,
                fake,
                clock,
                quit,
                thread: Some(thread),
            },
            core,
        )
    }

    fn send(&self, e: impl Into<CoreEvent>) {
        self.link.send(e.into()).expect("room");
    }

    fn key(&self, key: Key) {
        for state in [KeyState::Pressed, KeyState::Released] {
            self.send(InputEvent::Key(KeyEvent::new(key, state)));
        }
    }

    fn fake(&self) -> std::sync::MutexGuard<'_, FakeCore> {
        self.fake.lock().expect("fake")
    }

    fn advance(&self, dt: Duration) {
        self.clock
            .fetch_add(dt.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Drop for FakeLoop {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn start() -> Start {
    Start {
        roots: FakeCore::roots(),
        settings: FakeCore::new().settings(),
    }
}

/// Waits (real time, 10 s at most) until `what` holds.
fn until(why: &str, what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !what() {
        assert!(Instant::now() < end, "timed out waiting for {why}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn list_view(title: &str) -> View {
    let app = App::new(FakeCore::roots(), FakeCore::new().settings());
    let mut view = View::build(&app, Duration::ZERO);
    if let View::Files(f) = &mut view {
        f.title = title.to_string();
    }
    view
}

#[test]
fn the_painter_draws_only_what_changed_and_nothing_before_the_plane_is_ready() {
    let mut plane = MemoryPlane::default();
    let mut painter = Painter::new();
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!(painter.report().frames, 0, "no plane yet");
    plane.with(|s| s.ready = true);
    painter.show(list_view("Tern"), &mut plane);
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!(plane.frames(), 1, "an unchanged view isn't drawn again");
    painter.invalidate();
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!(plane.frames(), 2, "unless the plane may be stale");
    // a new curve is a new frame
    plane.with(|s| s.transfer = Some(PlaneTransfer::Pq));
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!(painter.report().transfer, Some(Transfer::Pq));
    assert_eq!(plane.frames(), 3);
    // the frame fills the plane's rows, not the padding past them
    let frame = plane.with(|s| s.frames[2].clone());
    let stride = (W * 4 + 64) as usize;
    assert!(frame[..W as usize * 4].iter().any(|&b| b != 0xaa));
    assert!(frame[W as usize * 4..stride].iter().all(|&b| b == 0xaa));
    // an empty view takes the plane off
    painter.show(View::Playback(None), &mut plane);
    assert_eq!((plane.with(|s| s.hides), painter.report().hides), (1, 1));
    painter.show(View::Playback(None), &mut plane);
    assert_eq!(painter.report().hides, 1);
    assert_eq!(painter.report().last, Some(View::Playback(None)));
}

#[test]
fn a_busy_plane_is_tried_again_soon_and_a_refused_one_later() {
    let mut plane = MemoryPlane::default();
    plane.with(|s| {
        s.ready = true;
        s.busy = true;
    });
    let mut painter = Painter::new();
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!(painter.report().buffer_waits, 1);
    let again = painter.again.expect("a retry");
    assert!(again <= Instant::now() + BUFFER_RETRY);
    plane.with(|s| {
        s.busy = false;
        s.failing = true;
    });
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!(painter.report().failures, 1);
    let again = painter.again.expect("a retry");
    assert!(again > Instant::now() + FAILURE_RETRY / 2, "backed off");
    plane.with(|s| s.failing = false);
    painter.show(list_view("Tern"), &mut plane);
    assert_eq!((painter.report().frames, painter.again), (1, None));
}

#[test]
fn the_front_end_draws_once_the_plane_is_ready_follows_the_keys_and_stops_when_told() {
    let (core_loop, core) = FakeLoop::new();
    let plane = MemoryPlane::default();
    let ui: Box<dyn Ui> = Box::new(TextUi::new());
    assert_eq!(ui.name(), "text");
    let p = plane.clone();
    let thread = std::thread::spawn(move || ui.run(start(), core, Box::new(p)));
    // keys work before the display: the model moves, nothing is drawn
    core_loop.key(Key::Down);
    until("the key read", || core_loop.link.waiting() == 0);
    assert_eq!(plane.frames(), 0);
    plane.with(|s| s.ready = true);
    core_loop.link.plane(PlaneEvent::Ready).expect("room");
    until("the list drawn", || plane.frames() == 1);
    // into the focused place (the second, the SD card's videos): the core is asked
    core_loop.key(Key::Select);
    until("the listing asked for", || {
        core_loop.fake().requests().iter().any(|r| {
            matches!(r, Request::Browse(BrowseRequest::List { dir, .. }) if dir.as_path() == std::path::Path::new("/storage/videos"))
        })
    });
    until("the folder drawn loading", || plane.frames() == 2);
    let events = core_loop
        .fake()
        .answer(&[("Films", EntryKind::Folder), ("clip.mkv", EntryKind::Video)]);
    for e in events {
        core_loop.send(e);
    }
    until("the folder drawn", || plane.frames() == 3);
    // nothing changes: nothing is drawn, nothing asked
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(plane.frames(), 3);
    // a stale plane: drawn again
    core_loop.link.plane(PlaneEvent::Redraw).expect("room");
    until("drawn again", || plane.frames() == 4);
    let t0 = Instant::now();
    core_loop.link.stop();
    thread.join().expect("the UI returns");
    assert!(t0.elapsed() < STOP_WITHIN, "within the bound");
}

#[test]
fn the_overlay_s_clock_asks_on_the_ui_s_own_timer() {
    let (core_loop, core) = FakeLoop::new();
    let plane = MemoryPlane::default();
    plane.with(|s| s.ready = true);
    let mut front = Front::new(start());
    let mut p = plane.clone();
    // a file played: Down to the SD card's videos, into it, the file
    core_loop.key(Key::Down);
    core_loop.key(Key::Select);
    while core_loop.link.waiting() > 0 {
        front.round(&core, &mut p);
    }
    until("the listing asked for", || {
        core_loop.fake().waiting().len() == 1
    });
    let events = core_loop.fake().answer(&[("clip.mkv", EntryKind::Video)]);
    for e in events {
        core_loop.send(e);
    }
    core_loop.key(Key::Select);
    while core_loop.link.waiting() > 0 {
        front.round(&core, &mut p);
    }
    until("the file opened", || core_loop.fake().session().is_some());
    let session = core_loop.fake().session().expect("a session");
    for e in core_loop.fake().started() {
        core_loop.send(e);
    }
    while core_loop.link.waiting() > 0 {
        front.round(&core, &mut p);
    }
    let progress = |fake: std::sync::MutexGuard<'_, FakeCore>| {
        fake.requests()
            .iter()
            .filter(|r| **r == Request::Playback(PlaybackRequest::Progress { session }))
            .count()
    };
    let asked = progress(core_loop.fake());
    assert!(asked >= 1, "asked once the file started");
    assert_eq!(front.app().screen(), Screen::Playback);
    // the overlay's next look is a second on: on the UI's clock, with nothing from the core
    let now = core.now();
    let next = front.app().next_deadline(now).expect("the overlay's clock");
    assert!(next > now && next <= now + Duration::from_secs(1));
    core_loop.advance(Duration::from_secs(1));
    front.round(&core, &mut p);
    until("asked again", || progress(core_loop.fake()) > asked);
}
