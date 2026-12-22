// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;

/// Numbers that look random and are the same each run (xorshift).
struct Dice(u64);

impl Dice {
    fn up_to(&mut self, n: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        i64::try_from(self.0 % n.unsigned_abs().max(1)).unwrap_or(0)
    }
}

const FILM: i64 = 100 * 60_000;

/// The moments someone starts to speak in a film: irregular, some close, some far apart.
fn speech(seed: u64) -> Vec<i64> {
    let mut d = Dice(seed);
    let mut t = 45_000;
    let mut out = Vec::new();
    while t < FILM - 8 * 60_000 {
        out.push(t);
        t += 1_200 + d.up_to(5_000);
        if d.up_to(20) == 0 {
            t += d.up_to(60_000);
        }
    }
    out
}

/// A translation of those lines: `kept` of 100 at about the same moment (within `jitter`), some
/// split in two, others left out.
fn translation(speech: &[i64], seed: u64, kept: i64, jitter: i64) -> Vec<Cue> {
    let mut d = Dice(seed);
    let mut out = Vec::new();
    for s in speech {
        if d.up_to(100) >= kept {
            continue;
        }
        let start = s + d.up_to(2 * jitter + 1) - jitter;
        out.push(line(start));
        if d.up_to(8) == 0 {
            out.push(line(start + 1_100));
        }
    }
    out
}

fn line(start: i64) -> Cue {
    Cue {
        start,
        end: start + 1_000,
        text: "line".into(),
    }
}

/// The subtitle as it is before `change` puts it in time.
fn before(cues: &[Cue], change: Change) -> Vec<Cue> {
    let back = |t: i64| ((t - change.shift) as f64 / change.ratio).round() as i64;
    cues.iter()
        .map(|c| Cue {
            start: back(c.start),
            end: back(c.end),
            text: c.text.clone(),
        })
        .collect()
}

fn about(reference: &[i64]) -> About<'_> {
    About {
        duration: Some(FILM),
        reference: Some(reference),
        forced: false,
        hash_match: false,
    }
}

fn shift(shift: i64) -> Change {
    Change { shift, ratio: 1.0 }
}

#[test]
fn one_in_time_is_left_as_it_came() {
    for seed in 1..=20 {
        let film = speech(seed);
        for (kept, jitter) in [(100, 0), (90, 150), (80, 250)] {
            let t = translation(&film, seed + 100, kept, jitter);
            assert_eq!(
                check(&t, &about(&film)),
                Verdict::InTime,
                "{seed} {kept} {jitter}"
            );
            // off by less than anyone sees
            let near = before(&t, shift(150));
            assert_eq!(check(&near, &about(&film)), Verdict::InTime);
        }
    }
}

#[test]
fn a_shift_is_found_and_corrected() {
    for (seed, by) in [
        (1, 800),
        (2, -1_500),
        (3, 12_340),
        (4, -41_000),
        (5, 90_000),
        (6, 400),
    ] {
        let film = speech(seed);
        let t = translation(&film, seed + 7, 90, 150);
        let off = before(&t, shift(by));
        let Verdict::Correct(c) = check(&off, &about(&film)) else {
            panic!("{seed}: {:?}", check(&off, &about(&film)));
        };
        assert!(!c.is_rate());
        assert!((c.shift - by).abs() <= 100, "{by}: {}", c.shift);
        // corrected, it is in time, and nothing is left to correct
        assert_eq!(check(&corrected(&off, c), &about(&film)), Verdict::InTime);
    }
}

#[test]
fn each_frame_rate_s_ratio_is_found_and_corrected() {
    for (i, ratio) in RATIOS.into_iter().enumerate().skip(1) {
        let seed = i as u64 + 30;
        let film = speech(seed);
        let t = translation(&film, seed + 7, 90, 150);
        for by in [0, 3_000, -9_000] {
            let off = before(&t, Change { shift: by, ratio });
            let Verdict::Correct(c) = check(&off, &about(&film)) else {
                panic!("{ratio} {by}: {:?}", check(&off, &about(&film)));
            };
            assert_eq!(c.ratio, ratio, "{by}");
            assert!((c.shift - by).abs() <= 150, "{by}: {}", c.shift);
            assert_eq!(check(&corrected(&off, c), &about(&film)), Verdict::InTime);
        }
    }
}

/// Another film's, another episode's: they agree by chance only, and nothing is changed.
#[test]
fn another_film_s_is_unclear_and_never_corrected() {
    for seed in 1..=40 {
        let film = speech(seed);
        let other = translation(&speech(seed + 1000), seed, 95, 100);
        assert_eq!(check(&other, &about(&film)), Verdict::Unclear, "{seed}");
        // few lines agree by chance more easily
        let few: Vec<Cue> = other.iter().step_by(30).cloned().collect();
        let forced = About {
            forced: true,
            ..about(&film)
        };
        assert!(few.len() >= MIN_CUES);
        assert_eq!(check(&few, &forced), Verdict::Unclear, "{seed}");
    }
}

/// Another cut: in time up to a scene the film doesn't have. No one shift is right for all of
/// it, so none is made.
#[test]
fn another_cut_is_unclear() {
    for seed in 1..=20 {
        let film = speech(seed);
        let mut t = translation(&film, seed + 7, 90, 100);
        let half = t.len() / 2;
        for c in &mut t[half..] {
            c.start += 40_000;
            c.end += 40_000;
        }
        assert_eq!(check(&t, &about(&film)), Verdict::Unclear, "{seed}");
    }
}

/// A translation that shares too few moments with the film's track: left as it came.
#[test]
fn a_loose_agreement_corrects_nothing() {
    let film = speech(3);
    let mut t = before(&translation(&film, 9, 90, 100), shift(5_000));
    let mut d = Dice(77);
    for c in &mut t {
        if d.up_to(100) < 65 {
            let by = 700 + d.up_to(1_500);
            c.start += by;
            c.end += by;
        }
    }
    t.sort_by_key(|c| c.start);
    assert_eq!(check(&t, &about(&film)), Verdict::Unclear);
}

/// The forced lines are among the full track's: enough of them are corrected, a few not.
#[test]
fn forced_lines_against_the_full_track() {
    let film = speech(11);
    let all = translation(&film, 12, 100, 80);
    let forced: Vec<Cue> = all.iter().step_by(40).cloned().collect();
    assert!((MIN_CUES..60).contains(&forced.len()), "{}", forced.len());
    let a = About {
        forced: true,
        ..about(&film)
    };
    assert_eq!(check(&forced, &a), Verdict::InTime);
    let Verdict::Correct(c) = check(&before(&forced, shift(20_000)), &a) else {
        panic!("not found");
    };
    assert!((c.shift - 20_000).abs() <= 100);
    let few: Vec<Cue> = forced[..MIN_CUES - 1].to_vec();
    assert_eq!(
        check(&before(&few, shift(20_000)), &a),
        Verdict::NotCompared
    );
}

#[test]
fn a_track_that_can_t_be_compared_with() {
    let film = speech(5);
    let t = translation(&film, 6, 90, 100);
    let verdict = |r: &[i64]| check(&t, &about(r));
    assert_eq!(verdict(&[]), Verdict::NotCompared);
    assert_eq!(verdict(&film[..MIN_REFERENCE - 1]), Verdict::NotCompared);
    // it covers the start only
    assert_eq!(verdict(&film[..200]), Verdict::NotCompared);
    // signs drawn a frame at a time
    let signs: Vec<i64> = (0..20_000).map(|i| i * 290).collect();
    assert_eq!(verdict(&signs), Verdict::NotCompared);
    // one moment many times, and times before the start
    let mut odd = vec![-5, i64::MIN];
    odd.extend(film.iter().flat_map(|t| [*t, *t, *t]));
    assert_eq!(verdict(&odd), Verdict::InTime);
    let none = About {
        reference: None,
        ..about(&[])
    };
    assert_eq!(check(&t, &none), Verdict::NotCompared);
}

#[test]
fn the_length() {
    let full =
        |last: i64| -> Vec<Cue> { (1..=100).map(|i| line(last * i / 100 - 1_000)).collect() };
    let a = About {
        reference: None,
        ..about(&[])
    };
    let fits = |cues: &[Cue], a: &About<'_>| check(cues, a) != Verdict::Unfit;
    assert!(fits(&full(FILM - 5 * 60_000), &a));
    assert!(fits(&full(FILM + 9_000), &a), "a last line a little long");
    assert!(!fits(&full(FILM + 11_000), &a), "a longer film's");
    assert!(!fits(&full(FILM / 2), &a), "the first half of two");
    assert!(!fits(&full(FILM * 10)[..5], &a), "too few lines");
    // an advertisement after the end doesn't count, nor one alone
    let mut ad = full(FILM - 5 * 60_000);
    ad.push(Cue {
        text: "www.example.org".into(),
        ..line(FILM * 2)
    });
    assert!(fits(&ad, &a));
    assert!(!fits(&ad[100..], &a));
    // the fingerprint knows a film whose last half has no word; forced lines may be few
    let few = &full(FILM / 2)[..4];
    assert!(fits(
        few,
        &About {
            hash_match: true,
            ..a
        }
    ));
    assert!(fits(few, &About { forced: true, ..a }));
    assert!(!fits(
        &full(FILM * 2),
        &About {
            hash_match: true,
            forced: true,
            ..a
        }
    ));
    // a film whose length isn't known, and one too short to say
    assert!(fits(
        &full(FILM * 2),
        &About {
            duration: None,
            ..a
        }
    ));
    assert!(
        fits(
            few,
            &About {
                duration: Some(9 * 60_000),
                ..a
            }
        ) == (few[3].end <= 9 * 60_000 + END_MARGIN)
    );
}

/// A subtitle for 25 frames a second is too short for the film until it is corrected, and one
/// for 23.976 too long for a film at 25: the length is looked at once the times are right.
#[test]
fn the_length_after_the_correction() {
    let film = speech(8);
    let t = translation(&film, 9, 95, 80);
    let last = film[film.len() - 1];
    let a = About {
        duration: Some(last + 3_000),
        ..about(&film)
    };
    let slow = Change {
        shift: 0,
        ratio: 24.0 / 25.0,
    };
    let off = before(&t, slow);
    assert!(off[off.len() - 1].end > last + 3_000 + END_MARGIN);
    assert!(matches!(check(&off, &a), Verdict::Correct(c) if c.ratio == slow.ratio));
}

#[test]
fn a_correction_keeps_to_the_film_s_start() {
    let cues = [line(1_000), line(5_000), line(9_000)];
    let out = corrected(&cues, shift(-5_500));
    assert_eq!(
        out.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(),
        [(0, 500), (3_500, 4_500)]
    );
}

/// The work for the longest inputs taken stays small enough for the Pi's background.
#[test]
fn the_largest_inputs() {
    let film: Vec<i64> = (0..8_000).map(|i| i * 700 + (i * i) % 311).collect();
    let cues: Vec<Cue> = (0..20_000).map(|i| line(i * 280 + (i * i) % 97)).collect();
    let a = About {
        duration: Some(5_700_000),
        ..about(&film)
    };
    assert_ne!(check(&cues, &a), Verdict::InTime);
}
