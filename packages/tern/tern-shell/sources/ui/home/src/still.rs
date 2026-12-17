// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The frame's still part, as data: the longest run of a frame's first draws that is drawn
//! exactly as the frame before drew it, kept as a picture at the frame's size so that the
//! frames after lay it (one texture read a pixel) and draw only what follows it.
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
//! pixels. A copy is made only when the still part grew by at least [`WORTH`] screens of
//! fill ([`choose`]), so a screen whose still part is small or changes from frame to frame
//! draws as before.

use std::hash::{DefaultHasher, Hash, Hasher};

use tern_api::plane::Transfer;

use crate::levels::{self, Plan, Rect, What};
use crate::scene::{Backdrop, Scene, VIEW_H, VIEW_W};

/// The fill (in screens, shapes and glyphs counted by their quads) a still part must add
/// before it is copied: the copy costs a frame two screens' worth of plain texture reads
/// (drawn into the copy, laid from it), and each frame after one.
pub const WORTH: f32 = 1.0;

/// The still part kept: its first `draws` draw calls, of running signature `sig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Still {
    pub draws: usize,
    pub sig: u64,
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

/// Each draw's running signature: what the frame holds once it is drawn. `lower`: the
/// captures' signatures this frame (`crate::levels::fresh`), `fb` the frame's size.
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
    let mut out = Vec::with_capacity(plan.draws.len());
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
            }
        }
        out.push(h.finish());
    }
    out
}

/// The fill of the first `n` draws, in screens: each shape's and glyph's quad, cut to the
/// frame.
pub fn area(scene: &Scene, plan: &Plan, n: usize) -> f32 {
    let view = Rect::new(0.0, 0.0, VIEW_W, VIEW_H);
    let cut = |r: Rect| {
        let w = (r.x1.min(view.x1) - r.x0.max(view.x0)).max(0.0);
        let h = (r.y1.min(view.y1) - r.y0.max(view.y0)).max(0.0);
        w * h
    };
    let mut px = 0.0;
    for d in plan.draws.iter().take(n) {
        let l = &scene.layers[d.layer];
        match d.what {
            What::Shapes { start, end } => {
                for s in &l.shapes[start..end] {
                    px += cut(Rect::new(s.x, s.y, s.w, s.h));
                }
            }
            What::Glyphs => {
                for g in &l.glyphs {
                    px += cut(Rect::new(g.x, g.y, g.w, g.h));
                }
            }
        }
    }
    px / (VIEW_W * VIEW_H)
}

/// What this frame (running signatures `now`) does, given the copy kept and the frame
/// before's signatures (`last`); `area` the fill of a frame's first n draws. A copy is laid
/// while its draws are unchanged; one is made of the part still since the frame before when
/// it adds at least [`WORTH`] to the copy kept.
pub fn choose(kept: Option<Still>, last: &[u64], now: &[u64], area: impl Fn(usize) -> f32) -> Use {
    let valid = kept.filter(|k| k.draws >= 1 && now.get(k.draws - 1) == Some(&k.sig));
    let have = valid.map_or(0, |k| k.draws);
    let same = last.iter().zip(now).take_while(|(a, b)| a == b).count();
    if same > have && area(same) - area(have) >= WORTH {
        Use::Make(same)
    } else if have > 0 {
        Use::Lay(have)
    } else {
        Use::Draw
    }
}

#[cfg(test)]
mod tests;
