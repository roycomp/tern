// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A collection's view drawn (docs/ui/design.md, "The collection's view"): Movies' home with
//! one row and no bars, held to Movies itself frame by frame; and how it comes and goes.

use tern_api::library::fake::loft_item;
use tern_api::library::{Artwork, Details, Item, PictureId};

use super::*;
use crate::home::{HERO_FOLLOWS_AFTER, HeroButton, PAGES, Tab};
use crate::pictures::Pictures;
use crate::scene::Shade;
use crate::testing::{fake_core, fake_home, home_with, two_versions};

/// Nine films with artwork: the first watched, the third in progress, the fifth of two
/// versions (in progress too), the last without a backdrop.
fn nine() -> Vec<Item> {
    let mut all = long(1, 9);
    for (i, f) in all.iter_mut().enumerate() {
        let of = |n: u64| Some(PictureId(n + 10 * (1 + i as u64 % 3)));
        f.artwork = Some(Box::new(Artwork {
            poster: of(1),
            backdrop: of(2).filter(|_| i < 8),
            logo: (i % 3 == 0).then_some(PictureId(13)),
            still: None,
        }));
    }
    // overviews of one line and of many
    for (i, f) in all.iter_mut().enumerate() {
        f.details = Some(Box::new(Details {
            overview: Some("What the film is about, in some more words. ".repeat(3 * i + 1)),
            ..Details::default()
        }));
    }
    all[0].state.watched = true;
    all[2].state.resume = Some(Duration::from_secs(600));
    all[2].state.duration = Some(Duration::from_secs(7200));
    let two = two_versions();
    all[4].id = two.id;
    all[4].state = two.state;
    let story = all[4].details.take().and_then(|d| d.overview);
    all[4].details = two.details;
    if let Some(d) = all[4].details.as_mut() {
        d.overview = story;
    }
    all
}

/// The fake core's collection holding `films`, named as Movies' first row, for nothing but
/// the bars to tell the two apart.
fn entry_of(films: Vec<Item>) -> Item {
    let mut entry = fake_core().library().item(loft_item()).expect("one");
    if let Some(c) = entry.details.as_mut().and_then(|d| d.collection.as_mut()) {
        c.name = "Recently added".to_string();
        c.members = films;
    }
    entry
}

/// The view of the collection `entry`, opened from its card on Movies.
fn view_of(entry: &Item) -> Home {
    let mut h = home_with(0, 0);
    stock(&mut h, Shelf::Films, Vec::new(), vec![entry.clone()], None);
    h.focus = Focus::Row { row: 0, col: 0 };
    h.key(Key::Select, false, NOW);
    h
}

/// Movies with `films` recently added and the focus on the `col`th, its hero that film's; and
/// the view of a collection of the same films, where it opens.
fn movies_and_view(films: Vec<Item>, col: usize) -> [Home; 2] {
    let mut movies = home_with(0, 0);
    stock(&mut movies, Shelf::Films, Vec::new(), films.clone(), None);
    movies.focus = Focus::Row { row: 0, col };
    if let Some(r) = movies.content[0].rows.first_mut() {
        r.col = col;
        r.show(col);
    }
    movies.tick(NOW);
    movies.tick(NOW + HERO_FOLLOWS_AFTER);
    let view = view_of(&entry_of(films));
    assert_eq!((view.tab, view.focus), (Tab::Collection, movies.focus));
    [movies, view]
}

/// What of `s` is held to Movies: its layers but the bars, its backdrops that show, its
/// shade but the bars' corner.
fn held_to(s: &Scene) -> (Vec<Layer>, Vec<Shape>, Shade) {
    let mut layers: Vec<Layer> = s.layers.iter().filter(|l| !l.steady).cloned().collect();
    for l in &mut layers {
        // (the next hero's logo, asked ahead unseen on Movies)
        l.shapes.retain(|x| x.opacity > 0.0);
    }
    let shows = |b: &&Shape| b.opacity > 0.0;
    let back = s.background.iter().filter(shows).copied().collect();
    (
        layers,
        back,
        Shade {
            bars: 0.0,
            ..s.shade
        },
    )
}

/// Movies and the view moved together, frame by frame at 60 Hz, every frame the same.
struct Pair {
    homes: [Home; 2],
    views: [View; 2],
    last: [Scene; 2],
    pics: Pictures,
    t: Duration,
}

impl Pair {
    fn new(homes: [Home; 2], f: &Fonts) -> Pair {
        let mut views = homes.each_ref().map(settled);
        let pics = with_pictures(&homes[0], &views[0], f);
        let t = NOW + Duration::from_secs(20);
        let draw = |n: usize, views: &[View; 2]| {
            scene_with(&homes[n], &views[n], f, &pics, t, Transfer::Sdr)
        };
        // (the first settles which backdrop is held)
        let _ = [0, 1].map(|n| draw(n, &views));
        let last = [0, 1].map(|n| draw(n, &views));
        for v in &mut views {
            v.restart(t);
        }
        Pair {
            homes,
            views,
            last,
            pics,
            t,
        }
    }

    fn same(&self, what: &str) {
        let [m, c] = self.last.each_ref().map(held_to);
        assert_eq!(m.0.len(), c.0.len(), "{what}: the layers");
        for (i, (m, c)) in m.0.iter().zip(&c.0).enumerate() {
            assert_eq!(m, c, "{what}: layer {i}");
        }
        assert_eq!(m.1, c.1, "{what}: the backdrops");
        assert_eq!(m.2, c.2, "{what}: the shade");
        assert_eq!(bars(&self.last[1]), 0.0, "{what}: no bars");
    }

    fn frame(&mut self, f: &Fonts) {
        self.t += Duration::from_micros(16_667);
        for n in 0..2 {
            let (h, v) = (&mut self.homes[n], &mut self.views[n]);
            h.tick(self.t);
            v.sync(h, self.t);
            if v.leaving() {
                v.leave(Some(self.last[n].clone()));
            }
            v.step(self.t);
            let own = scene_with(h, v, f, &self.pics, self.t, Transfer::Sdr);
            self.last[n] = v.blend(own);
        }
    }

    /// `key` pressed on both, and the frames after it: `frames` of them, or until both rest
    /// and the hero has followed.
    fn press(&mut self, key: Key, frames: Option<usize>, f: &Fonts) {
        for h in &mut self.homes {
            h.key(key, false, self.t);
        }
        let rests = self.t + HERO_FOLLOWS_AFTER * 2;
        for n in 0..frames.unwrap_or(1000) {
            self.frame(f);
            self.same(&format!("frame {n} after {key:?}"));
            let still = self.views.iter().all(|v| !v.animating()) && self.t > rests;
            if frames.is_none() && still {
                return;
            }
        }
        assert!(frames.is_some(), "still moving after {key:?}");
    }
}

#[test]
fn every_frame_of_it_is_movies_but_for_the_bars() {
    let f = fonts();
    let mut p = Pair::new(movies_and_view(nine(), 2), &f);
    p.same("on the row, as it opens");
    // the focus on every film: the row scrolls, the hero follows
    for _ in 0..7 {
        p.press(Key::Right, None, &f);
    }
    for _ in 0..4 {
        p.press(Key::Left, None, &f);
    }
    // on the film of two versions: the hero by Up, its buttons, the versions unfolding
    for k in [Key::Up, Key::Select] {
        p.press(k, None, &f);
    }
    assert!(p.homes.iter().all(|h| h.versions.is_some()));
    for k in [Key::Back, Key::Right, Key::Left, Key::Down] {
        p.press(k, None, &f);
    }
    // OK's slide, and Back, whole; its details from there
    for k in [
        Key::Select,
        Key::Right,
        Key::Select,
        Key::Back,
        Key::Back,
        // the hero's Details' turn, and Back
        Key::Up,
        Key::Right,
        Key::Select,
        Key::Back,
        Key::Down,
    ] {
        p.press(k, None, &f);
    }
    assert!(p.homes.iter().all(|h| h.detail.is_none()));
    // turned round part way
    for (k, n) in [
        (Key::Select, 9),
        (Key::Back, 12),
        (Key::Up, 14),
        (Key::Right, 5),
        (Key::Select, 11),
        (Key::Back, 7),
    ] {
        p.press(k, Some(n), &f);
    }
    p.press(Key::Down, None, &f);
    // OK before the hero has followed the focus: the cross-fade
    p.press(Key::Right, Some(3), &f);
    p.press(Key::Select, None, &f);
    let slides = |h: &Home| h.detail.as_ref().is_some_and(|d| d.slides);
    assert!(p.homes.iter().all(|h| h.detail.is_some() && !slides(h)));
    p.press(Key::Back, None, &f);
}

/// The view's cluster, buttons, row and shade beside Movies' at a quarter, a half and three
/// quarters of OK's slide and of the hero's Details' turn.
#[test]
fn part_way_through_the_slide_and_the_details_it_is_where_movies_is() {
    let f = fonts();
    for (keys, by_slide) in [
        (&[Key::Select][..], true),
        (&[Key::Up, Key::Right, Key::Select][..], false),
    ] {
        let mut p = Pair::new(movies_and_view(nine(), 2), &f);
        let (last, before) = keys.split_last().expect("a key");
        for k in before {
            p.press(*k, None, &f);
        }
        let row = p.last[1].clone();
        for h in &mut p.homes {
            h.key(*last, false, p.t);
        }
        p.frame(&f);
        let come = |v: &View| if by_slide { v.slid() } else { v.openness(true) };
        assert!(p.views.iter().all(|v| come(v) < 0.25), "from its start");
        for quarter in [0.25, 0.5, 0.75] {
            while p.views.iter().any(|v| come(v) < quarter) {
                p.frame(&f);
            }
            assert!(come(&p.views[1]) < quarter + 0.2, "not past it");
            p.same(&format!("{quarter} of the way after {last:?}"));
            assert_eq!(come(&p.views[0]), come(&p.views[1]));
            let at = p.last.each_ref().map(details_middle);
            assert_eq!(at[0], at[1], "the buttons");
            assert_ne!(at[1], details_middle(&row), "on its way");
        }
    }
}

#[test]
fn nothing_is_written_under_its_posters_and_its_name_is_over_them() {
    let f = fonts();
    let entry = fake_core().library().item(loft_item()).expect("one");
    let mut h = view_of(&entry);
    let words = said(&h, &f);
    // Movies' hero's words and buttons, the film's; the collection's name over the row, once
    let times = |w: &str| words.iter().filter(|s| *s == w).count();
    let film = h.hero().expect("a film").clone();
    for w in ["The Loft Trilogy", "Play", "Details"] {
        assert_eq!(times(w), 1, "{w}: {words:?}");
    }
    for w in [words::hero_title(&film), words::hero_facts(&film)] {
        assert!(times(&w) > 0, "{w}: {words:?}");
    }
    assert!(!words.iter().any(|w| w.starts_with("Collection")));
    // its two posters, whole in the frame, where Movies' are
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let p = arts(&s);
    assert_eq!(p.len(), 2);
    assert!(p.iter().all(|r| r.y + r.h < VIEW_H && r.x + r.w < VIEW_W));
    let foot = p.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
    let mut glyphs = s.layers.iter().flat_map(|l| &l.glyphs);
    assert!(glyphs.all(|g| g.y + g.h < foot), "nothing under them");
    assert_eq!(bars(&s), 0.0);
    assert_eq!(s.shade.bars, 0.0, "no bar to be read there");
    // a name too long for the frame is cut inside it
    let mut long = entry.clone();
    if let Some(c) = long.details.as_mut().and_then(|d| d.collection.as_mut()) {
        c.name = "The Loft Trilogy and all of its many sequels ".repeat(6);
    }
    h.item_answered(&long, NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let ends = s.layers.iter().flat_map(|l| &l.glyphs).map(|g| g.x + g.w);
    assert!(ends.fold(0.0, f32::max) <= VIEW_W - MARGIN + 1.0);
}

#[test]
fn it_says_so_while_its_films_are_not_there() {
    let f = fonts();
    let entry = fake_core().library().item(loft_item()).expect("one");
    let mut row = entry.clone();
    if let Some(c) = row.details.as_mut().and_then(|d| d.collection.as_mut()) {
        c.members.clear();
    }
    let mut h = view_of(&row);
    let line = |h: &Home, w: &str| said(h, &f).iter().any(|s| s.starts_with(w));
    assert!(line(&h, "The Loft Trilogy") && line(&h, "Loading the collection"));
    assert!(!line(&h, "Play"), "no hero yet");
    let mut failed = view_of(&row);
    assert!(failed.item_unanswered(loft_item()));
    assert!(line(&failed, "The collection's films can't be listed"));
    // told while it shows: where they are at once, the focused one grown, nothing gliding
    let mut v = settled(&h);
    h.item_answered(&entry, NOW);
    v.sync(&h, NOW);
    let grown = POSTER_W * (1.0 + TILE_GROW);
    let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
    assert!(focused_art(&s).is_some_and(|a| (a.w - grown).abs() < 0.5));
    // none left on the box
    let mut none = view_of(&row);
    none.item_answered(&row, NOW);
    assert!(line(&none, "None of its films is on this box"));
}

#[test]
fn it_cross_fades_in_and_out_from_recently_added_as_from_anywhere_else() {
    let f = fonts();
    let mut core = fake_core();
    let mut h = fake_home(&mut core);
    let entry = core.library().item(loft_item()).expect("the collection");
    let items = &h.content[0].rows[0].items;
    let col = items.iter().position(|i| i.id == loft_item());
    let col = col.expect("its card");
    h.focus = Focus::Row { row: 0, col };
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    let mut run = Run::new(h, &f);
    let movies = run.frame(&f);
    let top = |s: &Scene| rows_top(s).expect("the posters");
    for key in [Key::Select, Key::Back] {
        run.key(key);
        run.h.item_answered(&entry, run.t);
        let first = run.frame(&f);
        assert_eq!((run.v.slide_way, run.v.morph_way), (None, None), "{key:?}");
        // the page that comes stands still from its first frame, its focused tile grown
        assert!(run.v.turning(), "{key:?}: what was on screen fades out");
        let k = run.h.tab.shelf().expect("a page");
        let Focus::Row { row, col } = run.h.focus else {
            panic!("on a row");
        };
        assert_eq!(run.v.tile((k, row, col)), 1.0, "{key:?}");
        let place = (run.v.page.value, run.v.peek.value);
        while run.v.turn.value < 0.5 {
            run.frame(&f);
        }
        let faded = |l: &&Layer| l.alpha > 0.3 && l.alpha < 0.7;
        let half = run.last.layers.iter().filter(faded).count();
        assert!(half >= 2, "{key:?}: {half} layers half way");
        assert!(
            (top(&run.last) - top(&first)).abs() < 0.01,
            "nothing slides"
        );
        run.settle(&f, 3000);
        assert_eq!((run.v.page.value, run.v.peek.value), place, "{key:?}");
    }
    assert_eq!(run.last.layers, movies.layers, "Movies as it was");
    assert_eq!(run.last.shade, movies.shade);
}

#[test]
fn the_collection_s_backdrop_is_held_until_its_film_s_comes_over_it() {
    let f = fonts();
    let mut films = nine();
    films.truncate(1);
    let mut entry = entry_of(films);
    entry.artwork = Some(Box::new(Artwork {
        backdrop: Some(PictureId(32)),
        ..Artwork::default()
    }));
    let mut h = home_with(0, 0);
    stock(&mut h, Shelf::Films, Vec::new(), vec![entry], None);
    h.focus = Focus::Row { row: 0, col: 0 };
    let mut v = settled(&h);
    let (mut p, mut pending) = (Pictures::new(), Vec::new());
    let mut t = NOW;
    let mut frame = |h: &Home, v: &mut View, allow: &[u64]| {
        t += Duration::from_millis(16);
        let allow: Vec<PictureId> = allow.iter().copied().map(PictureId).collect();
        let mut b = backdrop_frame(h, v, &f, &mut p, &mut pending, &allow, t);
        b.retain(|(_, a)| *a > 0.0);
        b
    };
    for _ in 0..60 {
        frame(&h, &mut v, &[32]);
    }
    let own = (PictureId(32), 1.0);
    assert_eq!(frame(&h, &mut v, &[32]), [own], "its card's hero's");
    h.key(Key::Select, false, NOW);
    for _ in 0..90 {
        assert_eq!(frame(&h, &mut v, &[32]), [own], "the film's not there yet");
    }
    let mut last = 0.0;
    for _ in 0..90 {
        let b = frame(&h, &mut v, &[32, 12]);
        if let [under, (film, a)] = b[..] {
            assert_eq!((under, film), (own, PictureId(12)));
            assert!(a >= last, "{a} after {last}");
            last = a;
        }
    }
    assert_eq!(frame(&h, &mut v, &[]), [(PictureId(12), 1.0)]);
}

#[test]
fn each_page_has_springs_and_tiles_of_its_own() {
    assert_eq!(Tab::Collection.shelf(), Some(PAGES - 1));
    assert!(
        [crate::view::BROWSER, crate::view::FULL]
            .iter()
            .all(|k| *k >= PAGES)
    );
    let [movies, view] = movies_and_view(nine(), 2);
    let (m, c) = (settled(&movies), settled(&view));
    assert_eq!((m.tile((0, 0, 2)), c.tile((2, 0, 2))), (1.0, 1.0));
    assert_eq!((m.tile((2, 0, 2)), c.tile((0, 0, 0))), (0.0, 0.0));
    let mut up = view;
    up.key(Key::Up, false, NOW);
    assert_eq!(up.lit_button(), Some(HeroButton::Play));
    assert_eq!(settled(&up).peek.value, ROWS_PEEK);
}
