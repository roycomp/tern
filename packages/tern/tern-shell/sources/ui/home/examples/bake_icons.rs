// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Bakes the icons Home draws, from Phosphor's SVG files (github.com/phosphor-icons/core,
//! `assets/regular/` and `assets/fill/`; MIT, `data/LICENSE-icons.txt`), into a glyph file
//! of the same layout as the text's (`examples/bake_font.rs` says it; read by `src/text.rs`):
//! run on a developer's machine, never in the program, so the program carries no SVG parser,
//! only the icons' outlines.
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-home-ui --example bake_icons -- <phosphor assets dir> <out.glyphs>
//! ```
//!
//! Each icon is one `<path>` on a 256-unit square (`viewBox="0 0 256 256"`, filled nonzero).
//! Its path data (every SVG command: lines, quadratic and cubic curves, their smooth forms,
//! elliptical arcs) is made into TrueType-style contours: lines as they are, a cubic curve
//! split into quadratic ones within [`TOLERANCE`], an arc into cubic quarters first. The
//! square becomes an em of 1024 units, y up, its foot on the baseline; the regular weight at
//! U+E000 on, the fill weight at U+E100 on, in the order of [`ICONS`] (`src/text.rs`'s
//! `Icon`). No kerning.

use std::process::ExitCode;

/// The icons, in the order of `src/text.rs`'s `Icon`: Phosphor's names.
const ICONS: [&str; 11] = [
    "magnifying-glass",
    "film-slate",
    "television-simple",
    "compass",
    "gear-six",
    "power",
    "play",
    "pause",
    "caret-up",
    "caret-down",
    "caret-left",
];

const REGULAR_AT: u32 = 0xe000;
const FILL_AT: u32 = 0xe100;
/// Font units per SVG unit: 256 → 1024.
const SCALE: f64 = 4.0;
const EM: u16 = 1024;
/// How far a quadratic curve may stray from the cubic it stands for, in SVG units (1/256 of
/// the icon: a hundredth of a pixel at the sizes Home draws).
const TOLERANCE: f64 = 0.02;

type P = (f64, f64);

#[derive(Clone, Copy, Debug)]
enum Seg {
    Line(P),
    Quad(P, P),
    Cubic(P, P, P),
}

/// A subpath: its start and its segments.
type Sub = (P, Vec<Seg>);

/// The path data's tokens: commands and numbers.
struct Lexer<'a> {
    s: &'a [u8],
    at: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self
            .s
            .get(self.at)
            .is_some_and(|c| c.is_ascii_whitespace() || *c == b',')
        {
            self.at += 1;
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.at)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.at += 1;
            return Some(c);
        }
        None
    }

    fn at_number(&mut self) -> bool {
        self.skip();
        self.s
            .get(self.at)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.'))
    }

    fn number(&mut self) -> Result<f64, String> {
        self.skip();
        let start = self.at;
        if matches!(self.s.get(self.at), Some(b'-' | b'+')) {
            self.at += 1;
        }
        let mut dot = false;
        while let Some(&c) = self.s.get(self.at) {
            if c.is_ascii_digit() {
                self.at += 1;
            } else if c == b'.' && !dot {
                dot = true;
                self.at += 1;
            } else {
                break;
            }
        }
        if matches!(self.s.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.s.get(self.at), Some(b'-' | b'+')) {
                self.at += 1;
            }
            while self.s.get(self.at).is_some_and(u8::is_ascii_digit) {
                self.at += 1;
            }
        }
        std::str::from_utf8(&self.s[start..self.at])
            .ok()
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| format!("a number expected at {start}"))
    }

    /// An arc's flag: one character, 0 or 1, separators optional.
    fn flag(&mut self) -> Result<bool, String> {
        self.skip();
        let c = self.s.get(self.at).copied();
        self.at += 1;
        match c {
            Some(b'0') => Ok(false),
            Some(b'1') => Ok(true),
            _ => Err(format!("an arc flag expected at {}", self.at - 1)),
        }
    }
}

/// An elliptical arc from `a` to `b` as cubic curves (SVG 1.1, appendix F.6: the endpoint
/// form made into the centre form, then quarters at most).
#[allow(clippy::too_many_arguments)]
fn arc(a: P, r: P, rotation: f64, large: bool, sweep: bool, b: P, out: &mut Vec<Seg>) {
    if a == b {
        return;
    }
    let (mut rx, mut ry) = (r.0.abs(), r.1.abs());
    if rx == 0.0 || ry == 0.0 {
        out.push(Seg::Line(b));
        return;
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let (dx, dy) = ((a.0 - b.0) / 2.0, (a.1 - b.1) / 2.0);
    let (x1, y1) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let lambda = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = (num / den).max(0.0).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let (cx1, cy1) = (coef * rx * y1 / ry, -coef * ry * x1 / rx);
    let (cx, cy) = (
        cos * cx1 - sin * cy1 + (a.0 + b.0) / 2.0,
        sin * cx1 + cos * cy1 + (a.1 + b.1) / 2.0,
    );
    let angle = |u: P, v: P| (u.0 * v.1 - u.1 * v.0).atan2(u.0 * v.0 + u.1 * v.1);
    let u = ((x1 - cx1) / rx, (y1 - cy1) / ry);
    let v = ((-x1 - cx1) / rx, (-y1 - cy1) / ry);
    let start = angle((1.0, 0.0), u);
    let mut delta = angle(u, v);
    if !sweep && delta > 0.0 {
        delta -= std::f64::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f64::consts::TAU;
    }
    let n = (delta.abs() / std::f64::consts::FRAC_PI_2 - 1e-9)
        .ceil()
        .max(1.0) as usize;
    let step = delta / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let map = |(x, y): P| {
        (
            cx + rx * cos * x - ry * sin * y,
            cy + rx * sin * x + ry * cos * y,
        )
    };
    for i in 0..n {
        let (t0, t1) = (start + step * i as f64, start + step * (i + 1) as f64);
        let (s0, c0) = t0.sin_cos();
        let (s1, c1) = t1.sin_cos();
        let end = if i + 1 == n { b } else { map((c1, s1)) };
        out.push(Seg::Cubic(
            map((c0 - k * s0, s0 + k * c0)),
            map((c1 + k * s1, s1 - k * c1)),
            end,
        ));
    }
}

/// The path data's subpaths, every coordinate absolute.
fn parse_path(d: &str) -> Result<Vec<Sub>, String> {
    let mut lx = Lexer {
        s: d.as_bytes(),
        at: 0,
    };
    let mut subs: Vec<Sub> = Vec::new();
    let mut cur: P = (0.0, 0.0);
    let mut start: P = (0.0, 0.0);
    // the last curve's second control point, for the smooth forms (S after C or S, T after Q
    // or T)
    let mut last_cubic: Option<P> = None;
    let mut last_quad: Option<P> = None;
    let mut cmd: Option<u8> = None;
    // whether the last subpath is still the one drawn on
    let mut open = false;
    loop {
        let c = match lx.command() {
            Some(c) => c,
            None if lx.at_number() => match cmd {
                // a repeated command; after a moveto, its pairs are lines
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(c) => c,
                None => return Err("path data starts with a number".to_string()),
            },
            None => {
                lx.skip();
                if lx.at < lx.s.len() {
                    return Err(format!("unexpected path data at {}", lx.at));
                }
                break;
            }
        };
        cmd = Some(c);
        let rel = c.is_ascii_lowercase();
        let base = if rel { cur } else { (0.0, 0.0) };
        let pt = |lx: &mut Lexer| -> Result<P, String> {
            Ok((lx.number()? + base.0, lx.number()? + base.1))
        };
        let (mut cubic, mut quad) = (None, None);
        match c.to_ascii_uppercase() {
            b'M' => {
                cur = pt(&mut lx)?;
                start = cur;
                subs.push((cur, Vec::new()));
                open = true;
            }
            b'Z' => {
                cur = start;
                open = false;
            }
            b'L' | b'H' | b'V' => {
                let to = match c.to_ascii_uppercase() {
                    b'L' => pt(&mut lx)?,
                    b'H' => (lx.number()? + base.0, cur.1),
                    _ => (cur.0, lx.number()? + base.1),
                };
                push(&mut subs, &mut open, cur, Seg::Line(to));
                cur = to;
            }
            b'C' | b'S' => {
                let c1 = if c.eq_ignore_ascii_case(&b'C') {
                    pt(&mut lx)?
                } else {
                    last_cubic.map_or(cur, |p| (2.0 * cur.0 - p.0, 2.0 * cur.1 - p.1))
                };
                let c2 = pt(&mut lx)?;
                let to = pt(&mut lx)?;
                push(&mut subs, &mut open, cur, Seg::Cubic(c1, c2, to));
                cubic = Some(c2);
                cur = to;
            }
            b'Q' | b'T' => {
                let q = if c.eq_ignore_ascii_case(&b'Q') {
                    pt(&mut lx)?
                } else {
                    last_quad.map_or(cur, |p| (2.0 * cur.0 - p.0, 2.0 * cur.1 - p.1))
                };
                let to = pt(&mut lx)?;
                push(&mut subs, &mut open, cur, Seg::Quad(q, to));
                quad = Some(q);
                cur = to;
            }
            b'A' => {
                let r = (lx.number()?, lx.number()?);
                let rotation = lx.number()?;
                let large = lx.flag()?;
                let sweep = lx.flag()?;
                let to = pt(&mut lx)?;
                let mut segs = Vec::new();
                arc(cur, r, rotation, large, sweep, to, &mut segs);
                for s in segs {
                    push(&mut subs, &mut open, cur, s);
                }
                cur = to;
            }
            other => return Err(format!("the path command {:?}", other as char)),
        }
        last_cubic = cubic;
        last_quad = quad;
    }
    Ok(subs)
}

/// A segment onto the current subpath, one begun at `cur` when there is none (a drawing
/// command after a closepath).
fn push(subs: &mut Vec<Sub>, open: &mut bool, cur: P, seg: Seg) {
    if !*open {
        subs.push((cur, Vec::new()));
        *open = true;
    }
    if let Some((_, segs)) = subs.last_mut() {
        segs.push(seg);
    }
}

fn lerp(a: P, b: P, t: f64) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// A cubic curve as quadratic ones (each `(control, end)`): split evenly into enough parts
/// that each one's quadratic stays within [`TOLERANCE`] of it.
fn cubic_to_quads(p0: P, p1: P, p2: P, p3: P, out: &mut Vec<(P, P)>) {
    // the third difference bounds the error of the one-quadratic approximation
    let d = (
        p3.0 - 3.0 * p2.0 + 3.0 * p1.0 - p0.0,
        p3.1 - 3.0 * p2.1 + 3.0 * p1.1 - p0.1,
    );
    let err = (d.0 * d.0 + d.1 * d.1).sqrt() * 3f64.sqrt() / 36.0;
    let n = ((err / TOLERANCE).cbrt().ceil() as usize).clamp(1, 32);
    let point = |t: f64| {
        let (a, b, c) = (lerp(p0, p1, t), lerp(p1, p2, t), lerp(p2, p3, t));
        let (d, e) = (lerp(a, b, t), lerp(b, c, t));
        lerp(d, e, t)
    };
    let tangent = |t: f64| {
        let u = 1.0 - t;
        (
            3.0 * (u * u * (p1.0 - p0.0) + 2.0 * u * t * (p2.0 - p1.0) + t * t * (p3.0 - p2.0)),
            3.0 * (u * u * (p1.1 - p0.1) + 2.0 * u * t * (p2.1 - p1.1) + t * t * (p3.1 - p2.1)),
        )
    };
    for i in 0..n {
        let (t0, t1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
        let h = t1 - t0;
        let (a, b) = (point(t0), point(t1));
        let (da, db) = (tangent(t0), tangent(t1));
        // the part's own control points, then the quadratic's: (3(c1 + c2) - (a + b)) / 4
        let c1 = (a.0 + da.0 * h / 3.0, a.1 + da.1 * h / 3.0);
        let c2 = (b.0 - db.0 * h / 3.0, b.1 - db.1 * h / 3.0);
        let q = (
            (3.0 * (c1.0 + c2.0) - (a.0 + b.0)) / 4.0,
            (3.0 * (c1.1 + c2.1) - (a.1 + b.1)) / 4.0,
        );
        out.push((q, if i + 1 == n { p3 } else { b }));
    }
}

type Contour = Vec<(i16, i16, bool)>;

/// SVG units (y down) to font units (y up, the square's foot at 0).
fn unit(p: P) -> Result<(i16, i16), String> {
    let (x, y) = ((p.0 * SCALE).round(), ((256.0 - p.1) * SCALE).round());
    let fits = |v: f64| (f64::from(i16::MIN)..=f64::from(i16::MAX)).contains(&v);
    if !fits(x) || !fits(y) {
        return Err("a point far outside the icon's square".to_string());
    }
    Ok((x as i16, y as i16))
}

fn contours(subs: &[Sub]) -> Result<Vec<Contour>, String> {
    let mut out = Vec::new();
    for (start, segs) in subs {
        if segs.is_empty() {
            continue;
        }
        let mut pts: Vec<(P, bool)> = vec![(*start, true)];
        let mut cur = *start;
        for s in segs {
            match *s {
                Seg::Line(b) => pts.push((b, true)),
                Seg::Quad(c, b) => pts.extend([(c, false), (b, true)]),
                Seg::Cubic(c1, c2, b) => {
                    let mut quads = Vec::new();
                    cubic_to_quads(cur, c1, c2, b, &mut quads);
                    for (q, e) in quads {
                        pts.extend([(q, false), (e, true)]);
                    }
                }
            }
            cur = match *s {
                Seg::Line(b) | Seg::Quad(_, b) | Seg::Cubic(_, _, b) => b,
            };
        }
        let mut c: Contour = Vec::with_capacity(pts.len());
        for (p, on) in pts {
            let (x, y) = unit(p)?;
            // a point on the one before it adds nothing
            if on && c.last().is_some_and(|l| l.2 && (l.0, l.1) == (x, y)) {
                continue;
            }
            c.push((x, y, on));
        }
        // the contour closes by itself: an end on its start is dropped
        if c.len() > 1
            && c.last()
                .is_some_and(|l| l.2 && (l.0, l.1) == (c[0].0, c[0].1))
        {
            c.pop();
        }
        if c.len() >= 3 {
            out.push(c);
        }
    }
    Ok(out)
}

/// The value of attribute `name` in the tag `tag`.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let at = tag.find(&key)? + key.len();
    let len = tag[at..].find('"')?;
    Some(&tag[at..at + len])
}

/// An icon's outline from its SVG file: its `<path>` elements' data, nothing else drawn.
fn icon(svg: &str) -> Result<Vec<Contour>, String> {
    let open = svg.find("<svg").ok_or("no <svg> element")?;
    let head = &svg[open..open + svg[open..].find('>').ok_or("an unclosed <svg>")?];
    if attribute(head, "viewBox") != Some("0 0 256 256") {
        return Err("not on Phosphor's 256-unit square".to_string());
    }
    let mut subs = Vec::new();
    let mut rest = &svg[open + head.len()..];
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        let end = rest.find('>').ok_or("an unclosed element")?;
        let tag = &rest[..end];
        let name: String = tag[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        match name.as_str() {
            "path" => {
                if attribute(tag, "fill") == Some("none") || attribute(tag, "opacity").is_some() {
                    return Err("a path drawn other than filled".to_string());
                }
                let d = attribute(tag, "d").ok_or("a path without data")?;
                subs.extend(parse_path(d)?);
            }
            "" | "g" | "title" => {}
            other => return Err(format!("an element <{other}> the baker doesn't draw")),
        }
        rest = &rest[end..];
    }
    contours(&subs)
}

fn bake(dir: &std::path::Path) -> Result<Vec<u8>, String> {
    let mut glyphs: Vec<(u32, Vec<Contour>)> = Vec::new();
    for (weight, at, suffix) in [("regular", REGULAR_AT, ""), ("fill", FILL_AT, "-fill")] {
        for (i, name) in ICONS.iter().enumerate() {
            let path = dir.join(weight).join(format!("{name}{suffix}.svg"));
            let svg = std::fs::read_to_string(&path)
                .map_err(|e| format!("reading {}: {e}", path.display()))?;
            let c = icon(&svg).map_err(|e| format!("{name}{suffix}: {e}"))?;
            glyphs.push((at + i as u32, c));
        }
    }
    let mut out = b"TGF2".to_vec();
    out.extend(EM.to_le_bytes());
    out.extend((EM as i16).to_le_bytes());
    out.extend(0i16.to_le_bytes());
    out.extend(0i16.to_le_bytes());
    out.extend((glyphs.len() as u16).to_le_bytes());
    for (cp, contours) in glyphs {
        out.extend(cp.to_le_bytes());
        out.extend(EM.to_le_bytes());
        out.extend((contours.len() as u16).to_le_bytes());
        for c in contours {
            out.extend((c.len() as u16).to_le_bytes());
            for (x, y, on) in c {
                out.extend(x.to_le_bytes());
                out.extend(y.to_le_bytes());
                out.push(u8::from(on));
            }
        }
    }
    // no kerning
    out.extend(0u32.to_le_bytes());
    Ok(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, output] = args.as_slice() else {
        eprintln!("usage: bake_icons <phosphor assets dir (regular/, fill/)> <out.glyphs>");
        return ExitCode::from(2);
    };
    let baked = bake(std::path::Path::new(dir)).and_then(|b| {
        std::fs::write(output, &b)
            .map(|()| b.len())
            .map_err(|e| format!("writing the icons: {e}"))
    });
    match baked {
        Ok(n) => {
            eprintln!("bake_icons: {} icons, {n} bytes written", 2 * ICONS.len());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bake_icons: {e}");
            ExitCode::FAILURE
        }
    }
}
