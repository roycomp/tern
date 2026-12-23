// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A pane's turn drawn from what is blurred once, as data: Settings coming in over Home, or
//! going.
//!
//! Drawn whole, as any other frame is, each frame of the turn draws everything beneath the
//! pane a second time, at half the frame's size, and blurs it, because the page fades and
//! the scrim darkens beneath the pane's glass from frame to frame (a capture,
//! `crate::levels`: 4.5 ms of the Pi 5's GPU), then draws the scrim over the whole frame and
//! the pane's glass over three quarters of it (3.3 ms and 8.6 ms): 22 ms in all, where a
//! frame drawn as here takes under 13. The blur is linear, so what the pane's glass
//! samples at any point of the turn is a mix of two blurred pictures that do not change
//! while it turns, darkened as the scrim darkens: what lies beneath with the page there
//! ([`beneath`] with the page) and with the page gone. Both are made ahead, while nothing
//! moves ([`sigs`] says what they hold); a frame of the turn lays the one over the other at
//! a quarter of the frame's size and the glass samples that, a window onto the one blurred
//! picture at its own place.
//!
//! Two things more come off the frame itself:
//! - the scrim is drawn round the glass's flat inside only, by the plain program (black is
//!   black through it as through the shapes'), and so is the pane's shadow (under a
//!   scissor, so each of its pixels is the one it has drawn whole), which is as dark all
//!   over that inside; the flat inside lets what is beneath it through darker by what the
//!   two would have taken ([`Marks::under`]): the same picture, but for a value rounded once
//!   where a frame drawn whole rounds three times;
//! - the pane's glass is drawn in parts ([`parts`]): its rim by the glass's program, its
//!   flat inside by a small one (`shaders::glass_inside_fs`).
//!
//! The setup wizard's turns onto Settings' pane and off it are drawn whole, and this way
//! only for the candidate `once-wizard` (`crate::candidate`): they fade Home's bars too, at a
//! share of their own ([`Turning::over`]). What is beneath is then one layer over another at
//! two opacities, which is four pictures mixed bilinearly ([`Picture::share`]): the ground
//! alone (not made where it is the generated background, black), with the bars, with the
//! page, with both. The page's pictures are wanted while the wizard hides it, so that they
//! are there when it is blurred ahead.
//!
//! The pictures are made at a rest, once a move has been over for a moment (as the still
//! part's copy), and made again at a rest where what they hold has changed, the bars
//! included ([`Sig`]); they are let go at a rest where no turn can begin.
//!
//! What differs from the frames drawn whole, all of it inside the pane's glass: the blurred
//! page fades as one picture (else each of its shapes fades, which shows where they
//! overlap), the bars are blurred as they were at the rest before the turn (they move on
//! their own as it turns), and values are rounded in another order. Everything outside the
//! pane's glass is the same to the value; so are the pane's motion, its rim, tint, frost
//! and shadow. A frame the pictures do not hold (the page changed, the frost, a backdrop
//! cross-fading) is drawn whole; so is every frame with the blur off, and the one at rest
//! after the turn.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::levels::{self, Plan, Rect, What};
use crate::scene::{Backdrop, Kind, Layer, Scene, Shape, Turn, Turning, VIEW_H, VIEW_W};

/// What the two blurred pictures cover: where the pane's glass is at any point of the turn,
/// and as far around as its capture would reach.
pub fn region(scene: &Scene, turn: &Turn) -> Rect {
    let [x, y, w, h] = turn.area;
    Rect::new(x, y, w, h)
        .grow(levels::reach(scene.frost, scene.blur).max(crate::lens::GATHER))
        .aligned()
}

/// What lies beneath the pane, as a frame of its own: the ground, the page (or not) and
/// what stays over it (or not).
pub fn beneath(scene: &Scene, turn: &Turn, page: bool, over: bool) -> Scene {
    let mut layers = if page { turn.page.clone() } else { Vec::new() };
    if over {
        layers.extend(turn.over.iter().cloned());
    }
    Scene {
        backdrop: scene.backdrop,
        background: scene.background.clone(),
        layers,
        transfer: scene.transfer,
        frost: scene.frost,
        blur: scene.blur,
        turn: None,
    }
}

fn layer_into(l: &Layer, h: &mut impl Hasher) {
    l.alpha.to_bits().hash(h);
    if let Some((a, b)) = l.fade {
        a.to_bits().hash(h);
        b.to_bits().hash(h);
    }
    l.shapes.len().hash(h);
    for s in &l.shapes {
        for v in [s.kind.code(), s.x, s.y, s.w, s.h, s.radius, s.a, s.b] {
            v.to_bits().hash(h);
        }
        for v in s.color {
            v.to_bits().hash(h);
        }
        s.opacity.to_bits().hash(h);
        if let Some(p) = s.pic {
            p.tex.hash(h);
            for v in p.uv {
                v.to_bits().hash(h);
            }
        }
    }
    for g in &l.glyphs {
        for v in [g.x, g.y, g.w, g.h] {
            v.to_bits().hash(h);
        }
        g.atlas.hash(h);
        for v in g.color {
            v.to_bits().hash(h);
        }
    }
}

/// What a blurred picture holds ([`sigs`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sig {
    /// What a frame of the turn asks of it: all but what stays over the page (the bars move
    /// on their own while the pane turns, and reach the pane's glass only through the blur,
    /// at its top edge: they are blurred as they were at the rest before).
    pub turn: u64,
    /// What a rest asks of it: that too, as it is now (a minute on, a bar's words: the
    /// picture is made again at that rest, not kept until the page changes).
    pub rest: u64,
}

/// What each blurred picture holds, by [`Picture::index`]: the frost, the area and the
/// ground; the page as it shows with the pane away where it holds the page; and, for a
/// rest ([`Sig::rest`]), what stays over the page where it holds that.
pub fn sigs(scene: &Scene, turn: &Turn) -> [Sig; 4] {
    let mut h = DefaultHasher::new();
    scene.frost.to_bits().hash(&mut h);
    scene.blur.hash(&mut h);
    for v in turn.area {
        v.to_bits().hash(&mut h);
    }
    levels::background_into(scene, &mut h);
    let layers = |layers: &[Layer], h: &mut DefaultHasher| {
        layers.len().hash(h);
        for l in layers {
            layer_into(l, h);
        }
    };
    Picture::ALL.map(|p| {
        let (page, over) = p.holds();
        let mut h = h.clone();
        p.index().hash(&mut h);
        if page {
            layers(&turn.page, &mut h);
        }
        let at_turn = h.finish();
        if over {
            layers(&turn.over, &mut h);
        }
        Sig {
            turn: at_turn,
            rest: h.finish(),
        }
    })
}

/// Where a frame of the turn departs from its plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marks {
    /// The scrim's draw call, its layer and what it leaves of what is beneath it (1: all).
    pub scrim: usize,
    pub scrim_layer: usize,
    pub dim: f32,
    /// The draw call the pane's glass is in, and its shape there (the layer's index).
    pub glass: usize,
    pub shape: usize,
    /// The capture the pane's glass samples (its level): laid from the two pictures.
    pub level: usize,
    /// How far in the glass's flat inside begins.
    pub inset: f32,
    /// How much of what is beneath the glass's flat inside shows through it: what the
    /// glass leaves (it comes in at the layer's opacity) times what the scrim leaves, and
    /// the shadows before the glass where they are `folded`.
    pub under: f32,
    /// The shadows before the glass in its layer are as dark all over its flat inside:
    /// drawn round it only.
    pub folded: bool,
    /// How far the turn is.
    pub s: f32,
    /// The shares the page and what is over it show at ([`Turning`]), and whether what is
    /// over the page fades too ([`Turn::over_fades`]: four pictures, else two).
    pub page: f32,
    pub over: f32,
    pub fades: bool,
    /// The ground is the generated background alone, black: its picture is not made, and
    /// adds nothing to the mix.
    pub black: bool,
}

/// The four pictures of what is beneath the pane, by what each holds over the ground: the
/// ground alone, with what is over the page, with the page, with both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    Ground,
    Over,
    Page,
    Both,
}

impl Picture {
    pub const ALL: [Picture; 4] = [Picture::Ground, Picture::Over, Picture::Page, Picture::Both];

    /// Its place in [`Picture::ALL`].
    pub fn index(self) -> usize {
        match self {
            Picture::Ground => 0,
            Picture::Over => 1,
            Picture::Page => 2,
            Picture::Both => 3,
        }
    }

    /// Whether it holds the page, and what is over it.
    pub fn holds(self) -> (bool, bool) {
        match self {
            Picture::Ground => (false, false),
            Picture::Over => (false, true),
            Picture::Page => (true, false),
            Picture::Both => (true, true),
        }
    }

    /// Its share of what is beneath the pane when the page shows at `page` of its opacity
    /// and what is over it at `over`: one layer over another at those opacities is the four
    /// pictures mixed bilinearly (each layer's colour and coverage enter once, times its
    /// opacity), and the blur is linear, so their blurred pictures mix the same way.
    pub fn share(self, page: f32, over: f32) -> f32 {
        let (p, o) = (page.clamp(0.0, 1.0), over.clamp(0.0, 1.0));
        match self {
            Picture::Ground => (1.0 - p) * (1.0 - o),
            Picture::Over => (1.0 - p) * o,
            Picture::Page => p * (1.0 - o),
            Picture::Both => p * o,
        }
    }
}

/// The pictures a turn mixes: where what is over the page stays, the two that hold it.
pub fn pictures(turn: &Turn) -> &'static [Picture] {
    if turn.over_fades {
        &Picture::ALL
    } else {
        &[Picture::Over, Picture::Both]
    }
}

/// The marks of a frame of the turn; none where the frame is not what a turn's is (it is
/// then drawn as it is): one black scrim over the whole frame in a layer and a draw call of
/// its own, then the pane's layer with nothing but black shadows before a box-like glass
/// that alone samples a capture.
pub fn marks(scene: &Scene, plan: &Plan, now: Turning) -> Option<Marks> {
    if scene.backdrop != Backdrop::Background || !scene.blur {
        return None;
    }
    let scrim = scene.layers.get(now.scrim)?;
    let [fill] = scrim.shapes.as_slice() else {
        return None;
    };
    let black = |s: &Shape| s.color[..3].iter().all(|c| *c == 0.0);
    let whole = fill.x <= 0.0 && fill.y <= 0.0 && fill.w >= VIEW_W && fill.h >= VIEW_H;
    let plain =
        fill.kind == Kind::Fill && fill.radius <= 0.0 && fill.pic.is_none() && fill.a == 0.0;
    if !(black(fill) && whole && plain && fill.b == 0.0)
        || !scrim.glyphs.is_empty()
        || scrim.fade.is_some()
        || !(0.0..=1.0).contains(&now.s)
    {
        return None;
    }
    let dim = 1.0 - (fill.color[3] * fill.opacity * scrim.alpha).clamp(0.0, 1.0);
    let mut of_scrim = plan
        .draws
        .iter()
        .enumerate()
        .filter(|(_, d)| d.layer == now.scrim);
    let (scrim_draw, _) = of_scrim.next()?;
    if of_scrim.next().is_some() {
        return None;
    }
    let pane = scene.layers.get(now.pane)?;
    if pane.fade.is_some() {
        return None;
    }
    let samples = |s: &Shape| s.kind == Kind::Glass && s.b < 0.5 && s.opacity > 0.0;
    let shape = pane.shapes.iter().position(samples)?;
    let glass = &pane.shapes[shape];
    let inset = crate::shaders::glass_inside_inset(glass.w, glass.h, glass.radius)?;
    // between the scrim and the glass: black shadows only (what darkens can be laid before
    // the scrim's share as well as after it)
    if !pane.shapes[..shape]
        .iter()
        .all(|s| s.kind == Kind::Shadow && black(s) && s.pic.is_none())
    {
        return None;
    }
    let glass_draw = scrim_draw + 1;
    let level = match plan.draws.get(glass_draw) {
        Some(d) if d.layer == now.pane => match d.what {
            What::Shapes { start, end } if start == 0 && shape < end => d.level,
            What::Shapes { .. } | What::Glyphs => return None,
        },
        Some(_) | None => return None,
    };
    if level == 0 {
        return None;
    }
    // no other glass samples that capture
    let alone = plan.draws.iter().all(|d| {
        let What::Shapes { start, end } = d.what else {
            return true;
        };
        d.level != level
            || scene.layers[d.layer].shapes[start..end]
                .iter()
                .enumerate()
                .all(|(i, s)| !samples(s) || (d.layer == now.pane && start + i == shape))
    });
    let cover = (pane.alpha * glass.opacity).clamp(0.0, 1.0);
    let (_, inside) = parts(glass, inset);
    let shadows = &pane.shapes[..shape];
    let folded = shadows.iter().all(|s| even_over(s, inside));
    let left = |s: &Shape| 1.0 - (s.color[3] * s.opacity * pane.alpha).clamp(0.0, 1.0);
    let shade: f32 = if folded {
        shadows.iter().map(left).product()
    } else {
        1.0
    };
    alone.then_some(Marks {
        scrim: scrim_draw,
        scrim_layer: now.scrim,
        dim,
        glass: glass_draw,
        shape,
        level,
        inset,
        under: (1.0 - cover) * dim * shade,
        folded,
        s: now.s,
        page: now.page,
        over: now.over,
        fades: false,
        black: false,
    })
}

/// Whether a shadow is as dark all over `inside` (`x0, y0, x1, y1`) as at its middle: the
/// shapes' shader draws it at full strength from four tenths of its spread inside its
/// body (the quad less the spread on every side, its corners rounded as the shader rounds
/// them); here a pixel further in. The body's distance is largest at a corner of `inside`.
pub fn even_over(shadow: &Shape, inside: [f32; 4]) -> bool {
    let spread = shadow.a.max(1.0);
    let half = [
        (shadow.w * 0.5 - spread).max(1.0),
        (shadow.h * 0.5 - spread).max(1.0),
    ];
    let least = half[0].min(half[1]);
    let r = shadow.radius.min(least);
    if shadow.kind != Kind::Shadow || r > 0.95 * least {
        return false;
    }
    let (cx, cy) = (shadow.x + shadow.w * 0.5, shadow.y + shadow.h * 0.5);
    let distance = |x: f32, y: f32| {
        let q = [
            (x - cx).abs() - (half[0] - r),
            (y - cy).abs() - (half[1] - r),
        ];
        if q[0] > 0.0 && q[1] > 0.0 {
            (q[0].powi(4) + q[1].powi(4)).sqrt().sqrt() - r
        } else {
            q[0].max(q[1]) - r
        }
    };
    let [x0, y0, x1, y1] = inside;
    [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
        .iter()
        .all(|&(x, y)| distance(x, y) <= -(0.4 * spread + 1.0))
}

/// A shape's quad less `inside` (`x0, y0, x1, y1`): four strips (top, bottom, left, right),
/// which with what of `inside` is in the quad cover it once.
pub fn round(s: &Shape, inside: [f32; 4]) -> [[f32; 4]; 4] {
    let (x0, y0, x1, y1) = (s.x, s.y, s.x + s.w, s.y + s.h);
    let (ix0, ix1) = (inside[0].clamp(x0, x1), inside[2].clamp(x0, x1));
    let (iy0, iy1) = (inside[1].clamp(y0, y1), inside[3].clamp(y0, y1));
    [
        [x0, y0, x1, iy0],
        [x0, iy1, x1, y1],
        [x0, iy0, ix0, iy1],
        [ix1, iy0, x1, iy1],
    ]
}

/// `inside` (`x0, y0, x1, y1`, of the frame as laid out) drawn in to whole pixels of a
/// target `fb` big, and those pixels (x0, y0, x1, y1, the last exclusive): what is drawn
/// over it and what is drawn round it then meet on a pixel's edge, whichever way each is
/// cut out (its own vertices, or a scissor).
pub fn snapped(inside: [f32; 4], fb: (u32, u32)) -> ([f32; 4], [u32; 4]) {
    let (sx, sy) = (fb.0 as f32 / VIEW_W, fb.1 as f32 / VIEW_H);
    let x0 = (inside[0] * sx).ceil().clamp(0.0, fb.0 as f32);
    let y0 = (inside[1] * sy).ceil().clamp(0.0, fb.1 as f32);
    let x1 = (inside[2] * sx).floor().clamp(x0, fb.0 as f32);
    let y1 = (inside[3] * sy).floor().clamp(y0, fb.1 as f32);
    (
        [x0 / sx, y0 / sy, x1 / sx, y1 / sy],
        [x0 as u32, y0 as u32, x1 as u32, y1 as u32],
    )
}

/// The target round the pixels `px` ([`snapped`]), as four scissors (x, y, width, height,
/// rows top-down): above, below, left and right of them.
pub fn outside(px: [u32; 4], fb: (u32, u32)) -> [(u32, u32, u32, u32); 4] {
    let [x0, y0, x1, y1] = px;
    [
        (0, 0, fb.0, y0),
        (0, y1, fb.0, fb.1.saturating_sub(y1)),
        (0, y0, x0, y1 - y0),
        (x1, y0, fb.0.saturating_sub(x1), y1 - y0),
    ]
}

/// A box-like glass in parts: its rim as four strips `inset` wide (top, bottom, left,
/// right), and its flat inside. Each `x0, y0, x1, y1`; together they cover the shape once.
pub fn parts(s: &Shape, inset: f32) -> ([[f32; 4]; 4], [f32; 4]) {
    let (x0, y0, x1, y1) = (s.x, s.y, s.x + s.w, s.y + s.h);
    let (ix0, iy0, ix1, iy1) = (x0 + inset, y0 + inset, x1 - inset, y1 - inset);
    (
        [
            [x0, y0, x1, iy0],
            [x0, iy1, x1, y1],
            [x0, iy0, ix0, iy1],
            [ix1, iy0, x1, iy1],
        ],
        [ix0, iy0, ix1, iy1],
    )
}

#[cfg(test)]
mod tests;
