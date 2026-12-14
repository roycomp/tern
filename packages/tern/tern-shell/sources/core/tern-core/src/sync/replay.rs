// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The presenter's loop replayed against a clock that restarts, for whole minutes of frames:
//! the vblanks at the display's exact period, each decision made just after the vblank before
//! the one it is for (as the presenter makes it, once the flip event is in), the clock read
//! with jitter, and the clock visible to the presenter only from when the player publishes it.

use super::*;

/// A small deterministic generator (xorshift64*) for the clock's jitter.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in `-a..=a`.
    fn within(&mut self, a: i64) -> i64 {
        if a <= 0 {
            return 0;
        }
        (self.next() % (2 * a as u64 + 1)) as i64 - a
    }
}

/// How the clock comes back.
#[derive(Clone, Copy, Debug)]
enum Anchor {
    /// The system clock from the paused position, set at the resume key (the player's resume
    /// after a pause that dropped the audio, and a file without audio); `steer` places it on
    /// the vblank grid by the nearest shift.
    Free { steer: bool },
    /// The PCM started once its buffer is full (a start, a seek, a refill): `steer` waits for
    /// the grid before starting; `predicted` publishes the clock it will have at once,
    /// otherwise the presenter sees it when a status read 2 ms after the start publishes it.
    Audio { steer: bool, predicted: bool },
}

struct Replay {
    cfg: SchedulerConfig,
    /// The display's period and the content's frame, in ns.
    refresh_ns: i64,
    frame_ns: i64,
    /// The clock's rate against the display's, in ppm.
    ppm: i64,
    jitter_us: i64,
    /// When the restart is asked, after a vblank.
    phase_us: i64,
    anchor: Anchor,
    seconds: i64,
    seed: u64,
    /// How far into the generation the restart comes: frames and vblanks are counted from
    /// the generation's start, where the content and the display began together.
    late_s: i64,
    /// Places the clock by the generation's first frame (the rule before the fix: whole-µs
    /// periods counted from the start drift a third of a µs a frame at 23.976) instead of by
    /// the frame on screen.
    by_start: bool,
}

/// What a replay saw: the counters over the whole run and from a second after the restart,
/// and each correction's refresh (positive: a drop, negative: a repeat).
struct Seen {
    all: SyncCounters,
    settled: SyncCounters,
    corrections: Vec<i64>,
}

fn minus(a: SyncCounters, b: SyncCounters) -> SyncCounters {
    SyncCounters {
        shown: a.shown - b.shown,
        dropped: a.dropped - b.dropped,
        dropped_resync: a.dropped_resync - b.dropped_resync,
        repeated: a.repeated - b.repeated,
    }
}

const SHOWN: i64 = 3;
/// Paused 0.4 of a frame after the frame on screen went up.
const PAUSED_AFTER: (i64, i64) = (2, 5);
const ASKED_AFTER: i64 = 100;

/// Frames into the generation at the restart.
fn late_frames(r: &Replay) -> i64 {
    r.late_s * 1_000_000_000 / r.frame_ns
}

fn frame_at(r: &Replay, j: i64) -> i64 {
    (late_frames(r) + j) * r.frame_ns / 1000
}

fn vblank_at(r: &Replay, k: i64) -> i64 {
    // the display started with the generation's first frame
    let k0 = late_frames(r) * r.frame_ns / r.refresh_ns;
    (k0 + k) * r.refresh_ns / 1000
}

fn paused_at(r: &Replay) -> i64 {
    frame_at(r, SHOWN) + r.frame_ns / 1000 * PAUSED_AFTER.0 / PAUSED_AFTER.1
}

fn replay(r: &Replay) -> Seen {
    let mut rng = Rng(r.seed | 1);
    let refresh_us = r.cfg.refresh_us;
    let mut s = Scheduler::new(r.cfg);
    s.shown_outside();
    let ask = vblank_at(r, ASKED_AFTER) + r.phase_us;
    let grid = VblankGrid {
        at_us: vblank_at(r, ASKED_AFTER),
        period_us: refresh_us,
    };
    // the anchor: the frame on screen (as the player now takes it), or the generation's first
    let first = if r.by_start {
        frame_at(r, -late_frames(r))
    } else {
        frame_at(r, SHOWN)
    };
    // the clock reads `media0` at `t0` and is seen from `visible`
    let (media0, t0, visible) = match r.anchor {
        Anchor::Free { steer } => {
            let paused = paused_at(r);
            let shift = if steer {
                grid.shift_for(ask, paused, first)
            } else {
                0
            };
            (paused + shift, ask, ask)
        }
        Anchor::Audio { steer, predicted } => {
            // the audio starts with the frame on screen (its lead-in lines them up)
            let start = frame_at(r, SHOWN);
            let t_s = if steer {
                ask + grid.wait_for(ask, start, first)
            } else {
                ask
            };
            (start, t_s, if predicted { ask } else { t_s + 2_000 })
        }
    };
    let clock_at = |t: i64| media0 + (t - t0) + (t - t0) * r.ppm / 1_000_000;
    let mut next = SHOWN + 1;
    let mut settled = None;
    let mut corrections = Vec::new();
    let refreshes = r.seconds * 1_000_000_000 / r.refresh_ns;
    for k in ASKED_AFTER + 1..ASKED_AFTER + 1 + refreshes {
        let decided = vblank_at(r, k - 1) + 300;
        let at = vblank_at(r, k - 1) + refresh_us;
        let clock = (decided >= visible).then(|| clock_at(at) + rng.within(r.jitter_us));
        let queue: Vec<i64> = (next..next + 4).map(|j| frame_at(r, j)).collect();
        if settled.is_none() && vblank_at(r, k) >= t0 + 1_000_000 {
            settled = Some(s.counters);
        }
        let before = s.counters;
        if let Decision::Show { skip } = s.decide(clock, &queue) {
            next += skip as i64 + 1;
        }
        if s.counters.dropped > before.dropped {
            corrections.push(k);
        }
        if s.counters.repeated > before.repeated {
            corrections.push(-k);
        }
    }
    let all = s.counters;
    Seen {
        all,
        settled: minus(all, settled.unwrap_or(all)),
        corrections,
    }
}

/// (Hz, period in ns) of the rates the Pi's modes give, the content at the same rate.
const RATES: [(&str, i64); 6] = [
    ("23.976", 41_708_333),
    ("24", 41_666_667),
    ("25", 40_000_000),
    ("50", 20_000_000),
    ("59.94", 16_683_333),
    ("60", 16_666_667),
];

fn own_rate(refresh_ns: i64, anchor: Anchor, phase_us: i64, seed: u64) -> Replay {
    let us = (refresh_ns + 500) / 1000;
    Replay {
        cfg: SchedulerConfig::new(us, us, Some(1)),
        refresh_ns,
        frame_ns: refresh_ns,
        ppm: 0,
        jitter_us: 2_000,
        phase_us,
        anchor,
        seconds: 120,
        seed,
        late_s: 0,
        by_start: false,
    }
}

/// A resume at every millisecond of the refresh, at each rate, with ±2 ms of jitter on every
/// reading: two minutes of frames with no drop and no repeat once the first second is over.
#[test]
fn a_resume_at_any_phase_plays_on_without_corrections() {
    for (name, ns) in RATES {
        let period_ms = ns / 1_000_000 + 1;
        for phase_ms in 0..period_ms {
            let r = own_rate(
                ns,
                Anchor::Free { steer: true },
                phase_ms * 1000,
                phase_ms as u64 + 7,
            );
            let seen = replay(&r);
            let c = seen.settled;
            assert_eq!(
                (c.dropped, c.dropped_resync, c.repeated),
                (0, 0, 0),
                "{name} Hz, resumed {phase_ms} ms after a vblank: {:?}",
                seen.corrections
            );
            assert!(c.shown > 0);
        }
    }
}

/// The resume the Pi showed (a1, 21:28:08): the clock came back with frames due half a
/// refresh from the vblanks, and the clock's jitter (±1.25 ms in the journal) flipped the
/// correction both ways for minutes. The rule before the fix (no hysteresis, the clock not
/// placed) shows the same alternating drops and repeats; the hysteresis alone leaves at most
/// one correction; with the clock placed there is none.
#[test]
fn the_sessions_stutter_alternates_only_without_the_fix() {
    let (_, ns) = RATES[0];
    let us = (ns + 500) / 1000;
    // asked this long after a vblank, frames fall due half a refresh after the vblanks
    let paused = paused_at(&own_rate(ns, Anchor::Free { steer: false }, 0, 1));
    let knife = (us / 2 + paused).rem_euclid(us);
    let run = |hysteresis_us: i64, steer: bool, seed: u64| {
        let mut r = own_rate(ns, Anchor::Free { steer }, knife, seed);
        r.cfg.hysteresis_us = hysteresis_us;
        r.jitter_us = 1_250;
        r.seconds = 95;
        replay(&r)
    };
    for seed in 1..6 {
        let old = run(0, false, seed);
        let flips = old
            .corrections
            .windows(2)
            .filter(|w| (w[0] > 0) != (w[1] > 0))
            .count();
        assert!(
            flips >= 10 && old.all.dropped >= 5 && old.all.repeated >= 5,
            "seed {seed}: the old rule should alternate: {:?} {:?}",
            old.all,
            old.corrections
        );
        let held = run(us / 4, false, seed);
        assert!(
            held.all.dropped + held.all.repeated <= 1,
            "seed {seed}: {:?} {:?}",
            held.all,
            held.corrections
        );
        let placed = run(us / 4, true, seed);
        assert_eq!(
            placed.all.dropped + placed.all.repeated + placed.all.dropped_resync,
            0,
            "seed {seed}: {:?}",
            placed.corrections
        );
    }
}

/// Content at 23.976 on a 24.000 Hz display (and the other way): one frame repeated (dropped)
/// about every 41.7 s, as the 0.1 % difference requires, each correction the same way and
/// never one answered by the other.
#[test]
fn a_rate_a_thousandth_off_corrects_as_the_arithmetic_says() {
    for (refresh_ns, frame_ns, repeats) in [
        (41_666_667, 41_708_333, true),
        (41_708_333, 41_666_667, false),
    ] {
        for phase_ms in [0, 7, 13, 21, 29, 37] {
            let r = Replay {
                cfg: SchedulerConfig::new((frame_ns + 500) / 1000, (refresh_ns + 500) / 1000, None),
                refresh_ns,
                frame_ns,
                ppm: 0,
                jitter_us: 2_000,
                phase_us: phase_ms * 1000,
                anchor: Anchor::Free { steer: true },
                seconds: 300,
                seed: phase_ms as u64 + 3,
                late_s: 0,
                by_start: false,
            };
            assert_eq!(
                r.cfg.cadence,
                Some(1),
                "near enough to correct one at a time"
            );
            let seen = replay(&r);
            let (want, other) = if repeats {
                (seen.all.repeated, seen.all.dropped)
            } else {
                (seen.all.dropped, seen.all.repeated)
            };
            // 300 s / 41.7 s
            assert!(
                (6..=8).contains(&want) && other == 0,
                "{refresh_ns}/{frame_ns} at {phase_ms} ms: {:?} {:?}",
                seen.all,
                seen.corrections
            );
            // about 41.7 s (1000 refreshes) apart, never back to back
            let gaps: Vec<i64> = seen
                .corrections
                .windows(2)
                .map(|w| w[1].abs() - w[0].abs())
                .collect();
            assert!(gaps.iter().all(|g| (950..=1050).contains(g)), "{gaps:?}");
        }
    }
}

/// A clock running 100 ppm off the display for ten minutes: corrections one way only.
#[test]
fn slow_drift_never_flips_the_correction() {
    for ppm in [-100, 100] {
        let mut r = own_rate(41_708_333, Anchor::Free { steer: true }, 9_000, 11);
        r.ppm = ppm;
        r.seconds = 600;
        let seen = replay(&r);
        assert!(
            seen.corrections
                .windows(2)
                .all(|w| (w[0] > 0) == (w[1] > 0)),
            "{:?}",
            seen.corrections
        );
        // 60 ms over ten minutes: one or two frames
        assert!(
            (1..=2).contains(&seen.corrections.len()),
            "{ppm}: {:?}",
            seen.corrections
        );
    }
}

/// A start (a file's, a seek's, a refill's) at every millisecond of the refresh, at each rate:
/// no frame dropped or repeated at all, the start included. Before, the PCM started whenever
/// its buffer was full and the presenter saw the clock a status read later; the decision for
/// the vblank after the start was made without it, so the first frame went up a refresh late
/// and every frame after it carried that lateness (0 to a whole frame) until the scheduler
/// may correct, 16 frames in: a drop at 0.64 s (25 fps) or 0.667 s (23.976) whenever the
/// lateness passed half a frame. Here that unplaced start still costs a frame, at the first
/// decision, in about half the phases.
#[test]
fn a_start_at_any_phase_drops_nothing() {
    let mut unplaced_skips = 0;
    let mut runs = 0;
    for (name, ns) in RATES {
        let period_ms = ns / 1_000_000 + 1;
        for phase_ms in 0..period_ms {
            let run = |steer: bool, predicted: bool| {
                let mut r = own_rate(
                    ns,
                    Anchor::Audio { steer, predicted },
                    phase_ms * 1000,
                    phase_ms as u64 + 5,
                );
                r.seconds = 30;
                replay(&r)
            };
            let placed = run(true, true);
            let c = placed.all;
            assert_eq!(
                (c.dropped, c.dropped_resync, c.repeated),
                (0, 0, 0),
                "{name} Hz, asked {phase_ms} ms after a vblank: {:?}",
                placed.corrections
            );
            let unplaced = run(false, false);
            unplaced_skips += unplaced.all.dropped_resync + unplaced.all.dropped;
            runs += 1;
        }
    }
    assert!(
        unplaced_skips * 4 >= runs && unplaced_skips * 4 <= 3 * runs,
        "{unplaced_skips} of {runs}"
    );
}

/// A resume and a cold start (a refill, a seek's start) one and three hours into a generation,
/// at every other millisecond of the refresh at each rate: placed by the frame on screen, no
/// correction. Placed by the generation's first frame, whole-µs periods counted over hours
/// put the frames half a refresh off (59.94 Hz: from about 7 minutes in), and the knife comes
/// back at some phase.
#[test]
fn a_restart_hours_into_a_generation_plays_on_without_corrections() {
    let anchors = [
        Anchor::Free { steer: true },
        Anchor::Audio {
            steer: true,
            predicted: true,
        },
    ];
    for late_s in [3_600, 10_800] {
        for (name, ns) in RATES {
            let period_ms = ns / 1_000_000 + 1;
            for anchor in anchors {
                for phase_ms in (0..period_ms).step_by(2) {
                    let mut r = own_rate(ns, anchor, phase_ms * 1000, phase_ms as u64 + 5);
                    r.late_s = late_s;
                    r.seconds = 60;
                    let seen = replay(&r);
                    let c = seen.settled;
                    assert_eq!(
                        (c.dropped, c.dropped_resync, c.repeated),
                        (0, 0, 0),
                        "{name} Hz, {late_s} s in, {anchor:?}, {phase_ms} ms: {:?}",
                        seen.corrections
                    );
                }
            }
        }
    }
    // the rule before: some phase corrects, three hours in at 59.94
    let off = (0..17).any(|phase_ms| {
        let mut r = own_rate(16_683_333, anchors[0], phase_ms * 1000, 3);
        (r.late_s, r.by_start, r.seconds) = (10_800, true, 60);
        let c = replay(&r).all;
        c.dropped + c.repeated + c.dropped_resync > 0
    });
    assert!(off, "the generation's first frame as the anchor drifts");
}

/// A threshold under half a frame (`TERN_SYNC_THRESHOLD_PCT` 20 or 37) puts a correction's
/// landing past the other threshold: the opposite one still waits a quarter frame past that
/// landing, so the session's knife edge gives at most one correction, never the alternation.
#[test]
fn a_low_threshold_doesnt_bring_the_alternation_back() {
    let (_, ns) = RATES[0];
    let paused = paused_at(&own_rate(ns, Anchor::Free { steer: false }, 0, 1));
    let us = (ns + 500) / 1000;
    let knife = (us / 2 + paused).rem_euclid(us);
    for pct in [20, 37, 50] {
        for seed in 1..6 {
            let mut r = own_rate(ns, Anchor::Free { steer: false }, knife, seed);
            r.cfg.threshold_us = us * pct / 100;
            r.jitter_us = 1_250;
            r.seconds = 95;
            let seen = replay(&r);
            assert!(
                seen.corrections.len() <= 1,
                "{pct} %, seed {seed}: {:?}",
                seen.corrections
            );
        }
    }
}
