// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::Kind as Shelf;
use tern_api::plane::Transfer;

use super::*;
use crate::home::Home;
use crate::testing::{films, stock};
use crate::text::Fonts;
use crate::view::View;

const NOW: Duration = Duration::from_secs(30);

/// Home with its rows stocked, the focus on Settings' entry in the bar.
fn on_the_entry() -> Home {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    for (kind, from) in [(Shelf::Films, 1), (Shelf::Shows, 10_000)] {
        stock(
            &mut h,
            kind,
            films(from, 10),
            films(from + 1000, 10),
            Some(films(from + 2000, 10)),
        );
    }
    h.key(Key::Up, false, NOW);
    for _ in 0..6 {
        if h.focus == crate::home::Focus::Bar(crate::home::Item::Settings) {
            break;
        }
        h.key(Key::Right, false, NOW);
    }
    assert_eq!(
        h.focus,
        crate::home::Focus::Bar(crate::home::Item::Settings)
    );
    h
}

/// The frame of `h` with everything at rest but Settings `s` of its way in.
fn frame(h: &Home, f: &Fonts, s: Option<f32>) -> Scene {
    let mut v = View::new(h);
    v.sync(h, NOW);
    v.settle();
    if let Some(s) = s {
        v.settings.value = s;
    }
    crate::layout::scene(h, &v, f, NOW, Transfer::Sdr)
}

/// The same frame as it is drawn whole: as it is laid out with the blur off, where no turn
/// is said, and blurred all the same.
fn whole(h: &mut Home, f: &Fonts, s: Option<f32>) -> Scene {
    h.blur = false;
    let mut scene = frame(h, f, s);
    h.blur = true;
    assert_eq!(scene.turn, None, "the blur off: no turn");
    assert!(!scene.blur);
    scene.blur = true;
    scene
}

#[test]
fn a_glass_in_parts_and_a_quad_round_its_inside_are_each_covered_once() {
    let s = Shape::new(Kind::Glass, 96.0, 150.0, 1728.0, 880.0, 56.0);
    let (rim, inside) = parts(&s, 58.0);
    let area = |r: [f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    let sum: f32 = rim.iter().map(|r| area(*r)).sum::<f32>() + area(inside);
    assert_eq!(sum, s.w * s.h);
    assert_eq!(inside, [154.0, 208.0, 1766.0, 972.0]);
    // the frame round that inside
    let fill = Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0);
    let strips = round(&fill, inside);
    let sum: f32 = strips.iter().map(|r| area(*r)).sum::<f32>() + area(inside);
    assert_eq!(sum, VIEW_W * VIEW_H);
    // an inside that leaves the quad: only what is in it is left out
    let low = [154.0, 208.0, 1766.0, 1200.0];
    let strips = round(&fill, low);
    let sum: f32 = strips.iter().map(|r| area(*r)).sum();
    assert_eq!(sum, VIEW_W * VIEW_H - (1766.0 - 154.0) * (VIEW_H - 208.0));
    assert_eq!(area(strips[1]), 0.0, "nothing below");
}

#[test]
fn the_inside_is_drawn_in_to_whole_pixels_and_the_scissors_round_it_cover_the_rest() {
    // the pane on its way: its inside's rows fall between pixels at 1080p
    let inside = [154.0, 221.4, 1766.0, 985.4];
    let (v, px) = snapped(inside, (1920, 1080));
    assert_eq!(px, [154, 222, 1766, 985]);
    assert_eq!(v, [154.0, 222.0, 1766.0, 985.0]);
    // at 2160p a pixel is half a unit of the layout
    let (v, px) = snapped(inside, (3840, 2160));
    assert_eq!(px, [308, 443, 3532, 1970]);
    assert_eq!(v, [154.0, 221.5, 1766.0, 985.0]);
    let fb = (3840u32, 2160u32);
    let around = outside(px, fb);
    let area = |r: &(u32, u32, u32, u32)| u64::from(r.2) * u64::from(r.3);
    let rest: u64 = around.iter().map(area).sum();
    let within = u64::from(px[2] - px[0]) * u64::from(px[3] - px[1]);
    assert_eq!(rest + within, u64::from(fb.0) * u64::from(fb.1));
    assert_eq!(around[0], (0, 0, 3840, 443));
    assert_eq!(around[3], (3532, 443, 308, 1527));
    // an inside past the target's edge ends there
    let (_, px) = snapped([154.0, 221.4, 1766.0, 1200.0], (1920, 1080));
    assert_eq!(px, [154, 222, 1766, 1080]);
    assert_eq!(outside(px, (1920, 1080))[1].3, 0);
}

#[test]
fn a_shadow_is_even_only_well_inside_its_body() {
    let inside = [154.0, 208.0, 1766.0, 972.0];
    // Settings' pane's, as it is: its body is 96,166 to 1824,1046, corners of 56
    let mut shadow = Shape::new(Kind::Shadow, 56.0, 126.0, 1808.0, 960.0, 56.0);
    shadow.a = 40.0;
    // at full strength from 16 in (four tenths of its spread), here from 17
    assert!(even_over(&shadow, inside));
    assert!(!even_over(&shadow, [112.0, 208.0, 1766.0, 972.0]));
    assert!(!even_over(&shadow, [154.0, 208.0, 1766.0, 1030.0]));
    // in a corner the curve is further in than the sides: 24 in at 125,195, under 17 at
    // 119,189
    assert!(even_over(&shadow, [125.0, 195.0, 1766.0, 972.0]));
    assert!(!even_over(&shadow, [119.0, 189.0, 1766.0, 972.0]));
    // a wide spread reaches further in
    shadow.a = 160.0;
    assert!(!even_over(&shadow, inside));
    let fill = Shape::new(Kind::Fill, 56.0, 126.0, 1808.0, 960.0, 56.0);
    assert!(!even_over(&fill, inside), "no shadow");
    let mut pill = Shape::new(Kind::Shadow, 56.0, 126.0, 1808.0, 200.0, 100.0);
    pill.a = 40.0;
    assert!(
        !even_over(&pill, [400.0, 200.0, 500.0, 250.0]),
        "a capsule: not judged"
    );
}

#[test]
fn the_layout_says_the_turn_only_where_settings_may_turn_and_the_blur_is_on() {
    let f = Fonts::load().expect("the baked fonts");
    let mut h = on_the_entry();
    // on the entry, at rest: the page and the bars, no turn yet
    let rest = frame(&h, &f, None);
    let turn = rest.turn.as_deref().expect("a turn may begin here");
    assert_eq!(turn.now, None);
    let shown: Vec<Layer> = turn.page.iter().chain(&turn.over).cloned().collect();
    assert_eq!(
        shown, rest.layers,
        "the page, then the bars: the frame's own layers"
    );
    assert_eq!(beneath(&rest, turn, true, true).layers, rest.layers);
    assert_eq!(beneath(&rest, turn, false, true).layers, turn.over);
    assert_eq!(beneath(&rest, turn, true, true).turn, None);
    // the frame is the one drawn whole but for what it says of the turn
    let mut plain = rest.clone();
    plain.turn = None;
    assert_eq!(plain, whole(&mut h, &f, None));
    // elsewhere in the bar: no turn can begin
    let mut other = on_the_entry();
    other.key(Key::Left, false, NOW);
    assert_eq!(frame(&other, &f, None).turn, None);
}

#[test]
fn a_frame_of_the_turn_is_marked_and_the_two_pictures_hold_from_rest_to_rest() {
    let f = Fonts::load().expect("the baked fonts");
    let before = on_the_entry();
    let rest = frame(&before, &f, None);
    let held = sigs(&rest, rest.turn.as_deref().expect("a turn"));
    let mut h = on_the_entry();
    h.key(Key::Select, false, NOW);
    assert_eq!(h.overlay, Some(crate::home::Overlay::Settings));
    for s in [0.08, 0.5, 0.947, 1.0] {
        let scene = frame(&h, &f, Some(s));
        let turn = scene.turn.as_deref().expect("a turn");
        let now = turn.now.expect("it turns");
        assert_eq!(now.s, s);
        // what was blurred at rest, before the key, is what the turn needs: coming in,
        // going, and at rest with Settings open (the page is no layer of that frame)
        assert_eq!(
            sigs(&scene, turn).map(|g| g.turn),
            held.map(|g| g.turn),
            "at {s}"
        );
        assert_eq!(
            region(&scene, turn),
            region(&rest, rest.turn.as_deref().expect("a turn"))
        );
        let plan = levels::plan(&scene);
        let m = marks(&scene, &plan, now).expect("a turn's frame");
        let scrim = &scene.layers[now.scrim];
        assert_eq!(scrim.shapes.len(), 1);
        assert_eq!(m.scrim_layer, now.scrim);
        assert!((m.dim - (1.0 - 0.45 * s)).abs() < 1e-6, "{} at {s}", m.dim);
        let pane = &scene.layers[now.pane];
        let glass = &pane.shapes[m.shape];
        assert_eq!((glass.kind, glass.w, glass.h), (Kind::Glass, 1728.0, 880.0));
        assert_eq!((m.glass, m.inset, m.s), (m.scrim + 1, 58.0, s));
        assert!(m.level >= 1 && m.level <= plan.captures.len());
        // the pane's shadow is as dark all over the flat inside: with the scrim and the
        // glass it leaves this much of what is beneath
        assert!(m.folded && m.shape == 1, "one shadow before the glass");
        let shadow = &pane.shapes[0];
        let left = (1.0 - s) * (1.0 - 0.45 * s) * (1.0 - shadow.color[3] * shadow.opacity * s);
        assert!((m.under - left).abs() < 1e-6, "{} at {s}", m.under);
        // the frame is the one drawn whole but for what it says of the turn
        let mut plain = scene.clone();
        plain.turn = None;
        assert_eq!(plain, whole(&mut h, &f, Some(s)));
    }
    // four pictures, each its own; one without the bars asks the same of a turn and a rest
    for (i, a) in held.iter().enumerate() {
        assert!(
            held[i + 1..]
                .iter()
                .all(|b| a.turn != b.turn && a.rest != b.rest)
        );
    }
    for p in Picture::ALL {
        let g = held[p.index()];
        assert_eq!(g.turn == g.rest, !p.holds().1, "{p:?}");
    }
    // another frost: other pictures
    let mut other = rest.clone();
    other.frost = 0.25;
    let o = sigs(&other, other.turn.as_deref().expect("a turn"));
    assert!(
        o.iter()
            .zip(&held)
            .all(|(a, b)| a.turn != b.turn && a.rest != b.rest)
    );
    // other bars (a minute on, a bar's words): those with the bars are others at a rest,
    // and the same in a turn (where the bars move on their own); the rest the same
    let mut other = rest.clone();
    let turn = other.turn.as_mut().expect("a turn");
    turn.over[0].shapes.pop();
    let o = sigs(&other, other.turn.as_deref().expect("a turn"));
    for p in Picture::ALL {
        let (a, b) = (o[p.index()], held[p.index()]);
        assert_eq!(a.turn, b.turn, "{p:?}");
        assert_eq!(a.rest == b.rest, !p.holds().1, "{p:?}");
    }
    // another page: those with it are others, the rest the same
    let mut other = rest.clone();
    let turn = other.turn.as_mut().expect("a turn");
    turn.page[0].shapes.pop();
    let o = sigs(&other, other.turn.as_deref().expect("a turn"));
    for p in Picture::ALL {
        let (a, b) = (o[p.index()], held[p.index()]);
        assert_eq!(a.turn == b.turn, !p.holds().0, "{p:?}");
        assert_eq!(a.rest == b.rest, !p.holds().0, "{p:?}");
    }
}

#[test]
fn a_frame_that_is_no_turn_s_has_no_marks() {
    let f = Fonts::load().expect("the baked fonts");
    let mut h = on_the_entry();
    h.key(Key::Select, false, NOW);
    let scene = frame(&h, &f, Some(0.5));
    let now = scene.turn.as_deref().and_then(|t| t.now).expect("it turns");
    let marked = |s: &Scene| marks(s, &levels::plan(s), now);
    assert!(marked(&scene).is_some());
    // the blur off, or over a file playing
    let mut other = scene.clone();
    other.blur = false;
    assert_eq!(marked(&other), None);
    let mut other = scene.clone();
    other.backdrop = Backdrop::Clear;
    assert_eq!(marked(&other), None);
    // a scrim that is not black, or not the whole frame, or not alone in its layer
    let mut other = scene.clone();
    other.layers[now.scrim].shapes[0].color[0] = 0.1;
    assert_eq!(marked(&other), None);
    let mut other = scene.clone();
    other.layers[now.scrim].shapes[0].w = 1000.0;
    assert_eq!(marked(&other), None);
    let mut other = scene.clone();
    let fill = other.layers[now.scrim].shapes[0];
    other.layers[now.scrim].shapes.push(fill);
    assert_eq!(marked(&other), None);
    // something that is no black shadow before the glass
    let mut other = scene.clone();
    other.layers[now.pane].shapes[0].color[1] = 0.2;
    assert_eq!(marked(&other), None);
    // a pane with a fade of its own, or a glass too small for a flat inside
    let mut other = scene.clone();
    other.layers[now.pane].fade = Some((100.0, 200.0));
    assert_eq!(marked(&other), None);
    let mut other = scene.clone();
    other.layers[now.pane].shapes[1].h = 100.0;
    assert_eq!(marked(&other), None);
    // a shadow that is not even over the inside is drawn whole, and not counted
    let mut other = scene.clone();
    other.layers[now.pane].shapes[0].a = 200.0;
    let m = marked(&other).expect("still a turn's frame");
    assert!(!m.folded);
    assert!((m.under - 0.5 * (1.0 - 0.45 * 0.5)).abs() < 1e-6);
}
