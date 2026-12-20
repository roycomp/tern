// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The front's pacing (`crate::pace`) on the fake display's clock, against a GPU that takes
//! a set time a frame, one frame after another: which flips get a new frame.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use tern_api::plane::fake::FakePlane;
use tern_api::plane::{Frame, PlaneInfo, Presented};

use super::*;

const PERIOD: Duration = Duration::from_micros(16_667);

/// The GPU as the tests have it: `ms` a frame (or the next of `once`), a frame begun when
/// the one before it is finished and the renderer's `cpu` ms for it are over.
#[derive(Default)]
struct Gpu {
    ms: f64,
    /// The renderer's CPU time a frame, ms, before the GPU begins it.
    cpu: f64,
    /// The timer's figure holds the renderer's CPU time, as the box's does (`crate::pace`):
    /// it runs from the renderer's first call, or the GPU being free, to the frame's end.
    /// Otherwise it is the GPU's `ms` alone.
    cpu_inside: bool,
    once: VecDeque<f64>,
    free_at: Duration,
    /// When each buffer's last frame is finished.
    done: HashMap<BufferId, Duration>,
    /// Frames' times not yet told (when each was finished, its figure, the renderer's CPU
    /// time).
    untold: Vec<(Duration, f64, f64)>,
    drawn: usize,
    /// The other end of each frame's fence: it reads as closed once the fence is.
    fences: Vec<UnixStream>,
    /// Pictures uploaded since the last frame, and before each frame so far.
    uploading: usize,
    uploads: Vec<usize>,
    /// The textures drawn so far, and how opaque each picture was in the first frame that
    /// drew it.
    seen: HashSet<u32>,
    first_drawn: Vec<f32>,
}

impl Gpu {
    /// The fences made and not closed yet.
    fn open_fences(&self) -> usize {
        self.fences
            .iter()
            .filter(|peer| {
                // the other end closed reads as the end; open, as nothing to read yet
                let mut byte = [0u8; 1];
                !matches!((&**peer).read(&mut byte), Ok(0))
            })
            .count()
    }
}

type Shared = Arc<Mutex<Gpu>>;

fn locked(g: &Shared) -> std::sync::MutexGuard<'_, Gpu> {
    g.lock().unwrap_or_else(|p| p.into_inner())
}

struct Paced {
    gpu: Shared,
    display: FakeDisplay,
}

impl Painter for Paced {
    fn can_draw(&self) -> bool {
        true
    }

    fn import_set(&mut self, set: BufferSet) -> Result<(), String> {
        drop(set);
        Ok(())
    }

    fn drop_set(&mut self) {}

    fn render(&mut self, buffer: BufferId, scene: &mut Scene) -> Result<Rendered, String> {
        let now = self.display.now();
        let mut g = locked(&self.gpu);
        let before = std::mem::take(&mut g.uploading);
        g.uploads.push(before);
        for s in scene.layers.iter().flat_map(|l| &l.shapes) {
            if let Some(pic) = s.pic.filter(|p| p.tex != 0)
                && g.seen.insert(pic.tex)
            {
                g.first_drawn.push(s.opacity);
            }
        }
        // a fence the test can see closed: one end of a pair, the other kept
        let (fence, peer) = UnixStream::pair().map_err(|e| e.to_string())?;
        peer.set_nonblocking(true).map_err(|e| e.to_string())?;
        g.fences.push(peer);
        let ms = g.once.pop_front().unwrap_or(g.ms);
        let cpu = Duration::from_secs_f64(g.cpu / 1000.0);
        let from = now.max(g.free_at);
        let done = (now + cpu).max(g.free_at) + Duration::from_secs_f64(ms / 1000.0);
        g.free_at = done;
        g.done.insert(buffer, done);
        let figure = if g.cpu_inside {
            (done - from).as_secs_f64() * 1000.0
        } else {
            ms
        };
        let told = (done, figure, g.cpu);
        g.untold.push(told);
        g.drawn += 1;
        Ok(Rendered {
            fence: Some(OwnedFd::from(fence)),
            cpu_ms: 1.0,
            gl_error: None,
            stats: crate::paint::FrameStats::default(),
        })
    }

    fn gpu_times(&mut self) -> Vec<crate::paint::GpuTime> {
        // a frame's time is known once the GPU has finished it
        let now = self.display.now();
        let mut g = locked(&self.gpu);
        let (told, untold): (Vec<_>, Vec<_>) = g.untold.iter().partition(|(done, ..)| *done <= now);
        g.untold = untold;
        told.into_iter()
            .map(|(_, total, cpu)| crate::paint::GpuTime {
                total,
                cpu,
                passes: None,
            })
            .collect()
    }

    fn upload(
        &mut self,
        _: u32,
        _: &tern_api::library::Image,
        _: &crate::prepare::Prepared,
    ) -> Result<(), String> {
        locked(&self.gpu).uploading += 1;
        Ok(())
    }

    fn free(&mut self, _: u32) {}
}

/// The fake plane, each submitted fence signalling when the tests' GPU has finished the
/// buffer.
struct PacedPlane {
    inner: FakePlane,
    gpu: Shared,
    display: FakeDisplay,
}

impl Plane for PacedPlane {
    fn info(&self) -> Option<PlaneInfo> {
        self.inner.info()
    }

    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError> {
        self.inner.present(draw)
    }

    fn hide(&mut self) -> Result<(), PlaneError> {
        self.inner.hide()
    }

    fn gpu(&mut self) -> Option<&mut dyn GpuPlane> {
        Some(self)
    }
}

impl GpuPlane for PacedPlane {
    fn lend(&mut self) -> Result<BufferSet, PlaneError> {
        self.inner.lend()
    }

    fn submit(&mut self, submit: Submit) -> Result<(), SubmitError> {
        let now = self.display.now();
        let done = locked(&self.gpu).done.get(&submit.buffer).copied();
        let left = done.map_or(Duration::ZERO, |d| d.saturating_sub(now));
        self.display.set_fence_delay(Some(left));
        self.inner.submit(submit)
    }

    fn next(&mut self, timeout: Option<Duration>) -> Option<GpuEvent> {
        self.inner.next(timeout)
    }

    fn output(&self) -> Option<Output> {
        self.inner.output()
    }

    fn last_flip(&self) -> Option<Flip> {
        self.inner.last_flip()
    }

    fn counters(&self) -> tern_api::plane::gpu::GpuCounters {
        self.inner.counters()
    }
}

struct Pacing {
    r: Rig,
    gpu: Shared,
    /// Each flip so far: whether a new frame went on screen at it, and whether a frame was
    /// held ahead at some turn of the period before it.
    flips: Vec<(bool, bool)>,
    keys: usize,
}

impl Pacing {
    /// Home at rest, its GPU taking `ms` a frame.
    fn new(ms: f64) -> Pacing {
        Pacing::with(
            Gpu {
                ms,
                ..Gpu::default()
            },
            &[],
        )
    }

    /// Home at rest on this GPU, the fake library holding these pictures back.
    fn with(gpu: Gpu, held: &[u64]) -> Pacing {
        let display = FakeDisplay::new(output(HZ60, Transfer::Sdr));
        let gpu: Shared = Arc::new(Mutex::new(gpu));
        let plane: Box<dyn Plane> = Box::new(PacedPlane {
            inner: display.plane(),
            gpu: gpu.clone(),
            display: display.clone(),
        });
        let painter = Box::new(Paced {
            gpu: gpu.clone(),
            display: display.clone(),
        });
        let mut settings = FakeCore::new().settings();
        for s in &mut settings.settings {
            if s.key.as_str() == tern_api::setup::SETUP_DONE {
                s.value = Value::Switch(true);
            }
        }
        let mut r = Rig::assemble(display, plane, painter, settings);
        for id in held {
            r.core
                .library_mut()
                .hold_picture(tern_api::library::PictureId(*id));
        }
        r.rest();
        Pacing {
            r,
            gpu,
            flips: Vec::new(),
            keys: 0,
        }
    }

    fn shown(&mut self) -> u64 {
        self.r.plane.gpu().map_or(0, |g| g.counters().shown)
    }

    fn late(&mut self) -> u64 {
        self.r.plane.gpu().map_or(0, |g| g.counters().late)
    }

    /// One refresh, the loop turning four times in it (as it does while frames are due).
    fn flip(&mut self) {
        let before = self.shown();
        let mut ahead = false;
        for _ in 0..4 {
            self.r.turn();
            ahead |= self.r.front.ahead.is_some();
            self.r.display.advance(PERIOD / 4);
        }
        let new = self.shown() > before;
        self.r.turn();
        self.flips.push((new, ahead));
    }

    /// `n` refreshes of motion: the tabs changed back and forth, a key every 12 flips (a
    /// change takes longer), so something moves at every one of them.
    fn moving(&mut self, n: usize) -> Vec<(bool, bool)> {
        let from = self.flips.len();
        for i in 0..n {
            if i % 12 == 0 {
                self.change_tab();
            }
            self.flip();
        }
        self.flips[from..].to_vec()
    }

    fn set(&mut self, ms: f64) {
        locked(&self.gpu).ms = ms;
    }

    /// A key that changes the tab: Right from the first, Left back to it.
    fn change_tab(&mut self) {
        let first = crate::home::Focus::Bar(crate::home::Item::Movies);
        self.keys += 1;
        self.r.key(if self.r.front.home.focus == first {
            Key::Right
        } else {
            Key::Left
        });
    }

    fn submitted(&mut self) -> u64 {
        self.r.plane.gpu().map_or(0, |g| g.counters().submitted)
    }

    /// A quarter of a refresh: the loop turns, the display's clock goes on.
    fn quarter(&mut self) {
        self.r.turn();
        self.r.display.advance(PERIOD / 4);
    }

    /// Frames drawn one ahead, up to a turn that leaves one held ahead of the one in flight.
    fn until_one_is_held(&mut self) {
        self.r.key(Key::Up);
        self.r.rest();
        self.moving(36);
        assert!(self.r.front.pace.is_ahead());
        for i in 0..240 {
            if self.r.front.ahead.is_some() && self.r.front.in_flight().is_some() {
                return;
            }
            if i % 48 == 0 {
                self.change_tab();
            }
            self.quarter();
        }
        panic!("no frame was held ahead");
    }

    /// What must hold of the buffers and fences at any turn: a buffer is the UI's to draw
    /// into unless the display has it or it is held ahead; the only fence open is the held
    /// frame's.
    fn sound(&mut self, when: &str) {
        let held = self.r.front.ahead.as_ref().map(|a| a.buffer);
        let (on, waiting) = (self.r.display.on_screen(), self.r.display.waiting());
        for &(id, ours) in self.r.front.buffers() {
            let taken = Some(id) == on || Some(id) == waiting || Some(id) == held;
            assert_eq!(ours, !taken, "{when}: {id:?} (held {held:?})");
        }
        assert_eq!(
            locked(&self.gpu).open_fences(),
            usize::from(held.is_some()),
            "{when}: fences open"
        );
    }

    /// Motion goes on: frames are shown again, nothing lost.
    fn goes_on(&mut self, when: &str) {
        let (shown, submitted) = (self.shown(), self.submitted());
        let flips = self.moving(36);
        assert!(self.shown() >= shown + 30, "{when}: {flips:?}");
        // as many shown as submitted, but for those still on their way
        assert!(
            self.submitted() - submitted <= self.shown() - shown + 2,
            "{when}"
        );
        assert_eq!(self.r.front.buffers().len(), 3, "{when}");
        self.sound(when);
    }

    fn once(&mut self, ms: f64) {
        locked(&self.gpu).once.push_back(ms);
    }
}

fn missed(flips: &[(bool, bool)]) -> usize {
    flips.iter().filter(|f| !f.0).count()
}

fn ahead(flips: &[(bool, bool)]) -> usize {
    flips.iter().filter(|f| f.1).count()
}

#[test]
fn frames_that_fit_go_out_one_a_flip_with_one_in_flight() {
    let mut p = Pacing::new(14.0);
    // on the bar: Right and Left change the tab
    p.r.key(Key::Up);
    p.r.rest();
    let late = p.late();
    let flips = p.moving(72);
    // 14 ms and the commit's margin fit a period: a new frame at every flip, none ahead
    assert_eq!(missed(&flips[1..]), 0, "{flips:?}");
    assert_eq!(ahead(&flips), 0, "{flips:?}");
    assert_eq!(p.late(), late);
}

#[test]
fn a_key_s_frame_is_on_screen_at_the_next_flip_when_frames_fit() {
    let mut p = Pacing::new(10.0);
    p.r.key(Key::Up);
    p.r.rest();
    // warm: the GPU's time known
    p.moving(30);
    p.r.rest();
    let drawn = locked(&p.gpu).drawn;
    // a key just after a flip: drawn in the same turn, shown at the next flip
    p.r.key(Key::Right);
    p.r.turn();
    assert_eq!(locked(&p.gpu).drawn, drawn + 1);
    assert!(p.r.display.waiting().is_some());
    p.flip();
    assert_eq!(p.flips.last(), Some(&(true, false)));
}

#[test]
fn frames_a_little_too_slow_are_drawn_one_ahead_and_still_go_out_one_a_flip() {
    // 16 ms and the commit's margin miss a flip 16.7 ms on; 16 ms alone fit the period
    let mut p = Pacing::new(16.0);
    p.r.key(Key::Up);
    p.r.rest();
    let flips = p.moving(96);
    // the GPU's time is learnt and drawing ahead begun at the cost of a flip or two; from
    // then on every flip has a new frame, each drawn while the one before it waited
    let settled = &flips[12..];
    assert_eq!(missed(settled), 0, "{flips:?}");
    assert!(ahead(settled) > settled.len() - 4, "{flips:?}");
    assert!(missed(&flips[..12]) <= 2, "{flips:?}");
    assert!(p.r.front.pace.is_ahead());
    // no frame was late for the flip it was drawn for
    assert_eq!(p.late(), 0);
    // a slow frame among them costs nothing: the one ahead has two periods
    let from = p.flips.len();
    p.once(25.0);
    p.moving(24);
    assert_eq!(missed(&p.flips[from..]), 0, "{:?}", &p.flips[from..]);
    assert_eq!(p.late(), 0);
    // the smoothness line says how many were drawn ahead
    p.r.display.advance(Duration::from_secs(11));
    p.moving(2);
    let lines = p.r.front.take_lines();
    let line = lines
        .iter()
        .find(|l| l.starts_with("gpu-home:"))
        .unwrap_or_else(|| panic!("no smoothness line: {lines:?}"));
    let ahead: u64 = line
        .split_once(" frames drawn (")
        .and_then(|(_, rest)| rest.split_once(" ahead)"))
        .and_then(|(n, _)| n.parse().ok())
        .unwrap_or_else(|| panic!("{line}"));
    assert!(ahead > 80, "{line}");
    assert!(line.contains("; layout "), "{line}");
}

#[test]
fn one_slow_frame_costs_one_flip_and_no_more() {
    let mut p = Pacing::new(10.0);
    p.r.key(Key::Up);
    p.r.rest();
    p.moving(24);
    let late = p.late();
    let from = p.flips.len();
    p.once(25.0);
    let flips = p.moving(36);
    // the slow frame misses its flip and is shown at the next; nothing else is held back
    assert_eq!(missed(&flips), 1, "{flips:?}");
    assert_eq!(ahead(&flips), 0, "{flips:?}");
    assert_eq!(p.late(), late + 1);
    assert_eq!(p.flips.len(), from + 36);
}

#[test]
fn a_gpu_too_slow_for_a_frame_a_flip_falls_back_to_every_other_flip() {
    let mut p = Pacing::new(16.0);
    p.r.key(Key::Up);
    p.r.rest();
    p.moving(36);
    assert!(p.r.front.pace.is_ahead());
    let late = p.late();
    // 20 ms a frame from here on: the frames drawn ahead still make their flips, then
    // nothing is drawn ahead and the frames go out every other flip, none late
    p.set(20.0);
    let flips = p.moving(60);
    assert_eq!(p.late(), late, "{flips:?}");
    assert!(!p.r.front.pace.is_ahead());
    let settled = &flips[12..];
    assert_eq!(ahead(settled), 0, "{flips:?}");
    for pair in settled.as_chunks::<2>().0 {
        assert_eq!(missed(pair), 1, "{flips:?}");
    }
}

#[test]
fn drawing_ahead_ends_without_a_flip_lost_once_frames_fit_again() {
    let mut p = Pacing::new(16.0);
    p.r.key(Key::Up);
    p.r.rest();
    p.moving(36);
    assert!(p.r.front.pace.is_ahead());
    let late = p.late();
    p.set(10.0);
    let flips = p.moving(60);
    assert_eq!(missed(&flips), 0, "{flips:?}");
    assert_eq!(p.late(), late);
    // one in flight again
    assert!(!p.r.front.pace.is_ahead());
    assert_eq!(ahead(&flips[24..]), 0, "{flips:?}");
}

#[test]
fn uploads_before_a_frame_send_it_to_a_later_flip_never_late() {
    let mut p = Pacing::new(6.0);
    p.r.key(Key::Up);
    p.r.rest();
    p.moving(24);
    let late = p.late();
    // 12 ms of uploads before each frame: with the GPU's 6 ms and the margin no time for
    // the next flip. The frame is aimed at the one after (its motion stepped to that one):
    // never late, and nothing is drawn ahead for it (uploads are not what frames cost)
    p.r.front.stopwatch = crate::pace::Stopwatch::Fixed {
        uploads: 12.0,
        layout: 0.0,
    };
    let flips = p.moving(48);
    assert_eq!(p.late(), late, "{flips:?}");
    assert_eq!(ahead(&flips), 0, "{flips:?}");
    for pair in flips[2..].as_chunks::<2>().0 {
        assert_eq!(missed(pair), 1, "{flips:?}");
    }
}

#[test]
fn a_slow_layout_is_what_frames_cost_and_they_are_drawn_one_ahead() {
    let mut p = Pacing::new(6.0);
    p.r.key(Key::Up);
    p.r.rest();
    // 10 ms of layout before the renderer and 6 ms of GPU, each frame: with the margin
    // more than a period, the GPU alone well within one
    p.r.front.stopwatch = crate::pace::Stopwatch::Fixed {
        uploads: 0.0,
        layout: 10.0,
    };
    let flips = p.moving(72);
    assert_eq!(p.late(), 0, "{flips:?}");
    assert_eq!(missed(&flips[12..]), 0, "{flips:?}");
    assert!(ahead(&flips[12..]) > 50, "{flips:?}");
}

#[test]
fn the_renderer_s_cpu_time_inside_the_gpu_s_figure_does_not_keep_frames_from_going_ahead() {
    // 2 ms of renderer and 15 ms of GPU a frame, the timer holding both as the box's does:
    // 17 ms on it, more than a period, and the GPU's own part fits one
    let mut p = Pacing::with(
        Gpu {
            ms: 15.0,
            cpu: 2.0,
            cpu_inside: true,
            ..Gpu::default()
        },
        &[],
    );
    p.r.key(Key::Up);
    p.r.rest();
    // the figure is learnt and drawing ahead begun at the cost of a flip or two
    let first = p.moving(24);
    assert!(missed(&first) <= 3, "{first:?}");
    let late = p.late();
    // from then on a new frame at every flip, each drawn while the one before it waited,
    // for as long as it lasts: the GPU does not fall behind
    let flips = p.moving(240);
    assert_eq!(missed(&flips), 0, "{flips:?}");
    assert!(ahead(&flips) > flips.len() - 4, "{flips:?}");
    assert!(p.r.front.pace.is_ahead());
    assert_eq!(p.late(), late);
}

#[test]
fn a_timer_without_the_cpu_time_and_a_gpu_too_slow_ends_at_every_other_flip() {
    // the timer holds the GPU's 17.5 ms alone (another driver's): less the renderer's
    // 2 ms it looks as if a frame a flip would do, and it does not. Drawing ahead is
    // tried, fails twice, and is given up for this load: every other flip, evenly
    let mut p = Pacing::with(
        Gpu {
            ms: 17.5,
            cpu: 2.0,
            cpu_inside: false,
            ..Gpu::default()
        },
        &[],
    );
    p.r.key(Key::Up);
    p.r.rest();
    let tried = p.moving(120);
    assert!(ahead(&tried) > 0, "{tried:?}");
    let flips = p.moving(96);
    assert!(!p.r.front.pace.is_ahead());
    assert_eq!(ahead(&flips), 0, "{tried:?} {flips:?}");
    let late = p.late();
    for pair in flips[2..].as_chunks::<2>().0 {
        assert_eq!(missed(pair), 1, "{flips:?}");
    }
    assert_eq!(p.late(), late);
    // a rest does not start the trial again
    p.r.rest();
    let flips = p.moving(48);
    assert_eq!(ahead(&flips), 0, "{flips:?}");
}

#[test]
fn pictures_waiting_while_a_frame_is_ahead_go_up_two_a_frame_and_come_in_with_it() {
    // the posters and backdrops held back until frames are drawn one ahead
    let held = [11, 12, 21, 22, 31, 32, 51, 52];
    let mut p = Pacing::with(
        Gpu {
            ms: 16.0,
            ..Gpu::default()
        },
        &held,
    );
    p.until_one_is_held();
    let (frames, first) = {
        let g = locked(&p.gpu);
        (g.uploads.len(), g.first_drawn.len())
    };
    for id in held {
        let e =
            p.r.core
                .library_mut()
                .release_picture(tern_api::library::PictureId(id));
        p.r.events(e);
    }
    // each round of uploads takes 17 ms of the CPU: a frame ahead does not fit after one.
    // It is drawn at a later turn with nothing more uploaded before it
    let mut most_waiting = 0;
    for i in 0..(4 * 60) {
        if i % 48 == 0 {
            p.change_tab();
        }
        let uploads = p.r.front.pictures.has_uploads() && p.r.front.pictures.fresh() == 0;
        p.r.front.stopwatch = crate::pace::Stopwatch::Fixed {
            uploads: if uploads { 17.0 } else { 0.0 },
            layout: 0.0,
        };
        p.quarter();
        most_waiting = most_waiting.max(p.r.front.pictures.fresh());
    }
    let g = locked(&p.gpu);
    let rounds = &g.uploads[frames..];
    assert!(
        rounds.iter().sum::<usize>() >= 4,
        "pictures came: {rounds:?}"
    );
    assert!(
        rounds
            .iter()
            .all(|n| *n <= crate::pictures::UPLOADS_PER_FRAME),
        "{rounds:?}"
    );
    assert!(most_waiting <= crate::pictures::UPLOADS_PER_FRAME);
    assert_eq!(g.uploading, 0, "none left without its frame");
    // each came in with its frame's own flip: not seen in that frame, and a period into
    // its fade in the one after, the first that draws it (one first on screen after the
    // fade is whole). None further in: none was stamped for an earlier flip than its
    // frame's
    let firsts = &g.first_drawn[first..];
    let a_period_in = crate::pictures::faded(Duration::ZERO, PERIOD, crate::pictures::FADE_IN);
    let fresh = firsts.iter().filter(|o| **o < 1.0).collect::<Vec<_>>();
    assert!(fresh.len() >= 3, "{firsts:?}");
    assert!(
        fresh.iter().all(|o| (**o - a_period_in).abs() < 1e-4),
        "{firsts:?} ({a_period_in})"
    );
}

#[test]
fn a_frame_ahead_whose_predecessor_s_commit_is_refused_is_submitted_once() {
    let mut p = Pacing::new(16.0);
    p.until_one_is_held();
    p.sound("held");
    let submitted = p.submitted();
    let held = p.r.front.ahead.as_ref().map(|a| a.buffer);
    // the display refuses the commit of the one in flight: released unshown
    p.r.display.refuse_next_commit(Some(5));
    for _ in 0..4 {
        p.r.display.advance(PERIOD / 4);
        p.r.turn();
        if p.r.front.in_flight() == held {
            break;
        }
    }
    // the one ahead went to the core in its place, once
    assert_eq!(p.r.front.in_flight(), held);
    assert_eq!(p.submitted(), submitted + 1);
    p.sound("after the refusal");
    p.goes_on("after the refusal");
}

#[test]
fn a_frame_ahead_is_dropped_with_its_set_when_the_mode_changes_or_the_display_closes() {
    // the mode changes: the set revoked, another lent
    let mut p = Pacing::new(16.0);
    p.until_one_is_held();
    let (submitted, set) = (p.submitted(), p.r.front.set());
    p.r.display.set_mode(output(HZ60, Transfer::Sdr));
    p.r.turn();
    // the frame held went with its set and its fence is closed; what is drawn and
    // submitted in the same turn is of the new set
    assert_ne!(p.r.front.set(), set);
    let new = p.r.front.set();
    assert!(p.r.front.ahead.is_none());
    assert!(p.r.front.in_flight().is_none_or(|b| Some(b.set) == new));
    assert!(p.r.front.buffers().iter().all(|(b, _)| Some(b.set) == new));
    assert!(p.submitted() <= submitted + 1);
    p.sound("after the mode change");
    p.goes_on("after the mode change");
    // the display closes: nothing to draw into until it is back
    p.until_one_is_held();
    let submitted = p.submitted();
    p.r.display.close();
    p.r.turn();
    assert!(p.r.front.ahead.is_none() && p.r.front.in_flight().is_none());
    assert!(p.r.front.set().is_none() && p.r.front.buffers().is_empty());
    assert_eq!(locked(&p.gpu).open_fences(), 0);
    assert_eq!(p.submitted(), submitted);
    p.r.display.open();
    p.r.next(Next::Plane(PlaneEvent::Ready));
    p.goes_on("after the display is back");
}

#[test]
fn a_frame_ahead_the_core_refuses_is_drawn_again_on_a_set_it_takes() {
    // the one in flight is shown and, before the loop turns, the mode changes: the frame
    // held ahead is of a revoked set when it is submitted
    let mut p = Pacing::new(16.0);
    p.until_one_is_held();
    let submitted = p.submitted();
    while p.r.display.unread() == 0 {
        p.r.display.advance(PERIOD / 4);
    }
    p.r.display.set_mode(output(HZ60, Transfer::Sdr));
    p.r.turn();
    assert!(p.r.front.ahead.is_none() && p.r.front.in_flight().is_none());
    assert_eq!(p.submitted(), submitted, "refused: not taken");
    assert_eq!(locked(&p.gpu).open_fences(), 0);
    assert!(
        p.r.front
            .take_lines()
            .iter()
            .any(|l| l.contains("submit refused"))
    );
    // lent again after a while, and drawn
    p.r.display.advance(Duration::from_millis(1100));
    p.goes_on("after a submit of a revoked set");
    // the same with the display closed under it: nothing until it is open again
    p.until_one_is_held();
    let submitted = p.submitted();
    while p.r.display.unread() == 0 {
        p.r.display.advance(PERIOD / 4);
    }
    p.r.display.close();
    p.r.turn();
    assert!(p.r.front.ahead.is_none() && p.r.front.set().is_none());
    assert_eq!(p.submitted(), submitted);
    assert_eq!(locked(&p.gpu).open_fences(), 0);
    p.r.display.open();
    p.r.next(Next::Plane(PlaneEvent::Ready));
    p.goes_on("after a submit to a closed display");
}

#[test]
fn a_frame_ahead_goes_out_before_the_frame_drawn_for_a_changed_output() {
    let mut p = Pacing::new(16.0);
    p.until_one_is_held();
    let submitted = p.submitted();
    let held = p.r.front.ahead.as_ref().map(|a| a.buffer);
    // an HDR file's curve in the same mode: the buffers are kept
    p.r.display.set_transfer(Transfer::Pq);
    p.r.turn();
    p.sound("the output told");
    // the one held is still submitted once, in its turn
    for _ in 0..4 {
        if p.r.front.in_flight() == held {
            break;
        }
        p.r.display.advance(PERIOD / 4);
        p.r.turn();
    }
    assert_eq!(p.r.front.in_flight(), held);
    assert_eq!(p.submitted(), submitted + 1);
    p.goes_on("after the output changed");
    assert_eq!(p.r.front.current_transfer(), Transfer::Pq);
}

#[test]
fn a_frame_ahead_is_not_shown_once_the_plane_is_taken_off() {
    let mut p = Pacing::new(16.0);
    p.until_one_is_held();
    p.r.rest();
    if p.r.front.home.focus != crate::home::Focus::Bar(crate::home::Item::Movies) {
        p.r.key(Key::Left);
        p.r.rest();
    }
    // a file plays: the overlay over it, drawn ahead as it fades away, then the plane off
    p.r.key(Key::Down);
    p.r.key(Key::Down);
    p.r.key(Key::Select);
    p.r.turn();
    let e = p.r.core.started();
    p.r.events(e);
    let mut dropped = None;
    for _ in 0..4000 {
        let held = p.r.front.ahead.as_ref().map(|a| a.buffer);
        let submitted = p.submitted();
        p.quarter();
        if p.r.front.hidden() {
            dropped = Some((held, p.submitted() - submitted));
            break;
        }
    }
    let (held, submitted) = dropped.expect("the plane taken off");
    // a frame was held ahead at that turn (the overlay's last): it was not submitted, its
    // buffer is the UI's again and its fence closed
    let held = held.expect("a frame held ahead as the plane went");
    assert_eq!(submitted, 0);
    assert!(p.r.front.ahead.is_none());
    assert!(p.r.front.buffers().contains(&(held, true)));
    p.r.turn();
    p.sound("the plane off");
    // Back: Home again, and frames are shown
    let shown = p.shown();
    p.r.key(Key::Back);
    p.r.turn();
    let e = p.r.core.finished();
    p.r.events(e);
    for _ in 0..12 {
        p.flip();
    }
    assert!(!p.r.front.hidden());
    assert!(p.shown() > shown);
    p.sound("Home again");
}

#[test]
fn a_frame_ahead_of_a_late_one_goes_out_for_the_flip_after_it_and_is_not_late_itself() {
    let mut p = Pacing::new(16.0);
    p.r.key(Key::Up);
    p.r.rest();
    p.moving(36);
    assert!(p.r.front.pace.is_ahead());
    let late = p.late();
    // one frame of 40 ms among them: it misses the flip it was drawn for by one. The frame
    // drawn ahead of it was for the flip that one then took: it goes out for the next and
    // is not counted late, and the frames after it are back on their flips
    p.once(40.0);
    let flips = p.moving(36);
    assert_eq!(p.late(), late + 1, "{flips:?}");
    assert!(missed(&flips) <= 2, "{flips:?}");
    assert_eq!(missed(&flips[12..]), 0, "{flips:?}");
}
