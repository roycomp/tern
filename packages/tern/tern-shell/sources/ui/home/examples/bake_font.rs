// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Bakes a TrueType font's outlines for the characters Home draws into the crate's compact
//! glyph file (`data/*.glyphs`, read by `src/text.rs`): run on a developer's machine, never in
//! the program, so the program carries no font parser and no font file, only the outlines of
//! about 350 characters (Latin-1, Latin Extended-A, a few punctuation marks).
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-home-ui --example bake_font -- <font.ttf> <out.glyphs>
//! ```
//!
//! What it reads of the font (the OpenType specification's tables): `head` (units per em,
//! the `loca` format), `hhea` (ascender, descender, line gap, the metrics' count), `maxp`,
//! `hmtx` (advances), `cmap` (format 4 or 12, Windows Unicode), `loca` and `glyf` (quadratic
//! outlines; a composite glyph is flattened, its parts moved and scaled as it says), and
//! `GPOS` for the pair kerning (the `kern` feature of the Latin script, else the default
//! one: pair adjustment lookups, formats 1 and 2, through extension lookups too; the first
//! glyph's advance, as a text engine applies it). Hinting is left out.
//!
//! The file it writes, little-endian: `TGF2`, units per em (u16), ascender, descender, line
//! gap (i16 each), the glyph count (u16); then per glyph, in code point order: the code point
//! (u32), the advance (u16), the contour count (u16), and per contour its point count (u16)
//! and points (x, y as i16, 1 on the curve or 0 off it as u8); then the kerning: the pair
//! count (u32) and per pair the two glyphs' places in the list above (u16 each) and the
//! adjustment of the first's advance (i16, font units), pairs below [`KERN_MIN`] left out.
//! `examples/bake_icons.rs` writes the same layout for the icons.

use std::collections::BTreeMap;
use std::process::ExitCode;

/// Kerning smaller than this (in thousandths of the em) is left out: under a tenth of a pixel
/// at the largest size Home draws.
const KERN_MIN: i32 = 2;

/// The characters baked: printable ASCII, Latin-1's letters and signs, Latin Extended-A
/// (most European names), and the punctuation a title or a message may hold.
fn charset() -> Vec<u32> {
    let mut v: Vec<u32> = (0x20..=0x7e).collect();
    v.extend(0xa0..=0xff);
    v.extend(0x100..=0x17f);
    v.extend([
        0x2013, 0x2014, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2026, 0x2122, 0xfffd,
    ]);
    v
}

struct Font<'a> {
    data: &'a [u8],
    tables: Vec<([u8; 4], usize, usize)>,
}

fn u16_at(d: &[u8], o: usize) -> Result<u16, String> {
    d.get(o..o + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or_else(|| format!("read past the end at {o}"))
}

fn i16_at(d: &[u8], o: usize) -> Result<i16, String> {
    u16_at(d, o).map(|v| v as i16)
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| format!("read past the end at {o}"))
}

impl<'a> Font<'a> {
    fn new(data: &'a [u8]) -> Result<Font<'a>, String> {
        let n = u16_at(data, 4)? as usize;
        let mut tables = Vec::with_capacity(n);
        for i in 0..n {
            let r = 12 + 16 * i;
            let tag: [u8; 4] = data
                .get(r..r + 4)
                .and_then(|t| t.try_into().ok())
                .ok_or("a short table directory")?;
            let offset = u32_at(data, r + 8)? as usize;
            let length = u32_at(data, r + 12)? as usize;
            tables.push((tag, offset, length));
        }
        Ok(Font { data, tables })
    }

    fn table(&self, tag: &[u8; 4]) -> Result<&'a [u8], String> {
        let (_, o, l) = self
            .tables
            .iter()
            .find(|(t, _, _)| t == tag)
            .ok_or_else(|| format!("no {} table", String::from_utf8_lossy(tag)))?;
        self.data
            .get(*o..*o + *l)
            .ok_or_else(|| "a table past the file's end".to_string())
    }
}

/// The glyph index of each code point, from the Windows Unicode `cmap` subtable.
fn cmap<'a>(font: &Font<'a>) -> Result<Box<dyn Fn(u32) -> u16 + 'a>, String> {
    let t = font.table(b"cmap")?;
    let n = u16_at(t, 2)? as usize;
    let mut best: Option<(u16, usize)> = None;
    for i in 0..n {
        let r = 4 + 8 * i;
        let (platform, encoding) = (u16_at(t, r)?, u16_at(t, r + 2)?);
        let offset = u32_at(t, r + 4)? as usize;
        let format = u16_at(t, offset)?;
        let fits =
            platform == 3 && ((encoding == 1 && format == 4) || (encoding == 10 && format == 12));
        if fits && best.is_none_or(|(f, _)| format > f) {
            best = Some((format, offset));
        }
    }
    let (format, o) = best.ok_or("no Windows Unicode cmap subtable (format 4 or 12)")?;
    let s = &t[o..];
    if format == 12 {
        let groups = u32_at(s, 12)? as usize;
        return Ok(Box::new(move |cp| {
            (0..groups)
                .find_map(|g| {
                    let r = 16 + 12 * g;
                    let (start, end, glyph) = (
                        u32_at(s, r).ok()?,
                        u32_at(s, r + 4).ok()?,
                        u32_at(s, r + 8).ok()?,
                    );
                    (start..=end)
                        .contains(&cp)
                        .then(|| (glyph + cp - start) as u16)
                })
                .unwrap_or(0)
        }));
    }
    let segs = u16_at(s, 6)? as usize / 2;
    Ok(Box::new(move |cp| {
        let look = || -> Result<u16, String> {
            if cp > 0xffff {
                return Ok(0);
            }
            for i in 0..segs {
                let end = u16_at(s, 14 + 2 * i)? as u32;
                if cp > end {
                    continue;
                }
                let start = u16_at(s, 16 + 2 * segs + 2 * i)? as u32;
                if cp < start {
                    return Ok(0);
                }
                let delta = u16_at(s, 16 + 4 * segs + 2 * i)?;
                let ro_at = 16 + 6 * segs + 2 * i;
                let ro = u16_at(s, ro_at)? as usize;
                if ro == 0 {
                    return Ok((cp as u16).wrapping_add(delta));
                }
                let g = u16_at(s, ro_at + ro + 2 * (cp - start) as usize)?;
                return Ok(if g == 0 { 0 } else { g.wrapping_add(delta) });
            }
            Ok(0)
        };
        look().unwrap_or(0)
    }))
}

type Contour = Vec<(i16, i16, bool)>;

struct Glyphs<'a> {
    glyf: &'a [u8],
    loca: Vec<usize>,
}

impl Glyphs<'_> {
    /// Glyph `g`'s contours, a composite flattened (to a depth of 4).
    fn outline(&self, g: u16, depth: u32) -> Result<Vec<Contour>, String> {
        let (Some(&start), Some(&end)) = (self.loca.get(g as usize), self.loca.get(g as usize + 1))
        else {
            return Err(format!("glyph {g} past loca"));
        };
        if end <= start {
            return Ok(Vec::new());
        }
        let d = self.glyf.get(start..end).ok_or("glyph past glyf")?;
        let n = i16_at(d, 0)?;
        if n >= 0 {
            return simple(d, n as usize);
        }
        if depth > 4 {
            return Err("composite glyphs nested too deep".to_string());
        }
        let mut out = Vec::new();
        let mut o = 10;
        loop {
            let flags = u16_at(d, o)?;
            let part = u16_at(d, o + 2)?;
            o += 4;
            let (dx, dy) = if flags & 1 != 0 {
                let v = (i16_at(d, o)?, i16_at(d, o + 2)?);
                o += 4;
                v
            } else {
                let v = (d[o] as i8 as i16, d[o + 1] as i8 as i16);
                o += 2;
                v
            };
            if flags & 2 == 0 {
                return Err("a composite placed by point numbers".to_string());
            }
            let f2 = |o: usize| i16_at(d, o).map(|v| f32::from(v) / 16384.0);
            let (mut a, mut b, mut c, mut e) = (1.0, 0.0, 0.0, 1.0);
            if flags & 0x8 != 0 {
                a = f2(o)?;
                e = a;
                o += 2;
            } else if flags & 0x40 != 0 {
                a = f2(o)?;
                e = f2(o + 2)?;
                o += 4;
            } else if flags & 0x80 != 0 {
                a = f2(o)?;
                b = f2(o + 2)?;
                c = f2(o + 4)?;
                e = f2(o + 6)?;
                o += 8;
            }
            for contour in self.outline(part, depth + 1)? {
                out.push(
                    contour
                        .into_iter()
                        .map(|(x, y, on)| {
                            let (x, y) = (f32::from(x), f32::from(y));
                            let nx = a * x + c * y + f32::from(dx);
                            let ny = b * x + e * y + f32::from(dy);
                            (nx.round() as i16, ny.round() as i16, on)
                        })
                        .collect(),
                );
            }
            if flags & 0x20 == 0 {
                break;
            }
        }
        Ok(out)
    }
}

/// A simple glyph's contours (`glyf`'s simple description).
fn simple(d: &[u8], contours: usize) -> Result<Vec<Contour>, String> {
    let mut ends = Vec::with_capacity(contours);
    for i in 0..contours {
        ends.push(u16_at(d, 10 + 2 * i)? as usize);
    }
    let points = ends.last().map_or(0, |e| e + 1);
    let ins = u16_at(d, 10 + 2 * contours)? as usize;
    let mut o = 12 + 2 * contours + ins;
    let mut flags = Vec::with_capacity(points);
    while flags.len() < points {
        let f = *d.get(o).ok_or("flags past the glyph")?;
        o += 1;
        flags.push(f);
        if f & 8 != 0 {
            let r = *d.get(o).ok_or("flags past the glyph")?;
            o += 1;
            for _ in 0..r {
                flags.push(f);
            }
        }
    }
    flags.truncate(points);
    let mut coords = |short: u8, same: u8| -> Result<Vec<i16>, String> {
        let mut v = Vec::with_capacity(points);
        let mut at: i16 = 0;
        for &f in &flags {
            if f & short != 0 {
                let b = i16::from(*d.get(o).ok_or("coordinates past the glyph")?);
                o += 1;
                at = at.wrapping_add(if f & same != 0 { b } else { -b });
            } else if f & same == 0 {
                at = at.wrapping_add(i16_at(d, o)?);
                o += 2;
            }
            v.push(at);
        }
        Ok(v)
    };
    let xs = coords(2, 16)?;
    let ys = coords(4, 32)?;
    let mut out = Vec::with_capacity(contours);
    let mut first = 0;
    for end in ends {
        out.push(
            (first..=end)
                .map(|i| (xs[i], ys[i], flags[i] & 1 != 0))
                .collect(),
        );
        first = end + 1;
    }
    Ok(out)
}

/// The script whose `kern` feature is read: Latin, else the default.
fn kern_lookups(gpos: &[u8]) -> Result<Vec<u16>, String> {
    let scripts = u16_at(gpos, 4)? as usize;
    let features = u16_at(gpos, 6)? as usize;
    let script_count = u16_at(gpos, scripts)? as usize;
    let mut chosen: Option<usize> = None;
    for want in [b"latn", b"DFLT"] {
        for i in 0..script_count {
            let r = scripts + 2 + 6 * i;
            if gpos.get(r..r + 4) == Some(&want[..]) && chosen.is_none() {
                chosen = Some(scripts + u16_at(gpos, r + 4)? as usize);
            }
        }
    }
    let Some(script) = chosen else {
        return Ok(Vec::new());
    };
    let lang = u16_at(gpos, script)? as usize;
    if lang == 0 {
        return Ok(Vec::new());
    }
    let lang = script + lang;
    let count = u16_at(gpos, lang + 4)? as usize;
    let mut lookups = Vec::new();
    for i in 0..count {
        let f = u16_at(gpos, lang + 6 + 2 * i)? as usize;
        let r = features + 2 + 6 * f;
        if gpos.get(r..r + 4) != Some(&b"kern"[..]) {
            continue;
        }
        let table = features + u16_at(gpos, r + 4)? as usize;
        let n = u16_at(gpos, table + 2)? as usize;
        for k in 0..n {
            let l = u16_at(gpos, table + 4 + 2 * k)?;
            if !lookups.contains(&l) {
                lookups.push(l);
            }
        }
    }
    lookups.sort_unstable();
    Ok(lookups)
}

/// A coverage table's index for glyph `g`.
fn coverage(d: &[u8], at: usize, g: u16) -> Result<Option<usize>, String> {
    match u16_at(d, at)? {
        1 => {
            let n = u16_at(d, at + 2)? as usize;
            for i in 0..n {
                if u16_at(d, at + 4 + 2 * i)? == g {
                    return Ok(Some(i));
                }
            }
            Ok(None)
        }
        2 => {
            let n = u16_at(d, at + 2)? as usize;
            for i in 0..n {
                let r = at + 4 + 6 * i;
                let (start, end) = (u16_at(d, r)?, u16_at(d, r + 2)?);
                if (start..=end).contains(&g) {
                    return Ok(Some(u16_at(d, r + 4)? as usize + (g - start) as usize));
                }
            }
            Ok(None)
        }
        f => Err(format!("a coverage table of format {f}")),
    }
}

/// A class definition's class for glyph `g` (0 when it lists none).
fn class_of(d: &[u8], at: usize, g: u16) -> Result<usize, String> {
    match u16_at(d, at)? {
        1 => {
            let start = u16_at(d, at + 2)?;
            let n = u16_at(d, at + 4)?;
            if g >= start && g - start < n {
                return Ok(u16_at(d, at + 6 + 2 * (g - start) as usize)? as usize);
            }
            Ok(0)
        }
        2 => {
            let n = u16_at(d, at + 2)? as usize;
            for i in 0..n {
                let r = at + 4 + 6 * i;
                if (u16_at(d, r)?..=u16_at(d, r + 2)?).contains(&g) {
                    return Ok(u16_at(d, r + 4)? as usize);
                }
            }
            Ok(0)
        }
        f => Err(format!("a class definition of format {f}")),
    }
}

/// A value record's size, and the offset of its x advance in it (if it has one).
fn value_record(format: u16) -> (usize, Option<usize>) {
    let size = 2 * (format & 0xff).count_ones() as usize;
    let advance = (format & 0x4 != 0).then(|| 2 * (format & 0x3).count_ones() as usize);
    (size, advance)
}

/// A pair adjustment subtable's answer for (`a`, `b`): `None` when it doesn't apply, so the
/// lookup's next subtable is asked.
fn pair_pos(d: &[u8], at: usize, a: u16, b: u16) -> Result<Option<i32>, String> {
    let format = u16_at(d, at)?;
    let Some(index) = coverage(d, at + u16_at(d, at + 2)? as usize, a)? else {
        return Ok(None);
    };
    let (f1, f2) = (u16_at(d, at + 4)?, u16_at(d, at + 6)?);
    let ((s1, adv), (s2, _)) = (value_record(f1), value_record(f2));
    let read = |r: usize| -> Result<i32, String> {
        Ok(match adv {
            Some(o) => i32::from(i16_at(d, r + o)?),
            None => 0,
        })
    };
    match format {
        1 => {
            let set = at + u16_at(d, at + 10 + 2 * index)? as usize;
            let n = u16_at(d, set)? as usize;
            let rec = 2 + s1 + s2;
            for i in 0..n {
                let r = set + 2 + rec * i;
                if u16_at(d, r)? == b {
                    return read(r + 2).map(Some);
                }
            }
            Ok(None)
        }
        2 => {
            let c1 = class_of(d, at + u16_at(d, at + 8)? as usize, a)?;
            let c2 = class_of(d, at + u16_at(d, at + 10)? as usize, b)?;
            let (n1, n2) = (u16_at(d, at + 12)? as usize, u16_at(d, at + 14)? as usize);
            if c1 >= n1 || c2 >= n2 {
                return Ok(None);
            }
            read(at + 16 + (c1 * n2 + c2) * (s1 + s2)).map(Some)
        }
        f => Err(format!("a pair adjustment of format {f}")),
    }
}

/// The pair adjustment subtables of the `kern` lookups: their offsets in `GPOS`, each
/// lookup's in order.
fn kern_subtables(gpos: &[u8]) -> Result<Vec<Vec<usize>>, String> {
    let list = u16_at(gpos, 8)? as usize;
    let mut out = Vec::new();
    for l in kern_lookups(gpos)? {
        let lookup = list + u16_at(gpos, list + 2 + 2 * l as usize)? as usize;
        let kind = u16_at(gpos, lookup)?;
        let n = u16_at(gpos, lookup + 4)? as usize;
        let mut subs = Vec::new();
        for i in 0..n {
            let mut at = lookup + u16_at(gpos, lookup + 6 + 2 * i)? as usize;
            let mut kind = kind;
            if kind == 9 {
                // an extension: the real subtable further on
                kind = u16_at(gpos, at + 2)?;
                at += u32_at(gpos, at + 4)? as usize;
            }
            if kind == 2 {
                subs.push(at);
            }
        }
        out.push(subs);
    }
    Ok(out)
}

/// The kerning between every two of the glyphs baked (by their place in the list), in font
/// units; pairs too small to see left out.
fn kerning(font: &Font, glyphs: &[u16], units: u16) -> Result<BTreeMap<(u16, u16), i16>, String> {
    let mut out = BTreeMap::new();
    let Ok(gpos) = font.table(b"GPOS") else {
        return Ok(out);
    };
    let lookups = kern_subtables(gpos)?;
    let least = KERN_MIN * i32::from(units) / 1000;
    for (i, &a) in glyphs.iter().enumerate() {
        for (j, &b) in glyphs.iter().enumerate() {
            let mut total = 0;
            for subs in &lookups {
                for &at in subs {
                    if let Some(v) = pair_pos(gpos, at, a, b)? {
                        total += v;
                        break;
                    }
                }
            }
            if total.abs() >= least.max(1) {
                let v = i16::try_from(total).map_err(|_| "a kerning out of range".to_string())?;
                out.insert((i as u16, j as u16), v);
            }
        }
    }
    Ok(out)
}

fn bake(data: &[u8]) -> Result<Vec<u8>, String> {
    let font = Font::new(data)?;
    let head = font.table(b"head")?;
    let units = u16_at(head, 18)?;
    let long_loca = i16_at(head, 50)? != 0;
    let hhea = font.table(b"hhea")?;
    let (ascender, descender, gap) = (i16_at(hhea, 4)?, i16_at(hhea, 6)?, i16_at(hhea, 8)?);
    let metrics = u16_at(hhea, 34)? as usize;
    let glyph_count = u16_at(font.table(b"maxp")?, 4)? as usize;
    let hmtx = font.table(b"hmtx")?;
    let loca_t = font.table(b"loca")?;
    let loca: Vec<usize> = (0..=glyph_count)
        .map(|i| {
            if long_loca {
                u32_at(loca_t, 4 * i).map(|v| v as usize)
            } else {
                u16_at(loca_t, 2 * i).map(|v| v as usize * 2)
            }
        })
        .collect::<Result<_, _>>()?;
    let glyphs = Glyphs {
        glyf: font.table(b"glyf")?,
        loca,
    };
    let map = cmap(&font)?;
    let mut out = b"TGF2".to_vec();
    out.extend(units.to_le_bytes());
    out.extend(ascender.to_le_bytes());
    out.extend(descender.to_le_bytes());
    out.extend(gap.to_le_bytes());
    let mut body = Vec::new();
    let mut count: u16 = 0;
    let mut baked = Vec::new();
    for cp in charset() {
        // a font without a no-break space draws it as a space
        let g = match (map(cp), cp) {
            (0, 0xa0) => map(0x20),
            (g, _) => g,
        };
        if g == 0 {
            eprintln!("bake_font: no glyph for U+{cp:04X}, left out");
            continue;
        }
        let m = (g as usize).min(metrics.saturating_sub(1));
        let advance = u16_at(hmtx, 4 * m)?;
        let contours = glyphs.outline(g, 0)?;
        body.extend(cp.to_le_bytes());
        body.extend(advance.to_le_bytes());
        body.extend((contours.len() as u16).to_le_bytes());
        for c in contours {
            body.extend((c.len() as u16).to_le_bytes());
            for (x, y, on) in c {
                body.extend(x.to_le_bytes());
                body.extend(y.to_le_bytes());
                body.push(u8::from(on));
            }
        }
        count += 1;
        baked.push(g);
    }
    out.extend(count.to_le_bytes());
    out.extend(body);
    let pairs = kerning(&font, &baked, units)?;
    eprintln!("bake_font: {} kerning pairs", pairs.len());
    out.extend((pairs.len() as u32).to_le_bytes());
    for ((a, b), v) in pairs {
        out.extend(a.to_le_bytes());
        out.extend(b.to_le_bytes());
        out.extend(v.to_le_bytes());
    }
    Ok(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        eprintln!("usage: bake_font <font.ttf> <out.glyphs>");
        return ExitCode::from(2);
    };
    let baked = std::fs::read(input)
        .map_err(|e| format!("reading the font: {e}"))
        .and_then(|d| bake(&d))
        .and_then(|b| {
            std::fs::write(output, &b)
                .map(|()| b.len())
                .map_err(|e| format!("writing the glyphs: {e}"))
        });
    match baked {
        Ok(n) => {
            eprintln!("bake_font: {n} bytes written");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("bake_font: {e}");
            ExitCode::FAILURE
        }
    }
}
