// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Text: Noto Sans (Regular and Bold) as outlines baked into the crate (`data/*.glyphs`, made
//! by `examples/bake_font.rs`; the SIL Open Font License 1.1, `data/OFL.txt`), rasterised once
//! at the start into one atlas at the few sizes Home draws, with exact-area anti-aliasing.
//! No font file, font parser or crate in the program: only the outlines of about 350
//! characters (Latin-1, Latin Extended-A, a few marks), 110 kB for both weights.
//!
//! The rasteriser accumulates, cell by cell, the signed area each edge leaves to its right,
//! then sums each row (the accumulation method Raph Levien describes for `font-rs`; written
//! here from that description). Quadratic curves are flattened to lines first.
//!
//! A character the fonts lack is drawn as U+FFFD. No kerning, no shaping: Latin titles and
//! menu words only, which is what v1 shows.

use std::collections::HashMap;

/// The two weights, as baked.
const REGULAR: &[u8] = include_bytes!("../data/noto-sans-regular.glyphs");
const BOLD: &[u8] = include_bytes!("../data/noto-sans-bold.glyphs");

/// The atlas's width; its height is what the glyphs need, at most [`ATLAS_MAX_HEIGHT`].
pub const ATLAS_WIDTH: u32 = 2048;
pub const ATLAS_MAX_HEIGHT: u32 = 2048;

/// The faces Home draws (sizes in pixels of the 1080p frame, the em).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// Details, menus, messages: Regular 26.
    Body,
    /// A tile's name: Bold 22.
    Small,
    /// A tab's word, a button: Bold 26.
    Label,
    /// A row's title: Bold 30.
    Heading,
    /// The hero's title, a pane's name: Bold 56.
    Title,
}

impl Face {
    pub const ALL: [Face; 5] = [
        Face::Body,
        Face::Small,
        Face::Label,
        Face::Heading,
        Face::Title,
    ];

    fn spec(self) -> (bool, f32) {
        match self {
            Face::Body => (false, 26.0),
            Face::Small => (true, 22.0),
            Face::Label => (true, 26.0),
            Face::Heading => (true, 30.0),
            Face::Title => (true, 56.0),
        }
    }

    fn index(self) -> usize {
        match self {
            Face::Body => 0,
            Face::Small => 1,
            Face::Label => 2,
            Face::Heading => 3,
            Face::Title => 4,
        }
    }
}

/// One glyph's outline in font units: contours of points (x, y up, on the curve or not).
#[derive(Clone, Debug, Default)]
struct Outline {
    advance: u16,
    contours: Vec<Vec<(i16, i16, bool)>>,
}

/// A baked font: its metrics and its glyphs by code point.
#[derive(Debug)]
struct FontData {
    units: f32,
    ascender: f32,
    descender: f32,
    glyphs: HashMap<char, Outline>,
}

struct Reader<'a> {
    d: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let b = self
            .d
            .get(self.at..self.at + N)
            .and_then(|s| <[u8; N]>::try_from(s).ok())
            .ok_or("the glyph data ends early")?;
        self.at += N;
        Ok(b)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.bytes()?))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_le_bytes(self.bytes()?))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
}

/// Reads a baked glyph file (`examples/bake_font.rs` says its layout).
fn parse(d: &[u8]) -> Result<FontData, String> {
    let mut r = Reader { d, at: 0 };
    if r.bytes::<4>()? != *b"TGF1" {
        return Err("not a baked glyph file".to_string());
    }
    let units = f32::from(r.u16()?.max(1));
    let ascender = f32::from(r.i16()?);
    let descender = f32::from(r.i16()?);
    let _gap = r.i16()?;
    let count = r.u16()?;
    let mut glyphs = HashMap::with_capacity(usize::from(count));
    for _ in 0..count {
        let cp = r.u32()?;
        let advance = r.u16()?;
        let n = r.u16()?;
        let mut contours = Vec::with_capacity(usize::from(n));
        for _ in 0..n {
            let points = r.u16()?;
            let mut c = Vec::with_capacity(usize::from(points));
            for _ in 0..points {
                c.push((r.i16()?, r.i16()?, r.u8()? != 0));
            }
            contours.push(c);
        }
        if let Some(ch) = char::from_u32(cp) {
            glyphs.insert(ch, Outline { advance, contours });
        }
    }
    Ok(FontData {
        units,
        ascender,
        descender,
        glyphs,
    })
}

/// A coverage buffer the edges are accumulated into.
struct Raster {
    w: usize,
    h: usize,
    /// (w + 2) cells a row: an edge at the right border writes one past it.
    acc: Vec<f32>,
}

impl Raster {
    fn new(w: usize, h: usize) -> Raster {
        Raster {
            w,
            h,
            acc: vec![0.0; (w + 2) * h],
        }
    }

    fn add(&mut self, row: usize, cell: f32, v: f32) {
        let c = (cell.max(0.0) as usize).min(self.w + 1);
        if let Some(a) = self.acc.get_mut(row * (self.w + 2) + c) {
            *a += v;
        }
    }

    /// An edge from `a` to `b` (pixels, y down).
    fn line(&mut self, a: (f32, f32), b: (f32, f32)) {
        if a.1 == b.1 || !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite())
        {
            return;
        }
        let (dir, (xa, ya), (xb, yb)) = if a.1 < b.1 { (1.0, a, b) } else { (-1.0, b, a) };
        let dxdy = (xb - xa) / (yb - ya);
        let first = ya.max(0.0).floor() as usize;
        let last = (yb.min(self.h as f32)).ceil().max(0.0) as usize;
        for row in first..last {
            let top = (row as f32).max(ya);
            let bottom = ((row + 1) as f32).min(yb);
            if bottom <= top {
                continue;
            }
            let x0 = xa + (top - ya) * dxdy;
            let x1 = xa + (bottom - ya) * dxdy;
            self.span(row, x0, x1, (bottom - top) * dir);
        }
    }

    /// The part of an edge within one row, from `x0` to `x1`, `d` high (signed): each cell
    /// it crosses gets the area right of it within the cell, the next cell the rest.
    fn span(&mut self, row: usize, x0: f32, x1: f32, d: f32) {
        let w = self.w as f32;
        let (lo, hi) = if x0 < x1 { (x0, x1) } else { (x1, x0) };
        let (lo, hi) = (lo.clamp(0.0, w), hi.clamp(0.0, w));
        let total = hi - lo;
        if total < 1e-6 || lo.floor() == hi.floor() {
            let cell = lo.floor();
            let mid = (lo + hi) * 0.5 - cell;
            self.add(row, cell, d * (1.0 - mid));
            self.add(row, cell + 1.0, d * mid);
            return;
        }
        let mut x = lo;
        while x < hi {
            let cell = x.floor();
            let next = (cell + 1.0).min(hi);
            let part = d * (next - x) / total;
            let mid = (x + next) * 0.5 - cell;
            self.add(row, cell, part * (1.0 - mid));
            self.add(row, cell + 1.0, part * mid);
            x = next;
        }
    }

    /// A quadratic curve, flattened to lines.
    fn quad(&mut self, a: (f32, f32), c: (f32, f32), b: (f32, f32)) {
        let dev = ((a.0 - 2.0 * c.0 + b.0).powi(2) + (a.1 - 2.0 * c.1 + b.1).powi(2)).sqrt();
        let n = ((dev * 4.0).sqrt().ceil() as usize).clamp(1, 32);
        let mut p = a;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let q = (
                u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0,
                u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1,
            );
            self.line(p, q);
            p = q;
        }
    }

    /// The coverage, 0 to 255 a pixel, rows top first.
    fn coverage(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h);
        for row in self.acc.chunks(self.w + 2) {
            let mut sum = 0.0f32;
            for a in &row[..self.w] {
                sum += a;
                // a touch of boldening for light text on a dark ground
                let c = sum.abs().min(1.0).powf(0.87);
                out.push((c * 255.0 + 0.5) as u8);
            }
        }
        out
    }
}

/// A TrueType contour drawn: on-curve points joined by lines, an off-curve point the control
/// of a curve, a missing on-curve point between two off-curve ones implied at their middle.
fn draw_contour(r: &mut Raster, pts: &[(f32, f32, bool)]) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let mid = |a: (f32, f32, bool), b: (f32, f32, bool)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    // start at an on-curve point (or the middle of the first two)
    let start_i = pts.iter().position(|p| p.2);
    let start = match start_i {
        Some(i) => (pts[i].0, pts[i].1),
        None => mid(pts[0], pts[1]),
    };
    let first = start_i.unwrap_or(0);
    let mut cur = start;
    let mut control: Option<(f32, f32)> = None;
    for k in 1..=n {
        let p = pts[(first + k) % n];
        let at = (p.0, p.1);
        match (p.2, control) {
            (true, None) => {
                r.line(cur, at);
                cur = at;
            }
            (true, Some(c)) => {
                r.quad(cur, c, at);
                cur = at;
                control = None;
            }
            (false, None) => control = Some(at),
            (false, Some(c)) => {
                let m = ((c.0 + at.0) * 0.5, (c.1 + at.1) * 0.5);
                r.quad(cur, c, m);
                cur = m;
                control = Some(at);
            }
        }
    }
    // with no on-curve point the loop above ended on the start's control
    match control {
        Some(c) => r.quad(cur, c, start),
        None => r.line(cur, start),
    }
}

/// A glyph in the atlas: where, and where to put it from the pen on the baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    /// In atlas pixels: x, y, width, height.
    pub atlas: [u32; 4],
    /// The bitmap's top-left from the pen (pixels; y down, so `top` is negative above the
    /// baseline).
    pub left: i32,
    pub top: i32,
    pub advance: f32,
}

/// A face's metrics, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub size: f32,
    /// Above the baseline (positive), below it (positive).
    pub ascent: f32,
    pub descent: f32,
}

/// The atlas: RGBA8, premultiplied white (each byte the coverage), rows top first.
#[derive(Clone, Debug)]
pub struct Atlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Every face rasterised, and the atlas holding them.
pub struct Fonts {
    faces: Vec<(Metrics, HashMap<char, Glyph>)>,
    pub atlas: Atlas,
}

const REPLACEMENT: char = '\u{fffd}';
const ELLIPSIS: char = '\u{2026}';

impl Fonts {
    /// Rasterises every face into the atlas: a few milliseconds, once.
    pub fn load() -> Result<Fonts, String> {
        let regular = parse(REGULAR).map_err(|e| format!("Noto Sans Regular: {e}"))?;
        let bold = parse(BOLD).map_err(|e| format!("Noto Sans Bold: {e}"))?;
        // each glyph's bitmap first, then packed tallest first into shelves
        struct Bitmap {
            face: usize,
            ch: char,
            w: u32,
            h: u32,
            left: i32,
            top: i32,
            advance: f32,
            cover: Vec<u8>,
        }
        let mut bitmaps = Vec::new();
        let mut metrics = Vec::new();
        for face in Face::ALL {
            let (is_bold, size) = face.spec();
            let font = if is_bold { &bold } else { &regular };
            let s = size / font.units;
            metrics.push(Metrics {
                size,
                ascent: font.ascender * s,
                descent: -font.descender * s,
            });
            let mut chars: Vec<char> = font.glyphs.keys().copied().collect();
            chars.sort_unstable();
            for ch in chars {
                let Some(o) = font.glyphs.get(&ch) else {
                    continue;
                };
                let advance = f32::from(o.advance) * s;
                let pts = o.contours.iter().flatten();
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for &(x, y, _) in pts {
                    let (px, py) = (f32::from(x) * s, -f32::from(y) * s);
                    x0 = x0.min(px);
                    x1 = x1.max(px);
                    y0 = y0.min(py);
                    y1 = y1.max(py);
                }
                if x0 > x1 {
                    // no ink (a space)
                    bitmaps.push(Bitmap {
                        face: face.index(),
                        ch,
                        w: 0,
                        h: 0,
                        left: 0,
                        top: 0,
                        advance,
                        cover: Vec::new(),
                    });
                    continue;
                }
                let (left, top) = (x0.floor() as i32 - 1, y0.floor() as i32 - 1);
                let w = (x1.ceil() as i32 + 1 - left).max(1) as u32;
                let h = (y1.ceil() as i32 + 1 - top).max(1) as u32;
                let mut r = Raster::new(w as usize, h as usize);
                for c in &o.contours {
                    let pts: Vec<(f32, f32, bool)> = c
                        .iter()
                        .map(|&(x, y, on)| {
                            (
                                f32::from(x) * s - left as f32,
                                -f32::from(y) * s - top as f32,
                                on,
                            )
                        })
                        .collect();
                    draw_contour(&mut r, &pts);
                }
                bitmaps.push(Bitmap {
                    face: face.index(),
                    ch,
                    w,
                    h,
                    left,
                    top,
                    advance,
                    cover: r.coverage(),
                });
            }
        }
        let mut order: Vec<usize> = (0..bitmaps.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(bitmaps[i].h));
        let mut faces: Vec<(Metrics, HashMap<char, Glyph>)> =
            metrics.into_iter().map(|m| (m, HashMap::new())).collect();
        let (mut x, mut y, mut shelf) = (1u32, 1u32, 0u32);
        let mut placed = Vec::with_capacity(bitmaps.len());
        for i in order {
            let b = &bitmaps[i];
            if x + b.w + 1 > ATLAS_WIDTH {
                x = 1;
                y += shelf + 1;
                shelf = 0;
            }
            if y + b.h + 1 > ATLAS_MAX_HEIGHT {
                return Err("the glyphs don't fit the atlas".to_string());
            }
            placed.push((i, x, y));
            if let Some((_, map)) = faces.get_mut(b.face) {
                map.insert(
                    b.ch,
                    Glyph {
                        atlas: [x, y, b.w, b.h],
                        left: b.left,
                        top: b.top,
                        advance: b.advance,
                    },
                );
            }
            x += b.w + 1;
            shelf = shelf.max(b.h);
        }
        let height = (y + shelf + 2).next_multiple_of(4).min(ATLAS_MAX_HEIGHT);
        let mut pixels = vec![0u8; (ATLAS_WIDTH * height * 4) as usize];
        for (i, ax, ay) in placed {
            let b = &bitmaps[i];
            for row in 0..b.h {
                for col in 0..b.w {
                    let c = b.cover[(row * b.w + col) as usize];
                    let o = (((ay + row) * ATLAS_WIDTH + ax + col) * 4) as usize;
                    if let Some(px) = pixels.get_mut(o..o + 4) {
                        px.copy_from_slice(&[c, c, c, c]);
                    }
                }
            }
        }
        Ok(Fonts {
            faces,
            atlas: Atlas {
                width: ATLAS_WIDTH,
                height,
                pixels,
            },
        })
    }

    #[cfg(test)]
    pub fn metrics(&self, face: Face) -> Metrics {
        self.faces
            .get(face.index())
            .map(|f| f.0)
            .unwrap_or(Metrics {
                size: 1.0,
                ascent: 1.0,
                descent: 0.0,
            })
    }

    /// The glyph drawn for `ch`: its own, else U+FFFD, else none.
    pub fn glyph(&self, face: Face, ch: char) -> Option<&Glyph> {
        let map = &self.faces.get(face.index())?.1;
        map.get(&ch).or_else(|| map.get(&REPLACEMENT))
    }

    /// Whether the face has a glyph of its own for `ch`.
    #[cfg(test)]
    pub fn has(&self, face: Face, ch: char) -> bool {
        self.faces
            .get(face.index())
            .is_some_and(|f| f.1.contains_key(&ch))
    }

    /// The width of `text` in pixels.
    pub fn measure(&self, face: Face, text: &str) -> f32 {
        text.chars()
            .filter_map(|c| self.glyph(face, c))
            .map(|g| g.advance)
            .sum()
    }

    /// `text` cut to `max` pixels, ending in "…" when cut.
    pub fn fit(&self, face: Face, text: &str, max: f32) -> String {
        if self.measure(face, text) <= max {
            return text.to_string();
        }
        let room = max - self.measure(face, &ELLIPSIS.to_string());
        let mut out = String::new();
        let mut w = 0.0;
        for c in text.chars() {
            let a = self.glyph(face, c).map_or(0.0, |g| g.advance);
            if w + a > room {
                break;
            }
            w += a;
            out.push(c);
        }
        let mut out = out.trim_end().to_string();
        out.push(ELLIPSIS);
        out
    }

    /// `text` broken at spaces into at most `lines` lines of `max` pixels, the last cut with
    /// "…" when it doesn't fit; a word longer than a line is cut too.
    pub fn wrap(&self, face: Face, text: &str, max: f32, lines: usize) -> Vec<String> {
        let lines = lines.max(1);
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut out: Vec<String> = Vec::new();
        let mut line = String::new();
        let mut i = 0;
        while i < words.len() {
            if out.len() + 1 == lines {
                // the last line: what is left, cut to fit
                let rest = words[i..].join(" ");
                let last = if line.is_empty() {
                    rest
                } else {
                    format!("{line} {rest}")
                };
                out.push(self.fit(face, &last, max));
                return out;
            }
            let trial = if line.is_empty() {
                words[i].to_string()
            } else {
                format!("{line} {}", words[i])
            };
            if self.measure(face, &trial) <= max {
                line = trial;
                i += 1;
            } else if line.is_empty() {
                // a word wider than a line on its own
                out.push(self.fit(face, words[i], max));
                i += 1;
            } else {
                out.push(std::mem::take(&mut line));
            }
        }
        if !line.is_empty() {
            out.push(line);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts() -> Fonts {
        Fonts::load().expect("the baked fonts load")
    }

    #[test]
    fn the_baked_files_hold_latin_and_the_marks_used() {
        for d in [REGULAR, BOLD] {
            let f = parse(d).expect("parses");
            assert!(f.units >= 1000.0);
            assert!(f.ascender > 0.0 && f.descender < 0.0);
            for c in [
                'A',
                'z',
                '0',
                'é',
                'ß',
                'Ł',
                'ő',
                '…',
                '·',
                '’',
                REPLACEMENT,
            ] {
                assert!(f.glyphs.contains_key(&c), "{c:?}");
            }
            assert!(f.glyphs.len() > 300);
        }
        assert!(parse(b"nope").is_err());
        assert!(parse(&REGULAR[..100]).is_err(), "cut short");
    }

    #[test]
    fn a_square_fills_its_pixels_and_half_a_pixel_half_covers() {
        let mut r = Raster::new(4, 4);
        // a 2x2 square at (1,1), clockwise in y-down
        let sq = [(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)];
        for i in 0..4 {
            r.line(sq[i], sq[(i + 1) % 4]);
        }
        let c = r.coverage();
        assert_eq!(c[5], 255);
        assert_eq!(c[10], 255);
        assert_eq!(c[0], 0);
        assert_eq!(c[3], 0);
        let mut r = Raster::new(2, 1);
        let half = [(0.5, 0.0), (2.0, 0.0), (2.0, 1.0), (0.5, 1.0)];
        for i in 0..4 {
            r.line(half[i], half[(i + 1) % 4]);
        }
        let c = r.coverage();
        // half a pixel covered, through the boldening curve
        let expect = (0.5f32.powf(0.87) * 255.0 + 0.5) as u8;
        assert_eq!(c, vec![expect, 255]);
    }

    #[test]
    fn every_face_fits_the_atlas_with_its_glyphs() {
        let f = fonts();
        assert_eq!(f.atlas.width, ATLAS_WIDTH);
        assert!(f.atlas.height <= ATLAS_MAX_HEIGHT);
        assert_eq!(
            f.atlas.pixels.len(),
            (f.atlas.width * f.atlas.height * 4) as usize
        );
        for face in Face::ALL {
            let g = f.glyph(face, 'H').expect("H");
            assert!(g.atlas[0] + g.atlas[2] <= f.atlas.width);
            assert!(g.atlas[1] + g.atlas[3] <= f.atlas.height);
            assert!(g.top < 0, "above the baseline");
            let m = f.metrics(face);
            // an H's height is about 0.71 em in Noto Sans
            let cap = (g.atlas[3] as f32 - 2.0) / m.size;
            assert!((0.65..0.8).contains(&cap), "{face:?}: {cap}");
            // some ink in it
            let [x, y, w, h] = g.atlas;
            let ink = (y..y + h)
                .flat_map(|r| (x..x + w).map(move |c| (r, c)))
                .filter(|&(r, c)| f.atlas.pixels[((r * f.atlas.width + c) * 4) as usize] > 128)
                .count();
            assert!(ink > 20, "{face:?}");
        }
        assert!(f.glyph(Face::Body, '\u{4e00}').is_some(), "U+FFFD drawn");
        assert!(!f.has(Face::Body, '\u{4e00}'));
        assert!(f.has(Face::Title, 'ž'));
    }

    #[test]
    fn text_is_measured_fitted_and_wrapped() {
        let f = fonts();
        let w = f.measure(Face::Body, "Movies");
        assert!(w > 60.0 && w < 110.0, "{w}");
        assert!(f.measure(Face::Title, "Movies") > 2.0 * w);
        assert_eq!(f.fit(Face::Body, "Movies", 500.0), "Movies");
        let cut = f.fit(Face::Body, "A very long title of a film indeed", 150.0);
        assert!(cut.ends_with('…'));
        assert!(f.measure(Face::Body, &cut) <= 150.0);
        let lines = f.wrap(
            Face::Small,
            "The quick brown fox jumps over the lazy dog again and again",
            200.0,
            2,
        );
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'), "{lines:?}");
        for l in &lines {
            assert!(f.measure(Face::Small, l) <= 200.0, "{l}");
        }
        assert_eq!(f.wrap(Face::Small, "Short", 200.0, 2), vec!["Short"]);
        assert_eq!(
            f.wrap(Face::Small, "Two words", 2000.0, 2),
            vec!["Two words"]
        );
        let long = f.wrap(Face::Small, "Supercalifragilisticexpialidocious", 80.0, 2);
        assert!(!long.is_empty() && long.iter().all(|l| f.measure(Face::Small, l) <= 80.0));
        assert!(f.wrap(Face::Small, "", 80.0, 2).is_empty());
    }
}
