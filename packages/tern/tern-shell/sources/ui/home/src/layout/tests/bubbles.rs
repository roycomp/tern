// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A button's bubble with the focus on it (docs/ui/design.md, "A button bubble with the
//! focus"), as data at 1920x1080.

use super::*;

#[test]
fn a_focused_bubble_is_a_tenth_bigger_with_its_word_and_icon_and_sharp() {
    let f = fonts();
    let draw = |focus: f32| {
        let mut l = Layer::new();
        super::super::button(&mut l, &f, Some(Icon::Play), "Resume", 96.0, 522.0, focus);
        let g = *l
            .shapes
            .iter()
            .find(|x| x.kind == Kind::Glass)
            .expect("its glass");
        (g, l.glyphs)
    };
    let (rest, small) = draw(0.0);
    let (big, grown) = draw(1.0);
    assert!((big.w / rest.w - 1.1).abs() < 1e-4 && (big.h / rest.h - 1.1).abs() < 1e-4);
    let mid = |g: &Shape| (g.x + g.w * 0.5, g.y + g.h * 0.5);
    assert!((mid(&rest).0 - mid(&big).0).abs() < 1e-3);
    assert!((mid(&rest).1 - mid(&big).1).abs() < 1e-3);
    // the letters: each a tenth further from the middle (to its whole pixel), drawn one
    // pixel of the atlas to one of the frame at both ends, from bigger letters when grown
    assert_eq!(small.len(), grown.len());
    for (a, b) in small.iter().zip(&grown) {
        for g in [a, b] {
            assert_eq!((g.w, g.h), (g.atlas[2] as f32, g.atlas[3] as f32));
            assert_eq!((g.x, g.y), (g.x.round(), g.y.round()));
        }
        assert_ne!(a.atlas, b.atlas);
        let centre = |g: &GlyphQuad| g.x + g.w * 0.5;
        let want = mid(&rest).0 + (centre(a) - mid(&rest).0) * 1.1;
        assert!((centre(b) - want).abs() <= 1.6, "{} for {want}", centre(b));
        assert!(b.x > big.x + 20.0 && b.x + b.w < big.x + big.w - 20.0);
    }
    // between them everything moves evenly: no letter ever steps by more than its part
    let mut was = draw(0.0).1;
    for i in 1..=200 {
        let (_, now) = draw(i as f32 / 200.0);
        for (a, b) in was.iter().zip(&now).filter(|_| i > 1) {
            assert!((a.x - b.x).abs() < 0.08 && (a.y - b.y).abs() < 0.03, "{i}");
        }
        was = now;
    }
}
