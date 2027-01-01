// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! An episode's options (docs/ui/design.md, "A show's seasons and episodes"): its row slides
//! aside, a bubble like it comes forward from behind at its left, and all of it goes back.

use super::*;
use crate::shot::bars::{List, long};
use tern_api::input::Key;

const STEP: Duration = Duration::from_millis(8);

/// The list with its second episode focused, at rest.
fn listed(f: &Fonts) -> (Home, View, Duration) {
    let (mut h, now) = long(List::Episodes);
    if let Some(x) = h.show.as_mut() {
        x.focus = 0;
    }
    h.key(Key::Down, false, now);
    let mut v = View::new(&h);
    v.sync(&h, now);
    v.settle();
    v.step(now);
    assert!(!frame(&h, &v, f, now).layers.is_empty());
    (h, v, now)
}

fn frame(h: &Home, v: &View, f: &Fonts, now: Duration) -> Scene {
    scene(h, v, f, now, Transfer::Sdr)
}

/// The glass as high as an episode's row (or nearly, on its way forward), by its left.
fn bubbles(s: &Scene) -> Vec<Shape> {
    let mut out: Vec<Shape> = (s.layers.iter())
        .flat_map(|l| &l.shapes)
        .filter(|x| x.kind == Kind::Glass && (120.0..=168.01).contains(&x.h) && x.opacity > 0.01)
        .copied()
        .collect();
    out.sort_by(|a, b| a.x.total_cmp(&b.x));
    out
}

/// The row farthest aside: its layer, and its panel's left.
fn row_at(s: &Scene) -> (usize, f32) {
    let mut out = (0, 0.0);
    for (n, l) in s.layers.iter().enumerate() {
        for x in &l.shapes {
            if x.kind == Kind::Fill && x.w > 1700.0 && x.h > 160.0 && x.x >= out.1 {
                out = (n, x.x);
            }
        }
    }
    out
}

#[test]
fn an_episode_slides_aside_for_its_options_and_back_as_it_was() {
    let f = fonts();
    let (mut h, mut v, mut now) = listed(&f);
    let before = frame(&h, &v, &f, now);
    let row = bubbles(&before);
    assert_eq!(row.len(), 1, "the focused row's glass");
    for (open, close) in [
        (Key::Left, Key::Left),
        (Key::Left, Key::Back),
        (Key::Menu, Key::Right),
    ] {
        h.key(open, false, now);
        v.sync(&h, now);
        let (mut last, mut size) = (row[0].x, 0.0);
        while v.animating() {
            now += STEP;
            v.step(now);
            let s = frame(&h, &v, &f, now);
            let (on, x) = row_at(&s);
            assert!(x >= last, "the row only goes to the right");
            last = x;
            // the options lie under the row, in the layer before it, and only come forward
            // (not drawn while they are all in the dark)
            if let Some(options) = bubbles(&s).first().filter(|b| b.w < 800.0) {
                assert!(s.layers[on - 1].shapes.contains(options));
                assert!(options.x < 200.0 && options.h >= size);
                size = options.h;
            }
        }
        assert!(size > 160.0, "{size}");
        let s = frame(&h, &v, &f, now);
        let b = bubbles(&s);
        let options = b.first().expect("the options' glass");
        // as high as the row, where it was, and the row past it, clear of it
        assert_eq!(
            (options.x, options.y, options.h),
            (row[0].x, row[0].y, row[0].h)
        );
        assert_eq!(options.radius, row[0].radius);
        assert!(row_at(&s).1 >= options.x + options.w + 24.0);
        for l in s.layers.iter() {
            for g in &l.glyphs {
                assert_eq!((g.x, g.y), (g.x.round(), g.y.round()), "sharp at rest");
            }
        }
        h.key(close, false, now);
        v.sync(&h, now);
        assert!(h.show.as_ref().is_some_and(|x| x.menu.is_none()));
        while v.animating() {
            now += STEP;
            v.step(now);
            frame(&h, &v, &f, now);
        }
        assert_eq!(frame(&h, &v, &f, now).layers, before.layers);
    }
}

#[test]
fn every_choice_fits_the_options_bubble() {
    let f = fonts();
    let (mut h, mut v, now) = listed(&f);
    // an episode in progress has the most
    if let Some(e) = (h.show.as_mut()).and_then(|x| x.seasons[0].episodes.get_mut(1)) {
        e.state.watched = false;
        e.state.resume = Some(Duration::from_secs(600));
    }
    h.key(Key::Left, false, now);
    for _ in 0..3 {
        v.sync(&h, now);
        v.settle();
        let s = frame(&h, &v, &f, now);
        let b = bubbles(&s)[0];
        let lens = (s.layers.iter().flat_map(|l| &l.shapes))
            .find(|x| x.kind == Kind::Glass && x.x > b.x && x.x < b.x + 20.0 && x.h < 70.0)
            .copied()
            .expect("the chosen line's");
        assert!(lens.y >= b.y + 8.0 && lens.y + lens.h <= b.y + b.h - 8.0);
        let layer = (s.layers.iter())
            .find(|l| l.shapes.contains(&b))
            .expect("its layer");
        for g in &layer.glyphs {
            assert!(g.x > b.x + 20.0 && g.x + g.w < b.x + b.w - 20.0);
            assert!(g.y > b.y && g.y + g.h < b.y + b.h);
        }
        h.key(Key::Down, false, now);
    }
    let rows = h.show.as_ref().and_then(|x| x.menu.as_ref());
    assert_eq!(rows.map(|m| (m.rows.len(), m.row)), Some((3, 2)));
}
