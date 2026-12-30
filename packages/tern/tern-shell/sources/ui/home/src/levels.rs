// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The glass's depth levels, as data: what each piece of glass bends and frosts is what is
//! drawn beneath it (the background, tiles, words and lower glass), not the background alone.
//!
//! A frame is a list of things drawn in order: each layer's shapes, then its glyphs
//! (`crate::scene`). A piece of glass that has something of its own frame beneath it (within
//! [`TOUCH`] pixels: its shadow aside) needs a picture of the frame as it was just before it,
//! a *capture*: the draws so far, rendered again into a target of their own at half or a
//! quarter of the frame's size, only over the region the glass covers, then blurred as the
//! frost says. Glass with only the background beneath samples the background's blur, made
//! once (level 0, as before levels existed).
//!
//! How levels are assigned ([`plan`]): each glass that needs one gets the span of places in
//! the draw order where a capture would hold exactly what is beneath it (after the last thing
//! it lies on, before its own shadow); the fewest captures that cut every span are taken
//! (the classic interval stabbing, each capture as late as its span allows), at most
//! [`MAX_CAPTURES`]. Level k is the k-th capture; a glass samples the latest capture that
//! holds what is beneath it. Home's screens need one to four: the bar over scrolled tiles; a
//! pane over the scrim; a focused capsule over its bar, pane or menu; a menu or list over
//! what it opens on.
//!
//! What it costs: captures are made before the frame (never a break in the frame's own
//! render pass), each over its region only, and kept from frame to frame: a capture is made
//! again only when something it holds changed ([`signature`]: everything drawn before it in
//! its region, and the lower captures its glass samples) or its glass moved out of it. While
//! what is beneath changes a capture covers just its glass; once a focused capsule moves over
//! still ground its capture is made once over the glass it sits on, so the focus moving on
//! over a pane or a menu captures nothing more ([`fresh`]). At rest Home draws no frame at
//! all.
//!
//! Over video (a transparent backdrop) glass doesn't sample the frame: no levels.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::frost::blur_plan;
use crate::scene::{Backdrop, GlyphQuad, Kind, Layer, Scene, Shape, VIEW_H, VIEW_W};

/// The most captures a frame makes; glass past them samples the latest capture below it.
pub const MAX_CAPTURES: usize = 4;
/// What lies within this many pixels of a piece of glass is beneath it (its blur gathers
/// further, [`reach`], but faintly: that alone doesn't make a level).
pub const TOUCH: f32 = 24.0;
/// Captured regions are whole blocks of this many pixels, so they fall on whole texels down
/// to a sixteenth of the frame.
const ALIGN: f32 = 16.0;
/// Up to this frost a capture is drawn at half the frame's size and filtered down (the
/// words beneath stay legible through clear glass); over it, at a quarter, straight into
/// what the glass samples (the blur hides the difference, at a quarter of the cost).
pub const SHARP_FROST: f32 = 0.3;

/// How far around a point the blur for `frost` gathers, in pixels of the frame: the blur's
/// passes' taps added up (`crate::frost::BlurPlan`), rounded up; with the blur off
/// (`Scene::blur`), no further than a texel's filtering.
pub fn reach(frost: f32, blur: bool) -> f32 {
    if !blur {
        return 8.0;
    }
    match blur_plan(frost).levels {
        0 => 8.0,
        1 => 32.0,
        _ => 80.0,
    }
}

/// A rectangle in pixels of the 1080p frame: `x0, y0` its top left, `x1, y1` past its bottom
/// right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub const EMPTY: Rect = Rect {
        x0: f32::INFINITY,
        y0: f32::INFINITY,
        x1: f32::NEG_INFINITY,
        y1: f32::NEG_INFINITY,
    };

    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        }
    }

    fn of_shape(s: &Shape) -> Rect {
        Rect::new(s.x, s.y, s.w, s.h)
    }

    fn of_glyph(g: &GlyphQuad) -> Rect {
        Rect::new(g.x, g.y, g.w, g.h)
    }

    pub fn is_empty(&self) -> bool {
        // NaN compares false: a rectangle of NaN is empty too
        !(self.x1 > self.x0 && self.y1 > self.y0)
    }

    pub fn grow(&self, by: f32) -> Rect {
        Rect {
            x0: self.x0 - by,
            y0: self.y0 - by,
            x1: self.x1 + by,
            y1: self.y1 + by,
        }
    }

    pub fn union(&self, o: &Rect) -> Rect {
        if o.is_empty() {
            return *self;
        }
        if self.is_empty() {
            return *o;
        }
        Rect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    pub fn overlaps(&self, o: &Rect) -> bool {
        !self.is_empty()
            && !o.is_empty()
            && self.x0 < o.x1
            && o.x0 < self.x1
            && self.y0 < o.y1
            && o.y0 < self.y1
    }

    pub fn contains(&self, o: &Rect) -> bool {
        o.is_empty()
            || (!self.is_empty()
                && self.x0 <= o.x0
                && self.y0 <= o.y0
                && self.x1 >= o.x1
                && self.y1 >= o.y1)
    }

    /// Grown out to whole blocks of [`ALIGN`] pixels and cut to the frame.
    pub fn aligned(&self) -> Rect {
        if self.is_empty() {
            return Rect::EMPTY;
        }
        let r = Rect {
            x0: ((self.x0 / ALIGN).floor() * ALIGN).max(0.0),
            y0: ((self.y0 / ALIGN).floor() * ALIGN).max(0.0),
            x1: ((self.x1 / ALIGN).ceil() * ALIGN).min(VIEW_W),
            y1: ((self.y1 / ALIGN).ceil() * ALIGN).min(VIEW_H),
        };
        if r.is_empty() { Rect::EMPTY } else { r }
    }

    /// The pixels of a target `size` big (the frame mapped onto all of it) that cover it:
    /// x, y, width, height, rows top-down, for a scissor.
    pub fn pixels(&self, size: (u32, u32)) -> (u32, u32, u32, u32) {
        if self.is_empty() {
            return (0, 0, 0, 0);
        }
        let (sx, sy) = (size.0 as f32 / VIEW_W, size.1 as f32 / VIEW_H);
        let x0 = (self.x0 * sx).floor().clamp(0.0, size.0 as f32) as u32;
        let y0 = (self.y0 * sy).floor().clamp(0.0, size.1 as f32) as u32;
        let x1 = (self.x1 * sx).ceil().clamp(0.0, size.0 as f32) as u32;
        let y1 = (self.y1 * sy).ceil().clamp(0.0, size.1 as f32) as u32;
        (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    fn hash_into(&self, h: &mut impl Hasher) {
        for v in [self.x0, self.y0, self.x1, self.y1] {
            v.to_bits().hash(h);
        }
    }
}

/// What one draw call draws: shapes `start..end` of its layer, or all of its glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Shapes { start: usize, end: usize },
    Glyphs,
}

/// A draw call of the frame, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draw {
    pub layer: usize,
    pub what: What,
    /// What the glass among its shapes samples: 0 the background's blur, k the k-th
    /// capture.
    pub level: usize,
    /// A picture's texture (`crate::pictures`), bound where the glass's capture would be: a
    /// picture is a draw of its own. 0: none.
    pub tex: u32,
}

/// A capture: the frame's first `draws` draw calls, over `region` (its glass and as far
/// around as the blur gathers) or `wide` (as well the glass its focused capsules sit on).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capture {
    pub draws: usize,
    pub region: Rect,
    pub wide: Rect,
}

/// A frame's draws and its captures, the captures in the order they are made (each may
/// sample the ones before it).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub draws: Vec<Draw>,
    pub captures: Vec<Capture>,
}

impl Plan {
    /// Only the first `n` captures (the rest couldn't be made): glass on the others samples
    /// the background's blur, as before levels.
    pub fn truncate(&mut self, n: usize) {
        if self.captures.len() <= n {
            return;
        }
        self.captures.truncate(n);
        for d in &mut self.draws {
            if d.level > n {
                d.level = 0;
            }
        }
    }

    /// The level each piece of glass samples, in draw order (for the tests).
    #[cfg(test)]
    pub fn glass_levels(&self, scene: &Scene) -> Vec<usize> {
        let mut out = Vec::new();
        for d in &self.draws {
            if let What::Shapes { start, end } = d.what {
                for s in &scene.layers[d.layer].shapes[start..end] {
                    if samples(s) {
                        out.push(d.level);
                    }
                }
            }
        }
        out
    }
}

/// One thing of the frame, in draw order.
#[derive(Clone, Copy, Debug)]
enum Item {
    Shape { layer: usize, index: usize },
    Glyphs { layer: usize },
}

fn drawn(layer: &Layer) -> bool {
    !layer.is_empty() && layer.alpha > 0.0
}

/// Glass that samples what is beneath it (not the still fallback over video).
fn samples(s: &Shape) -> bool {
    s.kind == Kind::Glass && s.b < 0.5 && s.opacity > 0.0
}

/// Where a rectangle of the layer shows: its fade hides everything above its top.
fn shown(layer: &Layer, mut r: Rect) -> Rect {
    if let Some((top, bottom)) = layer.fade
        && bottom > top
    {
        r.y0 = r.y0.max(top);
    }
    r
}

/// Where a shape shows; empty when it doesn't.
fn shape_shows(layer: &Layer, s: &Shape) -> Rect {
    let clear = s.kind != Kind::Glass && s.color.iter().all(|c| *c <= 0.0);
    if s.opacity <= 0.0 || clear {
        return Rect::EMPTY;
    }
    shown(layer, Rect::of_shape(s))
}

struct Frame<'a> {
    scene: &'a Scene,
    items: Vec<Item>,
}

impl Frame<'_> {
    fn new(scene: &Scene) -> Frame<'_> {
        let mut items = Vec::new();
        for (li, l) in scene.layers.iter().enumerate() {
            if !drawn(l) {
                continue;
            }
            items.extend((0..l.shapes.len()).map(|index| Item::Shape { layer: li, index }));
            if !l.glyphs.is_empty() {
                items.push(Item::Glyphs { layer: li });
            }
        }
        Frame { scene, items }
    }

    fn shape(&self, i: usize) -> Option<(&Layer, &Shape)> {
        match self.items[i] {
            Item::Shape { layer, index } => {
                let l = &self.scene.layers[layer];
                Some((l, &l.shapes[index]))
            }
            Item::Glyphs { .. } => None,
        }
    }

    fn is_shadow(&self, i: usize) -> bool {
        self.shape(i).is_some_and(|(_, s)| s.kind == Kind::Shadow)
    }

    /// Whether item `i` shows anywhere in `area`.
    fn touches(&self, i: usize, area: &Rect) -> bool {
        match self.items[i] {
            Item::Shape { layer, index } => {
                let l = &self.scene.layers[layer];
                shape_shows(l, &l.shapes[index]).overlaps(area)
            }
            Item::Glyphs { layer } => {
                let l = &self.scene.layers[layer];
                l.glyphs
                    .iter()
                    .any(|g| shown(l, Rect::of_glyph(g)).overlaps(area))
            }
        }
    }
}

/// A glass's span: captures taken before any item in `lo..=hi` hold exactly what is beneath
/// it.
#[derive(Clone, Copy, Debug)]
struct Span {
    item: usize,
    lo: usize,
    hi: usize,
}

/// The frame's draws and captures (the module's description says how).
pub fn plan(scene: &Scene) -> Plan {
    let frame = Frame::new(scene);
    let n = frame.items.len();
    let mut spans: Vec<Span> = Vec::new();
    if scene.backdrop == Backdrop::Background {
        let touch = TOUCH.min(reach(scene.frost, scene.blur));
        for i in 0..n {
            let Some((layer, s)) = frame.shape(i) else {
                continue;
            };
            if !samples(s) {
                continue;
            }
            let area = shape_shows(layer, s).grow(touch);
            let Some(below) = (0..i)
                .rev()
                .find(|&j| !frame.is_shadow(j) && frame.touches(j, &area))
            else {
                continue;
            };
            let lo = below + 1;
            let hi = (lo..i)
                .find(|&j| frame.is_shadow(j) && frame.touches(j, &area))
                .unwrap_or(i);
            spans.push(Span { item: i, lo, hi });
        }
    }
    // the fewest cuts through every span: by their ends, each cut as late as it may be
    let mut by_end: Vec<Span> = spans.clone();
    by_end.sort_by_key(|s| s.hi);
    let mut cuts: Vec<usize> = Vec::new();
    for s in &by_end {
        if cuts.iter().any(|&c| c >= s.lo && c <= s.hi) {
            continue;
        }
        if cuts.len() < MAX_CAPTURES {
            cuts.push(s.hi);
        }
    }
    cuts.sort_unstable();
    let mut level = vec![0usize; n];
    for s in &spans {
        level[s.item] = cuts.iter().rposition(|&c| c <= s.hi).map_or(0, |k| k + 1);
    }

    // the draw calls: a layer's shapes in runs, split at the cuts and where the glass's
    // level changes
    struct Run {
        layer: usize,
        start: usize,
        end: usize,
        level: Option<usize>,
    }
    let mut draws: Vec<Draw> = Vec::new();
    let mut cut_at = vec![0usize; cuts.len()];
    let mut run: Option<Run> = None;
    let flush = |run: &mut Option<Run>, draws: &mut Vec<Draw>| {
        if let Some(r) = run.take() {
            draws.push(Draw {
                layer: r.layer,
                what: What::Shapes {
                    start: r.start,
                    end: r.end,
                },
                level: r.level.unwrap_or(0),
                tex: 0,
            });
        }
    };
    for (i, item) in frame.items.iter().enumerate() {
        if let Some(k) = cuts.iter().position(|&c| c == i) {
            flush(&mut run, &mut draws);
            cut_at[k] = draws.len();
        }
        match *item {
            Item::Shape { layer, index } => {
                // a picture: a draw of its own, its texture bound; none while it is unseen
                // (asked ahead, or not faded in yet)
                if frame
                    .shape(i)
                    .is_some_and(|(_, s)| s.pic.is_some() && s.opacity <= 0.0)
                {
                    continue;
                }
                if let Some(tex) = frame.shape(i).and_then(|(_, s)| s.pic).map(|p| p.tex) {
                    flush(&mut run, &mut draws);
                    draws.push(Draw {
                        layer,
                        what: What::Shapes {
                            start: index,
                            end: index + 1,
                        },
                        level: 0,
                        tex,
                    });
                    continue;
                }
                let glass = frame.shape(i).is_some_and(|(_, s)| samples(s));
                let lvl = glass.then_some(level[i]);
                let fits = run.as_ref().is_some_and(|r| {
                    r.layer == layer
                        && r.end == index
                        && (lvl.is_none() || r.level.is_none() || r.level == lvl)
                });
                if fits {
                    if let Some(r) = run.as_mut() {
                        r.end = index + 1;
                        r.level = r.level.or(lvl);
                    }
                } else {
                    flush(&mut run, &mut draws);
                    run = Some(Run {
                        layer,
                        start: index,
                        end: index + 1,
                        level: lvl,
                    });
                }
            }
            Item::Glyphs { layer } => {
                flush(&mut run, &mut draws);
                draws.push(Draw {
                    layer,
                    what: What::Glyphs,
                    level: 0,
                    tex: 0,
                });
            }
        }
    }
    flush(&mut run, &mut draws);

    // each capture's region: its glass, as far around as the blur gathers; and wide, a
    // focused capsule's with the glass it sits on
    let mut regions = vec![Rect::EMPTY; cuts.len()];
    let mut wides = vec![Rect::EMPTY; cuts.len()];
    for s in &spans {
        let k = level[s.item];
        let Some((layer, g)) = frame.shape(s.item) else {
            continue;
        };
        if k == 0 {
            continue;
        }
        let r = shape_shows(layer, g);
        regions[k - 1] = regions[k - 1].union(&r);
        let mut w = r;
        if g.a > 0.0
            && let Some(parent) = (0..s.item).rev().find_map(|j| {
                let (pl, p) = frame.shape(j)?;
                let pr = shape_shows(pl, p);
                (p.kind == Kind::Glass && pr.overlaps(&r)).then_some(pr)
            })
        {
            w = w.union(&parent);
        }
        wides[k - 1] = wides[k - 1].union(&w);
    }
    // as far as the blur gathers, and at least as far as the rim's coarsest taps do
    let grow = reach(scene.frost, scene.blur).max(crate::lens::GATHER);
    let captures = (0..cuts.len())
        .map(|k| Capture {
            draws: cut_at[k],
            region: regions[k].grow(grow).aligned(),
            wide: wides[k].grow(grow).aligned(),
        })
        .collect();
    Plan { draws, captures }
}

/// What capture `k` holds over `region`: the frost, and everything drawn before it that
/// shows there (each shape and glyph as drawn, its layer's opacity and fade, and for glass
/// the capture it samples, by that capture's own signature in `lower`). Equal signatures,
/// equal pictures.
pub fn signature(scene: &Scene, plan: &Plan, k: usize, region: Rect, lower: &[u64]) -> u64 {
    let mut h = DefaultHasher::new();
    scene.frost.to_bits().hash(&mut h);
    scene.blur.hash(&mut h);
    region.hash_into(&mut h);
    // what lies over the background is beneath every capture
    background_into(scene, &mut h);
    let upto = plan.captures.get(k).map_or(0, |c| c.draws);
    for d in plan.draws.iter().take(upto) {
        let l = &scene.layers[d.layer];
        let mut layer_hashed = false;
        let mut layer_once = |h: &mut DefaultHasher| {
            if !layer_hashed {
                layer_hashed = true;
                d.layer.hash(h);
                l.alpha.to_bits().hash(h);
                if let Some((a, b)) = l.fade {
                    a.to_bits().hash(h);
                    b.to_bits().hash(h);
                }
            }
        };
        match d.what {
            What::Shapes { start, end } => {
                for s in &l.shapes[start..end] {
                    if !shape_shows(l, s).overlaps(&region) {
                        continue;
                    }
                    layer_once(&mut h);
                    for v in [s.kind.code(), s.x, s.y, s.w, s.h, s.radius, s.a, s.b] {
                        v.to_bits().hash(&mut h);
                    }
                    for v in s.color {
                        v.to_bits().hash(&mut h);
                    }
                    s.opacity.to_bits().hash(&mut h);
                    pic_into(s, &mut h);
                    if samples(s) && d.level > 0 {
                        lower.get(d.level - 1).hash(&mut h);
                    }
                }
            }
            What::Glyphs => {
                for g in &l.glyphs {
                    if !shown(l, Rect::of_glyph(g)).overlaps(&region) {
                        continue;
                    }
                    layer_once(&mut h);
                    for v in [g.x, g.y, g.w, g.h] {
                        v.to_bits().hash(&mut h);
                    }
                    g.atlas.hash(&mut h);
                    for v in g.color {
                        v.to_bits().hash(&mut h);
                    }
                }
            }
        }
    }
    h.finish()
}

/// A picture's texture and the part of it shown, into a signature.
fn pic_into(s: &Shape, h: &mut impl Hasher) {
    if let Some(p) = s.pic {
        p.tex.hash(h);
        for v in p.uv {
            v.to_bits().hash(h);
        }
    }
}

/// The pictures over the background (and their opacity, their place) and the shade over
/// them, into a signature: what the background's blur holds besides the frost.
pub fn background_into(scene: &Scene, h: &mut impl Hasher) {
    for s in &scene.background {
        for v in [s.x, s.y, s.w, s.h, s.radius, s.a, s.b, s.opacity] {
            v.to_bits().hash(h);
        }
        for v in s.color {
            v.to_bits().hash(h);
        }
        pic_into(s, h);
    }
    crate::ground::shade_into(scene, h);
}

/// What a capture holds: made over `region`, of a frame whose signature over it was `sig`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kept {
    pub region: Rect,
    pub sig: u64,
}

/// Whether capture `k` must be made again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fresh {
    /// What it holds is still what is beneath its glass: its signature.
    Keep(u64),
    /// Made again, over this region.
    Capture(Kept),
}

/// Capture `k` of `plan` for this frame, given what it held (`kept`) and the signatures of
/// the captures below it this frame (`lower`). Kept while what is beneath is the same and
/// its glass within it. Made again over just its glass while what is beneath changes (a
/// pane fading in over the page: every frame, so as small as it can be); over the wide
/// region when only its glass moved, what is beneath staying (the focus moving over a pane:
/// once, and then kept as it moves on).
pub fn fresh(kept: Option<Kept>, scene: &Scene, plan: &Plan, k: usize, lower: &[u64]) -> Fresh {
    let Some(cap) = plan.captures.get(k) else {
        return Fresh::Keep(0);
    };
    let mut region = cap.region;
    if let Some(c) = kept
        && signature(scene, plan, k, c.region, lower) == c.sig
    {
        if c.region.contains(&cap.region) {
            return Fresh::Keep(c.sig);
        }
        region = cap.wide;
    }
    Fresh::Capture(Kept {
        region,
        sig: signature(scene, plan, k, region, lower),
    })
}

#[cfg(test)]
mod tests;
