// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A series on the frame: its own screen from the hero's Details, and in Continue while it
//! waits for its next episode; an Explore title's logo as its details come; a change of tab,
//! which moves nothing (docs/ui/design.md, "Home", "A series' screen", "Explore").

use std::sync::Arc;

use tern_api::library::{Date, Details, PictureId, ShowId};

use super::super::{DETAILS, DIMMED, EPISODES as EPISODES_WORD, OPTIONS};
use super::*;
use crate::clock::{Day, Today};
use crate::home::{HERO_FOLLOWS_AFTER, HeroButton, Tab};
use crate::testing::{episode, explored, home_with, on_explore, show_answer, show_with, waiting};

const LINE: &str = "Next episode Monday";

/// Home on TV, the hero show 7: its Continue `next`; Friday 1 January 2027.
fn tv(next: tern_api::library::Item) -> Home {
    let mut h = home_with(4, 0);
    let day = Day::of(Date {
        year: 2027,
        month: 1,
        day: 1,
    });
    h.set_today(Some(Today::at(day.0 * 86_400, Arc::default())));
    stock(
        &mut h,
        Shelf::Shows,
        vec![next],
        vec![episode(505, 7, 5)],
        None,
    );
    h.tab = Tab::Tv;
    h.focus = Focus::Hero(HeroButton::Details);
    h
}

fn tv_waiting() -> Home {
    let monday = Date {
        year: 2027,
        month: 1,
        day: 4,
    };
    tv(waiting(502, 7, monday, None))
}

/// The series' screen open over [`tv`], its episodes answered.
fn screen_of(mut h: Home) -> Home {
    h.key(Key::Select, false, NOW);
    let (own, seasons) = show_with(700, 7, 5, 2);
    assert!(h.episodes_answered(ShowId(7), show_answer(own, seasons)));
    h
}

/// Every text a scene of `h` draws with the view `v`.
fn said_in(h: &Home, v: &View, f: &Fonts) -> Vec<String> {
    SAID.with(|s| s.borrow_mut().clear());
    let _ = scene(h, v, f, NOW, Transfer::Sdr);
    SAID.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

/// Every text the title's screen open over `h` draws, without what is under it.
fn on_screen(h: &Home, f: &Fonts) -> Vec<String> {
    let pics = Pictures::new();
    let art = Art {
        pics: &pics,
        now: NOW,
    };
    SAID.with(|s| s.borrow_mut().clear());
    let _ = super::super::detail::layers(f, h, &settled(h), art, 1.0);
    SAID.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

fn has(words: &[String], w: &str) -> bool {
    words.iter().any(|x| x == w)
}

#[test]
fn a_change_of_tab_only_fades_and_moves_nothing() {
    let f = fonts();
    let mut h = home_with(10, 10);
    // the page scrolled down Movies' rows, then to the bar and on to TV before it is back
    h.focus = Focus::Bar(Item::Movies);
    let mut v = settled(&h);
    v.page.snap(300.0);
    h.key(Key::Right, false, NOW);
    assert_eq!(h.tab, Tab::Tv);
    v.sync(&h, NOW);
    let places = |v: &View| -> Vec<[f32; 4]> {
        scene(&h, v, &f, NOW, Transfer::Sdr)
            .layers
            .iter()
            .filter(|l| !l.steady)
            .flat_map(|l| {
                let shapes = l.shapes.iter().map(|s| [s.x, s.y, s.w, s.h]);
                let words = l.glyphs.iter().map(|g| [g.x, g.y, g.w, g.h]);
                shapes.chain(words).collect::<Vec<_>>()
            })
            .collect()
    };
    let first = places(&v);
    assert!(v.turn.value < 0.01, "it fades");
    v.settle();
    assert_eq!(first, places(&v), "where it is from its first frame on");
}

#[test]
fn a_series_screen_says_the_show_and_its_seasons_and_nothing_of_an_episode() {
    let f = fonts();
    let h = screen_of(tv(episode(503, 7, 3)));
    let words = on_screen(&h, &f);
    for w in [
        "Continue",
        OPTIONS,
        EPISODES_WORD,
        "The show",
        "In your library",
        "Created by",
        "Ada Quill",
        "What the series is about.",
        "5 episodes \u{b7} 2 watched",
        "Season 1: 5 episodes \u{b7} 2 watched",
    ] {
        assert!(has(&words, w), "{w}: {words:?}");
    }
    let episode = |w: &&String| w.contains("Part ") || w.contains("S01") || w.contains("part ");
    assert_eq!(words.iter().find(episode), None);
    // before the core answered: the show all the same
    let mut h = tv(episode_in_progress());
    h.key(Key::Select, false, NOW);
    let words = on_screen(&h, &f);
    assert!(has(&words, "Resume") && has(&words, "Reading the episodes\u{2026}"));
    assert_eq!(words.iter().find(episode), None);
}

fn episode_in_progress() -> tern_api::library::Item {
    let mut i = episode(503, 7, 3);
    i.state.resume = Some(Duration::from_secs(600));
    i.state.duration = Some(Duration::from_secs(2880));
    i
}

#[test]
fn the_series_screen_opens_from_the_hero_s_words_and_goes_back_into_them() {
    let f = fonts();
    for start in [tv(episode(503, 7, 3)), tv_waiting()] {
        let hero = said(&start, &f);
        let mut v = settled(&start);
        let mut h = start;
        h.key(Key::Select, false, NOW);
        v.sync(&h, NOW);
        assert!(v.morphing(Morph::ToDetail) < 0.01);
        let first = said_in(&h, &v, &f);
        // the hero's facts, overview, buttons and line as they were, no Episodes yet
        let (own, seasons) = show_with(700, 7, 5, 2);
        h.episodes_answered(ShowId(7), show_answer(own, seasons));
        for w in hero
            .iter()
            .filter(|w| w.contains("S01E") || w.contains('.') || *w == DETAILS || *w == LINE)
        {
            assert!(has(&first, w), "{w}: {first:?}");
        }
        assert!(!has(&first, EPISODES_WORD));
        v.settle();
        v.sync(&h, NOW);
        // Back: the same the other way round
        let _ = scene(&h, &v, &f, NOW, Transfer::Sdr);
        h.key(Key::Back, false, NOW);
        v.sync(&h, NOW);
        let back = said_in(&h, &v, &f);
        assert!(has(&back, EPISODES_WORD) && has(&back, "The show"));
        assert!(has(&back, "What the series is about."), "{back:?}");
        v.settle();
        v.sync(&h, NOW);
        assert_eq!(said_in(&h, &v, &f), hero);
    }
}

#[test]
fn a_waiting_series_hero_is_greyed_and_says_when_beside_its_buttons() {
    let f = fonts();
    let h = tv_waiting();
    let words = said(&h, &f);
    for w in ["Continue", DETAILS, LINE] {
        assert!(has(&words, w), "{w}: {words:?}");
    }
    // the coming episode's number and name, nothing of the one watched, nor its mark
    assert!(words.iter().any(|w| w.starts_with("S01E03 \u{b7} Part 3")));
    assert!(!words.iter().any(|w| w.contains("Watched")));
    assert!(!words.iter().any(|w| w.contains("part 2")));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let ink = play_ink(&s, &f).expect("the greyed button's icon");
    assert!((ink - DIMMED).abs() < 0.01, "{ink}");
    // the same on its own screen, Episodes between Options and the line
    let h = screen_of(h);
    let words = on_screen(&h, &f);
    for w in ["Continue", OPTIONS, EPISODES_WORD, LINE] {
        assert!(has(&words, w), "{w}: {words:?}");
    }
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let ink = play_ink(&s, &f).expect("the greyed button's icon");
    assert!((ink - DIMMED).abs() < 0.01, "{ink}");
}

#[test]
fn a_waiting_series_tile_says_the_coming_episode_with_no_mark_on_it() {
    let f = fonts();
    let mut h = tv_waiting();
    h.key(Key::Down, false, NOW);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    let words = said(&h, &f);
    assert!(has(&words, "S01E03"), "its tag: {words:?}");
    assert!(has(&words, "S01E03 \u{b7} Part 3"), "its caption");
    assert!(!words.iter().any(|w| w.starts_with("S01E02")));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(!s.shapes().any(|x| x.kind == Kind::Progress));
    // the tick of a watched item, which an item played to its end has
    let mut seen = tv(episode(502, 7, 2));
    let marks = |h: &Home| {
        let s = scene(h, &settled(h), &f, NOW, Transfer::Sdr);
        s.shapes().count() + s.layers.iter().map(|l| l.glyphs.len()).sum::<usize>()
    };
    seen.key(Key::Down, false, NOW);
    let plain = marks(&seen);
    let mut watched = episode(502, 7, 2);
    watched.state.watched = true;
    seen.item_changed(&watched);
    assert!(marks(&seen) > plain, "a tick is drawn");
}

#[test]
fn an_explore_title_s_logo_takes_its_title_s_place_and_nothing_else_moves() {
    let f = fonts();
    let mut h = on_explore(
        Shelf::Films,
        (300..310)
            .map(|t| explored(Shelf::Films, t, None))
            .collect(),
        Vec::new(),
    );
    h.focus = Focus::Hero(HeroButton::Play);
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    let mut v = settled(&h);
    let logo = PictureId(13);
    let logo_of = |s: &Scene| -> Option<f32> {
        s.shapes()
            .find(|x| x.pic.is_some_and(|p| p.key.picture == logo))
            .map(|x| x.opacity)
    };
    // the row of buttons' top, and the overview's first line's
    let at = |s: &Scene| -> (f32, f32) {
        let l = s.layers.iter().find(|l| l.hold == HERO_HOLD);
        let l = l.expect("the hero");
        let button = l.shapes.iter().filter(|x| x.kind == Kind::Glass);
        let top = button.map(|x| x.y).fold(f32::MAX, f32::min);
        let foot = l.glyphs.iter().map(|g| g.y).fold(0.0, f32::max);
        (top, foot)
    };
    let e = h.explore.hero_item().cloned().expect("a hero");
    let before = scene(&h, &v, &f, NOW, Transfer::Sdr);
    assert_eq!(logo_of(&before), None);
    // (its tile, with no poster, says it too)
    let named = |words: &[String]| words.iter().filter(|w| **w == e.title).count();
    assert_eq!(named(&said(&h, &f)), 2);
    let details = Details {
        logo: Some(logo),
        runtime: Some(Duration::from_secs(118 * 60)),
        overview: Some("Another way to put it, on and on.".to_string()),
        genres: vec!["Drama".to_string()],
        ..Details::default()
    };
    assert!(h.explore_details_answered(Shelf::Films, e.tmdb_id, Ok(Box::new(details))));
    // the frame they come: the same words, the fuller line only beginning to come in
    v.sync(&h, NOW);
    assert!(v.told.value < 0.01);
    let first = scene(&h, &v, &f, NOW, Transfer::Sdr);
    assert_eq!(at(&first), at(&before));
    // over its fade the logo comes and the title goes
    let mut v = settled(&h);
    let p = with_pictures(&h, &v, &f);
    v.settle();
    let later = NOW + Duration::from_secs(5);
    SAID.with(|s| s.borrow_mut().clear());
    let done = scene_with(&h, &v, &f, &p, later, Transfer::Sdr);
    let words = SAID.with(|s| std::mem::take(&mut *s.borrow_mut()));
    assert_eq!(logo_of(&done), Some(1.0));
    assert_eq!(named(&words), 1, "{words:?}");
    assert!(words.iter().any(|w| w.contains("1 h 58 min")), "{words:?}");
    // the list's overview stays, and with it every place under the title
    assert!(!words.iter().any(|w| w.starts_with("Another way")));
    assert_eq!(at(&done), at(&before));
}

#[test]
fn the_next_hero_s_logo_is_asked_ahead_unseen() {
    let f = fonts();
    let mut h = on_explore(
        Shelf::Films,
        (300..310)
            .map(|t| explored(Shelf::Films, t, None))
            .collect(),
        Vec::new(),
    );
    h.tick(NOW);
    let next = h.upcoming_explore_hero(0).expect("one comes next");
    let details = Details {
        logo: Some(PictureId(53)),
        ..Details::default()
    };
    h.explore_details_answered(Shelf::Films, next, Ok(Box::new(details)));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let asked: Vec<f32> = s
        .shapes()
        .filter(|x| x.pic.is_some_and(|p| p.key.picture == PictureId(53)))
        .map(|x| x.opacity)
        .collect();
    assert_eq!(asked, vec![0.0]);
}
