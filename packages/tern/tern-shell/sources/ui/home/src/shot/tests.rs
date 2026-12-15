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
