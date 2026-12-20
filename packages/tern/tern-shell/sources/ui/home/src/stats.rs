// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The last second of frames, as data, for the debug overlay (`crate::overlay`): frames drawn
//! and shown, each frame's time on the CPU (issuing its GL calls) and on the GPU (its timer
//! queries, by pass where timed so), frames the core showed late, and flips missed while
//! moving. Times on the link's clock; a frame's GPU time is counted when it comes back.

use std::collections::VecDeque;
use std::time::Duration;

use crate::paint::{GpuTime, Passes};

/// How far back the overlay looks.
pub const SPAN: Duration = Duration::from_secs(1);

/// The last [`SPAN`] of frames.
#[derive(Debug, Default)]
pub struct Frames {
    drawn: VecDeque<(Duration, f64)>,
    gpu: VecDeque<(Duration, GpuTime)>,
    /// When each was shown, whether late, how many flips it missed.
    shown: VecDeque<(Duration, (bool, u64))>,
}

/// Average, 99th percentile and largest of a list of milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub avg: f64,
    pub p99: f64,
    pub max: f64,
}

impl Spread {
    pub fn of(v: &[f64]) -> Option<Spread> {
        if v.is_empty() {
            return None;
        }
        let mut s = v.to_vec();
        s.sort_by(f64::total_cmp);
        let avg = s.iter().sum::<f64>() / s.len() as f64;
        let p99 = s[((s.len() as f64 * 0.99).ceil() as usize).clamp(1, s.len()) - 1];
        Some(Spread {
            avg,
            p99,
            max: s[s.len() - 1],
        })
    }
}

/// What the last second held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Summary {
    pub drawn: u32,
    pub shown: u32,
    pub late: u32,
    pub missed: u64,
    pub cpu: Option<Spread>,
    pub gpu: Option<Spread>,
    /// The GPU's time by pass, on average, over the frames timed so.
    pub passes: Option<Passes>,
}

fn prune<T>(q: &mut VecDeque<(Duration, T)>, now: Duration) {
    while q.front().is_some_and(|(at, _)| *at + SPAN <= now) {
        q.pop_front();
    }
}

impl Frames {
    pub fn new() -> Frames {
        Frames::default()
    }

    /// A frame drawn at `at`, `cpu_ms` issuing it.
    pub fn drawn(&mut self, at: Duration, cpu_ms: f64) {
        self.drawn.push_back((at, cpu_ms));
        prune(&mut self.drawn, at);
    }

    /// A frame's GPU time, come back at `at`.
    pub fn gpu(&mut self, at: Duration, t: GpuTime) {
        self.gpu.push_back((at, t));
        prune(&mut self.gpu, at);
    }

    /// A frame shown at `at`: late (after its target) or not, flips missed before it while
    /// moving.
    pub fn shown(&mut self, at: Duration, late: bool, missed: u64) {
        self.shown.push_back((at, (late, missed)));
        prune(&mut self.shown, at);
    }

    /// The last second, at `now`.
    pub fn summary(&mut self, now: Duration) -> Summary {
        prune(&mut self.drawn, now);
        prune(&mut self.gpu, now);
        prune(&mut self.shown, now);
        let cpu: Vec<f64> = self.drawn.iter().map(|(_, ms)| *ms).collect();
        let gpu: Vec<f64> = self.gpu.iter().map(|(_, t)| t.total).collect();
        let by_pass: Vec<Passes> = self.gpu.iter().filter_map(|(_, t)| t.passes).collect();
        let passes = (!by_pass.is_empty()).then(|| {
            let n = by_pass.len() as f64;
            Passes {
                ground: by_pass.iter().map(|p| p.ground).sum::<f64>() / n,
                captures: by_pass.iter().map(|p| p.captures).sum::<f64>() / n,
                frame: by_pass.iter().map(|p| p.frame).sum::<f64>() / n,
            }
        });
        Summary {
            drawn: self.drawn.len() as u32,
            shown: self.shown.len() as u32,
            late: self.shown.iter().filter(|(_, (late, _))| *late).count() as u32,
            missed: self.shown.iter().map(|(_, (_, m))| *m).sum(),
            cpu: Spread::of(&cpu),
            gpu: Spread::of(&gpu),
            passes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn it_holds_the_last_second_only() {
        let mut f = Frames::new();
        for i in 0..90u64 {
            let at = ms(i * 1000 / 60);
            f.drawn(at, 1.0 + (i % 3) as f64);
            f.shown(at + ms(16), i % 10 == 0, u64::from(i % 30 == 0));
            f.gpu(
                at + ms(20),
                GpuTime {
                    total: 4.0,
                    cpu: 0.0,
                    passes: None,
                },
            );
        }
        let now = ms(89 * 1000 / 60 + 20);
        let s = f.summary(now);
        // a second at 60 Hz: 60 frames, give or take the edge
        assert!((59..=61).contains(&s.drawn), "{}", s.drawn);
        assert!((59..=61).contains(&s.shown), "{}", s.shown);
        assert_eq!(s.late, 6);
        assert_eq!(s.missed, 2);
        let cpu = s.cpu.expect("times");
        assert!((cpu.avg - 2.0).abs() < 0.05, "{cpu:?}");
        assert_eq!(cpu.max, 3.0);
        assert_eq!(s.gpu.map(|g| g.p99), Some(4.0));
        assert_eq!(s.passes, None);
        // a still second later: nothing
        let s = f.summary(now + ms(1500));
        assert_eq!((s.drawn, s.shown, s.late, s.missed), (0, 0, 0, 0));
        assert_eq!((s.cpu, s.gpu), (None, None));
    }

    #[test]
    fn passes_average_over_the_frames_timed_so() {
        let mut f = Frames::new();
        let t = |g, c, fr| GpuTime {
            total: g + c + fr,
            cpu: 0.0,
            passes: Some(Passes {
                ground: g,
                captures: c,
                frame: fr,
            }),
        };
        f.gpu(ms(10), t(1.0, 0.0, 4.0));
        f.gpu(ms(20), t(0.0, 2.0, 6.0));
        f.gpu(
            ms(30),
            GpuTime {
                total: 9.0,
                cpu: 0.0,
                passes: None,
            },
        );
        let s = f.summary(ms(40));
        assert_eq!(
            s.passes,
            Some(Passes {
                ground: 0.5,
                captures: 1.0,
                frame: 5.0
            })
        );
        assert_eq!(s.gpu.map(|g| g.max), Some(9.0));
    }

    #[test]
    fn a_spread_of_one_is_that_one() {
        assert_eq!(
            Spread::of(&[2.5]),
            Some(Spread {
                avg: 2.5,
                p99: 2.5,
                max: 2.5
            })
        );
        assert_eq!(Spread::of(&[]), None);
    }
}
