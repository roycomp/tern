// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The whole overview on a title's own hero (docs/ui/design.md, "The whole overview";
//! `super::super::overview`), every frame of its motions at 60 Hz: no line over another nor
//! over a button, all of it in the frame and in the shade, no step greater than the spring's.

use std::collections::HashMap;

use tern_api::library::{Details, Item, ItemId, Kind as Of};

use super::super::overview::SUMMARY_LINES;
use super::super::shade::STRENGTH;
use super::super::{HERO_FACTS, HERO_OVERVIEW, OVERVIEW_LINE, OVERVIEW_W};
use super::*;
use crate::testing::{explored, on_explore};

/// A story that takes `n` lines of the hero, in words that begin with `with`.
fn story(f: &Fonts, n: usize, with: &str) -> String {
    let lines = |s: &str| f.wrap(Face::Body, s, OVERVIEW_W, usize::MAX).len();
    let mut s = format!("{with} 0");
    for i in 1.. {
        let more = format!("{s} {with}{} {i}", ["", "ly", "ing on", "er"][i % 4]);
        if lines(&more) > n {
            break;
        }
        s = more;
    }
    assert_eq!(lines(&s), n);
    s
}

fn told(mut i: Item, story: Option<String>) -> Item {
    i.details = Some(Box::new(Details {
        title: "The film".to_string(),
        year: i.year,
        genres: vec!["Drama".to_string()],
        overview: story,
        ..Details::default()
    }));
    i
}

/// Movies, the focus on a film recently added whose story is `story`, the hero that film's.
fn on_film(story: Option<String>) -> Home {
    let mut h = home_with_films(vec![told(films(1, 1).remove(0), story)]);
    h.focus = Focus::Row { row: 0, col: 0 };
    h.tick(NOW);
    h.tick(NOW + Duration::from_secs(1));
    h
}

fn home_with_films(films: Vec<Item>) -> Home {
    let mut h = crate::testing::home_with(0, 0);
    stock(&mut h, Shelf::Films, Vec::new(), films, None);
    h
}

/// What of the cluster a frame shows: its words' letters (the facts' and the overview's), by
/// their glyph, their place along the line and their line; its buttons' top; the first line's
/// baseline.
struct Shown {
    letters: HashMap<([u32; 4], i32, i32), f32>,
    top: f32,
    first: f32,
}

/// The frame checked by itself, and what it shows.
fn shown(s: &Scene, f: &Fonts, at: &str) -> Shown {
    let l = cluster_of(s);
    let buttons = l.shapes.iter().filter(|x| is_button(x));
    let top = buttons.map(|x| x.y).fold(f32::MAX, f32::min);
    let body: HashMap<[u32; 4], i32> = (' '..='\u{17e}')
        .chain(['\u{2026}'])
        .filter_map(|c| f.glyph(Face::Body, c))
        .map(|g| (g.atlas, g.top))
        .collect();
    let mut seen: Vec<(&GlyphQuad, f32)> = l
        .glyphs
        .iter()
        .filter(|g| g.color[3] > 0.01)
        .filter_map(|g| Some((g, g.y - *body.get(&g.atlas)? as f32)))
        // (a title's not in the library has a line under them)
        .filter(|(_, base)| *base < top + BUTTON_H)
        .collect();
    seen.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    let facts = seen.iter().map(|g| g.1).fold(f32::MAX, f32::min);
    let first = facts + HERO_OVERVIEW - HERO_FACTS;
    for (i, (g, base)) in seen.iter().enumerate() {
        // over nothing else (a glyph has a clear pixel round it, and letters lean a little; the
        // facts' one line cross-fades into another)
        for (o, line) in seen[i + 1..].iter().take_while(|o| o.0.x < g.x + g.w - 5.0) {
            assert!(
                (*base == facts && *line == facts)
                    || (o.y - g.y).abs() >= g.h.min(o.h) - 4.0
                    || o.y >= g.y + g.h - 2.0,
                "{at}: two lines over each other at {}, {}",
                g.x,
                g.y
            );
        }
        // clear of the buttons, and in the frame
        assert!(g.y + g.h - 1.0 <= top, "{at}: {} over {top}", g.y + g.h);
        assert!(g.y > 48.0 && g.x >= MARGIN - 1.0 && g.x + g.w <= VIEW_W - MARGIN + 1.0);
        // in the shade: the overview's at its darkest nearly
        if *base > facts + 1.0 && g.color[3] > 0.2 {
            let dark = s.shade.at(g.x + g.w, g.y) / s.shade.strength;
            assert!(dark > 0.7, "{at}: {dark} at {}, {}", g.x, g.y);
        }
    }
    assert!(s.shade.strength > STRENGTH * 0.8);
    Shown {
        letters: seen
            .iter()
            .map(|(g, base)| {
                let line = ((base - facts) / OVERVIEW_LINE).round() as i32;
                ((g.atlas, g.x as i32, line), g.color[3])
            })
            .collect(),
        top,
        first,
    }
}

/// The title's cluster: the tab's hero's, or its own screen's.
fn cluster_of(s: &Scene) -> &Layer {
    s.layers
        .iter()
        .find(|l| {
            !l.steady && l.alpha > 0.99 && l.shapes.iter().filter(|x| is_button(x)).count() == 2
        })
        .expect("the cluster")
}

/// The run's frames at 60 Hz until nothing moves (`most` at most), each checked by itself and
/// against the one before.
fn go(run: &mut Run, f: &Fonts, most: usize, what: &str) -> Vec<Shown> {
    // the hero's spring at its fastest, over the whole way there is for any of it
    let fast = crate::motion::speed::HERO_MOVE / std::f32::consts::E / 60.0;
    let step = fast * (super::super::detail::DOWN - super::super::detail::REST_DY) * 1.15 + 1.5;
    let mut last = shown(&run.last, f, what);
    let mut out = Vec::new();
    for n in 0..most {
        run.t += Duration::from_micros(15_667);
        let s = run.frame(f);
        let at = format!("{what}, frame {n}");
        let now = shown(&s, f, &at);
        assert!((now.top - last.top).abs() < step, "{at}: the buttons");
        assert!(
            (now.first - last.first).abs() < step,
            "{at}: the words, {} to {}",
            last.first,
            now.first
        );
        // no letter there or gone at once: the last line, which the buttons come up to first,
        // goes over two frames, the others over more
        let ink = |a: &Shown, b: &Shown| {
            let gone = |(k, v): (&_, &f32)| v - b.letters.get(k).unwrap_or(&0.0);
            let of_story = a.letters.iter().filter(|((_, _, line), _)| *line > 0);
            of_story.map(gone).fold(0.0, f32::max)
        };
        for (way, most) in [("came", ink(&now, &last)), ("went", ink(&last, &now))] {
            assert!(most < 0.5, "{at}: {most} of a letter {way} at once");
        }
        last = Shown {
            letters: now.letters.clone(),
            ..now
        };
        out.push(now);
        if !run.v.animating() {
            break;
        }
    }
    out
}

/// The overview's lines `s` shows, whole.
fn lines(s: &Shown) -> i32 {
    let whole = s.letters.iter().filter(|(_, ink)| **ink > 0.6);
    whole.map(|((_, _, line), _)| *line).max().unwrap_or(0)
}

const LENGTHS: [usize; 6] = [1, 2, 3, 6, 12, 20];

#[test]
fn the_hero_that_comes_down_shows_the_whole_overview_and_goes_back_to_two_lines_on_the_row() {
    let f = fonts();
    // TMDB's longest, a thousand characters, fits
    let long = "word and more ".repeat(72);
    assert!(f.wrap(Face::Body, &long, OVERVIEW_W, 99).len() <= SUMMARY_LINES);
    let mut places = Vec::new();
    for n in LENGTHS {
        let mut run = Run::new(on_film(Some(story(&f, n, "Tide"))), &f);
        let row = shown(&run.last, &f, "the row");
        assert_eq!(lines(&row), n.min(2) as i32);
        let whole = n.min(SUMMARY_LINES);
        // OK, Details, Back, Back
        run.key(Key::Select);
        let down = go(&mut run, &f, 999, &format!("{n} lines, OK"));
        let hero = down.last().expect("frames");
        assert_eq!(lines(hero), whole as i32, "all of it");
        let settled = scene(&run.h, &settled(&run.h), &f, NOW, Transfer::Sdr);
        assert_eq!(super::places(&settled), super::places(&run.last));
        // the buttons where Up has them, the words over them by as much as they are longer,
        // and only ever down
        assert!((hero.top - (HERO_BUTTONS + ROWS_PEEK)).abs() < 4.0);
        let up = hero.top - hero.first - (row.top - row.first);
        let more = (whole.max(2) - 2) as f32 * OVERVIEW_LINE;
        assert!((up - more).abs() < 5.0, "{n} lines: {up}, {more}");
        for w in down.windows(2) {
            assert!(w[1].first >= w[0].first - 1.0 && w[1].top >= w[0].top - 0.1);
        }
        run.key(Key::Right);
        go(&mut run, &f, 999, "to Details");
        let on_details = run.last.clone();
        run.key(Key::Select);
        go(&mut run, &f, 999, &format!("{n} lines, Details"));
        assert_eq!(
            pane(&run.last).map(|p| p.0[1]),
            Some(super::super::detail::HALF)
        );
        run.key(Key::Back);
        go(&mut run, &f, 999, &format!("{n} lines, Back"));
        assert_eq!(super::places(&run.last), super::places(&on_details));
        run.key(Key::Back);
        let back = go(&mut run, &f, 999, &format!("{n} lines, Back to the row"));
        let last = back.last().expect("frames");
        assert_eq!((last.top, last.first), (row.top, row.first));
        assert_eq!(last.letters, row.letters);
        places.push(hero.top);
    }
    assert!(places.windows(2).all(|w| w[0] == w[1]), "{places:?}");
}

#[test]
fn turned_round_part_way_it_goes_on_from_where_it_is() {
    let f = fonts();
    for n in LENGTHS {
        // Back after `a` frames of the slide, OK after `b` of that; then the same of Details
        for (a, b) in [(4, 3), (9, 6), (16, 12)] {
            let mut run = Run::new(on_film(Some(story(&f, n, "Tide"))), &f);
            let what = format!("{n} lines, {a} and {b}");
            for (k, frames) in [
                (Key::Select, a),
                (Key::Back, b),
                (Key::Select, a),
                (Key::Right, 1),
                // (Details while the hero still comes down)
                (Key::Select, a),
                (Key::Back, b),
                (Key::Select, 999),
                (Key::Back, a),
                (Key::Select, b),
                (Key::Back, 999),
                (Key::Back, 999),
            ] {
                run.key(k);
                go(&mut run, &f, frames, &format!("{what}: {k:?}"));
            }
            assert!(run.h.detail.is_none());
            // Back twice, the second while the details still close; OK again on the way
            for (k, frames) in [
                (Key::Select, 999),
                (Key::Right, 999),
                (Key::Select, a + b),
                (Key::Back, b),
                (Key::Back, a),
                (Key::Select, b),
                (Key::Back, 999),
            ] {
                run.key(k);
                go(&mut run, &f, frames, &format!("{what}, Back twice: {k:?}"));
            }
            assert!(run.h.detail.is_none() && pane(&run.last).is_none());
        }
    }
}

#[test]
fn a_tab_s_hero_has_two_lines_there_and_back_from_its_details() {
    let f = fonts();
    for n in LENGTHS {
        let mut run = Run::new(on_film(Some(story(&f, n, "Tide"))), &f);
        run.key(Key::Up);
        let up = go(&mut run, &f, 999, "Up");
        assert!(up.iter().all(|s| lines(s) == n.min(2) as i32));
        run.key(Key::Right);
        go(&mut run, &f, 999, "to Details");
        for (k, frames) in [
            (Key::Select, 999),
            (Key::Back, 9),
            (Key::Select, 7),
            (Key::Back, 999),
        ] {
            run.key(k);
            go(&mut run, &f, frames, &format!("{n} lines, {k:?}"));
        }
        assert!(run.h.detail.is_none());
        let rest = shown(&run.last, &f, "the hero");
        assert_eq!(lines(&rest), n.min(2) as i32);
    }
}

#[test]
fn a_title_opened_by_the_cross_fade_has_all_of_it_from_its_first_frame() {
    let f = fonts();
    let mut h = on_film(Some(story(&f, 6, "Tide")));
    let best = told(films(50, 1).remove(0), Some(story(&f, 6, "Reef")));
    let one = h.content[0].rows[0].items.clone();
    stock(&mut h, Shelf::Films, Vec::new(), one, Some(vec![best]));
    h.focus = Focus::Row { row: 1, col: 0 };
    let mut run = Run::new(h, &f);
    run.key(Key::Select);
    assert!(run.h.detail.as_ref().is_some_and(|d| !d.slides));
    run.frame(&f);
    let own = |run: &Run| scene(&run.h, &run.v, &f, run.t, Transfer::Sdr);
    let first = shown(&own(&run), &f, "its first frame");
    assert_eq!(lines(&first), 6);
    run.settle(&f, 3000);
    let last = shown(&run.last, &f, "at rest");
    assert_eq!((last.first, lines(&last)), (first.first, 6));
}

#[test]
fn an_overview_that_comes_or_changes_while_the_hero_shows_settles_without_a_jump() {
    let f = fonts();
    let film = |s: Option<String>| told(films(1, 1).remove(0), s);
    let says = |n, with| Some(story(&f, n, with));
    for (before, then) in [
        (None, vec![says(8, "Tide")]),
        (says(2, "Tide"), vec![says(7, "Reef")]),
        (says(12, "Tide"), vec![says(3, "Reef")]),
        (says(3, "Tide"), vec![says(9, "Reef"), says(4, "Moor")]),
        (says(5, "Tide"), vec![None]),
    ] {
        // at rest on the hero; as it comes down; with its details open
        for (opened, frames) in [(false, 999), (false, 6), (true, 999)] {
            let mut run = Run::new(on_film(before.clone()), &f);
            run.key(Key::Select);
            go(&mut run, &f, frames, "OK");
            if opened {
                run.key(Key::Right);
                run.key(Key::Select);
                go(&mut run, &f, 999, "Details");
            }
            for s in &then {
                assert!(run.h.item_answered(&film(s.clone()), run.t).0);
                // (the second while the first still comes)
                go(&mut run, &f, 7, "the words change");
            }
            go(&mut run, &f, 999, "the words change");
            let rest = scene(&run.h, &settled(&run.h), &f, NOW, Transfer::Sdr);
            assert_eq!(super::places(&run.last), super::places(&rest));
            assert_eq!(run.last.shade, rest.shade);
        }
    }
}

#[test]
fn a_title_not_in_the_library_has_all_of_it_too_once_its_details_bring_it() {
    let f = fonts();
    let mut e = explored(Of::Films, 77, None);
    e.overview = None;
    let mut h = on_explore(Of::Films, vec![e.clone()], vec![]);
    h.key(Key::Down, false, NOW);
    h.key(Key::Down, false, NOW);
    h.tick(NOW);
    h.tick(NOW + Duration::from_secs(1));
    let mut run = Run::new(h, &f);
    run.key(Key::Select);
    assert!(run.h.explore_detail.as_ref().is_some_and(|d| d.slides));
    go(&mut run, &f, 999, "OK");
    let bare = shown(&run.last, &f, "no overview yet");
    let d = told(films(1, 1).remove(0), Some(story(&f, 9, "Tide"))).details;
    run.h
        .explore_details_answered(Of::Films, 77, Ok(d.expect("details")));
    let came = go(&mut run, &f, 999, "its details");
    let last = came.last().expect("frames");
    assert_eq!((lines(last), last.top), (9, bare.top));
    run.key(Key::Back);
    go(&mut run, &f, 999, "Back");
    assert_eq!(lines(&shown(&run.last, &f, "the row")), 2);
}

#[test]
fn a_series_hero_has_its_episode_s_whole_overview_and_its_details_the_show_s() {
    let f = fonts();
    let mut e = crate::testing::episode(101, 1, 2);
    let of = |s: &mut Option<Box<Details>>, story: String| {
        s.as_mut().expect("details").overview = Some(story);
    };
    of(&mut e.details, story(&f, 7, "Tide"));
    of(&mut e.show_details, story(&f, 5, "Reef"));
    e.state.resume = Some(Duration::from_secs(600));
    assert_eq!(e.id, ItemId(101));
    let mut h = crate::testing::home_with(0, 0);
    stock(&mut h, Shelf::Shows, vec![e], Vec::new(), None);
    h.tab = crate::home::Tab::Tv;
    h.focus = Focus::Row { row: 0, col: 0 };
    h.tick(NOW);
    h.tick(NOW + Duration::from_secs(1));
    let mut run = Run::new(h, &f);
    run.key(Key::Select);
    let hero = go(&mut run, &f, 999, "OK");
    assert_eq!(lines(hero.last().expect("frames")), 7);
    let says = |run: &Run, w: &str| said(&run.h, &f).iter().any(|s| s.starts_with(w));
    assert!(says(&run, "Tide 0") && !says(&run, "Reef 0"));
    run.key(Key::Right);
    run.key(Key::Select);
    // (three buttons with Episodes: its frames are looked at in `tests/series.rs`)
    run.settle(&f, 3000);
    assert!(says(&run, "Reef 0"));
    run.key(Key::Back);
    run.settle(&f, 3000);
    run.key(Key::Back);
    go(&mut run, &f, 999, "Back");
}
