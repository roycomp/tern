// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The glass drawn by this machine's GL (Mesa's software rasteriser on the build machine),
//! checked by its pixels against the reference set-ups: what the lens does, not how it looks.
//! Skipped, saying so, where there is no GL to draw with.

use tern_api::plane::Transfer;

use super::*;

const W: usize = VIEW_W as usize;

struct Frame(Vec<u8>);

impl Frame {
    fn px(&self, x: f32, y: f32) -> [f32; 3] {
        let i = (y as usize * W + x as usize) * 4;
        [0, 1, 2].map(|c| f32::from(self.0[i + c]) / 255.0)
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The scene drawn at 1920x1080; none without GL here.
fn drawn(r: &mut Option<Renderer>, scene: &Scene) -> Option<Frame> {
    let r = r.as_mut()?;
    match r.offscreen(scene, (VIEW_W as u32, VIEW_H as u32)) {
        Ok(px) => Some(Frame(px)),
        Err(e) => panic!("drawing the scene: {e}"),
    }
}

fn renderer(fonts: &Fonts) -> Option<Renderer> {
    match Renderer::new(fonts) {
        Ok((r, _)) => Some(r),
        Err(e) => {
            eprintln!("no GL on this machine, the glass's pixels unchecked: {e}");
            None
        }
    }
}

#[test]
fn the_rim_shows_what_lies_under_the_far_side() {
    let Ok(fonts) = Fonts::load() else {
        panic!("the baked fonts load");
    };
    let mut r = renderer(&fonts);
    for frost in [0.0, 0.5, 1.0] {
        let Some(f) = drawn(&mut r, &glass_reference(&fonts, frost, Transfer::Sdr)) else {
            return;
        };
        let [x0, y0, w, h, _] = REF_PANEL;
        let x = x0 + w * 0.8;
        // the top rim lies over the dark field, yet shows the blue from under the bottom
        let top = f.px(x, y0 + 1.0);
        let field = f.px(x, y0 - 4.0);
        assert!(top[2] > top[0] + 0.15, "{frost}: top rim {top:?}");
        assert!(top[2] > field[2] + 0.15, "{frost}: {top:?} over {field:?}");
        if frost < 1.0 {
            // the bottom, going down: the blue behind, then (mirrored) the black above it
            let ys: Vec<f32> = (REF_SPLIT as i32..(y0 + h) as i32 - 2)
                .map(|y| y as f32)
                .collect();
            let blue = ys.iter().position(|&y| {
                let c = f.px(x, y);
                c[2] > c[0] + 0.12
            });
            let Some(blue) = blue else {
                panic!("{frost}: no blue at the bottom");
            };
            let b = luma(f.px(x, ys[blue]));
            assert!(
                ys[blue..].iter().any(|&y| luma(f.px(x, y)) < b * 0.75),
                "{frost}: nothing darker below the blue"
            );
        }
        // the flat middle, over the field, shows it nearly in place: no blue there
        let mid = f.px(x, y0 + h * 0.3);
        assert!(mid[2] < mid[0] + 0.05, "{frost}: the middle {mid:?}");
    }
}

#[test]
fn a_capsules_end_wraps_what_lies_under_it_round_its_rim() {
    let Ok(fonts) = Fonts::load() else {
        panic!("the baked fonts load");
    };
    let mut r = renderer(&fonts);
    let Some(f) = drawn(&mut r, &glass_reference_2(&fonts, 0.5, Transfer::Sdr)) else {
        return;
    };
    let [px, py, pw, ph] = REF2_PILL;
    let [dx, dy, _] = REF2_DISC;
    let orange = |c: [f32; 3]| c[0] > c[2] + 0.3;
    // the end's tip, its top and its bottom over the dark page beside the disc: all orange
    for (x, y) in [
        (px + 3.0, py + ph * 0.5),
        (px + 40.0, py + 2.0),
        (px + 40.0, py + ph - 3.0),
    ] {
        let c = f.px(x, y);
        assert!(orange(c), "the rim at {x},{y}: {c:?}");
    }
    // the far end lies over the dark page: its rim nearly neutral
    let c = f.px(px + pw - 3.0, py + ph * 0.5);
    assert!(!orange(c), "the far end {c:?}");
    // the panel's left end over the avatar the same, its top rim too
    let [x0, y0, _, _, _] = REF2_PANEL;
    assert!(orange(f.px(x0 + 3.0, dy)), "{:?}", f.px(x0 + 3.0, dy));
    assert!(orange(f.px(dx, y0 + 2.0)), "{:?}", f.px(dx, y0 + 2.0));
}

#[test]
fn the_glass_draws_through_each_curve_and_without_anything_beneath() {
    let Ok(fonts) = Fonts::load() else {
        panic!("the baked fonts load");
    };
    let mut r = renderer(&fonts);
    let [x0, y0, w, h, _] = REF_PANEL;
    let (x, y) = (x0 + w * 0.8, y0 + h * 0.3);
    let mut seen = Vec::new();
    for transfer in [Transfer::Sdr, Transfer::Pq, Transfer::Hlg] {
        let Some(f) = drawn(&mut r, &glass_reference(&fonts, 0.5, transfer)) else {
            return;
        };
        seen.push(f.px(x, y));
        // the still fallback (over video): nothing sampled, the panel still drawn
        let mut s = glass_reference(&fonts, 0.5, transfer);
        s.backdrop = crate::scene::Backdrop::Clear;
        for l in &mut s.layers {
            for g in l.shapes.iter_mut().filter(|g| g.kind == Kind::Glass) {
                g.b = 1.0;
            }
        }
        let Some(f) = drawn(&mut r, &s) else {
            return;
        };
        let c = f.px(x, y);
        assert!(luma(c) > 0.05, "{transfer:?}: the fallback {c:?}");
    }
    // the same grey through each curve: PQ and HLG at the reference white (203 cd/m², 75 %
    // HLG), as `shaders::common!`'s `encode` puts it
    let lin = seen[0][1].powf(2.2);
    let y = (lin * 203.0 / 10000.0).powf(0.159_301_76);
    let pq = ((0.835_937_5 + 18.851_563 * y) / (1.0 + 18.6875 * y)).powf(78.84375);
    let e = lin * 0.2646;
    let hlg = if e <= 1.0 / 12.0 {
        (3.0 * e).sqrt()
    } else {
        0.178_832_77 * (12.0 * e - 0.284_668_92).ln() + 0.559_910_7
    };
    assert!((seen[1][1] - pq).abs() < 0.02, "PQ {seen:?}, {pq}");
    assert!((seen[2][1] - hlg).abs() < 0.02, "HLG {seen:?}, {hlg}");
}

#[test]
fn the_rating_icons_draw_their_colours_and_white_in_black_and_white() {
    let Ok(fonts) = Fonts::load() else {
        panic!("the baked fonts load");
    };
    let mut r = renderer(&fonts);
    // each glyph 200 across on black, in colour (top) and in black and white (below)
    const SIZE: f32 = 200.0;
    let mut l = Layer::new();
    l.shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color(grey(0.0, 1.0)));
    for glyph in 0..5u8 {
        for (row, mono) in [(0.0, 0.0), (1.0, 1.0)] {
            let x = 100.0 + f32::from(glyph) * 300.0;
            l.shapes.push(
                Shape::new(Kind::Rating, x, 100.0 + row * 300.0, SIZE, SIZE, 0.0)
                    .params(f32::from(glyph), mono)
                    .color([1.0; 4]),
            );
        }
    }
    let scene = Scene::new(Backdrop::Clear, vec![l], Transfer::Sdr, 0.0);
    let Some(f) = drawn(&mut r, &scene) else {
        return;
    };
    // a point of a glyph by its own coordinates (-1..1 across)
    let at = |glyph: u8, mono: bool, qx: f32, qy: f32| {
        let x = 100.0 + f32::from(glyph) * 300.0 + (qx + 1.0) * SIZE * 0.5;
        let y = 100.0 + if mono { 300.0 } else { 0.0 } + (qy + 1.0) * SIZE * 0.5;
        f.px(x, y)
    };
    let red = |c: [f32; 3]| c[0] > 0.6 && c[1] < 0.35 && c[2] < 0.35;
    let green = |c: [f32; 3]| c[1] > 0.45 && c[1] > c[0] + 0.15 && c[1] > c[2] + 0.2;
    let amber = |c: [f32; 3]| c[0] > 0.8 && c[1] > 0.55 && c[2] < 0.3;
    let white = |c: [f32; 3]| c.iter().all(|v| *v > 0.85);
    let dark = |c: [f32; 3]| c.iter().all(|v| *v < 0.2);
    // the tomato's body, its leaves; the splat; the tub's red stripe; the badge round its star
    let tomato = at(0, false, 0.4, 0.4);
    assert!(red(tomato), "tomato {tomato:?}");
    let leaf = at(0, false, 0.0, -0.56);
    assert!(green(leaf), "leaf {leaf:?}");
    let splat = at(1, false, 0.0, 0.0);
    assert!(green(splat), "splat {splat:?}");
    let badge = at(4, false, 0.72, 0.0);
    assert!(amber(badge), "badge {badge:?}");
    let star = at(4, false, 0.0, 0.05);
    assert!(dark(star), "star {star:?}");
    // in black and white: white, the star cut out of its badge; nothing outside
    for (glyph, qx, qy) in [(0, 0.4, 0.4), (1, 0.0, 0.0), (4, 0.72, 0.0)] {
        let c = at(glyph, true, qx, qy);
        assert!(white(c), "{glyph}: {c:?}");
    }
    assert!(dark(at(4, true, 0.0, 0.05)));
    assert!(dark(at(0, true, 0.98, -0.98)));
}

/// A capsule and a panel of Home's glass over `left` and `right`, greys of half the frame
/// each, which meet in the middle of both.
fn glass_over(left: f32, right: f32, focus: f32, frost: f32) -> Scene {
    let mut ground = Layer::new();
    for (x, v) in [(0.0, left), (VIEW_W * 0.5, right)] {
        ground
            .shapes
            .push(Shape::new(Kind::Fill, x, 0.0, VIEW_W * 0.5, VIEW_H, 0.0).color(grey(v, 1.0)));
    }
    let mut top = Layer::new();
    for (w, h, y, r) in [(440.0, 72.0, 100.0, 36.0), (1400.0, 600.0, 300.0, 40.0)] {
        top.shapes.push(
            Shape::new(Kind::Glass, (VIEW_W - w) * 0.5, y, w, h, r)
                .params(focus, 0.0)
                .color([0.86, 0.91, 1.0, 0.10]),
        );
    }
    let mut s = nothing_at(frost);
    s.layers = vec![ground, top];
    s
}

/// A scene with nothing in it, at a frost.
fn nothing_at(frost: f32) -> Scene {
    Scene {
        backdrop: Backdrop::Background,
        background: Vec::new(),
        shade: crate::scene::Shade::NONE,
        layers: Vec::new(),
        transfer: Transfer::Sdr,
        frost,
        blur: true,
        turn: None,
    }
}

#[test]
fn glass_over_a_light_picture_darkens_for_its_words_and_over_a_dark_one_does_not() {
    let Ok(fonts) = Fonts::load() else {
        panic!("the baked fonts load");
    };
    let mut r = renderer(&fonts);
    // the capsule's flat and the panel's, left and right of the middle
    let (pill, panel) = (136.0, 600.0);
    let (l, rt) = (VIEW_W * 0.5 - 120.0, VIEW_W * 0.5 + 120.0);
    for frost in [0.0, 0.3, 1.0] {
        for focus in [0.0, 1.0] {
            let mut at = |left: f32, right: f32, x: f32, y: f32| {
                drawn(&mut r, &glass_over(left, right, focus, frost)).map(|f| luma(f.px(x, y)))
            };
            for y in [pill, panel] {
                let what = format!("frost {frost}, focus {focus}, at {y}");
                let Some(white) = at(1.0, 1.0, l, y) else {
                    return;
                };
                // white comes out about half as bright, a little more with the focus
                assert!((0.42..0.66).contains(&white), "{what}: over white {white}");
                // a little light and very light come out alike: no step where it sets in
                let light = at(0.7, 0.7, l, y).unwrap_or(0.0);
                assert!((light - white).abs() < 0.02, "{what}: {light} {white}");
                // a dark picture is left as it is: the glass only lays its light over it
                for v in [0.0, 0.2, 0.4] {
                    let dark = at(v, v, l, y).unwrap_or(0.0);
                    assert!(dark >= v - 0.01, "{what}: over {v}, {dark}");
                }
                // half of it over white is darkened nearly as all of it is, and both halves
                // alike: one shade for the whole piece
                let (a, b) = (at(1.0, 0.0, l, y), at(0.0, 1.0, rt, y));
                let (a, b) = (a.unwrap_or(1.0), b.unwrap_or(1.0));
                assert!(
                    a < white + 0.16,
                    "{what}: half white {a}, all white {white}"
                );
                assert!((a - b).abs() < 0.02, "{what}: {a} {b}");
            }
        }
    }
}

#[test]
fn a_glass_s_shade_is_even_and_what_lies_beside_it_does_not_count() {
    let Ok(fonts) = Fonts::load() else {
        panic!("the baked fonts load");
    };
    let mut r = renderer(&fonts);
    let over = |beside: f32| {
        let mut s = glass_over(1.0, 1.0, 0.0, 0.3);
        // all but the capsule's own place is `beside`
        let (x, y, w, h) = ((VIEW_W - 440.0) * 0.5, 100.0, 440.0, 72.0);
        s.layers[1].shapes.truncate(1);
        for q in [
            [0.0, 0.0, VIEW_W, y],
            [0.0, y + h, VIEW_W, VIEW_H - y - h],
            [0.0, y, x, h],
            [x + w, y, x, h],
        ] {
            s.layers[0]
                .shapes
                .push(Shape::new(Kind::Fill, q[0], q[1], q[2], q[3], 0.0).color(grey(beside, 1.0)));
        }
        s
    };
    let (Some(a), Some(b)) = (drawn(&mut r, &over(1.0)), drawn(&mut r, &over(0.0))) else {
        return;
    };
    let mid = VIEW_W * 0.5;
    let (c, d) = (luma(a.px(mid, 136.0)), luma(b.px(mid, 136.0)));
    assert!((c - d).abs() < 0.05, "beside it white {c}, black {d}");
    // along the capsule's middle, and on both of its triangles: one shade
    for x in [-120.0, -60.0, 60.0, 120.0] {
        for dy in [-6.0, 6.0] {
            let at = luma(a.px(mid + x, 136.0 + dy));
            assert!((at - c).abs() < 0.02, "{x} {dy}: {at} {c}");
        }
    }
}
