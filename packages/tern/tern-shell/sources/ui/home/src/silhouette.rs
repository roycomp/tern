// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A picture's shadow (the player's clear logo's): its own alpha, padded, made smaller and
//! blurred, once per picture as it is uploaded, so the shadow follows the logo's letters and
//! costs one small texture read a pixel when drawn ([`crate::scene::Fit::Shadow`]). Plain
//! data, tested on the host; the renderer uploads what [`shadow`] makes.

/// How far the shadow reaches past the picture on each side, as a share of its height.
pub const PAD: f32 = 0.12;
/// The shadow's texture is made no taller than this (the blur hides the rest).
const MAX_H: u32 = 64;

/// The shadow's margin, in the picture's pixels, for a picture `h` high.
pub fn pad(h: u32) -> u32 {
    ((h as f32 * PAD).round() as u32).max(2)
}

/// A picture's shadow: `w` by `h` RGBA (premultiplied white, the picture's alpha blurred),
/// covering the picture and [`pad`] of its height around it; none for an empty picture or
/// one whose pixels don't match its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shadow {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The shadow of the `width` by `height` premultiplied RGBA picture `rgba`.
pub fn shadow(width: u32, height: u32, rgba: &[u8]) -> Option<Shadow> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return None;
    }
    let p = pad(height) as usize;
    let (pw, ph) = (w + 2 * p, h + 2 * p);
    // made smaller by a whole step: each texel the mean of k by k of the padded alpha
    let k = (ph as u32).div_ceil(MAX_H).max(1) as usize;
    let (sw, sh) = (pw.div_ceil(k), ph.div_ceil(k));
    let mut a = vec![0f32; sw * sh];
    for y in 0..h {
        let row = &rgba[y * w * 4..(y + 1) * w * 4];
        let sy = (y + p) / k;
        for x in 0..w {
            let sx = (x + p) / k;
            a[sy * sw + sx] += f32::from(row[x * 4 + 3]);
        }
    }
    let n = (k * k) as f32;
    for v in &mut a {
        *v /= n;
    }
    // three box blurs, near enough a Gaussian, over about a third of the margin
    let r = ((p / k) / 3).max(1);
    for _ in 0..3 {
        a = blur(&a, sw, sh, r, true);
        a = blur(&a, sw, sh, r, false);
    }
    let mut out = Vec::with_capacity(sw * sh * 4);
    for v in a {
        let b = v.round().clamp(0.0, 255.0) as u8;
        out.extend_from_slice(&[b, b, b, b]);
    }
    Some(Shadow {
        width: sw as u32,
        height: sh as u32,
        rgba: out,
    })
}

/// A box blur of radius `r` along rows (`across`) or columns; outside is nothing.
fn blur(a: &[f32], w: usize, h: usize, r: usize, across: bool) -> Vec<f32> {
    let mut out = vec![0f32; a.len()];
    let (len, lines) = if across { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| {
        if across { line * w + i } else { i * w + line }
    };
    let n = (2 * r + 1) as f32;
    for line in 0..lines {
        let mut sum = 0f32;
        for i in 0..=r.min(len - 1) {
            sum += a[at(line, i)];
        }
        for i in 0..len {
            out[at(line, i)] = sum / n;
            if i + r + 1 < len {
                sum += a[at(line, i + r + 1)];
            }
            if i >= r {
                sum -= a[at(line, i - r)];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 100 by 40 picture: an opaque bar in its left half, the rest clear.
    fn bar() -> Vec<u8> {
        let mut px = vec![0u8; 100 * 40 * 4];
        for y in 10..30 {
            for x in 5..45 {
                px[(y * 100 + x) * 4..][..4].copy_from_slice(&[255; 4]);
            }
        }
        px
    }

    #[test]
    fn the_shadow_follows_the_picture_s_shape_with_a_margin_round_it() {
        let s = shadow(100, 40, &bar()).expect("a shadow");
        let p = pad(40) as usize;
        assert_eq!((s.width, s.height), (100 + 2 * p as u32, 40 + 2 * p as u32));
        let a = |x: usize, y: usize| s.rgba[(y * s.width as usize + x) * 4 + 3];
        // dark under the bar, nothing under the clear half, soft at the bar's edge
        assert!(a(p + 25, p + 20) > 200);
        assert_eq!(a(p + 80, p + 20), 0);
        let edge = a(p + 45, p + 20);
        assert!(edge > 30 && edge < 220, "soft: {edge}");
        // white, premultiplied
        let i = ((p + 20) * s.width as usize + p + 25) * 4;
        assert!(s.rgba[i..i + 4].iter().all(|&c| c == s.rgba[i + 3]));
    }

    #[test]
    fn a_tall_picture_s_shadow_is_made_small() {
        let (w, h) = (500u32, 300u32);
        let px = vec![255u8; (w * h * 4) as usize];
        let s = shadow(w, h, &px).expect("a shadow");
        assert!(s.height <= MAX_H);
        // the margin keeps its share of the whole
        let share = s.height as f32 / (h + 2 * pad(h)) as f32;
        assert!((s.width as f32 / (w + 2 * pad(h)) as f32 - share).abs() < 0.02);
    }

    #[test]
    fn a_broken_picture_has_no_shadow() {
        assert!(shadow(0, 10, &[]).is_none());
        assert!(shadow(10, 10, &[0; 12]).is_none());
    }
}
