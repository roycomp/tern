// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;

/// The fixtures (fixtures/make.py made them with segno 1.6.6): name and text.
const FIXTURES: [(&str, &str); 17] = [
    ("hello", include_str!("fixtures/hello.txt")),
    ("example", include_str!("fixtures/example.txt")),
    ("setup-v4", include_str!("fixtures/setup-v4.txt")),
    ("setup-v6", include_str!("fixtures/setup-v6.txt")),
    ("utf8", include_str!("fixtures/utf8.txt")),
    ("v7", include_str!("fixtures/v7.txt")),
    ("v8", include_str!("fixtures/v8.txt")),
    ("v9", include_str!("fixtures/v9.txt")),
    ("v10", include_str!("fixtures/v10.txt")),
    ("hello-mask0", include_str!("fixtures/hello-mask0.txt")),
    ("hello-mask1", include_str!("fixtures/hello-mask1.txt")),
    ("hello-mask2", include_str!("fixtures/hello-mask2.txt")),
    ("hello-mask3", include_str!("fixtures/hello-mask3.txt")),
    ("hello-mask4", include_str!("fixtures/hello-mask4.txt")),
    ("hello-mask5", include_str!("fixtures/hello-mask5.txt")),
    ("hello-mask6", include_str!("fixtures/hello-mask6.txt")),
    ("hello-mask7", include_str!("fixtures/hello-mask7.txt")),
];

struct Fixture {
    data: Vec<u8>,
    version: u8,
    mask: u8,
    rows: Vec<String>,
}

fn fixture(text: &str) -> Fixture {
    let mut lines = text.lines();
    let hex = lines
        .next()
        .and_then(|l| l.strip_prefix("; data "))
        .expect("data line");
    let data = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
        .collect();
    let head: Vec<&str> = lines
        .next()
        .expect("version line")
        .split_whitespace()
        .collect();
    assert_eq!((head[1], head[3]), ("version", "mask"));
    Fixture {
        data,
        version: head[2].parse().expect("version"),
        mask: head[4].parse().expect("mask"),
        rows: lines.map(str::to_string).collect(),
    }
}

fn rows(qr: &Qr) -> Vec<String> {
    (0..qr.size())
        .map(|y| {
            (0..qr.size())
                .map(|x| if qr.dark(x, y) { '#' } else { '.' })
                .collect()
        })
        .collect()
}

#[test]
fn every_fixture_is_matched_module_for_module_with_its_mask() {
    for (name, text) in FIXTURES {
        let f = fixture(text);
        let qr = encode_with(&f.data, None, Some(f.mask)).expect(name);
        assert_eq!(qr.version(), f.version, "{name}: version");
        assert_eq!(qr.size(), f.rows.len(), "{name}: size");
        let ours = rows(&qr);
        for (y, (a, b)) in ours.iter().zip(&f.rows).enumerate() {
            assert_eq!(a, b, "{name}: row {y}");
        }
    }
}

#[test]
fn the_fixtures_cover_every_mask_and_version_shape() {
    let fs: Vec<Fixture> = FIXTURES.iter().map(|(_, t)| fixture(t)).collect();
    for m in 0..8 {
        assert!(fs.iter().any(|f| f.mask == m), "mask {m}");
    }
    // one block, two blocks, four, five with long ones; version information; the 16-bit count
    for v in [1, 2, 4, 7, 8, 9, 10] {
        assert!(fs.iter().any(|f| f.version == v), "version {v}");
    }
}

#[test]
fn the_mask_chosen_scores_lowest_of_the_eight() {
    for (name, text) in FIXTURES {
        let f = fixture(text);
        let chosen = encode(&f.data).expect(name);
        let scores: Vec<u32> = (0..8)
            .map(|m| {
                let qr = encode_with(&f.data, None, Some(m)).expect(name);
                penalty(qr.modules(), qr.size())
            })
            .collect();
        let best = scores.iter().copied().min().expect("eight");
        let first = scores.iter().position(|&s| s == best).expect("one") as u8;
        assert_eq!(chosen.mask(), first, "{name}: {scores:?}");
        assert_eq!(chosen.version(), f.version, "{name}");
        // the rest of the symbol is the forced mask's
        assert_eq!(chosen, encode_with(&f.data, None, Some(first)).expect(name));
    }
}

#[test]
fn the_penalty_rules_score_as_the_standard_says() {
    // rule 1: a run of 7 scores 3 + 2; rule 3 needs 4 light on one side
    assert_eq!(runs(&[true; 7]), 5);
    assert_eq!(runs(&[true, true, true, true, false, true]), 0);
    let p = [true, false, true, true, true, false, true];
    let mut line = vec![false; 4];
    line.extend(p);
    assert_eq!(finder_like(&line), 40);
    // at the edge, outside counts as light
    assert_eq!(finder_like(&p), 40);
    let mut boxed = vec![true, false, true, false];
    boxed.extend(p);
    boxed.extend([true, false, true, false]);
    assert_eq!(finder_like(&boxed), 0);
    // rule 4: all light is 50 % off: 10 × 10; rule 2 on a 2 × 2 of one colour
    assert_eq!(penalty(&[false; 4], 2), 3 + 100);
}

#[test]
fn the_version_is_the_smallest_that_holds_the_data() {
    let caps: Vec<usize> = (1..=MAX_VERSION).map(capacity).collect();
    assert_eq!(caps, [14, 26, 42, 62, 84, 106, 122, 152, 180, 213]);
    assert_eq!(MAX_BYTES, capacity(MAX_VERSION));
    for (v, &cap) in caps.iter().enumerate() {
        let qr = encode(&vec![b'a'; cap]).expect("fits");
        assert_eq!(usize::from(qr.version()), v + 1);
        assert_eq!(qr.size(), 21 + 4 * v);
        assert_eq!(qr.modules().len(), qr.size() * qr.size());
    }
    assert_eq!(encode(&[0; MAX_BYTES + 1]), Err(QrError::TooLong));
    assert_eq!(encode_with(b"a", Some(0), None), Err(QrError::BadChoice));
    assert_eq!(encode_with(b"a", None, Some(8)), Err(QrError::BadChoice));
    assert_eq!(encode_with(&[0; 20], Some(1), None), Err(QrError::TooLong));
    assert!(encode(b"").is_ok());
}
