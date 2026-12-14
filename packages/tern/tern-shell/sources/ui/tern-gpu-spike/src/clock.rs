// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Time: the monotonic clock (the display's flip timestamps are on it), deadlines for every
//! wait, and the pacing of frames by a clock when there is no display to pace them.

use crate::sys::os;

pub const NS_PER_MS: u64 = 1_000_000;
pub const NS_PER_S: u64 = 1_000_000_000;

pub trait Clock {
    /// Nanoseconds on CLOCK_MONOTONIC (or a test's own).
    fn now_ns(&self) -> u64;
}

pub struct Monotonic;

impl Clock for Monotonic {
    fn now_ns(&self) -> u64 {
        os::monotonic_ns()
    }
}

/// A point in time a wait doesn't go past.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Deadline {
    at_ns: u64,
}

impl Deadline {
    pub fn at(at_ns: u64) -> Deadline {
        Deadline { at_ns }
    }

    pub fn after_ms(clock: &dyn Clock, ms: u64) -> Deadline {
        Deadline::at(clock.now_ns().saturating_add(ms.saturating_mul(NS_PER_MS)))
    }

    pub fn earlier(self, other: Deadline) -> Deadline {
        self.min(other)
    }

    pub fn passed(self, clock: &dyn Clock) -> bool {
        clock.now_ns() >= self.at_ns
    }

    /// The time left, in whole milliseconds rounded up (so a wait never ends just short of
    /// the deadline and spins), for poll: 0 once passed.
    pub fn poll_ms(self, clock: &dyn Clock) -> i32 {
        let left = self.at_ns.saturating_sub(clock.now_ns());
        i32::try_from(left.div_ceil(NS_PER_MS)).unwrap_or(i32::MAX)
    }
}

/// Pacing by a clock of `period` ns: the frame aimed at `tick` was ready at `ready`. Returns
/// the next tick to aim at (the first one at or after `ready`, never `tick` itself) and how
/// many ticks were missed on the way (0 when ready by `tick + period`).
pub fn next_tick(tick: u64, period: u64, ready: u64) -> (u64, u64) {
    let first = tick.saturating_add(period);
    if period == 0 || ready <= first {
        return (first, 0);
    }
    let late = (ready - first).div_ceil(period);
    (first + late * period, late)
}

/// `a - b` in milliseconds, negative when `a` is earlier.
pub fn signed_ms(a: u64, b: u64) -> f64 {
    if a >= b {
        (a - b) as f64 / NS_PER_MS as f64
    } else {
        -((b - a) as f64 / NS_PER_MS as f64)
    }
}

pub fn ms(ns: u64) -> f64 {
    ns as f64 / NS_PER_MS as f64
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::Cell;

    /// A clock that moves only when told.
    pub struct FakeClock(pub Cell<u64>);

    impl FakeClock {
        pub fn new(ns: u64) -> FakeClock {
            FakeClock(Cell::new(ns))
        }
        pub fn advance_ms(&self, ms: u64) {
            self.0.set(self.0.get() + ms * NS_PER_MS);
        }
    }

    impl Clock for FakeClock {
        fn now_ns(&self) -> u64 {
            self.0.get()
        }
    }

    #[test]
    fn a_deadline_counts_down_and_passes() {
        let clock = FakeClock::new(5 * NS_PER_S);
        let d = Deadline::after_ms(&clock, 500);
        assert_eq!(d, Deadline::at(5 * NS_PER_S + 500 * NS_PER_MS));
        assert!(!d.passed(&clock));
        assert_eq!(d.poll_ms(&clock), 500);
        clock.0.set(clock.0.get() + 499 * NS_PER_MS + 1);
        // 0.999999 ms left: rounded up, so poll doesn't return early and spin
        assert_eq!(d.poll_ms(&clock), 1);
        clock.advance_ms(1);
        assert!(d.passed(&clock));
        assert_eq!(d.poll_ms(&clock), 0);
        clock.advance_ms(1000);
        assert_eq!(d.poll_ms(&clock), 0);
    }

    #[test]
    fn the_earlier_deadline_wins_and_huge_waits_clamp() {
        let clock = FakeClock::new(0);
        let a = Deadline::after_ms(&clock, 100);
        let b = Deadline::after_ms(&clock, 50);
        assert_eq!(a.earlier(b), b);
        assert_eq!(b.earlier(a), b);
        let far = Deadline::at(u64::MAX);
        assert_eq!(far.poll_ms(&clock), i32::MAX);
        assert_eq!(Deadline::after_ms(&clock, u64::MAX), Deadline::at(u64::MAX));
    }

    #[test]
    fn clock_pacing_counts_missed_ticks() {
        let p = 16_666_667;
        // ready within the period: the next tick, nothing missed
        assert_eq!(next_tick(0, p, 10 * NS_PER_MS), (p, 0));
        assert_eq!(next_tick(0, p, p), (p, 0));
        // ready just after it: one tick missed, aim at the one after
        assert_eq!(next_tick(0, p, p + 1), (2 * p, 1));
        // three periods late
        assert_eq!(next_tick(0, p, 3 * p + 5), (4 * p, 3));
        // a zero period never loops
        assert_eq!(next_tick(7, 0, 100), (7, 0));
    }

    #[test]
    fn signed_differences_in_ms() {
        assert_eq!(signed_ms(3 * NS_PER_MS, NS_PER_MS), 2.0);
        assert_eq!(signed_ms(NS_PER_MS, 3 * NS_PER_MS), -2.0);
        assert_eq!(ms(1_500_000), 1.5);
    }
}
