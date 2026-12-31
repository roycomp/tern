// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions offered from its Play, and collections in place of their films
//! (ADR-0018), as Home decides them; the fake core's films where it matters
//! (`FakeLibrary::add_versions_and_collections`).

use tern_api::fake::FakeCore;
use tern_api::library::fake::loft_item;
use tern_api::library::{self as lib, ItemId, Kind};

use super::*;
use crate::collection::Told;
use crate::testing::{fake_core, fake_home, home_with, stock, two_versions};
use crate::versions::PickerAt;

const NOW: Duration = Duration::from_secs(50);

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

/// The library item the core was asked to play, if any.
fn played(actions: &[Action]) -> Option<ItemId> {
    actions.iter().find_map(|a| {
        if let Action::Library(LibraryRequest::Play { item, .. }) = a {
            Some(*item)
        } else {
            None
        }
    })
}

/// Home with one film recently added: `film`, the hero.
fn with_film(film: lib::Item) -> Home {
    let mut h = home_with(0, 0);
    stock(&mut h, Kind::Films, Vec::new(), vec![film], None);
    h.focus = Focus::Hero(HeroButton::Play);
    h
}

/// `two_versions` with neither version started.
fn fresh_two() -> lib::Item {
    let mut f = two_versions();
    f.id = ItemId(40);
    f.state = lib::UserState::default();
    if let Some(d) = f.details.as_mut() {
        for v in &mut d.versions {
            v.state = lib::UserState::default();
        }
    }
    f
}

#[test]
fn one_version_plays_at_once_and_two_unfold_from_the_hero_s_play() {
    // one version: Play plays, nothing to choose
    let mut h = home_with(3, 0);
    h.focus = Focus::Hero(HeroButton::Play);
    let id = h.hero().map(|i| i.id);
    assert_eq!(played(&press(&mut h, &[Key::Select])), id);
    assert!(h.versions.is_none());
    // two: the capsule unfolds, nothing plays; the focus on the version played last
    let mut h = with_film(two_versions());
    assert_eq!(played(&press(&mut h, &[Key::Select])), None);
    let p = h.versions.as_ref().expect("the versions");
    assert_eq!((p.at, p.row), (PickerAt::Hero, 1));
    assert!(h.playing.is_none());
    // Back folds it, the focus where it was
    assert!(press(&mut h, &[Key::Back]).is_empty());
    assert!(h.versions.is_none());
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // the Play key from Details: the same, the focus on the capsule it unfolds from
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Details));
    press(&mut h, &[Key::Play]);
    assert!(h.versions.is_some());
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // only the list takes the keys: Left and Right do nothing, Up and Down move
    press(&mut h, &[Key::Left, Key::Right, Key::Up]);
    assert_eq!(h.versions.as_ref().map(|p| p.row), Some(0));
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    // OK plays the version chosen, by its own item
    let out = press(&mut h, &[Key::Select]);
    assert_eq!(played(&out), Some(ItemId(40)));
    assert!(h.versions.is_none());
    assert!(h.playing.is_some());
}

#[test]
fn a_film_s_screen_unfolds_its_play_and_its_tile_plays_as_before() {
    // the Play key on a tile in progress resumes the version played last at once
    let mut h = with_film(two_versions());
    assert_eq!(
        played(&press(&mut h, &[Key::Down, Key::Play])),
        Some(ItemId(41))
    );
    assert!(h.versions.is_none());
    // a tile's Play key: at once too
    let mut h = with_film(fresh_two());
    assert_eq!(
        played(&press(&mut h, &[Key::Down, Key::Play])),
        Some(ItemId(40))
    );
    // OK on it: the title's hero; its Play unfolds the versions over its screen
    let mut h = with_film(fresh_two());
    press(&mut h, &[Key::Down, Key::Select]);
    assert!(h.detail.is_some());
    assert_eq!(played(&press(&mut h, &[Key::Select])), None);
    assert_eq!(
        h.versions.as_ref().map(|p| (p.at, p.row)),
        Some((PickerAt::Detail, 0))
    );
    // Back folds it, the screen stays; Play from Details unfolds it from Play again
    press(&mut h, &[Key::Back]);
    assert!(h.versions.is_none() && h.detail.is_some());
    press(&mut h, &[Key::Right, Key::Play]);
    assert_eq!(
        h.detail.as_ref().map(|d| d.button),
        Some(crate::detail::Button::Play)
    );
    let out = press(&mut h, &[Key::Down, Key::Select]);
    assert_eq!(played(&out), Some(ItemId(41)));
}

/// Where `id` is on Movies' rows: its row and column.
fn place(h: &Home, id: ItemId) -> Option<(usize, usize)> {
    h.content[0]
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, row)| row.items.iter().position(|i| i.id == id).map(|c| (r, c)))
}

/// The fake library's film of this name (its version standing for it).
fn film(core: &FakeCore, name: &str) -> lib::Item {
    let lib = core.library();
    lib.items()
        .into_iter()
        .filter_map(|i| lib.item(i.id))
        .find(|i| crate::library::words::tile_lines(i).0 == name)
        .expect("the film")
}

#[test]
fn a_collection_shows_once_in_place_of_its_films_and_a_film_s_versions_once() {
    let mut core = fake_core();
    let h = fake_home(&mut core);
    let entry = core.library().item(loft_item()).expect("the collection");
    let members: Vec<ItemId> = entry
        .collection()
        .map(|c| c.members.iter().map(|m| m.id).collect())
        .unwrap_or_default();
    assert_eq!(members.len(), 2);
    let recent = h.content[0]
        .rows
        .iter()
        .find(|r| r.which == lib::Row::RecentlyAdded)
        .expect("Recently added");
    let ids: Vec<ItemId> = recent.items.iter().map(|i| i.id).collect();
    assert_eq!(ids.iter().filter(|i| **i == loft_item()).count(), 1);
    assert!(members.iter().all(|m| !ids.contains(m)), "its films aren't");
    // a collection with one film here isn't one: the film is
    let dawn = film(&core, "Harbour Dawn");
    assert!(ids.contains(&dawn.id));
    // a film of two versions, in progress: once, in Continue
    let bay = film(&core, "Lantern Bay");
    let bays = recent
        .items
        .iter()
        .filter(|i| crate::versions::same_film(i, &bay))
        .count();
    assert_eq!(bays, 1);
    let begun = &recent.items[..recent.lead];
    assert!(begun.iter().any(|i| crate::versions::same_film(i, &bay)));
    assert_eq!(bay.versions().len(), 2);
    // the card says what it is
    let card = &recent.items[ids.iter().position(|i| *i == loft_item()).unwrap_or(0)];
    assert_eq!(
        crate::library::words::tile_lines(card),
        (
            "The Loft Trilogy".to_string(),
            Some("2 of 3 films".to_string())
        )
    );
}

/// Movies with the focus on the collection's card, its view then opened by OK and its films
/// told as the core answers them; and where the card is.
fn on_its_view(core: &mut tern_api::fake::FakeCore) -> (Home, Focus) {
    let mut h = fake_home(core);
    let (row, col) = place(&h, loft_item()).expect("the collection's card");
    let card = Focus::Row { row, col };
    h.focus = card;
    press(&mut h, &[Key::Select]);
    let entry = core.library().item(loft_item()).expect("the collection");
    assert!(h.item_answered(&entry, NOW).0);
    (h, card)
}

/// The name of the film the hero shows.
fn hero_name(h: &Home) -> Option<String> {
    h.hero().map(|i| crate::library::words::tile_lines(i).0)
}

const fn on(col: usize) -> Focus {
    Focus::Row { row: 0, col }
}

#[test]
fn a_collection_opens_its_view_on_a_film_and_back_returns_where_it_was_opened() {
    let mut core = fake_core();
    let mut h = fake_home(&mut core);
    let (row, col) = place(&h, loft_item()).expect("the collection's card");
    h.focus = Focus::Row { row, col };
    let out = press(&mut h, &[Key::Select]);
    assert!(out.contains(&Action::AskItem(loft_item())));
    assert_eq!(played(&out), None);
    let v = h.collection.as_ref().expect("its view");
    assert_eq!(v.told, Told::Loading);
    // on its row before the films came: nothing to move to, open or play yet
    assert_eq!((h.focus, h.hero()), (on(0), None));
    for k in [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Select,
        Key::Play,
    ] {
        assert_eq!(press(&mut h, &[k]), Vec::new(), "{k:?}");
        assert_eq!(h.focus, on(0), "{k:?}");
    }
    // an answer for the shelf behind it leaves it there
    let recent = lib::Row::RecentlyAdded;
    h.rows_answered(
        Kind::Films,
        recent,
        crate::testing::fake_row(&mut core, recent),
    );
    h.rows_answered(Kind::Shows, recent, Ok(crate::testing::films(900, 3)));
    assert_eq!(h.focus, on(0));
    // the core's answer: its films, in release order; the hero already the focused one's
    let entry = core.library().item(loft_item()).expect("the collection");
    assert!(h.item_answered(&entry, NOW).0);
    let names: Vec<String> = h
        .collection
        .iter()
        .flat_map(|v| v.films())
        .map(|f| crate::library::words::tile_lines(f).0)
        .collect();
    assert_eq!(names, ["Loft", "Loft Returns"]);
    // (the first is watched)
    assert_eq!(h.focus, on(1));
    assert_eq!(hero_name(&h).as_deref(), Some("Loft Returns"));
    // Back: Movies, on the card
    press(&mut h, &[Key::Back]);
    assert!(h.collection.is_none());
    assert_eq!((h.tab, h.focus), (Tab::Movies, Focus::Row { row, col }));
    // Play on the card: the core picks the film
    assert_eq!(played(&press(&mut h, &[Key::Play])), Some(loft_item()));
}

#[test]
fn a_collection_s_hero_follows_the_film_the_focus_rests_on_as_movies_does() {
    let mut core = fake_core();
    let (mut h, _) = on_its_view(&mut core);
    press(&mut h, &[Key::Right, Key::Down]);
    assert_eq!(h.focus, on(1), "held at the last, nothing below");
    press(&mut h, &[Key::Left]);
    assert_eq!(h.focus, on(0));
    h.tick(NOW);
    let shown = hero_name(&h);
    assert_eq!(
        shown.as_deref(),
        Some("Loft Returns"),
        "not before it rests"
    );
    assert_eq!(h.next_deadline(NOW), Some(NOW + HERO_FOLLOWS_AFTER));
    assert!(h.tick(NOW + HERO_FOLLOWS_AFTER).0);
    assert_eq!(hero_name(&h).as_deref(), Some("Loft"));
    // it never changes by itself, on the hero either
    press(&mut h, &[Key::Up]);
    let long = NOW + Duration::from_secs(600);
    assert!(!h.tick(long).0);
    assert_eq!(hero_name(&h).as_deref(), Some("Loft"));
}

#[test]
fn up_from_a_collection_s_row_is_its_hero_s_play_and_down_or_back_the_film_it_left() {
    let mut core = fake_core();
    let (mut h, card) = on_its_view(&mut core);
    let play = Focus::Hero(HeroButton::Play);
    let details = Focus::Hero(HeroButton::Details);
    for (key, to) in [
        (Key::Up, play),
        // no bar above it, and no other hero beside it
        (Key::Up, play),
        (Key::Left, play),
        (Key::Right, details),
        (Key::Right, details),
        (Key::Left, play),
        (Key::Right, details),
        (Key::Down, on(1)),
        (Key::Up, play),
        (Key::Back, on(1)),
    ] {
        assert_eq!(press(&mut h, &[key]), Vec::new(), "{key:?}");
        assert_eq!(h.focus, to, "{key:?}");
        assert_eq!(hero_name(&h).as_deref(), Some("Loft Returns"), "{key:?}");
    }
    assert!(h.collection.is_some());
    press(&mut h, &[Key::Back]);
    assert!(h.collection.is_none());
    assert_eq!(h.focus, card);
}

#[test]
fn ok_on_a_collection_s_film_slides_its_hero_down_in_progress_or_not() {
    let mut core = fake_core();
    let (mut h, _) = on_its_view(&mut core);
    let mut mid = h.hero().cloned().expect("a film");
    mid.state.resume = Some(Duration::from_secs(600));
    for state in [None, Some(mid)] {
        if let Some(i) = &state {
            assert!(h.item_changed(i));
        }
        let out = press(&mut h, &[Key::Select]);
        assert_eq!(played(&out), None);
        // its information names the collection at once: nothing to ask
        assert!(!out.contains(&Action::AskItem(loft_item())));
        let d = h.detail.as_ref().expect("the film's hero");
        assert!(d.slides && !d.open && !d.from_hero);
        assert_eq!(d.button, crate::detail::Button::Play);
        assert_eq!(d.collection.as_deref(), Some("The Loft Trilogy"));
        press(&mut h, &[Key::Back]);
        assert!(h.detail.is_none() && h.collection.is_some());
        assert_eq!(h.focus, on(1));
    }
    // chosen before the hero has followed it: the cross-fade, as on Movies
    press(&mut h, &[Key::Left, Key::Select]);
    assert!(h.detail.as_ref().is_some_and(|d| !d.slides));
    press(&mut h, &[Key::Back]);
    // the Play key plays it at once
    let film = h.collection.as_ref().map(|v| v.films()[0].id);
    assert_eq!(played(&press(&mut h, &[Key::Play])), film);
}

#[test]
fn a_collection_s_hero_s_play_and_details_are_movies() {
    let mut core = fake_core();
    let (mut h, _) = on_its_view(&mut core);
    let film = h.hero().cloned().expect("a film");
    assert_eq!(h.hero_play().map(|(w, _)| w), Some(PLAY));
    assert_eq!(
        played(&press(&mut h, &[Key::Up, Key::Select])),
        Some(film.id)
    );
    h.playing = None;
    // Details: the film's, by the hero's morph; Back: the hero, on Details
    press(&mut h, &[Key::Right, Key::Select]);
    let d = h.detail.as_ref().expect("its details");
    assert!(d.open && d.from_hero && !d.slides);
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Details));
    assert!(h.detail.is_none() && h.collection.is_some());
    // in progress: Resume; of two versions: unfolded from the capsule, on the hero
    let mut two = two_versions();
    two.id = film.id;
    assert!(h.item_changed(&two));
    assert_eq!(h.hero_play().map(|(w, _)| w), Some(RESUME));
    let out = press(&mut h, &[Key::Left, Key::Select]);
    assert_eq!(played(&out), None);
    assert_eq!(h.versions.as_ref().map(|p| p.at), Some(PickerAt::Hero));
    // the shelf behind answered meanwhile folds nothing
    let recent = lib::Row::RecentlyAdded;
    h.rows_answered(Kind::Films, recent, Ok(crate::testing::films(900, 3)));
    assert!(h.versions.is_some());
    press(&mut h, &[Key::Back]);
    assert!(h.versions.is_none());
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
}

#[test]
fn a_collection_with_a_film_gone_stays_on_what_is_left() {
    let mut core = fake_core();
    let (mut h, _) = on_its_view(&mut core);
    let entry = core.library().item(loft_item()).expect("the collection");
    let left = |n: usize| {
        let mut e = entry.clone();
        if let Some(c) = e.details.as_mut().and_then(|d| d.collection.as_mut()) {
            c.members.truncate(n);
        }
        e
    };
    // the focused film, the second, removed while the focus is on its hero
    press(&mut h, &[Key::Up]);
    h.item_answered(&left(1), NOW);
    assert_eq!(h.focus, Focus::Hero(HeroButton::Play));
    assert_eq!(hero_name(&h).as_deref(), Some("Loft"));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, on(0));
    // films that can't be had: the line, and Back still leaves
    let mut h = fake_home(&mut core);
    h.open_details(&left(0), NOW);
    assert!(h.item_unanswered(loft_item()));
    assert_eq!(h.collection.as_ref().map(|v| v.told), Some(Told::Failed));
    press(&mut h, &[Key::Up, Key::Select]);
    assert_eq!(h.focus, on(0));
    press(&mut h, &[Key::Back]);
    assert!(h.collection.is_none());
}

#[test]
fn a_collection_from_the_full_list_or_a_hero_s_details_returns_there() {
    let mut core = fake_core();
    let mut h = fake_home(&mut core);
    let entry = core.library().item(loft_item()).expect("the collection");
    // a hero's Details, or a search's result: its films came with it, no wait
    let from = Focus::Hero(HeroButton::Details);
    h.focus = from;
    let out = h.open_details(&entry, NOW);
    assert!(out.contains(&Action::AskItem(loft_item())));
    assert_eq!(h.collection.as_ref().map(|v| v.films().len()), Some(2));
    assert_eq!((h.focus, h.bar_tab()), (on(1), Tab::Movies));
    press(&mut h, &[Key::Back]);
    assert_eq!((h.focus, h.collection.is_none()), (from, true));
    // the full list: kept under it, still answered and asked for
    press(&mut h, &[Key::Up, Key::Select]);
    let (kind, sort) = h.all_open().expect("the full list");
    let list = |items| {
        Ok(lib::List {
            items,
            truncated: false,
        })
    };
    h.all_answered(kind, sort, list(vec![entry.clone()]));
    press(&mut h, &[Key::Select]);
    assert!(h.all.is_none() && h.collection.is_some());
    assert_eq!(h.all_open(), Some((kind, sort)));
    press(&mut h, &[Key::Right, Key::Back]);
    assert!(h.collection.is_none());
    assert!(h.all.as_ref().is_some_and(|a| a.items.len() == 1));
}

#[test]
fn a_film_of_a_collection_opened_elsewhere_asks_its_name_and_names_it() {
    let mut core = fake_core();
    let mut h = fake_home(&mut core);
    let returns = film(&core, "Loft Returns");
    let out = h.open_film(&returns, NOW);
    assert!(out.contains(&Action::AskItem(loft_item())));
    assert_eq!(h.detail.as_ref().and_then(|d| d.collection.clone()), None);
    let entry = core.library().item(loft_item()).expect("the collection");
    assert!(h.item_answered(&entry, NOW).0);
    assert_eq!(
        h.detail.as_ref().and_then(|d| d.collection.as_deref()),
        Some("The Loft Trilogy")
    );
    // a film of no collection asks nothing more
    let dawn = film(&core, "Harbour Dawn");
    h.detail = None;
    let out = h.open_film(&dawn, NOW);
    assert!(!out.iter().any(|a| matches!(a, Action::AskItem(_))));
}

#[test]
fn another_version_played_keeps_the_hero_and_the_screen_on_the_film() {
    let mut h = with_film(fresh_two());
    h.content[0].hero = Some(ItemId(40));
    // the Extended played since: the core gives the film by it now
    let mut now = two_versions();
    if let Some(d) = now.details.as_mut() {
        d.versions[0].state = lib::UserState::default();
    }
    stock(&mut h, Kind::Films, Vec::new(), vec![now.clone()], None);
    assert_eq!(h.content[0].hero, Some(ItemId(41)), "the same film");
    // a film's screen on the plain one keeps it, its versions' states followed
    let mut h = with_film(fresh_two());
    press(&mut h, &[Key::Down, Key::Select]);
    assert!(h.item_changed(&now));
    let d = h.detail.as_ref().expect("its screen");
    assert_eq!(d.item.id, ItemId(40));
    assert_eq!(d.item.versions(), now.versions());
}
