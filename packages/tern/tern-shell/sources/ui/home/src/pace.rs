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
//! GPU's figure for the frame, and before that the front's CPU time to lay the scene out.
//! One slow frame among them is not taken for the rule ([`Pace::likely`], the second
//! largest): it costs its own flip and no other.
//!
//! **The GPU's figure and the GPU's own part.** On the box (V3D, Mesa 26.3.1
//! `v3d_query_pipe.c:138-156` and `:198-215`) a timer query stamps, at its beginning, the
//! moment everything handed over before it is done, and at its end the moment the frame's
//! last job is: the figure runs from the renderer's first call (or the GPU being free for
//! the frame, whichever is later) to the GPU finishing the frame. The renderer's CPU time
//! is inside it, and so is whatever the GPU did meanwhile (a job goes to it at each change
//! of target, not at the frame's end). The GPU's own part is therefore somewhere between
//! the figure less the renderer's CPU time (the GPU began when the renderer was done) and
//! the whole figure (it began at once); another driver's timer may leave the CPU out
//! altogether. The renderer's CPU time is kept beside each figure ([`Pace::gpu`]), and
//! [`Pace::alone`] is the lower of the two bounds.
//!
//! Two ways to keep a frame a flip:
//!
//! - **One in flight** (the usual): a frame is drawn when the one before it is on screen,
//!   for the next flip, or for a later one when it would not be finished in time.
//! - **One ahead**: when a frame takes more than a period from layout to finish, but the
//!   GPU's own part fits a period ([`GUARD`] to spare), the next frame is drawn while the
//!   one before still waits for its flip, for the flip after that one's, and handed to the
//!   core once the one before is on screen (the core keeps one waiting frame, a second
//!   would replace it: `tern_api::plane::gpu`). Each frame then has two periods from its
//!   first call to its flip, the GPU working on them one after another, and the screen gets
//!   a new frame at every flip, each a flip later than its motion would have it with one in
//!   flight. Three buffers do: one on screen, one waiting, one drawn into. It ends, with no
//!   flip lost, once the slowest of the last frames fits again with [`HYSTERESIS`] to spare;
//!   and when the GPU's part alone no longer fits a period nothing is drawn ahead (a
//!   backlog would only grow): the frames then go out every other flip, evenly.
//!
//! **Where the two bounds disagree** (the whole figure does not fit a period, the figure
//! less the renderer's CPU time does) one ahead is tried, since it is what helps when the
//! lower bound is the truth: frame N+1's CPU part runs while the GPU works on N. Where it is
//! not, the GPU falls behind a little at each frame and, every so many, a frame ahead cannot
//! be drawn in time or comes late: uneven, which is worse than every other flip. So a frame
//! ahead that fails there is a strike ([`Pace::failed`]); a second within
//! [`STRIKE_FRAMES`] frames ends drawing ahead at that load, until the GPU's part is
//! [`HYSTERESIS`] lighter. Where the whole figure fits a period no backlog can build
//! whatever the timer holds, and nothing of this applies.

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
/// Two frames ahead that fail within this many frames end drawing ahead where only the
/// lower bound of the GPU's part fits a period (the module's description).
pub const STRIKE_FRAMES: u32 = 120;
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
    /// The last frames' GPU figures and the renderer's CPU time inside each (ms), newest
    /// last.
    recent: VecDeque<(f64, f64)>,
    /// The front's CPU time before the renderer began the last frame (layout, the scene),
    /// ms.
    front_ms: f64,
    /// When the GPU is reckoned to have finished everything drawn so far.
    busy_until: Duration,
    /// Frames are being drawn one ahead.
    ahead: bool,
    /// They are where only the lower bound of the GPU's part fits a period.
    unsure: bool,
    /// A frame ahead failed there: how many frames have been drawn since, and which flip
    /// it was for (one frame is one strike, however often it is asked about).
    strike: Option<u32>,
    struck: Option<u64>,
    /// Drawing ahead failed twice with the GPU's part this large, ms: not tried again
    /// until it is lighter.
    off_above: Option<f64>,
}

/// The second largest of up to [`RECKON_FRAMES`] values, the largest of fewer than three;
/// of none, 0.
fn second(values: impl Iterator<Item = f64>) -> f64 {
    let (mut first, mut second, mut n) = (0.0f64, 0.0f64, 0);
    for v in values {
        n += 1;
        if v > first {
            second = first;
            first = v;
        } else if v > second {
            second = v;
        }
    }
    if n < 3 { first } else { second }
}

impl Pace {
    /// A frame's GPU figure came, `cpu` of it the renderer's own CPU time where the timer
    /// holds it (the module's description).
    pub fn gpu(&mut self, ms: f64, cpu: f64) {
        self.recent.push_back((ms, cpu.clamp(0.0, ms.max(0.0))));
        if self.recent.len() > RECKON_FRAMES {
            self.recent.pop_front();
        }
    }

    /// The largest of the last frames' GPU figures, ms; none known, 0.
    pub fn worst(&self) -> f64 {
        self.recent.iter().map(|f| f.0).fold(0.0f64, f64::max)
    }

    /// What a frame's GPU figure is taken to be, ms: the second largest of the last frames'
    /// (one slow frame among them is an accident, two are the rule); the largest while
    /// fewer than three are known; none known, 0.
    pub fn likely(&self) -> f64 {
        second(self.recent.iter().map(|f| f.0))
    }

    /// The least the GPU's own part of a frame is taken to be, ms: the figure less the
    /// renderer's CPU time, reckoned as [`Pace::likely`] is.
    pub fn alone(&self) -> f64 {
        second(self.recent.iter().map(|f| f.0 - f.1))
    }

    /// The renderer's CPU time before the GPU is taken to begin a frame, ms.
    fn renderer(&self) -> f64 {
        (self.likely() - self.alone()).max(0.0)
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

    /// With nothing in flight: the CPU time a frame begun at `now` (`spent` gone on it
    /// already) can still give away and be finished for the flip due at `next`, ms; none
    /// where it would not be, or no GPU time is known.
    pub fn spare(&self, now: Duration, spent: f64, next: Duration) -> f64 {
        let gpu = self.likely();
        if gpu <= 0.0 {
            return 0.0;
        }
        let ready = now + dur(spent + self.front_ms + gpu) + COMMIT_MARGIN;
        ms(next.saturating_sub(ready))
    }

    /// Whether the next frame is to be drawn while the one before it waits for its flip
    /// (the module's description): a frame begun at a flip would miss the next one, and the
    /// GPU's own part fits a period. Once begun, it goes on until the slowest of the last
    /// frames fits a period again with [`HYSTERESIS`] to spare.
    pub fn wants_ahead(&mut self, period: Duration) -> bool {
        let period = ms(period);
        let margin = ms(COMMIT_MARGIN);
        let (likely, worst, alone) = (self.likely(), self.worst(), self.alone());
        if self.off_above.is_some_and(|off| alone + HYSTERESIS <= off) {
            // lighter than where it failed: tried again
            self.off_above = None;
        }
        // only the lower bound of the GPU's part fits a period
        let unsure = likely + GUARD > period;
        if likely <= 0.0
            || period <= 0.0
            || alone + GUARD > period
            || (unsure && self.off_above.is_some())
        {
            // nothing known, or the GPU alone is too slow for a frame a flip
            self.ahead = false;
            self.unsure = false;
            return false;
        }
        let misses = self.front_ms + likely + margin > period;
        let fits_again = self.front_ms + worst + margin + HYSTERESIS <= period;
        self.ahead = misses || (self.ahead && !fits_again);
        self.unsure = self.ahead && unsure;
        self.ahead
    }

    /// A frame drawn ahead for the flip `flip`, or to be, failed: it could not be begun in
    /// time, or was shown late. Where only the lower bound of the GPU's part fits a period,
    /// the second within [`STRIKE_FRAMES`] frames ends drawing ahead at this load (the
    /// module's description); elsewhere it is an accident and nothing follows.
    pub fn failed(&mut self, flip: u64) {
        if !self.unsure || self.struck == Some(flip) {
            return;
        }
        self.struck = Some(flip);
        if self.strike.take().is_some() {
            self.off_above = Some(self.alone());
            self.ahead = false;
            self.unsure = false;
        } else {
            self.strike = Some(0);
        }
    }

    /// When the GPU is reckoned to be done with a frame the renderer begins at `began`: it
    /// takes it up once the renderer's CPU part is over and it is done with what was drawn
    /// before.
    fn done(&self, began: Duration) -> Duration {
        (began + dur(self.renderer())).max(self.busy_until) + dur(self.alone())
    }

    /// Whether a frame begun at `now`, `spent` of CPU time gone on it already, is reckoned
    /// to be finished in time for a flip due at `at`.
    pub fn fits(&self, now: Duration, spent: f64, at: Duration) -> bool {
        self.done(now + dur(spent + self.front_ms)) + COMMIT_MARGIN <= at
    }

    /// The renderer began a frame at `began` and handed it to the GPU, the front's CPU time
    /// before it `front_ms`.
    pub fn drawn(&mut self, began: Duration, front_ms: f64) {
        self.front_ms = front_ms.max(0.0);
        self.busy_until = self.done(began);
        self.strike = self.strike.map(|n| n + 1).filter(|n| *n <= STRIKE_FRAMES);
    }

    /// Nothing is in flight any more and nothing moves: the next frame is drawn as the
    /// first of a motion.
    pub fn rest(&mut self) {
        self.ahead = false;
        self.unsure = false;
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
            p.gpu(*g, 0.0);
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
            p.gpu(10.0, 0.0);
            assert!(p.wants_ahead(P), "{p:?}");
        }
        p.gpu(10.0, 0.0);
        assert!(!p.wants_ahead(P));
        // just fitting is not room enough to end it, though it would not begin it
        let mut p = pace(&[16.0; 4]);
        assert!(p.wants_ahead(P));
        for _ in 0..4 {
            p.gpu(14.9, 0.0);
        }
        assert!(p.wants_ahead(P));
        assert!(!pace(&[14.9; 4]).wants_ahead(P));
        // the GPU alone too slow now: over at once
        p.gpu(20.0, 0.0);
        p.gpu(20.0, 0.0);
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

    /// Frames of `ms` each on the timer, `cpu` of it the renderer's.
    fn with_cpu(ms: f64, cpu: f64) -> Pace {
        let mut p = Pace::default();
        for _ in 0..RECKON_FRAMES {
            p.gpu(ms, cpu);
        }
        p
    }

    #[test]
    fn the_gpu_s_own_part_is_what_must_fit_a_period_to_draw_ahead() {
        // 17 ms on the timer, 2 of them the renderer's CPU time: the whole does not fit a
        // period, the GPU's own 15 ms do: one ahead
        let mut p = with_cpu(17.0, 2.0);
        assert_eq!((p.likely(), p.alone()), (17.0, 15.0));
        assert!(p.wants_ahead(P));
        // the same figure, all of it the GPU's: never
        assert!(!with_cpu(17.0, 0.0).wants_ahead(P));
        // the GPU's own part too large with the CPU's off
        assert!(!with_cpu(19.0, 2.0).wants_ahead(P));
        // a CPU time larger than the figure (a timer that leaves it out): no part below 0
        let p = with_cpu(3.0, 5.0);
        assert_eq!(p.alone(), 0.0);
        // one slow frame is not the rule for the part neither
        let mut p = with_cpu(12.0, 2.0);
        p.gpu(30.0, 2.0);
        assert_eq!((p.likely(), p.alone()), (12.0, 10.0));
        // the next frame's CPU part runs while the GPU works on the one before: one a
        // period fits, each with two periods from its first call
        let mut p = with_cpu(17.0, 2.0);
        let mut began = T;
        for _ in 0..200 {
            assert!(p.fits(began, 0.0, began + 2 * P));
            p.drawn(began, 0.0);
            began += P;
        }
        // a whole figure a frame would not: the old reckoning fell behind by 0.3 ms each
        let mut p = with_cpu(17.0, 0.0);
        let mut began = T;
        let mut held = 0;
        while p.fits(began, 0.0, began + 2 * P) && held < 200 {
            p.drawn(began, 0.0);
            began += P;
            held += 1;
        }
        assert!(held < 60, "{held}");
    }

    #[test]
    fn two_failures_where_only_the_lower_bound_fits_end_drawing_ahead_there() {
        let mut p = with_cpu(17.5, 2.0);
        assert!(p.wants_ahead(P));
        // a frame ahead fails: once is an accident, and one frame is one failure
        p.failed(7);
        p.failed(7);
        assert!(p.wants_ahead(P));
        // again within the window: no more ahead at this load
        for _ in 0..30 {
            p.drawn(T, 0.0);
        }
        p.failed(40);
        assert!(!p.is_ahead());
        assert!(!p.wants_ahead(P));
        // not after a rest neither, nor a little lighter
        p.rest();
        assert!(!p.wants_ahead(P));
        for _ in 0..RECKON_FRAMES {
            p.gpu(17.0, 2.0);
        }
        assert!(!p.wants_ahead(P));
        // a millisecond lighter: tried again
        for _ in 0..RECKON_FRAMES {
            p.gpu(16.9, 3.0);
        }
        assert!(p.wants_ahead(P));
        // two failures far apart are two accidents
        let mut p = with_cpu(17.5, 2.0);
        assert!(p.wants_ahead(P));
        p.failed(7);
        for _ in 0..=STRIKE_FRAMES {
            p.drawn(T, 0.0);
        }
        p.failed(500);
        assert!(p.wants_ahead(P));
        // where the whole figure fits a period nothing can build up: failures are accidents
        let mut p = with_cpu(16.0, 2.0);
        assert!(p.wants_ahead(P));
        p.failed(1);
        p.failed(2);
        p.failed(3);
        assert!(p.wants_ahead(P));
    }

    #[test]
    fn the_time_a_frame_can_spare_is_what_is_left_before_its_flip() {
        let next = T + P;
        // 10 ms of GPU and the margin of 1.5 leave 5.167 of the period
        let p = pace(&[10.0; 4]);
        assert!((p.spare(T, 0.0, next) - 5.167).abs() < 0.01);
        assert!((p.spare(T, 2.0, next) - 3.167).abs() < 0.01);
        // begun later, or a frame that does not fit: none
        assert_eq!(p.spare(T + Duration::from_millis(6), 0.0, next), 0.0);
        assert_eq!(pace(&[16.0; 4]).spare(T, 0.0, next), 0.0);
        // nothing known: none to give away
        assert_eq!(pace(&[]).spare(T, 0.0, next), 0.0);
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
