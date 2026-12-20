// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The pixel lock: every frame of the audit's scenarios drawn offscreen by the real renderer
//! (`Renderer::offscreen`, the path a lent buffer takes) and hashed, so that a change meant
//! to cost less can be shown to draw the very same pixels. A test only, run by name; it
//! needs this machine's GL, and its record holds for this machine's driver alone (it is
//! kept under `docs/logs/`, which git ignores).
//!
//! ```text
//! AUDIT_PIXELS=record tools/tern/cargo.sh test --release -q -p tern-home-ui \
//!     audit::pixels::lock -- --ignored --nocapture --test-threads=1 \
//!     | sed -n 's/^LOCK\t//p' > /abs/path
//! AUDIT_PIXELS=check AUDIT_PIXELS_FILE=/abs/path ... (the same, without the sed)
//! ```
//!
//! `record` prints a line a frame after the word LOCK (the variant, the scenario, the part,
//! the frame's number in its part, the hash), for the shell to keep: the test itself writes
//! no file (nothing in Tern's sources does outside the core's allow-list,
//! `core/tern-core/tests/no_writes.rs`). `check` reads the record, draws the frames again
//! and fails on the first frame count or hash that differs, naming where. `AUDIT_ONLY` and
//! `AUDIT_VARIANT` (substrings) narrow a run; a narrowed check compares only what it drew.

use std::fmt::Write as _;

use tern_api::plane::Transfer;

use super::{Draws, Setup, run};

/// A frame's pixels as one number: FNV-1a over 8-byte words, then mixed.
pub fn hash(px: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ px.len() as u64;
    let (words, rest) = px.as_chunks::<8>();
    for w in words {
        h = (h ^ u64::from_le_bytes(*w)).wrapping_mul(0x0000_0100_0000_01b3);
        h = h.rotate_left(23);
    }
    for b in rest {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^ (h >> 33)
}

/// A variant: its name, how the rig is set up, and the scenarios it runs (all when empty).
type Variant = (&'static str, Setup, &'static [&'static str]);

const FEW: &[&str] = &["Home", "Details", "Settings", "player's overlay"];
const FEWER: &[&str] = &["Home", "Settings", "player's overlay"];

fn variants() -> Vec<Variant> {
    let base = Setup::new(Draws::Hashed, (1920, 1080));
    let frost = |f: i64| Setup {
        frost: Some(f),
        ..base
    };
    vec![
        ("sdr-1080", base, &[]),
        (
            "sdr-2160",
            Setup {
                size: (3840, 2160),
                ..base
            },
            FEW,
        ),
        (
            "pq-1080",
            Setup {
                transfer: Transfer::Pq,
                ..base
            },
            FEWER,
        ),
        (
            "hlg-1080",
            Setup {
                transfer: Transfer::Hlg,
                ..base
            },
            FEWER,
        ),
        (
            "blur-off-1080",
            Setup {
                blur: false,
                ..base
            },
            FEW,
        ),
        ("frost-0-1080", frost(0), FEWER),
        ("frost-20-1080", frost(20), FEW),
        ("frost-40-1080", frost(40), FEW),
        ("frost-60-1080", frost(60), FEW),
        ("frost-100-1080", frost(100), FEWER),
    ]
}

/// Every frame of every variant, a line each.
fn draw() -> Result<Vec<String>, String> {
    let only = std::env::var("AUDIT_VARIANT").unwrap_or_default();
    let mut lines = Vec::new();
    for (variant, setup, which) in variants() {
        if !variant.contains(only.as_str()) {
            continue;
        }
        for (scenario, parts) in run(setup, which)? {
            for (part, frames) in parts {
                for (n, f) in frames.iter().enumerate() {
                    let Some(h) = f.hash else {
                        return Err(format!("{variant}: a frame of '{part}' was not drawn"));
                    };
                    lines.push(format!("{variant}\t{scenario}\t{part}\t{n}\t{h:016x}"));
                }
            }
        }
        eprintln!("{variant}: {} frames so far", lines.len());
    }
    Ok(lines)
}

/// A line's place (all but its hash).
fn place(line: &str) -> &str {
    line.rsplit_once('\t').map_or(line, |(p, _)| p)
}

/// What differs between the record and what was drawn now, over the parts drawn now.
fn compare(record: &[String], now: &[String]) -> (usize, String) {
    let mut out = String::new();
    let mut wrong = 0;
    // the part of a place: variant, scenario, part (without the frame's number)
    let part = |l: &str| place(place(l)).to_string();
    let drawn: std::collections::BTreeSet<String> = now.iter().map(|l| part(l)).collect();
    let was: std::collections::BTreeMap<&str, &str> = record
        .iter()
        .filter(|l| drawn.contains(&part(l)))
        .filter_map(|l| l.rsplit_once('\t'))
        .collect();
    let is: std::collections::BTreeMap<&str, &str> =
        now.iter().filter_map(|l| l.rsplit_once('\t')).collect();
    for (p, h) in &is {
        match was.get(p) {
            Some(w) if w == h => {}
            Some(w) => {
                wrong += 1;
                if wrong <= 40 {
                    let _ = writeln!(out, "DIFFERS {p}: was {w}, is {h}");
                }
            }
            None => {
                wrong += 1;
                if wrong <= 40 {
                    let _ = writeln!(out, "NEW FRAME {p} (not in the record)");
                }
            }
        }
    }
    for p in was.keys() {
        if !is.contains_key(p) {
            wrong += 1;
            if wrong <= 40 {
                let _ = writeln!(out, "MISSING FRAME {p} (in the record, not drawn now)");
            }
        }
    }
    (wrong, out)
}

/// The lock itself (the module's description).
#[test]
#[ignore = "the pixel lock: run by name, with AUDIT_PIXELS (and AUDIT_PIXELS_FILE to check)"]
fn lock() {
    let mode = std::env::var("AUDIT_PIXELS").unwrap_or_default();
    let file = std::env::var("AUDIT_PIXELS_FILE").unwrap_or_default();
    assert!(
        mode == "record" || (mode == "check" && !file.is_empty()),
        "set AUDIT_PIXELS=record, or AUDIT_PIXELS=check and AUDIT_PIXELS_FILE=<absolute path>"
    );
    let now = draw().expect("the frames drawn (this needs the machine's GL)");
    if mode == "record" {
        // printed, for the shell to keep: no file is written from here
        for line in &now {
            println!("LOCK\t{line}");
        }
        println!("pixel lock: {} frames recorded", now.len());
        return;
    }
    let text = std::fs::read_to_string(&file).expect("the record read");
    let record: Vec<String> = text.lines().map(str::to_string).collect();
    let (wrong, what) = compare(&record, &now);
    println!(
        "pixel lock: {} frames drawn, {wrong} differ from {file}",
        now.len()
    );
    print!("{what}");
    assert_eq!(wrong, 0, "frames differ from the record");
}

#[test]
fn the_hash_tells_frames_apart_and_a_comparison_names_what_differs() {
    let a = vec![7u8; 4 * 64];
    let mut b = a.clone();
    b[200] = 8;
    assert_eq!(hash(&a), hash(&a.clone()));
    assert_ne!(hash(&a), hash(&b));
    assert_ne!(hash(&a[..252]), hash(&a));
    let line = |part: &str, n: u32, h: u64| format!("v\ts\t{part}\t{n}\t{h:016x}");
    let record = vec![line("p", 0, 1), line("p", 1, 2), line("q", 0, 3)];
    // the same frames: nothing; a part not drawn now is not compared
    assert_eq!(compare(&record, &record[..2]).0, 0);
    // a hash that differs, a frame more, a frame less
    let (n, what) = compare(&record, &[line("p", 0, 1), line("p", 1, 9)]);
    assert_eq!(n, 1);
    assert!(what.contains("DIFFERS v\ts\tp\t1"));
    let now = [line("p", 0, 1), line("p", 1, 2), line("p", 2, 5)];
    assert_eq!(compare(&record, &now).0, 1);
    assert_eq!(compare(&record, &[line("p", 0, 1)]).0, 1);
}
