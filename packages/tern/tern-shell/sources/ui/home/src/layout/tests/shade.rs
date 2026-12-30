// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The shade a hero's words lie in (docs/ui/design.md, "Home"; `super::super::shade`): what it
//! covers, how it grows into the whole frame as the details open, and that it goes with the
//! hero's cluster and with nothing else.

use super::super::shade::{OPEN_STRENGTH, STRENGTH, hill};
use super::super::{HERO_FACTS, HERO_OVERVIEW, HERO_TITLE, LOGO};
use super::*;
use crate::scene::Shade;

/// Places all over the frame, its edges included.
fn everywhere() -> impl Iterator<Item = (f32, f32)> {
    (0..=32).flat_map(|i| (0..=18).map(move |j| (i as f32 * 60.0, j as f32 * 60.0)))
}

/// How much of the backdrop's light `s` takes at a place, its corner's under the bar included.
fn dark(s: &Shade, x: f32, y: f32) -> f32 {
    let [right, down] = Shade::CORNER;
    let w = (1.0 - (x / right).powi(2) - (y / down).powi(2)).max(0.0);
    1.0 - (1.0 - s.at(x, y)) * (1.0 - s.bars * w * w)
}

fn drawn_at_rest(h: &Home, f: &Fonts) -> Scene {
    scene(h, &settled(h), f, NOW, Transfer::Sdr)
}

#[test]
fn the_hill_covers_the_longest_words_there_can_be_and_leaves_the_picture_clear_beside_them() {
    let rest = hill(ROWS_PEEK, 0.0);
    let whole = |x: f32, y: f32| rest.at(x, y + ROWS_PEEK) / STRENGTH;
    // the logo's corners, or the title's first word; the facts as long as they mostly are; the
    // overview's; the bubbles'
    let [x, y, w, h] = LOGO;
    for (x, y, least) in [
        (x, y, 0.8),
        (x + w, y, 0.8),
        (x, y + h, 0.95),
        (x + w, y + h, 0.95),
        (MARGIN, HERO_TITLE, 0.95),
        (MARGIN, HERO_FACTS, 0.95),
        (MARGIN + 1160.0, HERO_FACTS, 0.75),
        (MARGIN + 1040.0, HERO_OVERVIEW, 0.9),
        (MARGIN + 1040.0, HERO_BUTTONS, 0.9),
        (MARGIN, HERO_BUTTONS + BUTTON_H, 0.99),
        (MARGIN + 700.0, HERO_BUTTONS + BUTTON_H, 0.99),
        // the facts at their very longest reach into the feather, not past it
        (MARGIN + 1500.0, HERO_FACTS, 0.25),
    ] {
        assert!(whole(x, y) >= least, "{} at {x}, {y}", whole(x, y));
    }
    // clear at the top and the top right, and at the right of the posters' top
    for (x, y) in [
        (VIEW_W, 0.0),
        (VIEW_W * 0.5, 100.0),
        (0.0, 200.0),
        (VIEW_W, 700.0),
    ] {
        assert!(rest.at(x, y) < 0.02, "{} at {x}, {y}", rest.at(x, y));
    }
    // no lower edge: as dark at the frame's foot as beneath the words
    assert_eq!(rest.at(0.0, VIEW_H), STRENGTH);
    // no edge anywhere: never more than a hundredth of the light from a pixel to the 4th next
    for (x, y) in everywhere() {
        let at = rest.at(x, y);
        assert!((rest.at(x + 4.0, y) - at).abs() < 0.01, "at {x}, {y}");
        assert!((rest.at(x, y + 4.0) - at).abs() < 0.01, "at {x}, {y}");
    }
}

#[test]
fn it_grows_into_the_whole_frame_evenly_with_the_details_one_way_and_with_no_step() {
    const STEPS: usize = 500;
    // where it is whole it eases to the details' strength, and nowhere faster
    let eases = (STRENGTH - OPEN_STRENGTH) / STEPS as f32 + 1e-5;
    let hills: Vec<Shade> = (0..=STEPS)
        .map(|i| hill(ROWS_PEEK, i as f32 / STEPS as f32))
        .collect();
    assert_eq!(hills[0], hill(ROWS_PEEK, -0.1));
    assert_eq!(hills[STEPS], hill(ROWS_PEEK, 1.1));
    for (x, y) in everywhere() {
        for (i, w) in hills.windows(2).enumerate() {
            let step = w[1].at(x, y) - w[0].at(x, y);
            assert!(step >= -eases, "lighter by {step} at {x}, {y}, step {i}");
            // (a step's share of the way, 1.8 of its reach, at the hill's steepest, 2.24 of
            // its strength over its reach)
            let most = 2.24 * 1.8 * STRENGTH / STEPS as f32;
            assert!(step <= most, "{step} at {x}, {y}, step {i}");
        }
        assert!((hills[STEPS].at(x, y) - OPEN_STRENGTH).abs() < 1e-5, "even");
        // wherever the page is as they open, the whole frame at the end
        assert!((hill(0.0, 1.0).at(x, y) - OPEN_STRENGTH).abs() < 1e-5);
    }
}

#[test]
fn details_and_back_move_the_one_shade_on_their_own_spring() {
    let f = fonts();
    let (card, _) = hero_and_screen();
    let mut run = Run::new(card, &f);
    let rest = run.frame(&f).shade;
    assert_eq!((rest.x, rest.y), {
        let h = hill(ROWS_PEEK, 0.0);
        (h.x, h.y)
    });
    assert!(rest.bars > 0.1, "the quad-bar's corner");
    run.key(Key::Select);
    let opening = run.settle(&f, 3000);
    let open = run.last.shade;
    run.key(Key::Back);
    let closing = run.settle(&f, 3000);
    // where the opening is, and nothing else: the same there and back
    let mut before = rest;
    for (p, s) in opening.iter() {
        let want = hill(ROWS_PEEK, *p);
        assert!((s.shade.x - want.x).abs() < 0.1 && (s.shade.y - want.y).abs() < 0.1);
        // (the cross-fade's own spring brings it: a little behind the place)
        assert!((OPEN_STRENGTH - 1e-4..=STRENGTH + 1e-4).contains(&s.shade.strength));
        assert!((s.shade.strength - want.strength).abs() < 0.04, "{p}");
        for (x, y) in everywhere().step_by(5) {
            let step = dark(&s.shade, x, y) - dark(&before, x, y);
            assert!(
                // (lighter only by the easing to the details' strength)
                (-5e-3..0.02).contains(&step),
                "{step} at {x}, {y}, {p} open"
            );
        }
        before = s.shade;
    }
    assert_eq!(open.bars, 0.0);
    assert!(
        (open.at(VIEW_W, 0.0) - OPEN_STRENGTH).abs() < 1e-3,
        "all of it"
    );
    assert!((open.at(0.0, 0.0) - OPEN_STRENGTH).abs() < 1e-3);
    for (p, s) in &closing {
        let want = hill(ROWS_PEEK, *p);
        assert!((s.shade.x - want.x).abs() < 0.1 && (s.shade.y - want.y).abs() < 0.1);
        // (the cross-fade's own spring brings it: a little behind the place)
        assert!((OPEN_STRENGTH - 1e-4..=STRENGTH + 1e-4).contains(&s.shade.strength));
        assert!((s.shade.strength - want.strength).abs() < 0.04, "{p}");
    }
    assert_eq!(run.last.shade, rest);
}

#[test]
fn it_is_the_same_under_a_short_title_a_long_one_and_none() {
    let f = fonts();
    let mut h = home(10);
    let at_rest = drawn_at_rest(&h, &f);
    for title in [
        "Io",
        "A made-up title so long that it is cut at the end of its line",
    ] {
        let mut films = long(1, 10);
        for i in &mut films {
            i.title = Title::Film {
                title: title.to_string(),
                edition: None,
                part: None,
            };
        }
        stock(&mut h, Shelf::Films, Vec::new(), films, None);
        let s = drawn_at_rest(&h, &f);
        assert_ne!(places(&s).1, places(&at_rest).1, "other words");
        assert_eq!(s.shade, at_rest.shade);
    }
    // and nothing of it is a shape among the cluster's
    let wide = |x: &&Shape| x.kind == Kind::Shadow && x.w > 500.0;
    let hero = at_rest.layers.iter().find(|l| l.hold == HERO_HOLD);
    assert_eq!(
        hero.expect("the hero").shapes.iter().filter(wide).count(),
        0
    );
}

#[test]
fn it_goes_with_the_cluster_to_the_rows_and_back_and_down_with_a_title_s_hero() {
    let f = fonts();
    let mut run = Run::new(home(10), &f);
    let first = run.frame(&f);
    let below = first.shade.y - details_middle(&first);
    let with_it = |frames: &[(f32, Scene)]| {
        assert!(frames.len() > 100);
        for (_, s) in frames {
            let off = s.shade.y - details_middle(s) - below;
            assert!(off.abs() < 1.0, "{off} from the cluster");
            assert_eq!(s.shade.at(0.0, VIEW_H), s.shade.strength, "to the foot");
            assert!(s.shade.strength > STRENGTH * 0.98, "{}", s.shade.strength);
        }
    };
    while !matches!(run.h.focus, Focus::Row { .. }) {
        run.key(Key::Down);
    }
    let up = run.settle(&f, 3000);
    with_it(&up);
    assert!(run.last.shade.y < first.shade.y - 300.0, "up with the rows");
    run.key(Key::Up);
    with_it(&run.settle(&f, 3000));
    assert_eq!(run.last.shade, first.shade);
    // OK on a poster: its hero comes down, and Back takes it up again
    let mut run = Run::new(on_recently_added(home(10)), &f);
    let row = run.frame(&f);
    run.key(Key::Select);
    with_it(&slide_frames(&mut run, &f));
    assert_eq!(run.last.shade.bars, 0.0, "no bar to be read there");
    run.key(Key::Back);
    let back = slide_frames(&mut run, &f);
    with_it(&back);
    assert!(back[0].1.shade.bars < 0.01, "it comes back with the bar");
    assert_eq!(run.last.shade, row.shade);
}

#[test]
fn it_fades_as_the_cluster_goes_up_under_the_bars() {
    let f = fonts();
    let mut h = home(10);
    stock(
        &mut h,
        Shelf::Films,
        Vec::new(),
        films(1, 10),
        Some(films(100, 10)),
    );
    let mut run = Run::new(on_recently_added(h), &f);
    run.frame(&f);
    run.key(Key::Down);
    let mut last = STRENGTH;
    for (_, s) in run.settle(&f, 3000) {
        let now = s.shade.strength;
        assert!(now <= last + 1e-4 && last - now < 0.02, "{last} to {now}");
        last = now;
    }
    assert!(last < 0.001, "{last} with the cluster gone");
    assert!(run.last.shade.shows(), "the bar's corner stays");
}

/// `s` over a backdrop (the tests' films have none): the cross-fade of two screens is over
/// what their pictures show.
fn over_a_picture(mut s: Scene) -> Scene {
    s.background = vec![super::super::backdrop(
        tern_api::library::PictureId(12),
        1.0,
    )];
    s
}

#[test]
fn a_change_of_screen_moves_the_one_shade_from_the_old_place_to_the_new() {
    let f = fonts();
    // a film's hero from Top rated: the hill gone from under the bars there, whole here
    let mut h = on_top_rated();
    let mut v = settled(&h);
    let mut t = NOW;
    v.restart(t);
    let own = |h: &Home, v: &View, t| over_a_picture(scene(h, v, &f, t, Transfer::Sdr));
    let mut last = own(&h, &v, t);
    let frame = |h: &Home, v: &mut View, t: &mut Duration, last: &mut Scene| {
        *t += Duration::from_millis(1);
        v.sync(h, *t);
        if v.leaving() {
            v.leave(Some(last.clone()));
        }
        v.step(*t);
        let before = std::mem::replace(last, v.blend(own(h, v, *t))).shade;
        assert!(last.shade.strength <= STRENGTH, "never two of them");
        for (x, y) in everywhere().step_by(5) {
            let step = (dark(&last.shade, x, y) - dark(&before, x, y)).abs();
            // (a fade rests within a twentieth of its end, as every one here)
            assert!(step < 0.055 * STRENGTH, "a step of {step} at {x}, {y}");
        }
        v.animating()
    };
    assert!(last.shade.strength < 0.01, "{}", last.shade.strength);
    h.key(Key::Select, false, t);
    assert!(h.detail.as_ref().is_some_and(|d| !d.slides && !d.open));
    while frame(&h, &mut v, &mut t, &mut last) {}
    assert_eq!(last.shade, hill(ROWS_PEEK, 0.0));
    // and back; then Details while the hero still comes in: as dark as it was, on from there
    h.key(Key::Back, false, t);
    while frame(&h, &mut v, &mut t, &mut last) {}
    h.key(Key::Select, false, t);
    assert!(h.detail.is_some());
    frame(&h, &mut v, &mut t, &mut last);
    while v.turn.value < 0.5 {
        frame(&h, &mut v, &mut t, &mut last);
    }
    assert!(v.turn.value < 0.6, "{}", v.turn.value);
    h.key(Key::Right, false, t);
    h.key(Key::Select, false, t);
    assert!(h.detail.as_ref().is_some_and(|d| d.open));
    while frame(&h, &mut v, &mut t, &mut last) {}
    assert_eq!(last.shade, hill(ROWS_PEEK, 1.0));
}

#[test]
fn a_title_s_screen_from_search_has_it_and_a_screen_without_a_hero_none() {
    let f = fonts();
    let mut h = searching();
    assert_eq!(drawn_at_rest(&h, &f).shade, Shade::NONE);
    for _ in 0..6 {
        h.key(Key::Right, false, NOW);
    }
    h.key(Key::Select, false, NOW);
    assert!(h.detail.is_some() || h.explore_detail.is_some());
    let hero = drawn_at_rest(&h, &f).shade;
    assert_eq!(hero, hill(ROWS_PEEK, 0.0));
    // the full list
    let mut h = home(10);
    while !matches!(h.focus, Focus::Bar(_)) {
        h.key(Key::Up, false, NOW);
    }
    h.key(Key::Select, false, NOW);
    assert!(h.all.is_some());
    assert_eq!(drawn_at_rest(&h, &f).shade, Shade::NONE);
}
