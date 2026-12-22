// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Whether a subtitle fits a film, and by how much to correct its times (ADR-0021, point 7).
//! Pure: cues and numbers in, a [`Verdict`] out.
//!
//! 1. **The length** ([`span`]): its last line ends before the film does, and a full one goes on
//!    to near its end. Another film's or episode's, or one half of two, seldom passes.
//! 2. **The film's own track** ([`align`]): when the film has a full subtitle of its own, in any
//!    language, lines start at the same moments in both, whatever they say. The two are laid
//!    over each other at every offset up to [`MAX_OFFSET`] and at the ratios between the usual
//!    frame rates (a film run at 25 instead of 23.976 frames a second is 4 % shorter), and the
//!    lines that start together ([`TOLERANCE`]) counted.
//!
//! **Cautious:** the times are corrected only when the two agree strongly at one place and
//! nowhere else: at least half of all lines, far more than chance would give ([`MIN_SIGMAS`]),
//! in each quarter of the film, and clearly more than as the subtitle came
//! ([`MIN_GAIN`]). Anything less leaves it as it came ([`Verdict::Unclear`]): a good one is
//! never made worse. A shift too small to see ([`IN_TIME`]) isn't corrected either.

use super::srt::{Cue, without_adverts};

/// The largest offset looked for, in milliseconds: releases differ by logos and a recap.
pub const MAX_OFFSET: i64 = 120_000;
/// Lines that start this close to each other start together: translators cut at the same
/// moment, not at the same millisecond.
pub const TOLERANCE: i64 = 300;
/// An offset up to this is in time.
pub const IN_TIME: i64 = 250;
/// The share of the lines that must start together with the film's.
const MIN_SHARE: f64 = 0.5;
/// How many standard deviations above what chance gives.
const MIN_SIGMAS: f64 = 8.0;
/// How much larger a share a correction must reach than the subtitle does as it came.
const MIN_GAIN: f64 = 0.25;
/// Another offset further than this from the best must agree much less.
const APART: i64 = 1_500;
/// How much of the best agreement a second place may have.
const SECOND: f64 = 0.6;
/// How much of the whole share each quarter must have.
const QUARTER: f64 = 0.6;
/// The fewest lines an alignment is made from: a subtitle's, and the film's track's.
const MIN_CUES: usize = 12;
const MIN_REFERENCE: usize = 60;
/// The most of either taken: past it a track is animated signs, not lines.
const MAX_REFERENCE: usize = 8_000;
/// A bin of the count of differences, in milliseconds.
const BIN: i64 = 100;

/// How far past the film's end a last line may end.
const END_MARGIN: i64 = 10_000;
/// The share of the film a full subtitle's last line must reach (the credits come after it).
const MIN_REACH: f64 = 0.65;
/// The fewest lines of a full subtitle of a film longer than [`SHORT`].
const MIN_FULL: usize = 10;
const SHORT: i64 = 15 * 60_000;

/// The film's times over the subtitle's, between the usual frame rates (23.976, 24, 25).
const RATIOS: [f64; 7] = [
    1.0,
    1001.0 / 1000.0,
    1000.0 / 1001.0,
    // made for 25, the film runs at 23.976 or at 24
    25.0 * 1001.0 / 24_000.0,
    25.0 / 24.0,
    // made for 23.976 or 24, the film runs at 25
    24_000.0 / 1001.0 / 25.0,
    24.0 / 25.0,
];

/// A change to a subtitle's times: `t * ratio + shift`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub shift: i64,
    pub ratio: f64,
}

impl Change {
    pub fn is_rate(&self) -> bool {
        self.ratio != 1.0
    }

    fn apply(&self, t: i64) -> i64 {
        (t as f64 * self.ratio).round() as i64 + self.shift
    }
}

/// What the check found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// In time with the film's own track as it came.
    InTime,
    /// In time with it once changed so.
    Correct(Change),
    /// Nothing to compare with.
    NotCompared,
    /// Compared, and they don't agree clearly anywhere.
    Unclear,
    /// It isn't this film's, or this cut's.
    Unfit,
}

/// What the check knows of the film and of the subtitle.
#[derive(Clone, Copy, Debug)]
pub struct About<'a> {
    /// The film's length, in milliseconds, when known.
    pub duration: Option<i64>,
    /// The starts of the lines of the film's own full track, in milliseconds.
    pub reference: Option<&'a [i64]>,
    /// The subtitle holds the forced lines only.
    pub forced: bool,
    /// The provider knows it as this very file's.
    pub hash_match: bool,
}

/// Whether `cues` (in the order of their starts) fit the film.
pub fn check(cues: &[Cue], film: &About<'_>) -> Verdict {
    let lines = without_adverts(cues);
    if lines.is_empty() {
        return Verdict::Unfit;
    }
    let starts: Vec<i64> = lines.iter().map(|c| c.start).collect();
    let found = align(&starts, film.reference.unwrap_or_default(), film.duration);
    let change = match found {
        Verdict::Correct(c) => c,
        Verdict::InTime | Verdict::NotCompared | Verdict::Unclear | Verdict::Unfit => Change {
            shift: 0,
            ratio: 1.0,
        },
    };
    let last = lines.iter().map(|c| c.end).max().unwrap_or(0);
    if span(change.apply(last), lines.len(), film) {
        found
    } else {
        Verdict::Unfit
    }
}

/// Whether a subtitle whose last of `lines` ends at `last` is as long as the film.
fn span(last: i64, lines: usize, film: &About<'_>) -> bool {
    let Some(duration) = film.duration.filter(|d| *d > 0) else {
        return true;
    };
    if last > duration + END_MARGIN {
        return false;
    }
    // forced lines may all be at the start, and a fingerprint knows a film without words
    film.forced
        || film.hash_match
        || duration < SHORT
        || (lines >= MIN_FULL && last as f64 >= duration as f64 * MIN_REACH)
}

/// The film's own track as it can be compared: its starts in order, each once; none when it has
/// too few or too many, or doesn't cover the film (a forced track, a sample).
fn usable(reference: &[i64], duration: Option<i64>) -> Option<Vec<i64>> {
    let mut r: Vec<i64> = reference.iter().copied().filter(|t| *t >= 0).collect();
    r.sort_unstable();
    // two lines on the screen at once are two events of one moment
    r.dedup_by_key(|t| *t / 50);
    let (first, last) = (*r.first()?, *r.last()?);
    let covers = duration.is_none_or(|d| (last - first) as f64 >= d as f64 * 0.5);
    ((MIN_REFERENCE..=MAX_REFERENCE).contains(&r.len()) && covers).then_some(r)
}

/// How many of `starts`, changed by `c`, start together with one of `reference`; and the
/// differences left (the reference's start less the line's).
fn together(starts: &[i64], reference: &[i64], c: Change) -> (Vec<bool>, Vec<i64>) {
    let mut left = Vec::new();
    let hits = starts
        .iter()
        .map(|s| {
            let t = c.apply(*s);
            let i = reference.partition_point(|r| *r < t);
            let near = [i.checked_sub(1), Some(i)]
                .into_iter()
                .flatten()
                .filter_map(|i| reference.get(i))
                .map(|r| r - t)
                .min_by_key(|d| d.abs())
                .filter(|d| d.abs() <= TOLERANCE);
            if let Some(d) = near {
                left.push(d);
            }
            near.is_some()
        })
        .collect();
    (hits, left)
}

fn share(hits: &[bool]) -> f64 {
    hits.iter().filter(|h| **h).count() as f64 / hits.len().max(1) as f64
}

/// The offset at which most of `starts` times `ratio` meet the reference, from a count of all
/// their differences; and the best share further than [`APART`] from it.
fn peak(starts: &[i64], reference: &[i64], ratio: f64) -> (Change, f64) {
    let bins = usize::try_from(2 * MAX_OFFSET / BIN + 1).unwrap_or(0);
    let mut count = vec![0u32; bins];
    let scale = Change { shift: 0, ratio };
    for s in starts {
        let t = scale.apply(*s);
        let from = reference.partition_point(|r| *r < t - MAX_OFFSET);
        for r in reference[from..]
            .iter()
            .take_while(|r| **r <= t + MAX_OFFSET)
        {
            let bin = usize::try_from((r - t + MAX_OFFSET) / BIN).unwrap_or(0);
            if let Some(c) = count.get_mut(bin) {
                *c += 1;
            }
        }
    }
    // the differences around a bin's middle, all within the tolerance (half a bin more on
    // either side)
    let wide = usize::try_from(TOLERANCE / BIN - 1).unwrap_or(1);
    let sums: Vec<u32> = (0..bins)
        .map(|i| {
            count[i.saturating_sub(wide)..(i + wide + 1).min(bins)]
                .iter()
                .sum()
        })
        .collect();
    let at = |i: usize| i64::try_from(i).unwrap_or(0) * BIN - MAX_OFFSET + BIN / 2;
    // of equal ones, the smallest correction
    let best = (0..bins)
        .max_by_key(|i| (sums[*i], std::cmp::Reverse(at(*i).abs())))
        .unwrap_or(0);
    let second = (0..bins)
        .filter(|i| (at(*i) - at(best)).abs() > APART)
        .max_by_key(|i| sums[*i]);
    let of = |i: usize| Change {
        shift: at(i),
        ratio,
    };
    let second = second.map_or(0.0, |i| share(&together(starts, reference, of(i)).0));
    (of(best), second)
}

/// `c` moved by what its lines still differ by in the middle.
fn refined(starts: &[i64], reference: &[i64], c: Change) -> Change {
    let mut left = together(starts, reference, c).1;
    left.sort_unstable();
    let middle = left.get(left.len() / 2).copied().unwrap_or(0);
    Change {
        shift: c.shift + middle,
        ..c
    }
}

/// `starts` (a subtitle's lines, in order) against the film's own track.
fn align(starts: &[i64], reference: &[i64], duration: Option<i64>) -> Verdict {
    if starts.len() < MIN_CUES {
        return Verdict::NotCompared;
    }
    let Some(reference) = usable(reference, duration) else {
        return Verdict::NotCompared;
    };
    let as_it_came = share(
        &together(
            starts,
            &reference,
            Change {
                shift: 0,
                ratio: 1.0,
            },
        )
        .0,
    );
    let mut best: Option<(Change, Vec<bool>, f64)> = None;
    for ratio in RATIOS {
        let (c, second) = peak(starts, &reference, ratio);
        // twice: the first moves it to where more lines meet
        let c = refined(starts, &reference, c);
        let c = refined(starts, &reference, c);
        let hits = together(starts, &reference, c).0;
        // of ratios as good as each other the first: none
        if best
            .as_ref()
            .is_none_or(|(_, h, _)| share(&hits) > share(h) + 0.02)
        {
            best = Some((c, hits, second));
        }
    }
    let Some((change, hits, second)) = best else {
        return Verdict::Unclear;
    };
    let s = share(&hits);
    let n = hits.len() as f64;
    // the share of the film's time that is within the tolerance of a line of its own track
    let length = (reference[reference.len() - 1] - reference[0]).max(1) as f64;
    let chance = (reference.len() as f64 * 2.0 * TOLERANCE as f64 / length).min(1.0);
    let sigma = (chance * (1.0 - chance) / n).sqrt();
    let clear = s >= MIN_SHARE && sigma > 0.0 && (s - chance) / sigma >= MIN_SIGMAS;
    let alone = second <= s * SECOND;
    let quarters = hits.len() < 4 * MIN_CUES
        || hits
            .chunks(hits.len().div_ceil(4))
            .all(|q| share(q) >= s * QUARTER);
    if !(clear && alone && quarters) {
        return Verdict::Unclear;
    }
    if !change.is_rate() && change.shift.abs() <= IN_TIME {
        return Verdict::InTime;
    }
    if s - as_it_came < MIN_GAIN {
        return Verdict::Unclear;
    }
    Verdict::Correct(change)
}

/// `cues` with their times changed; those that would end before the film starts are dropped.
pub fn corrected(cues: &[Cue], change: Change) -> Vec<Cue> {
    cues.iter()
        .map(|c| Cue {
            start: change.apply(c.start).max(0),
            end: change.apply(c.end),
            text: c.text.clone(),
        })
        .filter(|c| c.end > c.start)
        .collect()
}

#[cfg(test)]
mod tests;
