// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The tiles of Home's rows, on Movies and on TV (docs/ui/design.md, "Home"): nothing written
//! under them but the episode's number on TV's Continue, what stands on one and that tag growing
//! with it as one thing, their place under their row's title; what TV's hero says for the row its tile is in, and how it comes down on OK.

use std::sync::Arc;

use tern_api::library::{Artwork, Date, Details, Item, PictureId, Ratings, Row as LibRow, Score};

use super::super::{OUTLINE, TAG_GAP, TAG_H, row_tile};
use super::*;
use crate::clock::{Day, Today};
use crate::home::{HERO_FOLLOWS_AFTER, HeroButton, Tab};
use crate::testing::{episode, home_with, show_with, waiting};

/// The fake library's film's poster, backdrop and logo.
fn pictured(mut i: Item) -> Item {
    i.artwork = Some(Box::new(Artwork {
        poster: Some(PictureId(11)),
        backdrop: Some(PictureId(12)),
        logo: Some(PictureId(13)),
        still: None,
    }));
    i
}

/// TV with a series of each kind on its tiles: in Continue show 1 in progress, show 2 at its
/// next episode, show 3 waiting for one; show 4 recently added, all of it watched; the best
/// rated show 5 and show 3 again. The focus on the tile (`row`, `col`), the hero that tile's.
fn tv(row: usize, col: usize) -> Home {
    let mut mid = episode(101, 1, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    mid.state.duration = Some(Duration::from_secs(2880));
    let mut seen = episode(401, 4, 5);
    seen.state.watched = true;
    if let Some(d) = seen.show_details.as_mut() {
        d.ratings = Ratings {
            imdb: Some(Score {
                value: 79,
                votes: Some(1000),
            }),
            ..Ratings::default()
        };
    }
    let day = |day| Date {
        year: 2027,
        month: 1,
        day,
    };
    let next = vec![mid, episode(202, 2, 4), waiting(301, 3, day(4), None)];
    let best = vec![show_with(500, 5, 3, 0).0, show_with(300, 3, 2, 2).0];
    let mut h = home_with(0, 0);
    h.set_today(Some(Today::at(Day::of(day(1)).0 * 86_400, Arc::default())));
    let all = |i: Vec<Item>| i.into_iter().map(pictured).collect::<Vec<_>>();
    stock(
        &mut h,
        Shelf::Shows,
        all(next),
        all(vec![seen]),
        Some(all(best)),
    );
    h.tab = Tab::Tv;
    h.focus = Focus::Row { row, col };
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    h
}

/// Movies with one film in progress, one recently added and one best rated, the focus on the
/// tile (`row`, `col`), the hero that tile's.
fn movies(row: usize, col: usize) -> Home {
    let matched = |id| {
        let mut film = pictured(long(id, 1).remove(0));
        film.details = Some(Box::new(Details {
            title: "The film".to_string(),
            year: film.year,
            genres: vec!["Drama".to_string()],
            ..Details::default()
        }));
        film
    };
    let mut mid = matched(1);
    mid.state.resume = Some(Duration::from_secs(600));
    mid.state.duration = Some(Duration::from_secs(7200));
    let film = |id| vec![matched(id)];
    let mut h = home_with(0, 0);
    stock(&mut h, Shelf::Films, vec![mid], film(20), Some(film(30)));
    h.focus = Focus::Row { row, col };
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    h
}

/// Every tile of both tabs, focused.
fn every_tile() -> Vec<Home> {
    let on_tv = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1)];
    let on_movies = [(0, 0), (0, 1), (1, 0)];
    let tv = on_tv.into_iter().map(|(r, c)| tv(r, c));
    let films = on_movies.into_iter().map(|(r, c)| movies(r, c));
    tv.chain(films).collect()
}

/// The frame of `h` at rest with every picture there, and what it says.
fn whole(h: &Home, f: &Fonts) -> (Scene, Vec<String>) {
    let v = settled(h);
    let pics = with_pictures(h, &v, f);
    SAID.with(|s| s.borrow_mut().clear());
    let s = scene_with(h, &v, f, &pics, NOW + Duration::from_secs(5), Transfer::Sdr);
    (s, SAID.with(|s| std::mem::take(&mut *s.borrow_mut())))
}

/// The focused poster in `s`, grown: `[x, y, w, h]`, without its outline.
fn focused_poster(s: &Scene) -> [f32; 4] {
    let grown = POSTER_W * (1.0 + TILE_GROW);
    let mut found = s.shapes().filter(|x| {
        matches!(x.kind, Kind::Picture | Kind::Art) && (x.w - grown).abs() < 0.5 && x.h > x.w
    });
    let p = found.next().expect("a focused poster");
    [p.x, p.y, p.w, p.h]
}

/// The tags in `s`: the dark capsules of a tag's shape, by their left edge.
fn tags(s: &Scene) -> Vec<Shape> {
    let tag = |x: &&Shape| {
        let s = x.h / TAG_H;
        x.kind == Kind::Fill
            && (1.0..=1.0 + TILE_GROW + 1e-3).contains(&s)
            && (x.radius - x.h * 0.5).abs() < 0.01
            && x.w > 2.0 * x.h
    };
    let mut found: Vec<Shape> = s.shapes().filter(tag).copied().collect();
    found.sort_by(|a, b| a.x.total_cmp(&b.x));
    found
}

#[test]
fn only_its_episode_s_number_is_written_under_a_poster_on_movies_or_tv() {
    let f = fonts();
    for h in every_tile() {
        let (s, words) = whole(&h, &f);
        let [x, y, _, height] = focused_poster(&s);
        let tags = tags(&s);
        let Focus::Row { row, col } = h.focus else {
            panic!("on a tile");
        };
        // TV's Continue has one under each of its three, no other tile any
        let on_tv = h.tab == Tab::Tv;
        assert_eq!(tags.len(), if on_tv { 3 } else { 0 }, "{:?}", h.focus);
        assert_eq!(
            tags.iter().filter(|t| (t.x - x).abs() < 0.01).count(),
            usize::from(on_tv && row == 0 && col < 3),
            "the focused one's flush with it"
        );
        // the corner's carets are left of the content
        let mut under = s
            .layers
            .iter()
            .flat_map(|l| &l.glyphs)
            .filter(|g| g.y + g.h > y + height && g.x > MARGIN - 20.0);
        let on = |g: &GlyphQuad, t: &Shape| {
            g.x >= t.x && g.x + g.w <= t.x + t.w && g.y >= t.y && g.y + g.h <= t.y + t.h
        };
        assert!(
            under.all(|g| tags.iter().any(|t| on(g, t))),
            "{:?}: {words:?}",
            h.focus
        );
        // its picture and its logo say its name: no letters do, nor its year alone, nor an
        // episode's line (its tag, under the poster, says the number; the hero's facts the rest)
        let hero = h.hero().expect("the tile's title");
        let (title, line) = words::tile_lines(hero);
        assert!(!words.contains(&title), "{title}: {words:?}");
        if let Some(line) = line {
            assert!(!words.contains(&line), "{line}: {words:?}");
        }
    }
}

#[test]
fn what_stands_on_a_poster_grows_with_it_about_its_middle() {
    let f = fonts();
    let pics = Pictures::new();
    let art = Art {
        pics: &pics,
        now: NOW,
    };
    let mut mid = episode(101, 1, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    mid.state.duration = Some(Duration::from_secs(2880));
    let mut seen = episode(202, 2, 4);
    seen.state.watched = true;
    let (x, y) = (300.0, 620.0);
    let (cx, cy) = (x + POSTER_W * 0.5, y + POSTER_H * 0.5);
    // its tag and progress bar; a tick; the fade over the third; the name on its pattern (none
    // of them has a picture)
    for (item, tag, faded) in [
        (&mid, true, false),
        (&seen, true, true),
        (&seen, false, false),
    ] {
        let at = |focus: f32| {
            let mut l = Layer::new();
            row_tile(&mut l, &f, art, item, 1, tag, faded, x, y, focus);
            // the outline, only round a focused one
            if focus > 0.01 {
                l.shapes.remove(0);
            }
            l
        };
        let rest = at(0.0);
        assert!(rest.shapes.len() > 3 && rest.glyphs.len() > 5);
        for focus in [0.25, 0.5, 0.75, 1.0] {
            let l = at(focus);
            let s = 1.0 + TILE_GROW * focus;
            assert_eq!(l.shapes.len(), rest.shapes.len());
            assert_eq!(l.glyphs.len(), rest.glyphs.len());
            for (a, b) in rest.shapes.iter().zip(&l.shapes) {
                assert_eq!(a.kind, b.kind);
                let want = [
                    cx + (a.x - cx) * s,
                    cy + (a.y - cy) * s,
                    a.w * s,
                    a.h * s,
                    a.radius * s,
                ];
                for (w, got) in want.iter().zip([b.x, b.y, b.w, b.h, b.radius]) {
                    assert!((w - got).abs() < 0.01, "{:?} at {focus}: {w} {got}", a.kind);
                }
            }
            // the letters by the same factor, as near as the whole pixels they stand on at
            // either end and the clear one round each let them be
            for (a, b) in rest.glyphs.iter().zip(&l.glyphs) {
                let (mx, my) = (a.x + a.w * 0.5, a.y + a.h * 0.5);
                let (gx, gy) = (b.x + b.w * 0.5, b.y + b.h * 0.5);
                assert!((cx + (mx - cx) * s - gx).abs() < 2.0, "{focus}: {gx}");
                assert!((cy + (my - cy) * s - gy).abs() < 2.0, "{focus}: {gy}");
                assert!((a.h * s - b.h).abs() < 2.0, "{focus}: {} {}", a.h, b.h);
            }
            let span = |l: &Layer| {
                let g = &l.glyphs;
                g[g.len() - 1].x - g[g.len() - 6].x
            };
            assert!((span(&l) - span(&rest) * s).abs() < 1.5);
        }
    }
}

#[test]
fn the_tag_is_flush_under_its_poster_at_every_size_and_grows_with_it() {
    let f = fonts();
    let pics = Pictures::new();
    let art = Art {
        pics: &pics,
        now: NOW,
    };
    let mut mid = episode(101, 1, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    mid.state.duration = Some(Duration::from_secs(2880));
    // two episodes in one file, numbers of three digits
    let mut long = episode(301, 3, 1);
    if let Title::Episode {
        season, episodes, ..
    } = &mut long.title
    {
        (*season, *episodes) = (Some(12), vec![118, 119]);
    }
    let (x, y) = (300.0, 620.0);
    for (item, faded) in [(&mid, false), (&episode(202, 2, 4), true), (&long, false)] {
        for step in 0..=20 {
            let focus = step as f32 / 20.0;
            let mut l = Layer::new();
            row_tile(&mut l, &f, art, item, 1, true, faded, x, y, focus);
            let s = 1.0 + TILE_GROW * focus;
            let mut scene = scene(&home(1), &settled(&home(1)), &f, NOW, Transfer::Sdr);
            scene.layers = vec![l];
            let tag = *tags(&scene).first().expect("the tag");
            let poster = scene.shapes().find(|x| x.kind == Kind::Art).expect("it");
            let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{focus}: {a} {b}");
            near(tag.x, poster.x);
            near(tag.y - (poster.y + poster.h), TAG_GAP * s);
            near(tag.h, TAG_H * s);
            assert!(tag.x + tag.w <= poster.x + poster.w, "{focus}");
            // clear of the outline round a focused one
            assert!(tag.y > poster.y + poster.h + OUTLINE * s, "{focus}");
            let code = scene.layers[0].glyphs.iter().filter(|g| g.y > tag.y);
            assert!(code.clone().count() >= 6);
            for g in code {
                assert!(
                    g.x > tag.x + 6.0 && g.x + g.w < tag.x + tag.w - 6.0,
                    "{focus}"
                );
                assert!(g.y + g.h <= tag.y + tag.h, "{focus}");
            }
        }
    }
}

/// The focus going along TV's Continue, down from the hero and back up: every frame, each tag
/// under its poster, on no poster and no title, and clear of the frame's foot.
#[test]
fn the_tags_go_with_their_posters_in_every_frame_as_the_focus_moves() {
    let f = fonts();
    let mut h = tv(0, 0);
    h.focus = Focus::Hero(HeroButton::Play);
    let mut run = Run::new(h, &f);
    for k in [
        Key::Down,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Left,
        Key::Up,
    ] {
        run.key(k);
        for (_, s) in run.settle(&f, 3000).iter().step_by(8) {
            let tags = tags(s);
            // (past Continue the row goes on to its own tiles)
            assert!((1..=3).contains(&tags.len()), "{}", tags.len());
            let posters: Vec<&Shape> = s
                .shapes()
                .filter(|x| x.kind == Kind::Art && x.h > x.w)
                .collect();
            for t in &tags {
                let own = posters.iter().find(|p| (p.x - t.x).abs() < 0.01);
                let own = own.expect("its poster");
                let gap = t.y - own.y - own.h;
                assert!((gap / t.h - TAG_GAP / TAG_H).abs() < 0.01, "{gap}");
                for p in &posters {
                    let clear = t.y >= p.y + p.h || t.x >= p.x + p.w || t.x + t.w <= p.x;
                    assert!(clear, "a tag over a poster");
                }
                // (as the rows rise they are still below it)
                let foot = t.y + t.h;
                let rises = matches!(k, Key::Down | Key::Up);
                assert!(rises || foot <= VIEW_H - BOTTOM_ROOM * 0.5, "{foot}");
            }
        }
    }
}

#[test]
fn a_tagged_tile_with_no_poster_says_the_series_name_alone_where_the_others_have_theirs() {
    let f = fonts();
    let pics = Pictures::new();
    let art = Art {
        pics: &pics,
        now: NOW,
    };
    let mut mid = episode(101, 1, 2);
    mid.state.resume = Some(Duration::from_secs(600));
    mid.state.duration = Some(Duration::from_secs(2880));
    let said = |item: &Item, tag: bool| {
        SAID.with(|s| s.borrow_mut().clear());
        let mut l = Layer::new();
        row_tile(&mut l, &f, art, item, 1, tag, false, 300.0, 620.0, 0.0);
        (l, SAID.with(|s| std::mem::take(&mut *s.borrow_mut())))
    };
    // in progress, and at its next episode
    for item in [mid, episode(202, 2, 4)] {
        let (name, line) = words::tile_lines(&item);
        let line = line.expect("an episode's line");
        let (l, words) = said(&item, true);
        let code = &line[..6];
        assert_eq!(words, [name.as_str(), code]);
        // the same tile with no tag (Recently added's) says both; the name alone is where its
        // last line is, clear of the progress bar
        let (untagged, both) = said(&item, false);
        assert_eq!(both, [name.as_str(), line.as_str()]);
        let n = name.replace(' ', "").len();
        let foot = |g: &[GlyphQuad]| g.iter().map(|g| g.y + g.h).fold(0.0, f32::max);
        let (own, last) = (foot(&l.glyphs[..n]), foot(&untagged.glyphs[n..]));
        assert!((own - last).abs() <= 1.0, "{own} {last}");
        let bar = l.shapes.iter().find(|s| s.kind == Kind::Progress);
        assert!(bar.is_none_or(|b| own < b.y - 4.0), "{own}");
    }
}

/// The lowest point of the letters of the row's title `title` in `s`; none when it isn't there.
fn title_foot(s: &Scene, f: &Fonts, title: &str) -> Option<f32> {
    let g = |c| f.glyph(Face::Heading, c);
    let first = g(title.chars().next()?)?;
    let quad = s
        .layers
        .iter()
        .flat_map(|l| &l.glyphs)
        .find(|q| q.atlas == first.atlas)?;
    let base = quad.y - first.top as f32;
    // (a glyph has a clear pixel round it)
    let low = title.chars().filter_map(g);
    let low = low.map(|g| g.top as f32 + g.atlas[3] as f32 - 1.0);
    Some(base + low.fold(0.0, f32::max))
}

#[test]
fn a_focused_poster_at_its_full_size_is_clear_of_its_row_s_title_and_of_the_foot() {
    let f = fonts();
    for h in every_tile() {
        let Focus::Row { row, col } = h.focus else {
            panic!("on a tile");
        };
        let (s, _) = whole(&h, &f);
        let c = h.shown().expect("a shelf");
        let title = if col < c.rows[row].lead {
            "Continue"
        } else {
            c.rows[row].title
        };
        let foot = title_foot(&s, &f, title).expect("its title");
        let [_, y, _, height] = focused_poster(&s);
        let outline = OUTLINE * (1.0 + TILE_GROW);
        // ("Continue" has no letter below its line)
        let foot = if title == "Continue" {
            foot + 7.0
        } else {
            foot
        };
        let gap = y - outline - foot;
        assert!(
            (10.0..=12.0).contains(&gap),
            "{title}, {:?}: {gap}",
            h.focus
        );
        // whole, and inside the frame's safe room
        assert!(y + height + outline <= VIEW_H - BOTTOM_ROOM);
        // a tag under it, at its full size, in the half room, on every row; those there are
        let half = VIEW_H - BOTTOM_ROOM * 0.5;
        let foot = y + height + (TAG_GAP + TAG_H) * (1.0 + TILE_GROW);
        assert!(foot <= half, "{:?}: {foot}", h.focus);
        let lowest = tags(&s).iter().map(|t| t.y + t.h).fold(0.0, f32::max);
        assert!(lowest <= half, "{:?}: {lowest}", h.focus);
        if h.tab == Tab::Tv && row == 0 && col < 3 {
            assert!((lowest - foot).abs() < 0.01, "{lowest} {foot}");
        }
    }
}

/// The posters alone moved: every place that isn't theirs is what it was (2026-12-30), with the
/// tag under them too (2026-12-31).
#[test]
fn the_row_titles_the_hero_and_the_page_s_scroll_are_where_they_were() {
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} {b}");
    for (row, scroll) in [(0, 25.44), (1, 491.44)] {
        for h in [tv(row, 0), movies(row, 0)] {
            near(page_scroll(&h), scroll);
            // the hero's logo, as tall as its box, is whole over the first row, clear of the
            // page's fade under the bar
            assert!(row > 0 || super::super::LOGO[1] - scroll > super::super::FADE.1);
            let tops = row_tops(&h.shown().expect("a shelf").rows);
            assert_eq!(tops, [620.0, 1086.0]);
        }
    }
    near(ROWS_PEEK, 382.8);
    near(ROWS_AWAY, 137.2);
}

#[test]
fn the_posters_lower_place_comes_in_as_the_row_rises_and_none_of_it_shows_while_it_peeks() {
    let f = fonts();
    for mut h in [tv(0, 0), movies(0, 0)] {
        h.focus = Focus::Hero(HeroButton::Play);
        let mut run = Run::new(h, &f);
        let peeking = run.frame(&f);
        // as much of them as their band leaves: the frame's last 27 pixels
        let top = rows_top(&peeking).expect("the posters");
        assert!((top - 1052.8).abs() < 0.01, "{top}");
        let title = |s: &Scene| title_foot(s, &f, "Continue").expect("the row's title");
        let mut under = top - title(&peeking);
        let first = under;
        run.key(Key::Down);
        assert_eq!(run.h.focus, Focus::Row { row: 0, col: 0 });
        for (_, s) in run.settle(&f, 3000) {
            // by one of the posters at rest: the focused one grows
            let rest = s.layers.iter().flat_map(|l| &l.shapes);
            let rest = rest.filter(|x| x.kind == Kind::Art && (x.w - POSTER_W).abs() < 0.001);
            let y = rest.map(|x| x.y).fold(f32::MAX, f32::min);
            let now = y - title(&s);
            // (the title on whole pixels, the posters between them)
            assert!((now - under).abs() < 1.6, "a jump: {under} to {now}");
            under = now;
        }
        assert!((under - first - TILE_DROP).abs() < 1.0, "{first} {under}");
    }
}

/// The hero's facts and overview among `words`.
fn told(words: &[String]) -> Vec<&str> {
    words
        .iter()
        .map(String::as_str)
        .filter(|w| w.contains("  \u{b7}  ") || w.ends_with('.'))
        .collect()
}

const SERIES: [&str; 2] = ["2024  \u{b7}  Drama", "What the series is about."];

#[test]
fn tv_s_hero_says_the_whole_series_for_every_row_but_continue() {
    let f = fonts();
    let says = |h: &Home| -> Vec<String> {
        let (_, words) = whole(h, &f);
        told(&words).into_iter().map(str::to_string).collect()
    };
    // Continue as it was: its episode, one that waits its coming one
    assert_eq!(
        says(&tv(0, 0)),
        [
            "S01E02 \u{b7} Part 2  \u{b7}  2024  \u{b7}  48 min  \u{b7}  Drama  \u{b7}  \
             Resumes at 10:00 of 48:00",
            "What happens in part 2."
        ]
    );
    let waits = says(&tv(0, 2));
    assert!(
        waits[0].starts_with("S01E03 \u{b7} Part 3  \u{b7}  "),
        "{waits:?}"
    );
    assert_eq!(waits[1], SERIES[1]);
    // recently added, all of it watched; the best rated, one of them waiting for an episode
    for h in [tv(0, 3), tv(1, 0), tv(1, 1)] {
        assert_eq!(says(&h), SERIES, "{:?}", h.focus);
    }
    // its ratings the show's; the same with the focus on the hero, or on the bar as it
    // changes by itself
    let mut h = tv(0, 3);
    for focus in [
        h.focus,
        Focus::Hero(HeroButton::Play),
        Focus::Bar(crate::home::Item::Tv),
    ] {
        h.focus = focus;
        let (_, words) = whole(&h, &f);
        assert_eq!(told(&words), SERIES);
        assert!(words.iter().any(|w| w == "7.9"), "{words:?}");
    }
}

#[test]
fn the_words_stay_the_tile_s_as_its_hero_comes_down_and_turn_into_the_show_s_with_its_details() {
    let f = fonts();
    for (row, col) in [(0, 0), (0, 1), (0, 2), (0, 3), (1, 0), (1, 1)] {
        let mut h = tv(row, col);
        let (_, words) = whole(&h, &f);
        let before = told(&words).into_iter().map(str::to_string);
        let before: Vec<String> = before.collect();
        // the hero followed the tile, or not yet
        for followed in [true, false] {
            if !followed {
                h.content[1].hero = Some(tern_api::library::ItemId(202));
            }
            h.key(Key::Select, false, NOW);
            assert!(h.detail.is_some(), "its hero");
            let mut v = settled(&h);
            let on = |h: &Home, v: &View| {
                SAID.with(|s| s.borrow_mut().clear());
                let _ = super::super::detail::layers(
                    &f,
                    h,
                    v,
                    Art {
                        pics: &Pictures::new(),
                        now: NOW,
                    },
                    1.0,
                );
                SAID.with(|s| std::mem::take(&mut *s.borrow_mut()))
            };
            assert_eq!(told(&on(&h, &v)), before, "{row} {col}, {followed}");
            // its details: the show's
            h.key(Key::Right, false, NOW);
            h.key(Key::Select, false, NOW);
            v.sync(&h, NOW);
            v.settle();
            v.sync(&h, NOW);
            let words = on(&h, &v);
            assert!(words.iter().any(|w| w == SERIES[1]), "{words:?}");
            assert!(!words.iter().any(|w| w.contains("S01E")), "{words:?}");
            h.key(Key::Back, false, NOW);
            h.key(Key::Back, false, NOW);
            assert!(h.detail.is_none());
        }
    }
}

#[test]
fn ok_on_any_tile_of_tv_brings_its_series_hero_down_as_movies_does() {
    // with none of their pictures: the places alone
    let plain = |row, col| {
        let mut h = tv(row, col);
        for i in h.content[1].rows.iter_mut().flat_map(|r| &mut r.items) {
            i.artwork = None;
        }
        h
    };
    for (row, col) in [(0, 0), (0, 1), (0, 2), (0, 3)] {
        comes_down_and_goes_back_up(plain(row, col), Some(plain(row, col)));
    }
    // (Up from the best rated goes to the row's chooser first)
    comes_down_and_goes_back_up(plain(1, 0), None);
    let which = tv(1, 0).shown().map(|c| c.rows[1].which);
    assert!(matches!(which, Some(LibRow::TopRated(_))));
}

#[test]
fn the_page_stays_down_while_a_series_episodes_show_over_its_screen() {
    let f = fonts();
    let mut run = Run::new(tv(0, 0), &f);
    run.key(Key::Select);
    run.settle(&f, 3000);
    for k in [Key::Right, Key::Select, Key::Right] {
        run.key(k);
    }
    run.settle(&f, 3000);
    let rest = second_button(&cluster(&run.last));
    run.key(Key::Select);
    assert!(run.h.show.is_some(), "its episodes");
    run.settle(&f, 3000);
    assert_eq!((run.v.peek.value, run.v.page.value), (ROWS_PEEK, 0.0));
    // Back: its screen where it was from its first frame, nothing of it sliding in
    run.key(Key::Back);
    for (_, s) in run.settle(&f, 3000) {
        let b = s
            .layers
            .iter()
            .filter(|l| l.rises)
            .flat_map(|l| l.shapes.iter().filter(|x| is_button(x)))
            .map(|x| x.y + x.h * 0.5)
            .fold(f32::MAX, f32::min);
        assert!((b - (rest.y + rest.h * 0.5)).abs() < 0.01, "{b}");
    }
}
