// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Pictures ahead of the focus (`Home::near`, `layout::near_keys`, `crate::pictures`), on
//! the fake core's library: which titles are near, in which order; that their pictures are
//! the ones the layout then asks for; that they are on the GPU before the focus reaches
//! them, at the pace the front allows.

use tern_api::library::ItemId;

use super::*;
use crate::home::{Focus, NearAs, Travel};
use crate::scene::PicKey;

fn near(r: &Rig, travel: Travel) -> Vec<(ItemId, NearAs)> {
    let mut out = Vec::new();
    r.front
        .home
        .near(travel, &mut |item, shows| out.push((item.id, shows)));
    out
}

fn keys(r: &Rig, travel: Travel) -> Vec<PicKey> {
    let mut out = Vec::new();
    layout::near_keys(&r.front.home, travel, &mut out);
    out
}

/// Home at rest, the focus on tile `col` of Movies' row `row`.
fn on_tile(row: usize, col: usize) -> Rig {
    let mut r = Rig::new();
    r.rest();
    r.key(Key::Down);
    r.key(Key::Down);
    r.rest();
    r.front.home.focus = Focus::Row { row, col };
    r.rest();
    r
}

/// As [`on_tile`], on tile `col` of Movies' films with none of them in progress.
fn on_film(col: usize) -> Rig {
    let mut r = on_tile(0, 0);
    let none = Ok(Vec::new());
    r.front
        .home
        .rows_answered(Kind::Films, LibRow::Resume, none);
    assert_eq!(r.front.home.content[0].rows[0].lead, 0);
    r.front.home.focus = Focus::Row { row: 0, col };
    r.rest();
    r
}

/// The item at a place of Movies' rows, and its row's span.
fn at(r: &Rig, row: usize, col: usize) -> (ItemId, NearAs) {
    let rows = &r.front.home.content[0].rows;
    (rows[row].items[col].id, NearAs::Tile(rows[row].span))
}

#[test]
fn what_is_near_is_the_focused_title_then_the_row_the_way_the_focus_travels() {
    let mut r = on_tile(0, 4);
    // the fake's Movies have one row of tiles: three of it, the first as it is (two in
    // progress lead it), the others without those
    let first = r.front.home.content[0].rows[0].clone();
    assert!(first.items.len() >= 5 && first.lead == 2, "the fake's row");
    let mut plain = first.clone();
    plain.lead = 0;
    plain.items.extend(crate::testing::films(900, 1));
    r.front.home.content[0].rows = vec![first, plain.clone(), plain];
    r.front.home.focus = Focus::Row { row: 1, col: 2 };
    let focused = (at(&r, 1, 2).0, NearAs::Focused);
    // the tile the focus would land on: the same column below; above, among what is in
    // progress
    let (below, above) = (at(&r, 2, 2), at(&r, 0, 1));
    // to the right: three on, one back; then below and above
    assert_eq!(
        near(&r, Travel::Right),
        [
            focused,
            at(&r, 1, 3),
            at(&r, 1, 4),
            at(&r, 1, 5),
            at(&r, 1, 1),
            below,
            above
        ]
    );
    // to the left: the other way round along the row
    assert_eq!(
        near(&r, Travel::Left),
        [
            focused,
            at(&r, 1, 1),
            at(&r, 1, 0),
            at(&r, 1, 3),
            below,
            above
        ]
    );
    // down and up: the row that way first, the other last
    assert_eq!(near(&r, Travel::Down)[..2], [focused, below]);
    assert_eq!(near(&r, Travel::Down).last(), Some(&above));
    assert_eq!(near(&r, Travel::Up)[..2], [focused, above]);
    assert_eq!(near(&r, Travel::Up).last(), Some(&below));
    // no key yet: as to the right
    assert_eq!(near(&r, Travel::None), near(&r, Travel::Right));
    // at the row's end there is nothing beyond it
    r.front.home.focus = Focus::Row { row: 1, col: 0 };
    assert_eq!(near(&r, Travel::Left)[1], at(&r, 1, 1));
    let last = r.front.home.content[0].rows[1].items.len() - 1;
    r.front.home.focus = Focus::Row { row: 1, col: last };
    assert_eq!(near(&r, Travel::Right)[1], at(&r, 1, last - 1));
}

#[test]
fn nothing_is_near_on_explore_under_a_screen_or_while_a_file_plays() {
    // Explore's titles are not the library's: none of their pictures before they show
    let mut r = Rig::new();
    r.rest();
    r.front.home.tab = crate::home::Tab::Explore;
    r.front.home.focus = Focus::Row { row: 0, col: 0 };
    assert!(near(&r, Travel::Right).is_empty());
    // under a film's own screen
    let mut r = on_tile(0, 4);
    assert!(!near(&r, Travel::Right).is_empty());
    r.key(Key::Select);
    r.rest();
    assert!(r.front.home.detail.is_some(), "the film's screen");
    assert!(near(&r, Travel::Right).is_empty());
    // while a file plays: the store is told so, and waits for none
    let mut r = on_tile(0, 0);
    for _ in 0..4 {
        r.frame();
    }
    assert!(!r.front.near.is_empty());
    r.key(Key::Play);
    r.turn();
    let e = r.core.started();
    r.events(e);
    r.frame();
    assert!(r.front.home.playing.is_some());
    assert!(near(&r, Travel::Right).is_empty());
    assert!(r.front.near.is_empty());
    assert!(!r.front.pictures.has_ahead_uploads());
}

#[test]
fn on_the_bar_the_other_tab_s_hero_is_near_and_on_the_hero_the_row_below() {
    // on Movies' icon: TV's hero, a key away (its backdrop and logo; no tile of it)
    let mut r = Rig::new();
    r.rest();
    assert!(matches!(r.front.home.focus, Focus::Bar(_)));
    let hero = |r: &Rig, k: usize| {
        (
            r.front.home.content[k].hero.expect("a hero"),
            NearAs::Focused,
        )
    };
    assert_eq!(near(&r, Travel::Right), [hero(&r, 1)]);
    r.key(Key::Right);
    r.rest();
    assert_eq!(r.front.home.tab, crate::home::Tab::Tv);
    assert_eq!(near(&r, Travel::Right), [hero(&r, 0)]);
    r.key(Key::Left);
    r.rest();
    // on the hero: the tile Down lands on, then those along its row
    r.key(Key::Down);
    r.rest();
    assert!(matches!(r.front.home.focus, Focus::Hero(_)));
    let n = near(&r, Travel::Down);
    r.key(Key::Down);
    let Focus::Row { row: 0, col } = r.front.home.focus else {
        panic!("the first row");
    };
    assert_eq!(n[0], at(&r, 0, col));
    assert_eq!(n[1], at(&r, 0, col + 1));
    // Movies has no other row in the fake: the same titles as on the tile itself
    let ids = |n: Vec<(ItemId, NearAs)>| n.into_iter().map(|(i, _)| i).collect::<Vec<_>>();
    assert_eq!(ids(n), ids(near(&r, Travel::Down)));
    // on Top rated's chooser: its tile, as the row had it last
    let mut top = r.front.home.content[0].rows[0].clone();
    top.which = LibRow::TopRated(crate::library::DEFAULT_TOP);
    top.lead = 0;
    top.col = 3;
    r.front.home.content[0].rows.truncate(1);
    r.front.home.content[0].rows.push(top);
    r.front.home.focus = Focus::Window;
    assert_eq!(near(&r, Travel::Down)[0], at(&r, 1, 3));
}

#[test]
fn on_a_full_list_the_focused_title_s_screen_and_the_next_rows_posters_are_near() {
    use crate::all::COLUMNS;
    use crate::home::Item;
    let mut r = Rig::new();
    r.rest();
    r.front.home.focus = Focus::Bar(Item::Movies);
    r.key(Key::Select);
    r.rest();
    let films = crate::testing::films(900, 5 * COLUMNS);
    let all = r.front.home.all.as_mut().expect("the full list");
    assert!(all.chooser.is_none());
    all.items = films.clone();
    all.focus = 2 * COLUMNS + 3;
    let posters = |rows: [usize; 2]| {
        let tiles = rows
            .into_iter()
            .flat_map(|w| &films[w * COLUMNS..(w + 1) * COLUMNS]);
        let mut out = vec![(films[2 * COLUMNS + 3].id, NearAs::Focused)];
        out.extend(tiles.map(|i| (i.id, NearAs::Poster)));
        out
    };
    // down, before a key and along the row too; up once it moved up
    for way in [Travel::Down, Travel::Right, Travel::Left, Travel::None] {
        assert_eq!(near(&r, way), posters([3, 4]));
    }
    assert_eq!(near(&r, Travel::Up), posters([1, 0]));
    // the list's ends
    let all = r.front.home.all.as_mut().expect("the full list");
    all.focus = 5 * COLUMNS - 1;
    assert_eq!(near(&r, Travel::Down).len(), 1);
    // on the chooser: nothing
    let all = r.front.home.all.as_mut().expect("the full list");
    all.chooser = Some(tern_api::library::Sort::Title);
    assert!(near(&r, Travel::Down).is_empty());
}

#[test]
fn a_film_opened_from_the_full_list_has_its_pictures_there() {
    use crate::home::Item;
    let mut r = Rig::new();
    r.rest();
    r.front.home.focus = Focus::Bar(Item::Movies);
    r.key(Key::Select);
    r.rest();
    let all = r.front.home.all.as_mut().expect("the full list");
    let own = |i: &tern_api::library::Item| i.artwork.as_ref().and_then(|a| a.backdrop);
    all.focus = (all.items.iter())
        .position(|i| own(i).is_some())
        .expect("a film with a backdrop");
    let backdrop = own(&all.items[all.focus]).expect("a backdrop");
    // a second and a half at rest on it, then OK: its screen's backdrop is whole at once
    for _ in 0..90 {
        r.frame();
    }
    let k = keys(&r, Travel::None);
    assert_eq!(k[0].picture, backdrop);
    assert!(r.front.pictures.texture(k[0]).is_some(), "uploaded ahead");
    r.key(Key::Select);
    r.frame();
    assert!(r.front.home.detail.is_some(), "its screen");
    let log = r.log.borrow();
    assert!(drawn(log.scene.as_ref().expect("a frame")).contains(&k[0]));
}

#[test]
fn a_collection_s_films_are_near_along_its_row() {
    use tern_api::library::fake::loft_item;
    let mut core = FakeCore::new();
    core.library_mut().add_versions_and_collections();
    let mut r = Rig::with(core.settings());
    r.core.library_mut().add_versions_and_collections();
    r.rest();
    let place = r.front.home.content[0]
        .rows
        .iter()
        .enumerate()
        .find_map(|(n, row)| {
            row.items
                .iter()
                .position(|i| i.id == loft_item())
                .map(|c| (n, c))
        });
    let Some((row, col)) = place else {
        panic!("the fake's collection among Movies' rows");
    };
    r.front.home.focus = Focus::Row { row, col };
    r.rest();
    r.key(Key::Select);
    r.rest();
    let v = r.front.home.collection.as_ref().expect("the view");
    let films: Vec<ItemId> = v.films().iter().map(|f| f.id).collect();
    assert!(films.len() >= 2, "{films:?}");
    // the film it opens on (the first not watched), then along its row
    let n = near(&r, Travel::Right);
    assert_eq!(n[0], (films[1], NearAs::Focused));
    assert_eq!(n[1], (films[0], NearAs::Tile(1)));
    assert_eq!(n.len(), films.len().min(4));
    // their pictures are the films' own: a backdrop and a logo each, the tile's poster
    let k = keys(&r, Travel::Right);
    assert!(!k.is_empty() && k.len() <= crate::pictures::AHEAD_MOST);
}

/// The keys of the pictures a scene draws.
fn drawn(scene: &Scene) -> Vec<PicKey> {
    scene
        .layers
        .iter()
        .flat_map(|l| &l.shapes)
        .chain(&scene.background)
        .filter_map(|s| s.pic.map(|p| p.key))
        .collect()
}

#[test]
fn the_pictures_asked_ahead_are_the_ones_the_layout_then_draws() {
    let mut r = on_film(2);
    let rows = r.front.home.content[0].rows.clone();
    let art = |col: usize| rows[0].items[col].artwork.clone().expect("its artwork");
    // the focused title: its backdrop and its logo, as the hero's place asks for them
    let k = keys(&r, Travel::Right);
    let focused = art(2);
    assert_eq!(k[0].picture, focused.backdrop.expect("a backdrop"));
    assert_eq!((k[0].w, k[0].h), (1920, 1080));
    assert_eq!(k[1].picture, focused.logo.expect("a logo"));
    // then its neighbour's poster and backdrop (it has no logo), and the next one's
    let next = art(3);
    assert_eq!(k[2].picture, next.poster.expect("a poster"));
    assert_eq!(k[3].picture, next.backdrop.expect("a backdrop"));
    assert_eq!(next.logo, None);
    assert_eq!(k[4].picture, art(4).poster.expect("a poster"));
    // a title's own pictures only, each once; a title without artwork gives none
    let mut once = k.clone();
    once.sort_by_key(|k| (k.picture, k.w, k.h));
    once.dedup();
    assert_eq!(once.len(), k.len());
    assert!(rows[0].items[1].artwork.is_none());
    assert_eq!(k.len(), 2 + 2 + 3);
    // the hero has followed the focus: what it draws are those very keys
    for _ in 0..40 {
        r.frame();
    }
    let log = r.log.borrow();
    let scene = log.scene.as_ref().expect("a frame");
    let shown = drawn(scene);
    assert!(
        shown.contains(&k[0]),
        "the backdrop, by the key asked ahead"
    );
    assert!(shown.contains(&k[1]), "the logo");
    assert!(shown.contains(&k[2]), "the neighbour's poster");
}

#[test]
fn a_neighbour_s_pictures_are_on_the_gpu_before_the_focus_reaches_it() {
    let mut r = on_film(2);
    let rows = r.front.home.content[0].rows.clone();
    let next = rows[0].items[3].artwork.clone().expect("its artwork");
    // a second and a half at rest on the tile
    for _ in 0..90 {
        r.frame();
    }
    // everything near is there now
    let near = r.front.near.clone();
    assert!(!near.is_empty());
    for k in &near {
        assert!(r.front.pictures.texture(*k).is_some(), "{k:?}");
    }
    let backdrop = *near
        .iter()
        .find(|k| Some(k.picture) == next.backdrop)
        .expect("the neighbour's backdrop is near");
    let tex = r.front.pictures.texture(backdrop).expect("uploaded ahead");
    assert_eq!(r.front.pictures.fade(backdrop, r.now()), 1.0);
    // the core was asked for it once
    let asked = |r: &Rig, key: PicKey| {
        r.core
            .requests()
            .iter()
            .filter(|q| {
                matches!(q, Request::Library(LibraryRequest::Picture { picture, max_width, .. })
                    if *picture == key.picture && *max_width == key.w)
            })
            .count()
    };
    assert_eq!(asked(&r, backdrop), 1);
    // Right: the focus reaches it, the hero follows: its backdrop is drawn from the texture
    // uploaded before, and nothing of it is asked or uploaded again
    let uploads = r.log.borrow().uploads.len();
    r.key(Key::Right);
    for _ in 0..40 {
        r.frame();
    }
    assert_eq!(r.front.home.focus, Focus::Row { row: 0, col: 3 });
    {
        let log = r.log.borrow();
        let scene = log.scene.as_ref().expect("a frame");
        let pic = scene
            .background
            .iter()
            .chain(scene.layers.iter().flat_map(|l| &l.shapes))
            .filter_map(|s| s.pic)
            .find(|p| p.key == backdrop)
            .expect("the hero's backdrop is the neighbour's now");
        assert_eq!(pic.tex, tex);
        assert!(!log.uploads[uploads..].iter().any(|u| u.0 == tex));
    }
    assert_eq!(asked(&r, backdrop), 1);
    // and what is near now starts with it and lies further along the row
    assert_eq!(r.front.travel, Travel::Right);
    assert_eq!(r.front.near.first(), Some(&backdrop));
    let further = rows[0].items[4].artwork.clone().expect("its artwork");
    assert!(
        r.front
            .near
            .iter()
            .any(|k| Some(k.picture) == further.backdrop)
    );
}

#[test]
fn at_rest_one_picture_ahead_goes_up_a_refresh_and_no_frame_is_drawn_for_it() {
    let mut r = on_tile(0, 4);
    for _ in 0..90 {
        r.frame();
    }
    // three pictures nothing on screen shows (Explore's backdrops, a portrait), told the
    // store as what is ahead
    r.front.nothing_ahead();
    let key = |id: u64, w: u16, h: u16| PicKey {
        picture: tern_api::library::PictureId(id),
        w,
        h,
    };
    let ahead = [key(62, 1920, 1080), key(64, 1920, 1080), key(71, 185, 278)];
    r.front.pictures.ahead(&ahead);
    let (frames, uploads) = (r.frames(), r.log.borrow().uploads.len());
    // asked two at a time, answered, uploaded: one in a refresh at most, however often the
    // loop turns in it
    let mut by_refresh = Vec::new();
    for _ in 0..8 {
        let before = r.log.borrow().uploads.len();
        for _ in 0..4 {
            r.turn();
            r.display.advance(Duration::from_micros(16_667 / 4));
        }
        by_refresh.push(r.log.borrow().uploads.len() - before);
    }
    assert!(by_refresh.iter().all(|n| *n <= 1), "{by_refresh:?}");
    assert_eq!(by_refresh.iter().sum::<usize>(), 3, "{by_refresh:?}");
    assert_eq!(r.log.borrow().uploads.len(), uploads + 3);
    assert_eq!(r.frames(), frames, "no frame for a picture nobody sees yet");
    for k in ahead {
        assert!(r.front.pictures.texture(k).is_some(), "{k:?}");
    }
    // nothing more to go up: the loop sleeps as at rest
    assert!(r.front.wait(r.now()) > Duration::from_millis(100));
    // one more decoded and waiting: the loop looks again within the refresh
    r.front.pictures.ahead(&[key(72, 185, 278)]);
    r.turn();
    assert!(r.front.pictures.has_ahead_uploads());
    assert!(r.front.wait(r.now()) <= Duration::from_micros(16_667));
}
