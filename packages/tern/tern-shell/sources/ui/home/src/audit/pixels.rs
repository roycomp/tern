// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The pixel lock: every frame of the audit's scenarios drawn offscreen by the real renderer
//! (`Renderer::offscreen`, the path a lent buffer takes) and hashed, so that a change meant
//! to cost less can be shown to draw the very same pixels. A test only, run by name; it
//! needs this machine's GL, and its record holds for this machine's driver alone (it is
//! kept outside the repository, where `AUDIT_PIXELS_FILE` says).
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
//!
//! `AUDIT_PIXELS=diff AUDIT_CANDIDATE=<names>` draws every frame of the same variants twice,
//! the shipped way and the candidate's (`crate::candidate`), and prints a line for each
//! frame that differs after the word DIFF (the variant, the scenario, the part, the frame's
//! number, the pixels that differ, the largest difference of a channel of 255, the box round
//! them, where the largest is, the pixels over each of [`OVER`], and `turn` where the
//! candidate drew it as a pane's turn, `crate::once`), then the
//! frames that differ, the largest difference and the frames drawn as a turn by variant,
//! scenario and part. It fails on nothing: it says what a candidate changes, frame by frame, so that a
//! new record can be shown to differ from the old one in those frames alone.

use std::fmt::Write as _;

use tern_api::plane::Transfer;

use super::{Draws, Setup, run};
use crate::candidate::Candidate;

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
        println!("{variant}: {} frames so far", lines.len());
    }
    Ok(lines)
}

/// Every frame of every variant drawn the shipped way and `candidate`'s: a line for each
/// that differs, and the count and the largest difference by part.
fn draw_both(candidate: Candidate) -> Result<Vec<String>, String> {
    let only = std::env::var("AUDIT_VARIANT").unwrap_or_default();
    let mut lines = Vec::new();
    let mut parts_out = Vec::new();
    let (mut frames, mut differing, mut most) = (0usize, 0usize, 0u8);
    for (variant, setup, which) in variants() {
        if !variant.contains(only.as_str()) {
            continue;
        }
        let setup = Setup {
            draws: Draws::Compared,
            candidate,
            ..setup
        };
        for (scenario, parts) in run(setup, which)? {
            for (part, costs) in parts {
                let (mut n_diff, mut part_most) = (0usize, 0u8);
                let turned = costs.iter().filter(|f| f.turned).count();
                for (n, f) in costs.iter().enumerate() {
                    let Some(d) = f.diff else {
                        return Err(format!("{variant}: a frame of '{part}' was not drawn"));
                    };
                    frames += 1;
                    if d.pixels == 0 {
                        continue;
                    }
                    n_diff += 1;
                    part_most = part_most.max(d.most);
                    let area = d.area.map_or(String::new(), |a| {
                        format!("{},{} to {},{}", a[0], a[1], a[2], a[3])
                    });
                    let how = if f.turned { "\tturn" } else { "" };
                    let at = d.at.map_or(String::new(), |a| format!("{},{}", a[0], a[1]));
                    lines.push(format!(
                        "DIFF\t{variant}\t{scenario}\t{part}\t{n}\t{}\t{}\t{area}\tmost at {at}\tover {OVER:?}: {:?}{how}",
                        d.pixels, d.most, d.over
                    ));
                }
                if n_diff > 0 || turned > 0 {
                    parts_out.push(format!(
                        "PART\t{variant}\t{scenario}\t{part}\t{n_diff} of {}\t{part_most}\t{turned} as a turn",
                        costs.len()
                    ));
                }
                differing += n_diff;
                most = most.max(part_most);
            }
        }
        println!("{variant}: {frames} frames so far, {differing} differ");
    }
    lines.extend(parts_out);
    lines.push(format!(
        "pixel diff ({}): {frames} frames drawn twice, {differing} differ, by {most} of 255 at most",
        candidate.name()
    ));
    Ok(lines)
}

/// How two drawings of a frame differ: the pixels with any channel different, the largest
/// difference of a channel (of 255), and the box round them (x0, y0, x1, y1, the last
/// exclusive; rows as read back).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub pixels: u64,
    pub most: u8,
    pub area: Option<[u32; 4]>,
    /// Where the largest difference is (the first such pixel): x, y.
    pub at: Option<[u32; 2]>,
    /// The pixels with a channel different by more than each of [`OVER`].
    pub over: [u64; 3],
}

/// The differences a [`Diff`] counts pixels over, of 255.
pub const OVER: [u8; 3] = [2, 4, 8];

impl Diff {
    /// The same, of a frame's part whose first pixel is at `x`, `y`.
    fn moved(mut self, x: u32, y: u32) -> Diff {
        self.at = self.at.map(|a| [a[0] + x, a[1] + y]);
        self.area = self.area.map(|a| [a[0] + x, a[1] + y, a[2] + x, a[3] + y]);
        self
    }

    /// Both taken together.
    pub fn with(self, o: Diff) -> Diff {
        Diff {
            pixels: self.pixels + o.pixels,
            most: self.most.max(o.most),
            at: if o.most > self.most { o.at } else { self.at },
            over: [0, 1, 2].map(|i| self.over[i] + o.over[i]),
            area: match (self.area, o.area) {
                (Some(a), Some(b)) => Some([
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]),
                (a, b) => a.or(b),
            },
        }
    }
}

/// How the RGBA frames `a` and `b`, `width` pixels wide, differ. Frames of different sizes
/// differ in every pixel of the larger.
pub fn differ(a: &[u8], b: &[u8], width: u32) -> Diff {
    let row = width as usize * 4;
    if a.len() != b.len() || row == 0 {
        return Diff {
            pixels: (a.len().max(b.len()) / 4) as u64,
            most: 255,
            ..Diff::default()
        };
    }
    let mut d = Diff::default();
    for (y, (ra, rb)) in a.chunks(row).zip(b.chunks(row)).enumerate() {
        if ra == rb {
            continue;
        }
        let (pa, pb) = (ra.as_chunks::<4>().0, rb.as_chunks::<4>().0);
        for (x, (p, q)) in pa.iter().zip(pb).enumerate() {
            if p == q {
                continue;
            }
            d.pixels += 1;
            let most = p
                .iter()
                .zip(q)
                .map(|(c, e)| c.abs_diff(*e))
                .max()
                .unwrap_or(0);
            let (x, y) = (x as u32, y as u32);
            if most > d.most {
                d.most = most;
                d.at = Some([x, y]);
            }
            for (n, over) in OVER.iter().enumerate() {
                d.over[n] += u64::from(most > *over);
            }
            d.area = Some(match d.area {
                None => [x, y, x + 1, y + 1],
                Some(r) => [r[0].min(x), r[1].min(y), r[2].max(x + 1), r[3].max(y + 1)],
            });
        }
    }
    d
}

/// A frame of a pane's turn kept for a picture: which way the pane went, how far it was,
/// and the frame drawn the shipped way and the candidate's.
pub struct Kept {
    pub opening: bool,
    pub s: f32,
    /// The pane's glass in the frame: x0, y0, x1, y1.
    pub pane: [f32; 4],
    /// Whether the candidate drew it as a turn's frame.
    pub turned: bool,
    pub shipped: Vec<u8>,
    pub candidate: Vec<u8>,
}

/// Which frames of a turn [`pictures`] keeps: the nearest to each point, coming in (true)
/// or going; and the turn's frame before this one.
struct Keep {
    last: Option<Kept>,
    wanted: Vec<(bool, f32)>,
    got: Vec<Kept>,
}

thread_local! {
    static KEEP: std::cell::RefCell<Option<Keep>> = const { std::cell::RefCell::new(None) };
}

/// A compared frame of a pane's turn, `s` of the way in: kept where [`pictures`] asked for
/// it. Nothing outside that test.
pub fn seen(s: f32, pane: [f32; 4], turned: bool, shipped: &[u8], candidate: &[u8]) {
    KEEP.with_borrow_mut(|k| {
        let Some(k) = k.as_mut() else {
            return;
        };
        let before = k
            .last
            .as_ref()
            .map_or(if s < 0.5 { 0.0 } else { 1.0 }, |l| l.s);
        let opening = s > before;
        let now = Kept {
            opening,
            s,
            pane,
            turned,
            shipped: shipped.to_vec(),
            candidate: candidate.to_vec(),
        };
        let crossed = |&(way, at): &(bool, f32)| {
            way == opening
                && if way {
                    before < at && at <= s
                } else {
                    before > at && at >= s
                }
        };
        match k.wanted.iter().position(crossed) {
            Some(i) => {
                let (_, at) = k.wanted.remove(i);
                // the frame before, where it is the nearer and of the same turn
                let nearer = k
                    .last
                    .take()
                    .filter(|l| l.opening == opening && (l.s - at).abs() < (s - at).abs());
                match nearer {
                    Some(l) => {
                        k.got.push(l);
                        k.last = Some(now);
                    }
                    None => {
                        k.got.push(Kept {
                            shipped: now.shipped.clone(),
                            candidate: now.candidate.clone(),
                            ..now
                        });
                        k.last = Some(now);
                    }
                }
            }
            None => k.last = Some(now),
        }
    });
}

/// The bytes as hexadecimal digits.
fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The pictures of Settings' turn, today's beside the candidate `once`'s (`crate::once`):
/// Settings coming in at a quarter, half and three quarters of its way and going at half,
/// each frame drawn the shipped way, the candidate's, and their difference made larger by
/// the factor in its name. Printed as PNG files in hexadecimal after the word PNG and the
/// file's name, for the shell to keep (no file is written from here); and for each frame
/// how the two differ, over the frame, inside the pane's glass, over the bars and beside
/// them.
///
/// ```text
/// tools/tern/cargo.sh test --release -q -p tern-home-ui audit::pixels::pictures -- \
///     --ignored --nocapture --test-threads=1 > /abs/path/out.txt
/// ```
#[test]
#[ignore = "the pictures of Settings' turn: run by name; it needs the machine's GL"]
fn pictures() {
    turn_pictures(
        "once",
        "Settings",
        &[(true, 0.25), (true, 0.5), (true, 0.75), (false, 0.5)],
        &["opening", "closing"],
    );
}

/// The same of the setup wizard's turn onto Settings' pane (Continue on the TV), today's
/// beside the candidate `once-wizard`'s, at a quarter, half and three quarters of its way.
#[test]
#[ignore = "the pictures of the wizard's turn: run by name; it needs the machine's GL"]
fn wizard_pictures() {
    turn_pictures(
        "once-wizard",
        "setup wizard",
        &[(true, 0.25), (true, 0.5), (true, 0.75)],
        &["tv", "back"],
    );
}

/// The pictures of a turn of scenario `which`, today's beside `candidate`'s, at the points
/// `wanted` (coming in, how far); each named after the way it went (`ways`: coming in,
/// going) and how far, percent.
fn turn_pictures(candidate: &str, which: &str, wanted: &[(bool, f32)], ways: &[&str; 2]) {
    let size = (1920u32, 1080u32);
    KEEP.set(Some(Keep {
        last: None,
        wanted: wanted.to_vec(),
        got: Vec::new(),
    }));
    let setup = Setup {
        candidate: Candidate::parse(candidate).expect("the candidate"),
        ..Setup::new(Draws::Compared, size)
    };
    run(setup, &[which]).expect("the frames drawn (this needs the machine's GL)");
    let got = KEEP.take().map(|k| k.got).unwrap_or_default();
    assert_eq!(got.len(), wanted.len(), "a frame at each point of the turn");
    for k in &got {
        assert!(k.turned, "drawn from what was blurred once");
        let way = if k.opening { ways[0] } else { ways[1] };
        let name = format!("{way}-{:02.0}", k.s * 100.0);
        let whole = differ(&k.shipped, &k.candidate, size.0);
        // the difference, as large as it can be shown without its largest clipping
        let factor = (255 / u32::from(whole.most.max(1))).clamp(1, 64);
        let factor = 1u32 << factor.ilog2();
        let diff: Vec<u8> = k
            .shipped
            .iter()
            .zip(&k.candidate)
            .enumerate()
            .map(|(i, (a, b))| {
                if i % 4 == 3 {
                    255
                } else {
                    u8::try_from((u32::from(a.abs_diff(*b)) * factor).min(255)).unwrap_or(255)
                }
            })
            .collect();
        for (what, px) in [
            ("today".to_string(), &k.shipped),
            (candidate.to_string(), &k.candidate),
            (format!("difference-x{factor}"), &diff),
        ] {
            let png = crate::png::encode(size.0, size.1, px).expect("a PNG");
            println!("PNG\t{name}-{what}.png\t{}", hex(&png));
        }
        // where: the pane's glass as it is at this point of the turn, its flat inside, the
        // bars over the page, and the rest
        let pane = k.pane.map(|v| v.round() as u32);
        let inside = [pane[0] + 58, pane[1] + 58, pane[2] - 58, pane[3] - 58];
        let within = |r: [u32; 4], not: Option<[u32; 4]>| {
            let inside =
                |r: [u32; 4], x: u32, y: u32| x >= r[0] && x < r[2] && y >= r[1] && y < r[3];
            let mut d = Diff::default();
            let row = size.0 as usize * 4;
            for (py, (ra, rb)) in k
                .shipped
                .chunks(row)
                .zip(k.candidate.chunks(row))
                .enumerate()
            {
                for (px, (p, q)) in ra
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(rb.as_chunks::<4>().0)
                    .enumerate()
                {
                    let (px, py) = (px as u32, py as u32);
                    if p == q || !inside(r, px, py) || not.is_some_and(|n| inside(n, px, py)) {
                        continue;
                    }
                    d = d.with(differ(p, q, 1).moved(px, py));
                }
            }
            d
        };
        println!(
            "PICTURE\t{name}\ts {:.3}\tfactor {factor}\tthe pane's glass {pane:?}",
            k.s
        );
        let screen = [0, 0, size.0, size.1];
        for (label, r, not) in [
            ("the whole frame", screen, None),
            ("the glass's flat inside", inside, None),
            ("the glass's rim", pane, Some(inside)),
            ("outside the pane's glass", screen, Some(pane)),
        ] {
            let d = within(r, not);
            println!(
                "PICTURE\t{name}\t{label}\t{} pixels differ\tby {} at most (at {:?})\tover {OVER:?}: {:?}",
                d.pixels, d.most, d.at, d.over
            );
            // on this machine's driver: nothing outside the pane's glass, and inside it
            // no more than rounding and the page's blurred picture fading as one
            if not == Some(pane) {
                assert_eq!(d.pixels, 0, "{name}: {label}");
            }
            assert!(d.most <= 4, "{name}: {label}: by {}", d.most);
        }
    }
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
    if mode == "diff" {
        let names = std::env::var("AUDIT_CANDIDATE").unwrap_or_default();
        let candidate = Candidate::parse(&names).expect("AUDIT_CANDIDATE");
        assert_ne!(
            candidate,
            Candidate::default(),
            "AUDIT_CANDIDATE names none"
        );
        let lines = draw_both(candidate).expect("the frames drawn (this needs the machine's GL)");
        for line in &lines {
            println!("{line}");
        }
        return;
    }
    assert!(
        mode == "record" || (mode == "check" && !file.is_empty()),
        "set AUDIT_PIXELS=record, or AUDIT_PIXELS=check and AUDIT_PIXELS_FILE=<absolute path>, \
         or AUDIT_PIXELS=diff and AUDIT_CANDIDATE=<names>"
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
fn two_drawings_differ_by_pixels_the_largest_channel_and_where() {
    let mut a = vec![10u8; 4 * 8 * 4];
    assert_eq!(differ(&a, &a.clone(), 8), Diff::default());
    let mut b = a.clone();
    // pixel (2, 1): one channel by 3; pixel (5, 3): two channels, by 1 and 40
    b[(8 + 2) * 4 + 1] = 13;
    b[(3 * 8 + 5) * 4] = 11;
    b[(3 * 8 + 5) * 4 + 3] = 50;
    let d = differ(&a, &b, 8);
    assert_eq!((d.pixels, d.most), (2, 40));
    assert_eq!(d.area, Some([2, 1, 6, 4]));
    assert_eq!((d.at, d.over), (Some([5, 3]), [2, 1, 1]));
    // taken together with another frame's
    a[0] = 0;
    let e = differ(&a, &b, 8).with(Diff::default());
    assert_eq!((e.pixels, e.area), (3, Some([0, 0, 6, 4])));
    // another size: every pixel
    assert_eq!(differ(&a, &b[..64], 8).pixels, 32);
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
