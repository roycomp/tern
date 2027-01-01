// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The glass's lens, its numbers in one place: a piece of glass is a slab whose rim is rounded
//! over (a bevel, a quarter circle in section), lying on what is drawn beneath it. Through
//! the flat middle what is beneath shows nearly in place, a touch magnified; through the
//! bevel the view is bent inward, through the middle towards the far side, the more the
//! steeper the bevel, so the rim shows what lies under the opposite side of the glass,
//! mirrored: the top rim a line of what is under the bottom edge, the bottom rim what is
//! above, then back to what is right behind. The bevel's tilt lights it too (a light from the
//! top left, in front), so the glass reads as a thick piece of something.
//!
//! The bevel and the bend scale with the shape (up to a most, [`BEVEL_MAX`]), so a small pill
//! bends as a large pane does, only smaller, never into pure distortion. Its width is
//! measured from the outline (`shaders::shape_fs`'s `g2box`, the same distance field as the
//! G2 corners and the capsule's ends), so it follows them with no crease; the bend eases in
//! from the flat ([`EASE`]) and points away from the shape's core (its long middle line,
//! [`away`]), so a rounded end, a capsule's or a rounded rectangle's, bends round its own
//! centre and wraps what lies under it round its rim in one unbroken band.
//!
//! The rim is always soft: four taps round the bent point, each read from the level of
//! detail as coarse as the softness ([`SOFT`]), so what it mirrors is a glow even through
//! unfrosted glass and no pixel aliases over sharp words; the flat stays one plain sample.
//!
//! The shape shader takes these numbers as constants ([`glsl`]); the functions here are the
//! same arithmetic, for the tests.

/// The bevel's width, as a part of half the shape's smaller side.
pub const BEVEL: f32 = 0.32;
/// The widest bevel, pixels of the 1080p frame (a large pane's).
pub const BEVEL_MAX: f32 = 34.0;
/// How far the bevel bends the view: the shift is this times the bevel's width times its
/// slope (0 on the flat, steeper to the edge).
pub const DEPTH: f32 = 3.2;
/// The bend eases in over this part of the bevel from where it leaves the flat (its slope
/// times a smooth step), so what it bends in starts to curve gently, with no crease.
pub const EASE: f32 = 0.5;
/// The farthest the view is bent: this part of the shape's smaller side (at a capsule's end
/// the rim looks in towards the end's middle, never down the whole capsule).
pub const REACH: f32 = 0.76;
/// The flat middle's magnification: what is beneath is drawn this much larger, from the
/// shape's centre.
pub const MAGNIFY: f32 = 0.03;
/// The rim's softness: what the bevel shows is gathered over [`SOFT`] pixels round the bent
/// point, and [`SOFT_SHIFT`] of the bend more, so its mirror is a glow even through
/// unfrosted glass (and no pixel's few samples alias over sharp words). It eases in from
/// [`SOFT_ZONE`] bevel widths in from the edge, so what the bevel bends in has a soft edge.
pub const SOFT: f32 = 10.0;
pub const SOFT_SHIFT: f32 = 0.2;
pub const SOFT_ZONE: f32 = 1.6;
/// What the glass samples is a quarter of the frame: a texel is this many pixels of it. Its
/// levels of detail go [`LOD_MAX`] down (`crate::render` makes them), the rim's taps reading
/// the one as coarse as its softness.
pub const TEXEL: f32 = 4.0;
pub const LOD_MAX: f32 = 4.0;
/// How far round a piece of glass its rim's taps gather at most, pixels: what the capture
/// beneath it must hold (`crate::levels`). The softest rim (its shift at most the smaller
/// side of a pane's, 0.76 x 800) reads level `LOD_MAX`, whose texels are 64 px.
pub const GATHER: f32 = 64.0;
/// Bent samples stay this many pixels inside the shape's box: what is beneath it and nothing
/// past it (a capture holds the region its glass covers, `crate::levels`).
pub const INSET: f32 = 2.0;
/// The bevel's light: lit where it faces the light, darker where it faces away.
pub const LIGHT: f32 = 0.10;
pub const SHADE: f32 = 0.22;
/// The bevel's sheen towards its edge, where the glass turns away from the eye.
pub const SHEEN: f32 = 0.10;
/// What shows through is made this much more vivid at full frost (none at 0: clear glass).
pub const SATURATE: f32 = 0.5;
/// The bevel gathers light: from where its slope is 0 to where it is [`RIM_SLOPE`], what it
/// bends in grows more vivid by [`RIM_VIVID`], brighter by [`RIM_GAIN`] (a part), and the
/// glass's tint over it fades by [`RIM_CLEAR`] (a part), so the colour it wraps round the rim
/// stays strong while the flat is frosted. Dark beneath stays dark.
pub const RIM_SLOPE: f32 = 1.0;
pub const RIM_VIVID: f32 = 0.4;
pub const RIM_GAIN: f32 = 0.15;
pub const RIM_CLEAR: f32 = 0.7;
/// The steepest slope the arithmetic takes (the edge's own is a right angle).
pub const SLOPE_MAX: f32 = 40.0;
/// How light (0 to 1, as the screen shows it) what lies behind a piece of glass may be before
/// the glass darkens it, all over and evenly, for its white words to read: lighter than this it
/// is brought down to this, and a darker picture is left as it is. The material lays a little
/// light of its own over it, so over white the glass comes out half as bright as the white
/// (the user's 50 %, 2027-01-01): white words then stand at about 4 to 1 on it at rest, and
/// over 3 to 1 with the focus.
pub const SHADE_ABOVE: f32 = 0.45;
/// The points it is measured at, across and down the glass (`shaders::glass_vs`).
pub const SHADE_ACROSS: f32 = 6.0;
pub const SHADE_DOWN: f32 = 4.0;

/// The bevel's width for a shape `w` by `h` pixels.
pub fn bevel(w: f32, h: f32) -> f32 {
    (0.5 * w.min(h) * BEVEL).clamp(0.0, BEVEL_MAX)
}

/// The bevel's slope `inside` pixels in from the edge: 0 on the flat (a bevel's width in and
/// more), rising to [`SLOPE_MAX`] at the edge.
#[cfg(test)]
pub fn slope(inside: f32, bevel: f32) -> f32 {
    if bevel <= 0.0 {
        return 0.0;
    }
    let u = 1.0 - (inside / bevel).clamp(0.0, 1.0);
    // eased in where the bevel leaves the flat, so the bend starts gently
    let e = (u / EASE).clamp(0.0, 1.0);
    let ease = e * e * (3.0 - 2.0 * e);
    (u / (1.0 - u * u).max(1e-6).sqrt() * ease).min(SLOPE_MAX)
}

/// The way the lens bends at `p` (from the shape's centre) in a shape `w` by `h`, outward:
/// from its core, the middle line along its longer side.
#[cfg(test)]
pub fn away(p: (f32, f32), w: f32, h: f32) -> (f32, f32) {
    let m = 0.5 * w.min(h);
    let (cx, cy) = (0.5 * w - m, 0.5 * h - m);
    let a = (p.0 - p.0.clamp(-cx, cx), p.1 - p.1.clamp(-cy, cy));
    let l = (a.0 * a.0 + a.1 * a.1).sqrt();
    if l > 1e-3 {
        (a.0 / l, a.1 / l)
    } else {
        (0.0, 0.0)
    }
}

/// How far the view is bent `inside` pixels in from the edge of a shape `w` by `h`.
#[cfg(test)]
pub fn shift(inside: f32, w: f32, h: f32) -> f32 {
    let b = bevel(w, h);
    (DEPTH * b * slope(inside, b)).min(REACH * w.min(h))
}

/// The numbers as the shape shader's constants.
pub fn glsl() -> String {
    let c = |name: &str, v: f32| format!("const float {name} = {v:?};\n");
    [
        c("LENS_BEVEL", BEVEL),
        c("LENS_BEVEL_MAX", BEVEL_MAX),
        c("LENS_DEPTH", DEPTH),
        c("LENS_EASE", EASE),
        c("LENS_REACH", REACH),
        c("LENS_MAGNIFY", MAGNIFY),
        c("LENS_SOFT", SOFT),
        c("LENS_SOFT_SHIFT", SOFT_SHIFT),
        c("LENS_SOFT_ZONE", SOFT_ZONE),
        c("LENS_TEXEL", TEXEL),
        c("LENS_LOD_MAX", LOD_MAX),
        c("LENS_INSET", INSET),
        c("LENS_LIGHT", LIGHT),
        c("LENS_SHADE", SHADE),
        c("LENS_SHEEN", SHEEN),
        c("LENS_SATURATE", SATURATE),
        c("LENS_RIM_SLOPE", RIM_SLOPE),
        c("LENS_RIM_VIVID", RIM_VIVID),
        c("LENS_RIM_GAIN", RIM_GAIN),
        c("LENS_RIM_CLEAR", RIM_CLEAR),
        c("LENS_SLOPE_MAX", SLOPE_MAX),
        c("LENS_SHADE_ABOVE", SHADE_ABOVE),
        c("LENS_SHADE_ACROSS", SHADE_ACROSS),
        c("LENS_SHADE_DOWN", SHADE_DOWN),
    ]
    .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bevel_and_the_bend_scale_with_the_shape_up_to_the_most() {
        // a pill half the size: half the bevel, half the bend at the same place in it
        let (w, h) = (300.0, 64.0);
        let b = bevel(w, h);
        assert!((bevel(w * 0.5, h * 0.5) - b * 0.5).abs() < 1e-4);
        for f in [0.1, 0.3, 0.5, 0.8] {
            let big = shift(b * f, w, h);
            let small = shift(b * 0.5 * f, w * 0.5, h * 0.5);
            assert!((small - big * 0.5).abs() < 1e-3, "{f}: {small} {big}");
        }
        // a pane: the bevel stops growing
        assert_eq!(bevel(1700.0, 800.0), BEVEL_MAX);
        assert!(bevel(1700.0, 800.0) < 0.5 * 800.0 * BEVEL);
        // a small pill keeps most of itself flat: the bevel under half its half height
        assert!(bevel(120.0, 40.0) < 20.0 * 0.5);
        assert_eq!(bevel(0.0, 10.0), 0.0);
    }

    #[test]
    fn the_flat_is_not_bent_and_the_bend_grows_to_the_edge() {
        let (w, h) = (640.0, 140.0);
        let b = bevel(w, h);
        assert_eq!(shift(b, w, h), 0.0);
        assert_eq!(shift(b * 3.0, w, h), 0.0);
        let mut last = 0.0;
        for i in (0..100).rev() {
            let s = shift(b * i as f32 / 100.0, w, h);
            assert!(s >= last, "{i}");
            last = s;
        }
        // at the edge it looks past the middle towards the far side, never past it
        assert!(shift(0.0, w, h) > 0.75 * h);
        assert!(shift(0.0, w, h) <= REACH * h);
        // halfway into the bevel it already looks well inward: the rim mirrors
        assert!(shift(b * 0.5, w, h) > b * 0.5);
    }

    #[test]
    fn a_rounded_end_bends_round_its_own_centre_with_no_break() {
        let (w, h) = (726.0, 159.0);
        let end = (-0.5 * w + 0.5 * h, 0.0);
        // round the left end, just inside the outline: every way points away from the end's
        // centre, and turns a little from one point to the next, never jumps
        let mut last: Option<(f32, f32)> = None;
        for i in 0..=180 {
            let t = std::f32::consts::PI * (0.5 + i as f32 / 180.0);
            let r = 0.5 * h - 3.0;
            let p = (end.0 + r * t.cos(), end.1 - r * t.sin());
            let a = away(p, w, h);
            let radial = ((p.0 - end.0) / r, (p.1 - end.1) / r);
            assert!(a.0 * radial.0 + a.1 * radial.1 > 0.999, "{i}: {a:?}");
            if let Some(l) = last {
                assert!(a.0 * l.0 + a.1 * l.1 > 0.99, "{i}: a jump");
            }
            last = Some(a);
        }
        // along the top it is straight up
        assert_eq!(away((0.0, -70.0), w, h), (0.0, -1.0));
    }

    #[test]
    fn the_rims_coarsest_level_lies_within_what_is_captured() {
        assert!(TEXEL * 2f32.powf(LOD_MAX) <= GATHER);
        // a level's texel covers what the rim's taps spread over
        let most = SOFT + SOFT_SHIFT * REACH * 1080.0;
        assert!(
            most / TEXEL >= 2f32.powf(LOD_MAX),
            "the coarsest level is reached"
        );
    }

    #[test]
    fn the_constants_reach_the_shader() {
        let g = glsl();
        assert!(g.contains(&format!("const float LENS_BEVEL_MAX = {BEVEL_MAX:?};")));
        assert!(g.contains(&format!("const float LENS_DEPTH = {DEPTH:?};")));
        // every number a float literal in GLSL's eyes
        for line in g.lines() {
            let v = line.trim_end_matches(';').rsplit(' ').next().unwrap_or("");
            assert!(v.contains('.') || v.contains('e'), "{line}");
        }
        assert!(crate::shaders::shape_fs().contains(&g));
    }
}
