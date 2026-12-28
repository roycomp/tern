// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Explore's heights, its hero's row for a title not in the library, how far apart its
//! bubbles stay and OK on its posters (docs/ui/design.md, "Explore"), as data at 1920x1080.

use tern_api::library::{ExploreItem, ItemId, TitleState};

use super::super::{BUTTON_GAP, BUTTON_GROW, detail::DOWN};
use super::*;
use crate::home::{ExploreAt, HERO_FOLLOWS_AFTER, HeroButton};
use crate::testing::{explored, film_with_art, on_explore, on_sonarr};

/// Between two bubbles of a row, whichever has the focus.
const CLEAR: f32 = 8.0;

/// The switch's foot, and the least the hero's logo stays clear of it.
const SWITCH_FOOT: f32 = 192.0;
const LOGO_CLEAR: f32 = 16.0;

/// Every state a request's button can show, with the longest words among them.
fn states() -> Vec<(TitleState, &'static str)> {
    let down = |percent| TitleState::Downloading {
        percent,
        eta: None,
        episodes: None,
    };
    vec![
        (TitleState::NotThere, "Request"),
        (TitleState::Wanted, "Requested"),
        (down(0), "Queued"),
        (down(45), "Downloading 45%"),
        (down(100), "Downloading 100%"),
        (TitleState::Downloaded { episodes: None }, "Downloaded"),
        (TitleState::Unmonitored, "In Sonarr, not monitored"),
    ]
}

/// Explore's half of `kind`, five titles a row: the first two the library's when `own` (a
/// film with a logo of the tallest its box allows).
fn explore(kind: Shelf, own: bool) -> Home {
    let row = |from: u64| -> Vec<ExploreItem> {
        (0..10)
            .map(|i| explored(kind, from + i, (own && i < 2).then_some(from + i)))
            .collect()
    };
    let mut h = on_explore(kind, row(300), row(400));
    if own {
        for id in [300, 301, 400, 401] {
            h.item_answered(&film_with_art(id), NOW);
        }
    }
    h
}

/// `h` with the focus on `at` and the hero settled on what it shows.
fn at(mut h: Home, focus: Focus) -> Home {
    h.focus = focus;
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    h
}

fn tile(row: usize, col: usize) -> Focus {
    Focus::Explore(ExploreAt::Tile { row, col })
}

/// The state of the hero's title answered: a show's with its first season there.
fn answered(h: &mut Home, state: TitleState) {
    let e = h.explore.hero_item().cloned().expect("a hero");
    h.tick(NOW + Duration::from_secs(2));
    h.tick(NOW + Duration::from_secs(4));
    h.arr_news(e.kind, e.tmdb_id);
    h.tick(NOW + Duration::from_secs(4));
    let seasons = vec![on_sonarr(1, 8, 8), on_sonarr(2, 8, 0)];
    h.arr_title_state(e.kind, e.tmdb_id, Ok(state), seasons, NOW);
}

/// The bubbles of a button row in `l`, left to right: the buttons and the dark capsule.
fn bubbles(l: &Layer) -> Vec<[f32; 4]> {
    let mut out: Vec<[f32; 4]> = l
        .shapes
        .iter()
        .filter(|x| is_button(x) || (x.kind == Kind::Fill && x.h == 52.0))
        .map(|x| [x.x, x.y, x.w, x.h])
        .collect();
    out.sort_by(|a, b| a[0].total_cmp(&b[0]));
    out
}

#[test]
fn no_two_bubbles_of_a_row_come_nearer_than_eight_pixels_with_the_longest_words() {
    let f = fonts();
    let clear = |l: &Layer, what: &str| {
        let b = bubbles(l);
        for w in b.windows(2) {
            let gap = w[1][0] - (w[0][0] + w[0][2]);
            assert!(gap >= CLEAR, "{what}: {gap}");
        }
        b.len()
    };
    let mut h = at(explore(Shelf::Shows, false), Focus::Hero(HeroButton::Play));
    let mut longest = 0.0f32;
    for (state, label) in states() {
        answered(&mut h, state.clone());
        assert!(said(&h, &f).iter().any(|w| w == label), "{label}");
        longest = longest.max(f.measure(Face::Label, label) + 60.0);
        for b in [HeroButton::Play, HeroButton::More, HeroButton::Details] {
            // each focused, and half way from one to the next
            for part in [1.0, 0.5] {
                let mut v = settled(&h);
                for (i, s) in v.hero.iter_mut().enumerate() {
                    s.snap(match i.abs_diff(b.index()) {
                        0 => part,
                        1 => 1.0 - part,
                        _ => 0.0,
                    });
                }
                let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
                let more = usize::from(state != TitleState::NotThere);
                assert_eq!(clear(hero_block_of(&s, 2 + more), label), 3 + more);
            }
        }
    }
    // the rule holds for them all: half the longest's growth and the clear room
    assert!(BUTTON_GAP - longest * BUTTON_GROW * 0.5 >= CLEAR);
    // Movies' Play or Resume and Details, and a film's screen's
    let (card, screen) = hero_and_screen();
    for h in [&card, &screen] {
        assert_eq!(
            clear(
                &cluster(&scene(h, &settled(h), &f, NOW, Transfer::Sdr)),
                "Movies"
            ),
            2
        );
    }
}

/// The layer of `s` with `n` buttons: the hero's cluster.
fn hero_block_of(s: &Scene, n: usize) -> &Layer {
    s.layers
        .iter()
        .find(|l| !l.steady && l.shapes.iter().filter(|x| is_button(x)).count() == n)
        .expect("the hero's cluster")
}

#[test]
fn explore_s_hero_shows_the_row_its_title_s_screen_shows() {
    let f = fonts();
    for kind in [Shelf::Films, Shelf::Shows] {
        for (state, label) in states() {
            let mut h = at(explore(kind, false), Focus::Hero(HeroButton::Details));
            answered(&mut h, state);
            let hero = said(&h, &f);
            let v = settled(&h);
            let card = cluster(&scene(&h, &v, &f, NOW, Transfer::Sdr));
            // Details: the screen as it comes, before anything moved
            h.key(Key::Select, false, NOW);
            let d = h.explore_detail.as_ref().expect("its screen");
            assert!(d.from_hero);
            let mut v2 = v;
            v2.step(NOW);
            v2.sync(&h, NOW);
            assert_eq!(v2.morphing(Morph::ToDetail), 0.0);
            let screen = cluster(&scene(&h, &v2, &f, NOW, Transfer::Sdr));
            assert_eq!(drawn(&card), drawn(&screen), "{kind:?} {label}");
            let words = ["Details", "Not in your library"];
            for w in words {
                assert!(hero.iter().any(|x| x == w), "{w}");
            }
            assert!(!hero.iter().any(|x| x == "Play"));
            // and its line under them
            let hint = h.requests.button(kind, 300 + u64::from(false)).hint;
            assert!(!hint.is_empty());
        }
    }
}

/// Everything `s` draws in the frame, whatever layer it is in: kind or glyph, place, and how strong.
fn everything(s: &Scene) -> Drawn {
    let mut all = (Vec::new(), Vec::new());
    for l in s.layers.iter().filter(|l| l.alpha > 0.0) {
        let mut l = l.clone();
        l.shapes.retain(|x| x.y < VIEW_H && x.y + x.h > 0.0);
        l.glyphs.retain(|g| g.y < VIEW_H && g.y + g.h > 0.0);
        for x in &mut l.shapes {
            x.opacity *= l.alpha;
        }
        for g in &mut l.glyphs {
            g.color[3] *= l.alpha;
        }
        let (a, b) = drawn(&l);
        all.0.extend(a);
        all.1.extend(b);
    }
    all.0.sort();
    all.1.sort();
    all
}

/// What one of two frames draws and the other doesn't.
fn apart(a: &Scene, b: &Scene) -> Vec<String> {
    let list = |s: &Scene| -> Vec<String> {
        let (shapes, glyphs) = everything(s);
        let shapes = shapes.iter().map(|x| format!("{x:?}"));
        shapes
            .chain(glyphs.iter().map(|g| format!("glyph {g:?}")))
            .collect()
    };
    let (a, b) = (list(a), list(b));
    let gone = a
        .iter()
        .filter(|x| !b.contains(x))
        .map(|x| format!("- {x}"));
    let come = b
        .iter()
        .filter(|x| !a.contains(x))
        .map(|x| format!("+ {x}"));
    gone.chain(come).collect()
}

/// `s` shows what `rest` did (the next hero's backdrop, asked ahead, unseen, aside).
fn as_it_was(s: &Scene, rest: &Scene) {
    assert_eq!(apart(s, rest), Vec::<String>::new());
    assert_eq!(shown(s), shown(rest));
}

/// The backdrops of `s` that show.
fn shown(s: &Scene) -> Vec<Shape> {
    let mut b: Vec<Shape> = s.background.clone();
    b.retain(|x| x.opacity > 0.0);
    b
}

#[test]
fn ok_on_an_explore_poster_brings_its_hero_down_and_back_from_both_rows_and_halves() {
    let f = fonts();
    for (kind, own) in [
        (Shelf::Films, true),
        (Shelf::Films, false),
        (Shelf::Shows, false),
    ] {
        for row in [0, 1] {
            let what = format!("{kind:?} own {own} row {row}");
            let mut h = at(explore(kind, own), tile(row, 1));
            if !own {
                answered(&mut h, TitleState::Wanted);
            }
            let mut run = Run::new(h, &f);
            let rest = run.frame(&f);
            run.key(Key::Select);
            assert!(run.h.detail.is_some() == own && run.h.explore_detail.is_some() != own);
            // the first frame, before any time has gone: Explore as it was
            run.v.sync(&run.h, run.t);
            assert_eq!(run.v.slide_way, Some(Morph::SlideIn), "{what}");
            assert!(!run.v.leaving(), "nothing cross-fades");
            let first = run.v.blend(scene(&run.h, &run.v, &f, run.t, Transfer::Sdr));
            assert_eq!(apart(&first, &rest), Vec::<String>::new(), "{what}");
            assert_eq!(shown(&first), shown(&rest), "{what}");
            // on the way: the cluster only comes down, whole; the rows only go down
            let mut last = f32::MIN;
            let mut rows = f32::MIN;
            for (s, frame) in slide_frames(&mut run, &f) {
                let l = frame
                    .layers
                    .iter()
                    .find(|l| l.rises)
                    .expect("the title's cluster");
                assert_eq!(l.alpha, 1.0);
                let y = second_button(l).y;
                assert!(y >= last - 0.01, "{what}: up at {s}");
                last = y;
                // one row of buttons, not two over each other
                let n: usize = frame
                    .layers
                    .iter()
                    .map(|l| l.shapes.iter().filter(|x| is_button(x)).count())
                    .sum();
                assert_eq!(n, if own || kind == Shelf::Films { 2 } else { 3 });
                if let Some(r) = rows_top(&frame).filter(|_| s < 1.0) {
                    assert!(r >= rows - 0.01, "{what}: the rows up at {s}");
                    rows = r;
                }
            }
            // the last: the title's hero at rest, nothing of Explore left
            let title = scene(&run.h, &settled(&run.h), &f, NOW, Transfer::Sdr);
            assert_eq!(places(&run.last), places(&title), "{what}");
            assert_eq!(bars(&run.last), 0.0);
            assert!((last - (HERO_BUTTONS + DOWN)).abs() < 4.0, "{last}");
            // Back: its first frame the title's hero, its last Explore as it was
            let before = run.last.clone();
            run.key(Key::Back);
            run.v.sync(&run.h, run.t);
            assert_eq!(run.v.slide_way, Some(Morph::SlideOut), "{what}");
            let first = run.v.blend(scene(&run.h, &run.v, &f, run.t, Transfer::Sdr));
            let ours = |s: &Scene, n| drawn(hero_block_of(s, n));
            let n = if own || kind == Shelf::Films { 2 } else { 3 };
            assert_eq!(ours(&first, n), ours(&before, n), "{what}");
            slide_frames(&mut run, &f);
            assert_eq!(run.h.focus, tile(row, 1));
            as_it_was(&run.last, &rest);
        }
    }
}

#[test]
fn back_or_details_part_way_through_explore_s_motion_goes_on_from_where_it_is() {
    let f = fonts();
    let start = || {
        let mut h = at(explore(Shelf::Films, false), tile(0, 1));
        answered(&mut h, TitleState::Wanted);
        let mut run = Run::new(h, &f);
        let rest = run.frame(&f);
        run.key(Key::Select);
        (run, rest)
    };
    let y = |s: &Scene| second_button(hero_block_of(s, 2)).y;
    // the fastest a slide of the two ways together goes in a millisecond
    let fast = crate::motion::speed::HERO_MOVE / std::f32::consts::E / 1000.0;
    let bound = fast * (DOWN + (DOWN - super::super::detail::REST_DY).abs()) * 1.15 + 1.0;
    let steady = |ys: &[f32]| {
        for w in ys.windows(2) {
            assert!((w[1] - w[0]).abs() <= bound, "a step of {}", w[1] - w[0]);
        }
    };
    let (mut run, rest) = start();
    let mut ys = Vec::new();
    while run.v.slid() < 0.4 || ys.len() < 2 {
        ys.push(y(&run.frame(&f)));
    }
    run.key(Key::Back);
    ys.extend(slide_frames(&mut run, &f).iter().map(|(_, s)| y(s)));
    steady(&ys);
    as_it_was(&run.last, &rest);
    // Details part way: they open from there, and rest where they always do
    let (mut run, _) = start();
    let mut ys = Vec::new();
    for _ in 0..200 {
        ys.push(y(&run.frame(&f)));
    }
    assert!(run.v.slide_way.is_some());
    run.key(Key::Right);
    run.key(Key::Select);
    assert!(run.h.explore_detail.as_ref().is_some_and(|d| d.open));
    ys.extend(slide_frames(&mut run, &f).iter().map(|(_, s)| y(s)));
    steady(&ys);
    let open = scene(&run.h, &settled(&run.h), &f, NOW, Transfer::Sdr);
    assert_eq!(places(&run.last), places(&open));
}

#[test]
fn a_library_show_s_poster_keeps_the_cross_fade_into_its_seasons() {
    let f = fonts();
    let mut h = on_explore(
        Shelf::Shows,
        vec![explored(Shelf::Shows, 300, Some(77))],
        Vec::new(),
    );
    let mut show = film_with_art(77);
    show.title = tern_api::library::Title::Show {
        name: "A made-up show".to_string(),
        episodes: 12,
        seasons: 2,
    };
    show.show = Some(tern_api::library::ShowId(77));
    assert_eq!(show.id, ItemId(77));
    h.item_answered(&show, NOW);
    let mut run = Run::new(at(h, tile(0, 0)), &f);
    run.key(Key::Select);
    assert!(run.h.show.is_some());
    run.frame(&f);
    assert_eq!((run.v.slide_way, run.v.morph_way), (None, None));
    assert!(run.v.turn.value < 0.5);
}

/// The hero's logo's box and its text's highest, and the switch's glass, in `s`.
fn tops(s: &Scene) -> (Option<[f32; 4]>, f32, Option<Shape>) {
    let l = s
        .layers
        .iter()
        .find(|l| !l.steady && l.shapes.iter().any(is_button));
    let logo = l.and_then(|l| {
        l.shapes
            .iter()
            .find(|x| x.pic.is_some() && x.w == LOGO[2] && x.h == LOGO[3])
            .map(|x| [x.x, x.y, x.w, x.h])
    });
    let text = l.map_or(f32::MAX, |l| {
        l.glyphs.iter().map(|g| g.y).fold(f32::MAX, f32::min)
    });
    let switch = s
        .layers
        .iter()
        .filter(|l| l.hold != 0 && l.hold != HERO_HOLD && l.alpha > 0.0)
        .flat_map(|l| &l.shapes)
        .find(|x| x.kind == Kind::Glass)
        .copied();
    (logo, text, switch)
}

#[test]
fn the_switch_never_reaches_the_hero_s_logo_and_popular_s_poster_is_whole() {
    let f = fonts();
    for (kind, own) in [
        (Shelf::Films, true),
        (Shelf::Films, false),
        (Shelf::Shows, false),
    ] {
        let mut h = at(explore(kind, own), tile(0, 1));
        if !own {
            answered(&mut h, TitleState::Wanted);
        }
        let clear = |s: &Scene| {
            let (logo, text, switch) = tops(s);
            let foot = switch.map(|g| g.y + g.h).expect("the switch");
            assert_eq!(foot, SWITCH_FOOT);
            assert_eq!(logo.is_some(), own);
            let top = logo.map_or(text, |l| l[1]);
            assert!(top >= foot + LOGO_CLEAR, "{top}");
            // nor does the page's fade reach it
            for l in s.layers.iter().filter(|l| l.shapes.iter().any(is_button)) {
                assert!(l.steady || l.fade.is_none_or(|(_, whole)| whole <= top));
            }
        };
        // Popular, up to the hero, and back down: at rest and at every frame between
        let mut run = Run::new(h, &f);
        let high = run.frame(&f);
        clear(&high);
        for k in [Key::Up, Key::Down] {
            run.key(k);
            for (_, s) in run.settle(&f, 3000) {
                clear(&s);
            }
        }
        // the poster, grown, whole with room under it; nothing of Top rated at the foot
        let grown = high
            .shapes()
            .filter(|x| x.kind == Kind::Art && x.w > POSTER_W + 1.0)
            .map(|x| x.y + x.h)
            .fold(0.0, f32::max);
        assert!(grown > 1000.0 && grown <= VIEW_H - 40.0, "{grown}");
        let words = said(&run.h, &f);
        assert!(!words.iter().any(|w| w == "Top rated"), "{words:?}");
        // Popular's title whole over its first poster, grown, its white edge round it
        let h = at(explore(kind, own), tile(0, 0));
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        let top = s
            .shapes()
            .filter(|x| x.kind == Kind::Art && x.w > POSTER_W + 1.0)
            .map(|x| x.y - 3.0)
            .fold(f32::MAX, f32::min);
        let title = s.layers[0]
            .glyphs
            .iter()
            .filter(|g| {
                (MARGIN..MARGIN + 110.0).contains(&g.x) && (SWITCH_FOOT..top).contains(&g.y)
            })
            .map(|g| g.y + g.h)
            .fold(0.0, f32::max);
        assert!(title > 0.0 && title <= top, "{title} over {top}");
        // no caption: the hero says the title, once
        let e = run.h.explore.hero_item().cloned().expect("a title");
        let n = words.iter().filter(|w| **w == e.title).count();
        assert!(n <= 2, "the hero and the stand-in on the poster: {words:?}");
        assert!(!words.iter().any(|w| w.contains("In your library")));
    }
}

#[test]
fn top_rated_s_focused_poster_keeps_its_caption_inside_the_frame() {
    let f = fonts();
    let h = at(explore(Shelf::Films, true), tile(1, 1));
    let words = said(&h, &f);
    assert!(
        words.iter().any(|w| w.contains("In your library")),
        "{words:?}"
    );
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let low = s
        .layers
        .iter()
        .flat_map(|l| l.glyphs.iter().map(|g| g.y + g.h))
        .fold(0.0, f32::max);
    assert!(low <= VIEW_H - 16.0, "{low}");
    // and its hero is out of sight
    let (_, text, _) = tops(&s);
    assert!(text < 0.0, "{text}");
}

#[test]
fn the_line_under_the_buttons_stands_clear_of_them_and_of_popular_s_title() {
    let f = fonts();
    for focus in [tile(0, 1), Focus::Hero(HeroButton::Play)] {
        let mut h = at(explore(Shelf::Films, false), focus);
        answered(&mut h, TitleState::Unmonitored);
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        let l = hero_block_of(&s, 2);
        let foot = bubbles(l).iter().map(|b| b[1] + b[3]).fold(0.0, f32::max);
        let line: Vec<&GlyphQuad> = l.glyphs.iter().filter(|g| g.y > foot).collect();
        assert!(line.len() > 20, "the line: {}", line.len());
        let (top, low) = line.iter().fold((f32::MAX, 0.0f32), |(t, b), g| {
            (t.min(g.y), b.max(g.y + g.h))
        });
        assert!(top - foot >= 6.0, "{top} under {foot}");
        // the row's title: the page's first words under it
        let page = s.layers.first().expect("the page");
        let title = page
            .glyphs
            .iter()
            .filter(|g| g.x < 400.0 && g.y > foot && g.h > 15.0)
            .map(|g| g.y)
            .fold(f32::MAX, f32::min);
        assert!(title - low >= 8.0, "{title} under {low}");
    }
}

#[test]
fn the_seasons_open_over_explore_s_hero_inside_the_frame_and_off_its_buttons() {
    let f = fonts();
    let mut h = at(explore(Shelf::Shows, false), Focus::Hero(HeroButton::More));
    h.tick(NOW + Duration::from_secs(4));
    let seasons = (1..=12).map(|n| on_sonarr(n, 10, 0)).collect();
    let e = h.explore.hero_item().map(|e| e.tmdb_id).expect("a hero");
    h.arr_title_state(Shelf::Shows, e, Ok(TitleState::Wanted), seasons, NOW);
    h.focus = Focus::Hero(HeroButton::More);
    h.key(Key::Select, false, NOW);
    assert!(h.requests.pick.is_some());
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let list = |l: &&Layer| {
        let mut shapes = l.shapes.iter();
        shapes.any(|x| x.kind == Kind::Glass && x.h > 300.0)
    };
    let l = s.layers.iter().find(list).expect("the list");
    let mut own = Scene::new(s.backdrop, vec![l.clone()], Transfer::Sdr, 0.0);
    own.blur = false;
    assert!(inside_frame(&own));
    let list = l
        .shapes
        .iter()
        .find(|x| x.kind == Kind::Glass && x.h > 300.0)
        .expect("its glass");
    let more = bubbles(hero_block_of(&s, 3))[1];
    assert!(list.y > SWITCH_FOOT, "{}", list.y);
    assert!(list.y + list.h <= more[1] - CLEAR, "over the buttons");
    assert!((list.x - more[0]).abs() < 12.0, "over Request more");
}
