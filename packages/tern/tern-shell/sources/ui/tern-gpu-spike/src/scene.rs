// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What is drawn where, as data: the UI-like scene, the glass panels, the blur pyramid's
//! sizes, the vertices the renderer uploads and the two small textures it samples. Pixel
//! coordinates top-down on a 1920x1080 frame; time in seconds from the run's start.

/// The UI's frame: always 1080p; the display's plane scales it to a 4K mode (ADR-0012).
pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;

/// A rectangle with rounded corners, textured or solid, premultiplied color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    /// The texture's part it shows: u0, v0, u1, v1.
    pub uv: [f32; 4],
    /// 1: solid color, no texture.
    pub solid: f32,
    pub color: [f32; 4],
}

/// Floats per vertex: position 2, position within the quad 2 (0..1), texture 2, shape 4
/// (width, height, radius, solid), color 4. The renderer's attribute layout follows.
pub const FLOATS_PER_VERTEX: usize = 14;
/// (location, floats) per attribute, in the order of `FLOATS_PER_VERTEX`.
pub const ATTRIBUTES: [(u32, i32); 5] = [(0, 2), (1, 2), (2, 2), (3, 4), (4, 4)];

/// Appends a quad's two triangles.
pub fn push_quad(out: &mut Vec<f32>, q: &Quad) {
    const CORNERS: [(f32, f32); 6] = [
        (0.0, 0.0),
        (1.0, 0.0),
        (0.0, 1.0),
        (0.0, 1.0),
        (1.0, 0.0),
        (1.0, 1.0),
    ];
    for (lx, ly) in CORNERS {
        out.extend_from_slice(&[
            q.x + lx * q.w,
            q.y + ly * q.h,
            lx,
            ly,
            q.uv[0] + lx * (q.uv[2] - q.uv[0]),
            q.uv[1] + ly * (q.uv[3] - q.uv[1]),
            q.w,
            q.h,
            q.radius,
            q.solid,
            q.color[0],
            q.color[1],
            q.color[2],
            q.color[3],
        ]);
    }
}

pub fn vertices(quads: &[Quad], out: &mut Vec<f32>) {
    out.clear();
    out.reserve(quads.len() * 6 * FLOATS_PER_VERTEX);
    for q in quads {
        push_quad(out, q);
    }
}

/// Smoothstep from 0 to 1 over u in 0..1: the focus's motion curve.
pub fn ease(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

const CARD_W: f32 = 220.0;
const CARD_H: f32 = 300.0;
const CARD_GAP: f32 = 30.0;
const CARDS_PER_ROW: usize = 8;
const ROWS_Y: [f32; 3] = [150.0, 520.0, 890.0];
/// The focus steps from card to card every this many seconds, moving over a quarter of it.
const FOCUS_STEP_S: f64 = 0.75;

/// The UI-like scene: cards (textured, rounded), a focus behind one of them, and text-sized
/// quads (a menu, a title under each card); rows scroll, the focus moves.
pub struct UiScene {
    pub cards: Vec<Quad>,
    pub text: Vec<Quad>,
}

pub fn ui_scene(t: f64) -> UiScene {
    let mut cards = Vec::with_capacity(1 + ROWS_Y.len() * CARDS_PER_ROW);
    let mut text = Vec::with_capacity(6 + ROWS_Y.len() * CARDS_PER_ROW);
    let pitch = CARD_W + CARD_GAP;
    // the focus, on row 0: a white rounded rectangle behind the card, easing between cards
    let step = (t / FOCUS_STEP_S).floor();
    let into = (t / FOCUS_STEP_S - step) * 4.0;
    let from = step.rem_euclid(6.0);
    let to = (step + 1.0).rem_euclid(6.0);
    let pos = if to > from {
        from + ease(into)
    } else {
        // wrapping back to the first card: jump at the end of the move
        if into >= 1.0 { to } else { from }
    };
    cards.push(Quad {
        x: 80.0 + pos as f32 * pitch - 12.0,
        y: ROWS_Y[0] - 12.0,
        w: CARD_W + 24.0,
        h: CARD_H + 24.0,
        radius: 28.0,
        uv: [0.0, 0.0, 1.0, 1.0],
        solid: 1.0,
        color: [0.85, 0.85, 0.85, 0.85],
    });
    for (row, &y) in ROWS_Y.iter().enumerate() {
        let speed = 40.0 + 20.0 * row as f64;
        let scroll = (t * speed).rem_euclid(f64::from(pitch)) as f32;
        for i in 0..CARDS_PER_ROW {
            let x = 80.0 + i as f32 * pitch - scroll;
            cards.push(Quad {
                x,
                y,
                w: CARD_W,
                h: CARD_H,
                radius: 18.0,
                uv: [0.0, 0.0, 1.0, 1.0],
                solid: 0.0,
                color: [1.0, 1.0, 1.0, 1.0],
            });
            let w = CARD_W - 40.0 - 30.0 * (i % 3) as f32;
            text.push(word(x + 10.0, y + CARD_H + 10.0, w, 20.0, 0.9));
        }
    }
    for k in 0..6 {
        let w = 120.0 + 20.0 * (k % 3) as f32;
        text.push(word(80.0 + k as f32 * 200.0, 60.0, w, 26.0, 1.0));
    }
    UiScene { cards, text }
}

/// A word: a strip of the glyph texture at 1:1 (it is `GLYPHS_W` wide), white.
fn word(x: f32, y: f32, w: f32, h: f32, alpha: f32) -> Quad {
    Quad {
        x,
        y,
        w,
        h,
        radius: 0.0,
        uv: [0.0, 0.0, w / GLYPHS_W as f32, 1.0],
        solid: 0.0,
        color: [alpha, alpha, alpha, alpha],
    }
}

/// The area the glass panels share, whatever their number: 1600x840, centred, so runs with
/// 1, 4 and 12 panels cover about the same pixels and differ by edges and draws.
const PANEL_AREA: (f32, f32, f32, f32) = (160.0, 120.0, 1600.0, 840.0);
const PANEL_GAP: f32 = 30.0;
/// The panels drift this far at most, so they stay on the frame.
const DRIFT_X: f32 = 24.0;
const DRIFT_Y: f32 = 16.0;

/// `n` glass panels in a grid (columns: the square root of n, rounded up), drifting with
/// time; the tint is in `color` (rgb, strength in a).
pub fn panels(n: usize, t: f64) -> Vec<Quad> {
    if n == 0 {
        return Vec::new();
    }
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
    let rows = n.div_ceil(cols);
    let (ax, ay, aw, ah) = PANEL_AREA;
    let pw = (aw - (cols - 1) as f32 * PANEL_GAP) / cols as f32;
    let ph = (ah - (rows - 1) as f32 * PANEL_GAP) / rows as f32;
    (0..n)
        .map(|i| {
            let (c, r) = (i % cols, i / cols);
            let phase = i as f64;
            let dx = DRIFT_X * (t * 0.9 + phase).sin() as f32;
            let dy = DRIFT_Y * (t * 0.7 + phase).cos() as f32;
            Quad {
                x: ax + c as f32 * (pw + PANEL_GAP) + dx,
                y: ay + r as f32 * (ph + PANEL_GAP) + dy,
                w: pw,
                h: ph,
                radius: 36.0_f32.min(pw / 4.0).min(ph / 4.0),
                uv: [0.0, 0.0, 1.0, 1.0],
                solid: 1.0,
                color: [0.85, 0.9, 1.0, 0.12],
            }
        })
        .collect()
}

/// The blur pyramid's sizes below (w, h): each level half the one above, rounded up, never
/// below 1.
pub fn pyramid(w: u32, h: u32, levels: usize) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(levels);
    let (mut w, mut h) = (w.max(1), h.max(1));
    for _ in 0..levels {
        w = w.div_ceil(2);
        h = h.div_ceil(2);
        out.push((w, h));
    }
    out
}

/// The cards' picture: opaque, a diagonal gradient with soft stripes, RGBA8 rows top first.
pub const POSTER: u32 = 256;

pub fn poster_pixels() -> Vec<u8> {
    let n = POSTER as usize;
    let mut v = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 / n as f32, y as f32 / n as f32);
            let stripe = if ((x + y) / 16) % 2 == 0 { 1.0 } else { 0.85 };
            let px = |base: f32, span: f32, f: f32| ((base + span * f) * stripe) as u8;
            v.extend_from_slice(&[
                px(40.0, 180.0, fx),
                px(60.0, 120.0, fy),
                px(140.0, 100.0, 1.0 - fx),
                255,
            ]);
        }
    }
    v
}

/// The text's "glyphs": white blobs 10 px wide, 4 px apart, a word gap every seventh, on a
/// strip `GLYPHS_W` x `GLYPHS_H`, premultiplied (transparent between).
pub const GLYPHS_W: u32 = 512;
pub const GLYPHS_H: u32 = 32;

pub fn glyph_pixels() -> Vec<u8> {
    let (w, h) = (GLYPHS_W as usize, GLYPHS_H as usize);
    let mut v = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let ink = x % 14 < 10 && (x / 14) % 7 != 6 && (6..h - 6).contains(&y);
            let a = if ink { 255 } else { 0 };
            v.extend_from_slice(&[a, a, a, a]);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quad_is_two_triangles_of_whole_vertices() {
        let q = Quad {
            x: 10.0,
            y: 20.0,
            w: 100.0,
            h: 50.0,
            radius: 8.0,
            uv: [0.0, 0.0, 0.5, 1.0],
            solid: 0.0,
            color: [1.0, 0.5, 0.25, 1.0],
        };
        let mut v = Vec::new();
        vertices(&[q, q], &mut v);
        assert_eq!(v.len(), 2 * 6 * FLOATS_PER_VERTEX);
        let total: i32 = ATTRIBUTES.iter().map(|a| a.1).sum();
        assert_eq!(total as usize, FLOATS_PER_VERTEX);
        // the last vertex: the bottom-right corner, u at the strip's end
        let last = &v[v.len() - FLOATS_PER_VERTEX..];
        assert_eq!(&last[..6], &[110.0, 70.0, 1.0, 1.0, 0.5, 1.0]);
        assert_eq!(&last[6..10], &[100.0, 50.0, 8.0, 0.0]);
        assert_eq!(&last[10..], &[1.0, 0.5, 0.25, 1.0]);
        vertices(&[], &mut v);
        assert!(v.is_empty());
    }

    #[test]
    fn the_ui_scene_has_dozens_of_quads_on_the_frame() {
        for t in [0.0, 0.3, 1.0, 7.77, 123.4] {
            let s = ui_scene(t);
            assert_eq!(s.cards.len(), 1 + 24);
            assert_eq!(s.text.len(), 24 + 6);
            for q in s.cards.iter().chain(&s.text) {
                assert!(q.w > 0.0 && q.h > 0.0);
                // on the frame or partly past its right and bottom edges (scrolling rows),
                // never wholly off it
                assert!(q.x + q.w > 0.0 && q.x < WIDTH as f32, "{q:?} at {t}");
                assert!(
                    q.y + q.h > 0.0 && q.y < HEIGHT as f32 + 200.0,
                    "{q:?} at {t}"
                );
            }
            // text samples the glyph strip at 1:1
            for q in &s.text {
                assert!((q.uv[2] * GLYPHS_W as f32 - q.w).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn the_focus_eases_between_cards() {
        let x = |t: f64| ui_scene(t).cards[0].x;
        let pitch = CARD_W + CARD_GAP;
        assert_eq!(x(0.0), 80.0 - 12.0);
        // a quarter of the step moves it one card; halfway through the move, half a card
        let half = FOCUS_STEP_S / 8.0;
        assert!((x(half) - (80.0 - 12.0 + pitch / 2.0)).abs() < 1e-3);
        assert!((x(FOCUS_STEP_S / 4.0) - (80.0 - 12.0 + pitch)).abs() < 1e-3);
        assert!((x(FOCUS_STEP_S * 0.9) - (80.0 - 12.0 + pitch)).abs() < 1e-3);
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(0.5), 0.5);
        assert_eq!(ease(1.0), 1.0);
        assert_eq!(ease(2.0), 1.0);
        assert!(ease(0.25) < 0.25 && ease(0.75) > 0.75);
    }

    #[test]
    fn panels_share_the_area_and_stay_on_the_frame() {
        for n in [1, 4, 12] {
            for t in [0.0, 1.3, 50.0] {
                let p = panels(n, t);
                assert_eq!(p.len(), n);
                let area: f32 = p.iter().map(|q| q.w * q.h).sum();
                // about the same glass whatever the count (gaps take the rest)
                assert!(area > 1_000_000.0 && area <= 1600.0 * 840.0, "{n}: {area}");
                for q in &p {
                    assert!(q.x >= 0.0 && q.y >= 0.0, "{q:?}");
                    assert!(
                        q.x + q.w <= WIDTH as f32 && q.y + q.h <= HEIGHT as f32,
                        "{q:?}"
                    );
                    assert!(q.radius <= q.w / 4.0 && q.radius <= q.h / 4.0);
                }
            }
        }
        assert!(panels(0, 0.0).is_empty());
        let grid = panels(12, 0.0);
        // 4 columns, 3 rows: the fourth panel on the first row (within the drift), the
        // fifth a row down
        assert!((grid[3].y - grid[0].y).abs() <= 2.0 * DRIFT_Y);
        assert!(grid[4].y > grid[0].y + 2.0 * DRIFT_Y + 200.0);
        assert!(grid[3].x > grid[2].x && grid[4].x < grid[1].x);
    }

    #[test]
    fn the_pyramid_halves_down_to_an_eighth() {
        assert_eq!(
            pyramid(1920, 1080, 3),
            vec![(960, 540), (480, 270), (240, 135)]
        );
        assert_eq!(pyramid(3, 1, 3), vec![(2, 1), (1, 1), (1, 1)]);
        assert_eq!(pyramid(0, 0, 1), vec![(1, 1)]);
        assert!(pyramid(1920, 1080, 0).is_empty());
    }

    #[test]
    fn the_textures_are_whole() {
        let p = poster_pixels();
        assert_eq!(p.len(), (POSTER * POSTER * 4) as usize);
        assert!(p.chunks(4).all(|px| px[3] == 255));
        let g = glyph_pixels();
        assert_eq!(g.len(), (GLYPHS_W * GLYPHS_H * 4) as usize);
        // premultiplied: no color brighter than its alpha
        assert!(g.chunks(4).all(|px| px[0] <= px[3]));
        assert!(g.chunks(4).any(|px| px[3] == 255) && g.chunks(4).any(|px| px[3] == 0));
    }
}
