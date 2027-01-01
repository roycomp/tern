// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The frame's still part, as data: the longest run of what a frame draws first that is
//! drawn exactly as the frame before drew it, kept as a picture at the frame's size so that
//! the frames after lay it (one texture read a pixel) and draw only what follows it.
//!
//! The run is counted in steps ([`Step`]): each shape of a draw call is one, a call's glyphs
//! together one. So the still part can end inside a draw call: a pane's shadow and glass are
//! still while the capsule drawn in the same call after them changes its colour (they were
//! drawn again every frame of such a move, nearly a screen of glass, the costliest thing
//! there is: 11 ms a screen on the Pi 5).
//!
//! A copy is also made while nothing moves ([`settle`]), so that the first frame of the
//! next move lays it and none of a move's frames has to draw the whole scene and the copy
//! as well.
//!
//! Why: a pane over Home (Settings: the scrim, the pane's shadow and its glass, nearly two
//! screens of fill under its words) was drawn again in every frame while only its focus
//! glided over it. On the Pi 5's V3D that put the frame over the period, and the loop then
//! aims every other flip (`crate::front`'s `aim`): the pane moved at 30 frames a second
//! where Home's rows moved at 60. Kept, a frame of it draws the lens and the rows alone.
//!
//! What a draw is, for "the same": its running signature ([`running`]), everything the frame
//! holds up to and including it (the frame's size, backdrop, curve, frost and blur, what is
//! over the background, each draw's shapes or glyphs as drawn, its layer's opacity and fade,
//! and for glass the signature of the capture it samples). Equal running signatures, equal
//! pixels. A copy is made only when the still part grew by at least [`WORTH`] ([`choose`]),
//! counted by what its shapes cost to draw ([`weight`]), so a screen whose still part is
//! small or changes from frame to frame draws as before.

use std::hash::{DefaultHasher, Hash, Hasher};

use tern_api::plane::Transfer;

use crate::levels::{self, Draw, Plan, Rect, What};
use crate::scene::{Backdrop, Kind, Scene, Shape, VIEW_H, VIEW_W};

/// What a still part must add before it is copied, in screens of a plain picture
/// ([`weight`]): laying the copy costs a frame one, more than the ground where that is
/// Home's plain background or nothing (over a file playing), so a copy has to save a frame
/// two to be worth making and laying.
pub const WORTH: f32 = 2.0;

/// What a screen of a shape costs to draw, in screens of a plain picture laid: from the
/// Pi 5's times at 1080p set against each part's fill by kind (2026-12-20: glass 11.5 ms a
/// screen, a rounded fill 3.3, a plain picture 1.9 or 1.0, a shadow 0.6). Rough, and only
/// ever a choice of what to copy: nothing drawn depends on it.
pub fn weight(s: &Shape) -> f32 {
    match s.kind {
        Kind::Glass => 6.0,
        Kind::Shadow => 0.3,
        Kind::Fill | Kind::Progress | Kind::Art | Kind::Rating | Kind::Ring => 1.8,
        Kind::Picture if s.radius <= 0.0 => 0.5,
        Kind::Picture => 1.8,
    }
}

/// A screen of glyphs' quads, as [`weight`].
pub const GLYPHS: f32 = 4.0;

/// A shape counts as big from this share of the screen on ([`settle`]).
pub const BIG: f32 = 0.125;

/// The still part kept: the frame's first `steps` steps, of running signature `sig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Still {
    pub steps: usize,
    pub sig: u64,
}

/// One step of a frame's drawing: a shape of a draw call, or a call's glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// The draw call (`Plan::draws`).
    pub draw: usize,
    /// How many of the call's shapes are drawn once this step is (a call's glyphs: 0).
    pub shapes: usize,
    /// The call's last step.
    pub last: bool,
}

/// Where the frame's first `n` steps end: so many whole draw calls, and so many shapes of
/// the next.
pub fn cut(steps: &[Step], n: usize) -> (usize, usize) {
    match n.checked_sub(1).and_then(|i| steps.get(i)) {
        None => (0, 0),
        Some(s) if s.last => (s.draw + 1, 0),
        Some(s) => (s.draw, s.shapes),
    }
}

/// The frame's draw calls from its step `from` up to its step `to` (both counts of steps),
/// each with its number in the plan: whole calls, and of a call a cut falls in the shapes on
/// that side of it.
pub fn span(plan: &Plan, steps: &[Step], from: usize, to: usize) -> Vec<(usize, Draw)> {
    let (a, b) = (cut(steps, from), cut(steps, to.min(steps.len())));
    let mut out = Vec::new();
    for (i, d) in plan.draws.iter().enumerate() {
        if i < a.0 || i > b.0 || (i == b.0 && b.1 == 0) {
            continue;
        }
        let mut d = *d;
        if let What::Shapes { start, end } = d.what {
            let lo = if i == a.0 { start + a.1 } else { start };
            let hi = if i == b.0 { start + b.1 } else { end };
            if lo >= hi {
                continue;
            }
            d.what = What::Shapes { start: lo, end: hi };
        }
        out.push((i, d));
    }
    out
}

/// The frame's steps, in order.
pub fn steps(plan: &Plan) -> Vec<Step> {
    let mut out = Vec::new();
    for (draw, d) in plan.draws.iter().enumerate() {
        match d.what {
            What::Shapes { start, end } => {
                let n = end.saturating_sub(start);
                out.extend((1..=n).map(|shapes| Step {
                    draw,
                    shapes,
                    last: shapes == n,
                }));
            }
            What::Glyphs => out.push(Step {
                draw,
                shapes: 0,
                last: true,
            }),
        }
    }
    out
}

/// What a frame does with its still part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// Drawn whole, as before.
    Draw,
    /// The kept copy laid, its draws not drawn: the frame's draws from this one on.
    Lay(usize),
    /// The first this many draws copied (drawn into the copy), then laid as [`Use::Lay`].
    Make(usize),
}

/// Each step's running signature ([`steps`], in their order): what the frame holds once it
/// is drawn. `lower`: the captures' signatures this frame (`crate::levels::fresh`), `fb`
/// the frame's size.
pub fn running(scene: &Scene, plan: &Plan, lower: &[u64], fb: (u32, u32)) -> Vec<u64> {
    let mut h = DefaultHasher::new();
    fb.hash(&mut h);
    match scene.backdrop {
        Backdrop::Background => 0u8,
        Backdrop::Clear => 1,
    }
    .hash(&mut h);
    match scene.transfer {
        Transfer::Sdr => 0u8,
        Transfer::Pq => 1,
        Transfer::Hlg => 2,
    }
    .hash(&mut h);
    scene.frost.to_bits().hash(&mut h);
    scene.blur.hash(&mut h);
    levels::background_into(scene, &mut h);
    let mut out = Vec::new();
    for d in &plan.draws {
        let l = &scene.layers[d.layer];
        d.layer.hash(&mut h);
        d.level.hash(&mut h);
        d.tex.hash(&mut h);
        if d.level > 0 {
            lower.get(d.level - 1).hash(&mut h);
        }
        l.alpha.to_bits().hash(&mut h);
        if let Some((a, b)) = l.fade {
            a.to_bits().hash(&mut h);
            b.to_bits().hash(&mut h);
        }
        match d.what {
            What::Shapes { start, end } => {
                for s in &l.shapes[start..end] {
                    for v in [s.kind.code(), s.x, s.y, s.w, s.h, s.radius, s.a, s.b] {
                        v.to_bits().hash(&mut h);
                    }
                    for v in s.color {
                        v.to_bits().hash(&mut h);
                    }
                    s.opacity.to_bits().hash(&mut h);
                    if let Some(p) = s.pic {
                        p.key.hash(&mut h);
                        p.tex.hash(&mut h);
                        for v in p.uv {
                            v.to_bits().hash(&mut h);
                        }
                    }
                    out.push(h.finish());
                }
            }
            What::Glyphs => {
                for g in &l.glyphs {
                    for v in [g.x, g.y, g.w, g.h] {
                        v.to_bits().hash(&mut h);
                    }
                    g.atlas.hash(&mut h);
                    for v in g.color {
                        v.to_bits().hash(&mut h);
                    }
                }
                out.push(h.finish());
            }
        }
    }
    out
}

/// What the frame's steps cost and which are big.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sizes {
    /// `cost[n]`: what the frame's first `n` steps cost to draw ([`weight`]: each shape's
    /// and glyph's quad, cut to the frame), so one more than there are steps.
    pub cost: Vec<f32>,
    /// The steps up to and with the last shape that covers [`BIG`] of the screen; 0: none.
    pub big: usize,
}

impl Sizes {
    pub fn cost(&self, n: usize) -> f32 {
        self.cost.get(n).copied().unwrap_or(0.0)
    }
}

/// The frame's steps measured ([`Sizes`]).
pub fn sizes(scene: &Scene, plan: &Plan) -> Sizes {
    let view = Rect::new(0.0, 0.0, VIEW_W, VIEW_H);
    let cut = |r: Rect| {
        let w = (r.x1.min(view.x1) - r.x0.max(view.x0)).max(0.0);
        let h = (r.y1.min(view.y1) - r.y0.max(view.y0)).max(0.0);
        w * h / (VIEW_W * VIEW_H)
    };
    let mut at = 0.0;
    let mut out = Sizes {
        cost: vec![0.0],
        big: 0,
    };
    for d in &plan.draws {
        let l = &scene.layers[d.layer];
        match d.what {
            What::Shapes { start, end } => {
                for s in &l.shapes[start..end] {
                    let screens = cut(Rect::new(s.x, s.y, s.w, s.h));
                    at += screens * weight(s);
                    out.cost.push(at);
                    if screens >= BIG {
                        out.big = out.cost.len() - 1;
                    }
                }
            }
            What::Glyphs => {
                for g in &l.glyphs {
                    at += cut(Rect::new(g.x, g.y, g.w, g.h)) * GLYPHS;
                }
                out.cost.push(at);
            }
        }
    }
    out
}

/// What this frame (running signatures `now`) does, given the copy kept and the frame
/// before's signatures (`last`); `cost` what a frame's first n steps cost ([`Sizes::cost`]).
/// A copy is laid while its steps are unchanged; one is made of the part still since the
/// frame before when it adds at least [`WORTH`] to the copy kept.
pub fn choose(kept: Option<Still>, last: &[u64], now: &[u64], cost: impl Fn(usize) -> f32) -> Use {
    let have = valid(kept, now);
    let same = last.iter().zip(now).take_while(|(a, b)| a == b).count();
    if same > have && cost(same) - cost(have) >= WORTH {
        Use::Make(same)
    } else if have > 0 {
        Use::Lay(have)
    } else {
        Use::Draw
    }
}

/// How many steps of this frame the copy kept holds: none where it is not this frame's.
pub fn valid(kept: Option<Still>, now: &[u64]) -> usize {
    kept.filter(|k| k.steps >= 1 && now.get(k.steps - 1) == Some(&k.sig))
        .map_or(0, |k| k.steps)
}

/// With nothing moving (the scene as the frame before drew it, all of it): the steps to copy
/// now, if any, so that the next move's first frame lays the copy. `big` and `cost` as
/// [`sizes`] gives them.
///
/// What the next move changes is not known. It is seldom a big shape (a pane, its shadow, a
/// scrim) and often a small one over them (the focus, a capsule, a line of words), so the
/// copy is taken through the last big shape and no further, where that is worth laying
/// ([`WORTH`]). A copy that holds more is made again, shorter: the move it was made in is
/// over, and one that changes a step the longer copy holds would have to draw the whole
/// frame and lay a copy of it in its first frame, where the shorter copy is laid.
pub fn settle(
    kept: Option<Still>,
    now: &[u64],
    big: usize,
    cost: impl Fn(usize) -> f32,
) -> Option<usize> {
    (big > 0 && big <= now.len() && big != valid(kept, now) && cost(big) >= WORTH).then_some(big)
}

#[cfg(test)]
mod tests;
