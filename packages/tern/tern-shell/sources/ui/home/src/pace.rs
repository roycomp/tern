// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Pacing: which flip a frame is drawn for, and whether one may be drawn while the frame
//! before it still waits for its flip. Data only: the front (`crate::front`) asks, draws and
//! submits.
//!
//! A frame is drawn for a flip and its motion stepped to that flip's time, so what counts is
//! finishing before the flip (the core commits [`COMMIT_MARGIN`] ahead of it), never how
//! long the frame took.
//!
//! What a frame takes is reckoned from the last frames ([`RECKON_FRAMES`] of them): the
//! GPU's time for the frame, which on the box runs from the moment the renderer begins a
//! frame (or the GPU is free for it) to the GPU finishing it, so it holds the renderer's
//! own CPU time already; and before that the front's CPU time to lay the scene out. One
//! slow frame among them is not taken for the rule ([`Pace::likely`], the second largest):
//! it costs its own flip and no other.
//!
//! Two ways to keep a frame a flip:
//!
//! - **One in flight** (the usual): a frame is drawn when the one before it is on screen,
//!   for the next flip, or for a later one when it would not be finished in time.
//! - **One ahead**: when a frame takes more than a period from layout to finish, but the
//!   GPU's part alone fits a period ([`GUARD`] to spare), the next frame is drawn while the
//!   one before still waits for its flip, for the flip after that one's, and handed to the
//!   core once the one before is on screen (the core keeps one waiting frame, a second
//!   would replace it: `tern_api::plane::gpu`). Each frame then has two periods from its
//!   first call to its flip, the GPU working on them one after another, and the screen gets
//!   a new frame at every flip, each a flip later than its motion would have it with one in
//!   flight. Three buffers do: one on screen, one waiting, one drawn into. It ends, with no
//!   flip lost, once the slowest of the last frames fits again with [`HYSTERESIS`] to spare;
//!   and when the GPU's part alone no longer fits a period nothing is drawn ahead (a
//!   backlog would only grow): the frames then go out every other flip, evenly.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A frame aimed at a flip is to be finished this long before it (the core's commit).
pub const COMMIT_MARGIN: Duration = Duration::from_micros(1500);
/// The last frames' GPU times the reckoning looks at.
pub const RECKON_FRAMES: usize = 4;
/// A frame is drawn ahead only while the GPU's time for one leaves this much of a period,
/// ms: a GPU that needs a whole period a frame falls behind a little at every frame.
pub const GUARD: f64 = 0.25;
/// Drawing ahead ends once a frame fits a period with this much to spare, ms.
pub const HYSTERESIS: f64 = 1.0;
/// A frame is aimed at most this many flips past the next.
const FLIPS_ON: u32 = 3;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn dur(ms: f64) -> Duration {
    Duration::from_secs_f64(ms.max(0.0) / 1000.0)
}

/// The CPU's time, measured: the wall clock in the program; in the tests nothing passes
/// unless a test says how much (a test's outcome never hangs on how busy its machine is).
#[derive(Clone, Copy, Debug)]
pub enum Stopwatch {
    Real,
    /// Every lap reads this many milliseconds: one over a frame's uploads, one over its
    /// layout.
    Fixed {
        uploads: f64,
        layout: f64,
    },
}

/// What a lap times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Pictures uploaded before a frame.
    Uploads,
    /// The frame's scene laid out, up to the renderer.
    Layout,
}

/// A lap begun ([`Stopwatch::start`]).
#[derive(Clone, Copy, Debug)]
pub struct Lap(Stopwatch, Part, Instant);

impl Stopwatch {
    /// The tests': no time passes.
    pub const STILL: Stopwatch = Stopwatch::Fixed {
        uploads: 0.0,
        layout: 0.0,
    };

    pub fn start(self, part: Part) -> Lap {
        Lap(self, part, Instant::now())
    }
}

impl Lap {
    /// Milliseconds since it began.
    pub fn ms(&self) -> f64 {
        match (self.0, self.1) {
            (Stopwatch::Real, _) => self.2.elapsed().as_secs_f64() * 1000.0,
            (Stopwatch::Fixed { uploads, .. }, Part::Uploads) => uploads,
            (Stopwatch::Fixed { layout, .. }, Part::Layout) => layout,
        }
    }
}

/// What the front knows of its frames' cost, and how it is drawing.
#[derive(Clone, Debug, Default)]
pub struct Pace {
    /// The last frames' GPU times (ms), newest last.
    recent_gpu: VecDeque<f64>,
    /// The front's CPU time before the renderer began the last frame (layout, the scene),
    /// ms.
    front_ms: f64,
    /// When the GPU is reckoned to have finished everything drawn so far.
    busy_until: Duration,
    /// Frames are being drawn one ahead.
    ahead: bool,
}

impl Pace {
    /// A frame's GPU time came.
    pub fn gpu(&mut self, ms: f64) {
        self.recent_gpu.push_back(ms);
        if self.recent_gpu.len() > RECKON_FRAMES {
            self.recent_gpu.pop_front();
        }
    }

    /// The largest of the last frames' GPU times, ms; none known, 0.
    pub fn worst(&self) -> f64 {
        self.recent_gpu.iter().copied().fold(0.0f64, f64::max)
    }

    /// What a frame's GPU time is taken to be, ms: the second largest of the last frames'
    /// (one slow frame among them is an accident, two are the rule); the largest while
    /// fewer than three are known; none known, 0.
    pub fn likely(&self) -> f64 {
        if self.recent_gpu.len() < 3 {
            return self.worst();
        }
        let mut v: Vec<f64> = self.recent_gpu.iter().copied().collect();
        v.sort_by(|a, b| b.total_cmp(a));
        v.get(1).copied().unwrap_or(0.0)
    }

    /// Whether frames are drawn one ahead now.
    #[cfg(test)]
    pub fn is_ahead(&self) -> bool {
        self.ahead
    }

    /// With one frame in flight: the flip a frame begun at `now` is drawn for, `spent` of
    /// CPU time gone on it already (pictures uploaded): how many flips past the next (due
    /// at `next`), and when that one is due. The first it is reckoned to be finished for;
    /// with no GPU time known, the next.
    pub fn aim(
        &self,
        now: Duration,
        spent: f64,
        next: Duration,
        period: Duration,
    ) -> (u64, Duration) {
        let gpu = self.likely();
        if gpu <= 0.0 {
            return (0, next);
        }
        let ready = now + dur(spent + self.front_ms + gpu) + COMMIT_MARGIN;
        let mut at = next;
        let mut on = 0;
        while at < ready && on < FLIPS_ON {
            at += period;
            on += 1;
        }
        (u64::from(on), at)
    }

    /// Whether the next frame is to be drawn while the one before it waits for its flip
    /// (the module's description): a frame begun at a flip would miss the next one, and the
    /// GPU's time alone fits a period. Once begun, it goes on until the slowest of the last
    /// frames fits a period again with [`HYSTERESIS`] to spare.
    pub fn wants_ahead(&mut self, period: Duration) -> bool {
        let period = ms(period);
        let margin = ms(COMMIT_MARGIN);
        let (likely, worst) = (self.likely(), self.worst());
        if likely <= 0.0 || period <= 0.0 || likely + GUARD > period {
            // nothing known, or the GPU alone is too slow for a frame a flip
            self.ahead = false;
            return false;
        }
        let misses = self.front_ms + likely + margin > period;
        let fits_again = self.front_ms + worst + margin + HYSTERESIS <= period;
        self.ahead = misses || (self.ahead && !fits_again);
        self.ahead
    }

    /// Whether a frame begun at `now`, `spent` of CPU time gone on it already, is reckoned
    /// to be finished in time for a flip due at `at`, the GPU taking it up once it is done
    /// with what was drawn before.
    pub fn fits(&self, now: Duration, spent: f64, at: Duration) -> bool {
        let start = (now + dur(spent + self.front_ms)).max(self.busy_until);
        start + dur(self.likely()) + COMMIT_MARGIN <= at
    }

    /// A frame was handed to the GPU at `now`, the front's CPU time before it `front_ms`.
    pub fn drawn(&mut self, now: Duration, front_ms: f64) {
        self.front_ms = front_ms.max(0.0);
        self.busy_until = now.max(self.busy_until) + dur(self.likely());
    }

    /// Nothing is in flight any more and nothing moves: the next frame is drawn as the
    /// first of a motion.
    pub fn rest(&mut self) {
        self.ahead = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Duration = Duration::from_micros(16_667);
    const T: Duration = Duration::from_secs(10);

    fn pace(gpu: &[f64]) -> Pace {
        let mut p = Pace::default();
        for g in gpu {
            p.gpu(*g);
        }
        p
    }

    #[test]
    fn one_slow_frame_is_not_the_rule_two_are() {
        assert_eq!(pace(&[]).likely(), 0.0);
        assert_eq!(pace(&[9.0]).likely(), 9.0);
        assert_eq!(pace(&[9.0, 12.0]).likely(), 12.0);
        // one of the last four slow: the others say what a frame takes
        let p = pace(&[10.0, 25.0, 10.0, 9.0]);
        assert_eq!((p.likely(), p.worst()), (10.0, 25.0));
        // two slow: that is what frames take now
        assert_eq!(pace(&[10.0, 25.0, 24.0, 9.0]).likely(), 24.0);
        // only the last four count
        assert_eq!(pace(&[30.0, 30.0, 8.0, 8.0, 8.0, 8.0]).worst(), 8.0);
    }

    #[test]
    fn a_frame_is_aimed_at_the_first_flip_it_can_be_finished_for() {
        let next = T + P;
        // nothing known: the next flip
        assert_eq!(pace(&[]).aim(T, 0.0, next, P), (0, next));
        // 10 ms and the margin fit a period
        assert_eq!(pace(&[10.0; 4]).aim(T, 0.0, next, P), (0, next));
        // 16 ms don't: the flip after; 40 ms: three on
        assert_eq!(pace(&[16.0; 4]).aim(T, 0.0, next, P), (1, next + P));
        assert_eq!(pace(&[40.0; 4]).aim(T, 0.0, next, P), (2, next + 2 * P));
        // never more than three on
        assert_eq!(pace(&[400.0; 4]).aim(T, 0.0, next, P).0, 3);
        // one slow frame before does not push the next one on
        assert_eq!(
            pace(&[10.0, 10.0, 10.0, 25.0]).aim(T, 0.0, next, P),
            (0, next)
        );
        // the CPU time gone on uploads, and the front's own, count
        assert_eq!(pace(&[10.0; 4]).aim(T, 6.0, next, P), (1, next + P));
        let mut p = pace(&[10.0; 4]);
        p.drawn(T, 6.0);
        assert_eq!(p.aim(T, 0.0, next, P), (1, next + P));
        // begun late in the period
        assert_eq!(
            pace(&[10.0; 4]).aim(T + Duration::from_millis(8), 0.0, next, P),
            (1, next + P)
        );
    }

    #[test]
    fn ahead_begins_when_a_period_is_missed_and_the_gpu_alone_fits_it() {
        // fits: one in flight
        assert!(!pace(&[14.0; 4]).wants_ahead(P));
        // 16 ms and the margin miss the flip, 16 ms alone fit the period: one ahead
        let mut p = pace(&[16.0; 4]);
        assert!(p.wants_ahead(P));
        assert!(p.is_ahead());
        // the GPU alone too slow: never ahead, and none known neither
        assert!(!pace(&[16.5; 4]).wants_ahead(P));
        assert!(!pace(&[20.0; 4]).wants_ahead(P));
        assert!(!pace(&[]).wants_ahead(P));
        // one slow frame does not begin it
        assert!(!pace(&[10.0, 10.0, 25.0, 10.0]).wants_ahead(P));
        // the front's own CPU time counts toward missing the flip
        let mut p = pace(&[12.0; 4]);
        p.drawn(T, 4.0);
        assert!(p.wants_ahead(P));
    }

    #[test]
    fn ahead_ends_only_once_the_slowest_of_the_last_frames_fits_with_room() {
        let mut p = pace(&[16.0; 4]);
        assert!(p.wants_ahead(P));
        // faster frames come: it goes on while one of the last four would still miss
        for _ in 0..3 {
            p.gpu(10.0);
            assert!(p.wants_ahead(P), "{p:?}");
        }
        p.gpu(10.0);
        assert!(!p.wants_ahead(P));
        // just fitting is not room enough to end it, though it would not begin it
        let mut p = pace(&[16.0; 4]);
        assert!(p.wants_ahead(P));
        for _ in 0..4 {
            p.gpu(14.9);
        }
        assert!(p.wants_ahead(P));
        assert!(!pace(&[14.9; 4]).wants_ahead(P));
        // the GPU alone too slow now: over at once
        p.gpu(20.0);
        p.gpu(20.0);
        assert!(!p.wants_ahead(P));
        // at rest it is over
        let mut p = pace(&[16.0; 4]);
        assert!(p.wants_ahead(P));
        p.rest();
        assert!(!p.is_ahead());
    }

    #[test]
    fn a_frame_ahead_waits_for_the_gpu_to_be_done_with_the_one_before() {
        let mut p = pace(&[16.0; 4]);
        // nothing queued: 16 ms and the margin before a flip two periods on
        assert!(p.fits(T, 0.0, T + 2 * P));
        assert!(!p.fits(T, 0.0, T + P));
        // a frame handed over just now: the next begins when the GPU is done with it, and
        // two of 16 ms don't fit two periods with the margin
        p.drawn(T, 0.0);
        assert!(!p.fits(T, 0.0, T + 2 * P));
        // a period later the first is done: the next fits
        assert!(p.fits(T + P, 0.0, T + 3 * P));
        // CPU time gone before the frame counts
        assert!(!p.fits(T + P, 17.0, T + 3 * P));
    }

    #[test]
    fn a_test_s_stopwatch_reads_what_it_is_told() {
        assert_eq!(Stopwatch::STILL.start(Part::Uploads).ms(), 0.0);
        let s = Stopwatch::Fixed {
            uploads: 2.5,
            layout: 4.0,
        };
        assert_eq!(s.start(Part::Uploads).ms(), 2.5);
        assert_eq!(s.start(Part::Layout).ms(), 4.0);
        assert!(Stopwatch::Real.start(Part::Layout).ms() >= 0.0);
    }
}
