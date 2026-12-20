// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The front's pacing (`crate::pace`) on the fake display's clock, against a GPU that takes
//! a set time a frame, one frame after another: which flips get a new frame.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use tern_api::plane::fake::FakePlane;
use tern_api::plane::{Frame, PlaneInfo, Presented};

use super::*;

const PERIOD: Duration = Duration::from_micros(16_667);

/// The GPU as the tests have it: `ms` a frame (or the next of `once`), a frame begun when
/// the one before it is finished.
#[derive(Default)]
struct Gpu {
    ms: f64,
    once: VecDeque<f64>,
    free_at: Duration,
    /// When each buffer's last frame is finished.
    done: HashMap<BufferId, Duration>,
    /// Frames' times not yet told (when each was finished, its time).
    untold: Vec<(Duration, f64)>,
    drawn: usize,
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

    fn render(&mut self, buffer: BufferId, _: &Scene) -> Result<Rendered, String> {
        let now = self.display.now();
        let mut g = locked(&self.gpu);
        let ms = g.once.pop_front().unwrap_or(g.ms);
        let done = now.max(g.free_at) + Duration::from_secs_f64(ms / 1000.0);
        g.free_at = done;
        g.done.insert(buffer, done);
        g.untold.push((done, ms));
        g.drawn += 1;
        Ok(Rendered {
            fence: fence().ok(),
            cpu_ms: 1.0,
            gl_error: None,
            stats: crate::paint::FrameStats::default(),
        })
    }

    fn gpu_times(&mut self) -> Vec<crate::paint::GpuTime> {
        // a frame's time is known once the GPU has finished it
        let now = self.display.now();
        let mut g = locked(&self.gpu);
        let (told, untold): (Vec<_>, Vec<_>) = g.untold.iter().partition(|(done, _)| *done <= now);
        g.untold = untold;
        told.into_iter()
            .map(|(_, total)| crate::paint::GpuTime {
                total,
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
        let display = FakeDisplay::new(output(HZ60, Transfer::Sdr));
        let gpu: Shared = Arc::new(Mutex::new(Gpu {
            ms,
            ..Gpu::default()
        }));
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
                self.keys += 1;
                self.r.key(if self.keys % 2 == 1 {
                    Key::Right
                } else {
                    Key::Left
                });
            }
            self.flip();
        }
        self.flips[from..].to_vec()
    }

    fn set(&mut self, ms: f64) {
        locked(&self.gpu).ms = ms;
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
