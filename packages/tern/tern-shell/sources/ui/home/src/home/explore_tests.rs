// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Explore's page, its two halves and its titles' screens, against made-up lists.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{
    Details, Explore, ExploreError, ExploreItem, ExploreList, ItemId, Kind, LibraryRequest,
    RatingSource, Ratings, Score, Title, Window,
};
use tern_api::playback::PlaybackRequest;

use super::*;
use crate::testing::home_with;

const NOW: Duration = Duration::from_secs(100);

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

/// A made-up Explore title of `kind`; `library`: the library item it is.
fn title(kind: Kind, tmdb: u64, library: Option<u64>) -> ExploreItem {
    ExploreItem {
        kind,
        tmdb_id: tmdb,
        title: format!("Explored {tmdb}"),
        year: Some(2026),
        overview: Some("A made-up title.".to_string()),
        poster: None,
        backdrop: None,
        ratings: Ratings {
            imdb: Some(Score {
                value: 74,
                votes: None,
            }),
            rt_critics: None,
            rt_audience: None,
        },
        rank: 1,
        in_library: library.map(ItemId),
    }
}

fn film(tmdb: u64, library: Option<u64>) -> ExploreItem {
    title(Kind::Films, tmdb, library)
}

fn show(tmdb: u64, library: Option<u64>) -> ExploreItem {
    title(Kind::Shows, tmdb, library)
}

fn answer(items: Vec<ExploreItem>) -> Result<Explore, ExploreError> {
    Ok(Explore {
        items,
        by: Some(RatingSource::Imdb),
        refreshing: false,
    })
}

fn list(from: u64, n: u64) -> Result<Explore, ExploreError> {
    answer((from..from + n).map(|t| film(t, None)).collect())
}

fn shows(from: u64, n: u64) -> Result<Explore, ExploreError> {
    answer((from..from + n).map(|t| show(t, None)).collect())
}

/// The library's show of id `id`: its episodes as one.
fn library_show(id: u64) -> lib::Item {
    let mut i = crate::testing::films(id, 1).remove(0);
    i.title = Title::Show {
        name: "A made-up show".to_string(),
        episodes: 12,
        seasons: 2,
    };
    i.show = Some(lib::ShowId(id));
    i
}

/// Home on its Explore tab (the focus on the bar), both film lists answered with `n` films.
fn on_explore(n: u64) -> Home {
    let mut h = home_with(4, 0);
    let asked = press(&mut h, &[Key::Up, Key::Right, Key::Right]);
    assert_eq!(h.tab, Tab::Explore);
    assert_eq!(
        asked,
        vec![
            Action::AskExplore(ExploreList::Popular),
            Action::AskExplore(ExploreList::TopRated(Window::Year)),
        ]
    );
    h.explore_answered(ExploreList::Popular, list(100, n));
    h.explore_answered(ExploreList::TopRated(Window::Year), list(200, n));
    h
}

/// The same, then the switch turned to TV (the focus on it), its lists answered with `items`
/// and `n` shows; the library items asked.
fn on_tv(n: u64, items: Vec<ExploreItem>) -> (Home, Vec<Action>) {
    let mut h = on_explore(n);
    // Down from the quad-bar: the switch
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, SWITCH);
    let asked = press(&mut h, &[Key::Right]);
    assert_eq!(
        asked,
        vec![
            Action::AskExplore(ExploreList::PopularShows),
            Action::AskExplore(ExploreList::TopRatedShows(Window::Year)),
        ]
    );
    let a = h.explore_answered(ExploreList::PopularShows, answer(items));
    h.explore_answered(ExploreList::TopRatedShows(Window::Year), shows(600, n));
    (h, a)
}

fn tile(row: usize, col: usize) -> Focus {
    Focus::Explore(ExploreAt::Tile { row, col })
}

const SWITCH: Focus = Focus::Explore(ExploreAt::Switch);
const PLAY: Focus = Focus::Hero(HeroButton::Play);
const DETAILS: Focus = Focus::Hero(HeroButton::Details);

fn played(a: &[Action]) -> Option<ItemId> {
    match a {
        [
            Action::Library(LibraryRequest::Play { item, .. }),
            Action::Playback(PlaybackRequest::Play { .. }),
        ] => Some(*item),
        _ => None,
    }
}

#[test]
fn the_rows_keep_their_column_the_chooser_moves_the_window_and_back_goes_to_the_bar() {
    let mut h = on_explore(10);
    // Down from the quad-bar reaches the switch under it, then the hero's Play, then the
    // first row
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, SWITCH);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, PLAY);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, tile(0, 0));
    press(&mut h, &[Key::Right, Key::Right]);
    assert_eq!(h.focus, tile(0, 2));
    // the hero follows the film the focus rests on, after the Movies tab's delay
    h.tick(NOW);
    assert_eq!(h.explore.shown_half().hero, Some(100));
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    assert_eq!(h.explore.shown_half().hero, Some(102));
    // down: the same column on Top rated
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, tile(1, 2));
    // up from Top rated: its chooser; Right asks the next window
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    let a = press(&mut h, &[Key::Right]);
    assert_eq!(
        a,
        vec![Action::AskExplore(ExploreList::TopRated(Window::AllTime))]
    );
    assert_eq!(h.explore.window(), Window::AllTime);
    // the last window: Right goes no further
    assert!(press(&mut h, &[Key::Right]).is_empty());
    let a = press(&mut h, &[Key::Left, Key::Left]);
    assert_eq!(
        a,
        vec![
            Action::AskExplore(ExploreList::TopRated(Window::Year)),
            Action::AskExplore(ExploreList::TopRated(Window::Month)),
        ]
    );
    // the window is the session's: back on the tab later, it is asked again
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Bar(Item::Explore));
    press(&mut h, &[Key::Left]);
    let a = press(&mut h, &[Key::Right]);
    assert!(a.contains(&Action::AskExplore(ExploreList::TopRated(Window::Month))));
    // Down from the quad-bar: the switch; from it, where the focus was (the chooser)
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, SWITCH);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    // the month's films not here yet: up, Popular where it was; down from it the chooser
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, tile(0, 2));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    // up from Popular: the hero; up from it the switch, then the bar
    press(&mut h, &[Key::Up, Key::Up]);
    assert_eq!(h.focus, PLAY);
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, SWITCH);
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, Focus::Bar(Item::Explore));
    // Back from a film: the bar
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    assert_eq!(h.focus, tile(0, 2));
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Bar(Item::Explore));
}

#[test]
fn the_switch_turns_the_half_and_each_half_keeps_its_focus_scroll_and_window() {
    let mut h = on_explore(10);
    assert_eq!(h.explore.kind(), Kind::Films);
    // Movies: Popular's ninth film, then the switch
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    press(&mut h, &[Key::Right; 8]);
    assert_eq!(h.focus, tile(0, 8));
    let movies_first = h.explore.shown_half().rows[0].first;
    assert!(movies_first > 0);
    press(&mut h, &[Key::Up, Key::Up]);
    assert_eq!(h.focus, SWITCH);
    // Left on Movies: nothing; Right: TV, its lists asked, the focus kept on the switch
    assert!(press(&mut h, &[Key::Left]).is_empty());
    let a = press(&mut h, &[Key::Right]);
    assert_eq!(
        a,
        vec![
            Action::AskExplore(ExploreList::PopularShows),
            Action::AskExplore(ExploreList::TopRatedShows(Window::Year)),
        ]
    );
    assert_eq!((h.explore.kind(), h.focus), (Kind::Shows, SWITCH));
    assert!(press(&mut h, &[Key::Right]).is_empty());
    // TV's shows; its hero its own, its rows at their start
    h.explore_answered(ExploreList::PopularShows, shows(500, 10));
    h.explore_answered(ExploreList::TopRatedShows(Window::Year), shows(600, 10));
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(500));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, PLAY);
    press(&mut h, &[Key::Down, Key::Right]);
    assert_eq!(h.focus, tile(0, 1));
    // TV's own window
    press(&mut h, &[Key::Down, Key::Up]);
    let a = press(&mut h, &[Key::Left]);
    assert_eq!(
        a,
        vec![Action::AskExplore(ExploreList::TopRatedShows(
            Window::Month
        ))]
    );
    // back to Movies: its window, its scroll, its column; its hero
    press(&mut h, &[Key::Up, Key::Up, Key::Up]);
    assert_eq!(h.focus, SWITCH);
    let a = press(&mut h, &[Key::Left]);
    assert_eq!(
        a,
        vec![
            Action::AskExplore(ExploreList::Popular),
            Action::AskExplore(ExploreList::TopRated(Window::Year)),
        ]
    );
    assert_eq!(h.explore.window(), Window::Year);
    assert_eq!(h.explore.shown_half().rows[0].first, movies_first);
    press(&mut h, &[Key::Down, Key::Down]);
    assert_eq!(h.focus, tile(0, 8));
    // the half is the session's: off the tab and back, still Movies; Down from the quad-bar
    // reaches the switch, from it where the focus was in the half
    press(&mut h, &[Key::Back, Key::Left, Key::Right]);
    assert_eq!(h.explore.kind(), Kind::Films);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, SWITCH);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, tile(0, 8));
    // and TV's where it was in TV
    press(&mut h, &[Key::Up, Key::Up, Key::Right, Key::Up]);
    assert_eq!(h.focus, Focus::Bar(Item::Explore));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, SWITCH);
    // its month's shows not here yet: Down from Popular is the chooser
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    assert_eq!(h.explore.window(), Window::Month);
}

#[test]
fn the_hero_s_buttons_play_and_open_what_the_library_has_and_say_what_it_hasn_t() {
    // the hero a film the library has (its item answered, in progress)
    let mut h = on_explore(0);
    let asked = h.explore_answered(
        ExploreList::Popular,
        answer(vec![film(100, Some(2)), film(101, None)]),
    );
    assert_eq!(asked, vec![Action::AskItem(ItemId(2))]);
    let mine = crate::testing::started(crate::testing::films(1, 4), 30).remove(1);
    h.item_answered(&mine, NOW);
    press(&mut h, &[Key::Down, Key::Down]);
    assert_eq!(h.focus, PLAY);
    assert_eq!(played(&press(&mut h, &[Key::Select])), Some(ItemId(2)));
    h.playing = None;
    // Details: the film's own screen (in progress or not)
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, DETAILS);
    assert!(crate::home::tests::only_its_file(&press(
        &mut h,
        &[Key::Select]
    )));
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(2)));
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, DETAILS);
    // the hero a film the library hasn't: Request first (`explore_hero_tests`), the Play key
    // saying so; Details its screen
    press(&mut h, &[Key::Down, Key::Right]);
    h.tick(NOW);
    let (_, a) = h.tick(NOW + HERO_FOLLOWS_AFTER);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(101));
    // the hero asks its fuller details (its logo) as it comes to it
    assert_eq!(a, vec![Action::AskExploreDetails(Kind::Films, 101)]);
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, PLAY);
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert!(h.playing.is_none());
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text == "Explored 101 isn't in your library")
    );
    // on their way for the hero: not asked again for its screen
    let a = press(&mut h, &[Key::Right, Key::Select]);
    assert_eq!(a, vec![]);
    assert_eq!(h.explore_detail.as_ref().map(|d| d.item.tmdb_id), Some(101));
    press(&mut h, &[Key::Back]);
    assert!(h.explore_detail.is_none());
    assert_eq!(h.focus, DETAILS);
    // Left on Play and Right on Details step through the heroes shown, as on Movies
    press(&mut h, &[Key::Right]);
    assert_eq!(h.focus, DETAILS);
    press(&mut h, &[Key::Left, Key::Left]);
    assert_eq!(h.focus, PLAY);
}

/// The ids of the Explore half `half`'s heroes shown, as remembered.
fn shown(h: &Home, half: usize) -> Vec<u64> {
    h.explore.halves[half].rot.history.clone()
}

#[test]
fn explore_s_hero_rotates_through_popular_at_the_hero_interval_and_follows_the_focus() {
    let mut h = on_explore(6);
    let every = h.hero_every();
    // the first Popular title first; the focus on the bar: it rotates
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(100));
    h.tick(NOW);
    let at = NOW + every;
    assert!(h.next_deadline(NOW).is_some_and(|d| d <= at));
    let (changed, _) = h.tick(at - Duration::from_millis(1));
    assert!(!changed);
    let (changed, _) = h.tick(at);
    assert!(changed);
    let second = h.explore.hero_item().map(|e| e.tmdb_id);
    assert!(second.is_some_and(|t| t != 100 && (100..106).contains(&t)));
    assert_eq!(shown(&h, 0).len(), 2);
    // each of Popular before any again, never one of Top rated
    let mut t = at;
    for _ in 0..4 {
        t += every;
        h.tick(t);
    }
    let mut seen = shown(&h, 0);
    seen.sort_unstable();
    assert_eq!(seen, (100..106).collect::<Vec<u64>>());
    // the TV half, not shown, held all along
    assert!(shown(&h, 1).is_empty());
    assert_eq!(h.explore.halves[1].rot.since, t);
    // to a title of Top rated: the hero follows it once the focus rests there, and holds
    for k in [Key::Down, Key::Down, Key::Down, Key::Down] {
        h.key(k, false, t);
    }
    assert_eq!(h.focus, tile(explore::TOP, 0));
    h.tick(t);
    h.tick(t + HERO_FOLLOWS_AFTER);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(200));
    let held = t + Duration::from_secs(60);
    let (changed, _) = h.tick(held);
    assert!(!changed);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(200));
    // off the rows (Top rated's window chooser): rotating again from Popular, an interval on
    h.key(Key::Up, false, held);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    h.tick(held + every - Duration::from_millis(1));
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(200));
    h.tick(held + every);
    let next = h.explore.hero_item().map(|e| e.tmdb_id);
    assert!(next.is_some_and(|t| (100..106).contains(&t)), "{next:?}");
    // on the hero's buttons it holds
    h.key(Key::Up, false, held + every);
    h.key(Key::Up, false, held + every);
    assert_eq!(h.focus, PLAY);
    h.tick(held + every * 10);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), next);
}

#[test]
fn left_on_explore_s_play_steps_back_through_the_heroes_shown() {
    let mut h = on_explore(8);
    let every = h.hero_every();
    let mut t = NOW;
    h.tick(t);
    for _ in 0..3 {
        t += every;
        h.tick(t);
    }
    let was = shown(&h, 0);
    assert_eq!(was.len(), 4);
    // Down from the bar: the switch, then the hero's Play
    press(&mut h, &[Key::Down, Key::Down]);
    assert_eq!(h.focus, PLAY);
    press(&mut h, &[Key::Left, Key::Left]);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(was[1]));
    assert_eq!(h.focus, PLAY);
    // Right to Details, then on through the same ones; past the last a new pick
    press(&mut h, &[Key::Right, Key::Right, Key::Right]);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(was[3]));
    assert_eq!(shown(&h, 0), was, "nothing new picked yet");
    press(&mut h, &[Key::Right]);
    assert_eq!(shown(&h, 0).len(), 5);
    // to the first and no further
    press(&mut h, &[Key::Left; 9]);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(was[0]));
}

#[test]
fn a_library_show_s_hero_plays_its_next_episode_and_details_opens_its_series() {
    let (mut h, asked) = on_tv(0, vec![show(900, Some(1001)), show(901, None)]);
    assert_eq!(asked, vec![Action::AskItem(ItemId(1001))]);
    h.item_answered(&library_show(1001), NOW);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, PLAY);
    // Play: the show's item, which the core plays from its next episode
    assert_eq!(played(&press(&mut h, &[Key::Select])), Some(ItemId(1001)));
    h.playing = None;
    // Details: the series' own screen, as on the TV tab
    let a = press(&mut h, &[Key::Right, Key::Select]);
    assert_eq!(a, vec![Action::AskEpisodes(lib::ShowId(1001))]);
    assert_eq!(h.show_open(), Some(lib::ShowId(1001)));
    assert!(h.detail.as_ref().is_some_and(|d| d.series.is_some()));
    let a = press(&mut h, &[Key::Back]);
    assert_eq!(a, vec![Action::CloseEpisodes]);
    assert_eq!((h.focus, h.tab), (DETAILS, Tab::Explore));
    // a show not in the library: its own screen, a show's details asked
    press(&mut h, &[Key::Down, Key::Right]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskExploreDetails(Kind::Shows, 901)]);
    // a film's details of the same number don't land on it
    let details = Box::new(Details {
        title: "Explored 901".to_string(),
        seasons: Some(3),
        last_year: Some(2023),
        year: Some(2019),
        ..Details::default()
    });
    assert!(!h.explore_details_answered(Kind::Films, 901, Ok(details.clone())));
    assert!(h.explore_details_answered(Kind::Shows, 901, Ok(details)));
    let facts = crate::library::words::explore_facts(
        Kind::Shows,
        Some(2019),
        h.explore_detail.as_ref().and_then(|d| d.details.as_deref()),
    );
    assert_eq!(facts, "3 seasons  \u{b7}  2019\u{2013}2023");
}

/// What `actions` ask of titles not in the library.
fn told(actions: &[Action]) -> Vec<u64> {
    actions
        .iter()
        .filter_map(|a| {
            if let Action::AskExploreDetails(_, tmdb) = a {
                Some(*tmdb)
            } else {
                None
            }
        })
        .collect()
}

fn details(logo: Option<u64>) -> Box<Details> {
    Box::new(Details {
        logo: logo.map(lib::PictureId),
        ..Details::default()
    })
}

#[test]
fn the_hero_asks_each_title_s_details_once_it_has_settled_and_the_next_one_s() {
    let mut h = on_explore(6);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(100));
    let (_, a) = h.tick(NOW);
    assert!(told(&a).is_empty(), "not settled yet");
    let settled = NOW + HERO_FOLLOWS_AFTER;
    assert!(h.next_deadline(NOW).is_some_and(|d| d <= settled));
    let (_, a) = h.tick(settled);
    let next = h.upcoming_explore_hero(0).expect("one comes next");
    assert_eq!(told(&a), vec![100, next]);
    // neither again while they are on their way, nor once they are here
    let later = settled + Duration::from_secs(1);
    assert!(told(&h.tick(later).1).is_empty());
    assert!(h.explore_details_answered(Kind::Films, 100, Ok(details(Some(13)))));
    // (the next one's is worth a frame: its logo is asked ahead)
    assert!(h.explore_details_answered(Kind::Films, next, Ok(details(None))));
    assert!(told(&h.tick(later).1).is_empty());
    // the hero changes to it: only the one after it is asked
    let at = NOW + h.hero_every();
    h.tick(at);
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(next));
    let (_, a) = h.tick(at + HERO_FOLLOWS_AFTER);
    let after = h.upcoming_explore_hero(0).expect("one comes next");
    assert_eq!(told(&a), vec![after]);
    // that one can't be had: nothing is said, and it isn't asked for ever
    let failed = Err(ExploreError::Unreachable);
    assert!(!h.explore_details_answered(Kind::Films, after, failed));
    assert_eq!(h.toast, None);
    assert!(told(&h.tick(at + HERO_FOLLOWS_AFTER * 2).1).is_empty());
    // its own screen asks it anew; one kept opens with what is kept
    h.explore.halves[0].hero = Some(after);
    h.focus = DETAILS;
    assert_eq!(told(&press(&mut h, &[Key::Select])), vec![after]);
    press(&mut h, &[Key::Back]);
    h.explore.halves[0].hero = Some(100);
    assert!(told(&press(&mut h, &[Key::Select])).is_empty());
    let logo = h.explore_detail.as_ref().and_then(|d| d.details.as_ref());
    assert_eq!(logo.and_then(|d| d.logo), Some(lib::PictureId(13)));
}

#[test]
fn a_held_key_over_the_posters_asks_none_of_the_titles_it_passes() {
    let mut h = on_explore(30);
    let mut asked = Vec::new();
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    assert_eq!(h.focus, tile(explore::POPULAR, 0));
    // Right held: a tile each 40 ms, a tick between
    let mut t = NOW;
    for _ in 0..20 {
        t += Duration::from_millis(40);
        h.key(Key::Right, true, t);
        asked.extend(told(&h.tick(t).1));
    }
    assert_eq!(h.focus, tile(explore::POPULAR, 20));
    // (the hero's, which shows all the while)
    assert_eq!(asked, vec![100]);
    // it stops: the hero follows, its details are asked, and only its
    for _ in 0..20 {
        t += Duration::from_millis(40);
        asked.extend(told(&h.tick(t).1));
    }
    assert_eq!(h.explore.hero_item().map(|e| e.tmdb_id), Some(120));
    assert_eq!(asked, vec![100, 120]);
}

#[test]
fn titles_in_the_library_are_not_asked_and_the_answers_kept_are_the_last_ones() {
    let mut h = on_explore(0);
    h.explore_answered(ExploreList::Popular, answer(vec![film(100, Some(2))]));
    h.tick(NOW);
    let (_, a) = h.tick(NOW + HERO_FOLLOWS_AFTER);
    assert!(told(&a).is_empty());
    for t in 0..70 {
        h.explore_details_answered(Kind::Films, t, Ok(details(Some(t))));
    }
    assert!(h.explore.told.of(Kind::Films, 5).is_none());
    assert!(h.explore.told.of(Kind::Films, 6).is_some());
    // a show's are its own
    assert!(h.explore.told.of(Kind::Shows, 69).is_none());
    // the artwork reset: what is kept may name pictures gone
    h.artwork_reset(1, NOW);
    assert!(h.explore.told.of(Kind::Films, 69).is_none());
}

#[test]
fn ok_and_play_on_posters_open_and_play_as_on_movies() {
    // a library film: OK opens its screen, in progress or not, as on Movies; Play plays it
    let mut h = on_explore(0);
    h.explore_answered(
        ExploreList::Popular,
        answer(vec![
            film(100, Some(2)),
            film(101, Some(3)),
            film(102, None),
        ]),
    );
    let mut films = crate::testing::films(1, 4);
    let watching = crate::testing::started(vec![films.remove(1)], 20).remove(0);
    h.item_answered(&watching, NOW);
    h.item_answered(&films[1], NOW);
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    assert_eq!(h.focus, tile(0, 0));
    assert!(crate::home::tests::only_its_file(&press(
        &mut h,
        &[Key::Select]
    )));
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(2)));
    press(&mut h, &[Key::Back]);
    assert_eq!(played(&press(&mut h, &[Key::Play])), Some(ItemId(2)));
    h.playing = None;
    press(&mut h, &[Key::Right]);
    assert!(crate::home::tests::only_its_file(&press(
        &mut h,
        &[Key::Select]
    )));
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(3)));
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, tile(0, 1));
    // the Play key plays it
    assert_eq!(played(&press(&mut h, &[Key::Play])), Some(ItemId(3)));
    h.playing = None;
    // not in the library: its own screen, its details asked; nothing plays; only Back
    press(&mut h, &[Key::Right]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskExploreDetails(Kind::Films, 102)]);
    assert!(press(&mut h, &[Key::Play, Key::Left, Key::Down]).is_empty());
    assert!(h.explore_detail.is_some());
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, tile(0, 2));
    // the Play key on it says why nothing plays
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("isn't in your library"))
    );
    // TV: OK on the library's show opens its series; Play plays it
    let (mut h, _) = on_tv(0, vec![show(900, Some(1001)), show(901, None)]);
    h.item_answered(&library_show(1001), NOW);
    press(&mut h, &[Key::Down, Key::Down]);
    assert_eq!(h.focus, tile(0, 0));
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskEpisodes(lib::ShowId(1001))]);
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, tile(0, 0));
    assert_eq!(played(&press(&mut h, &[Key::Play])), Some(ItemId(1001)));
}

#[test]
fn a_library_title_not_known_yet_opens_once_the_core_answers() {
    let mut h = on_explore(0);
    h.explore_answered(ExploreList::Popular, answer(vec![film(100, Some(3))]));
    press(&mut h, &[Key::Down, Key::Down, Key::Down]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskItem(ItemId(3))]);
    assert!(h.detail.is_none());
    let mine = crate::testing::films(1, 4).remove(2);
    h.item_answered(&mine, NOW);
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(3)));
    // a show's, by the hero's Details: its series once it comes; not if the focus moved on
    let (mut h, _) = on_tv(0, vec![show(900, Some(1001)), show(901, None)]);
    press(&mut h, &[Key::Down, Key::Right]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskItem(ItemId(1001))]);
    let (_, a) = h.item_answered(&library_show(1001), NOW);
    assert_eq!(a, vec![Action::AskEpisodes(lib::ShowId(1001))]);
    let (mut h, _) = on_tv(0, vec![show(900, Some(1001))]);
    press(&mut h, &[Key::Down, Key::Right, Key::Select, Key::Left]);
    let (_, a) = h.item_answered(&library_show(1001), NOW);
    assert!(a.is_empty());
    assert!(h.show.is_none());
}

#[test]
fn errors_say_why_per_half_and_a_changed_list_is_asked_again_when_shown() {
    let mut h = on_explore(0);
    h.explore_answered(ExploreList::Popular, Err(ExploreError::NoKey));
    assert_eq!(
        h.explore.shelf(crate::explore::POPULAR),
        &crate::explore::Shelf::Failed(ExploreError::NoKey)
    );
    // nothing to focus but the switch and the chooser
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, SWITCH);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    // the key set: the core says the lists changed; the ones shown are asked again
    assert_eq!(
        h.explore_changed(ExploreList::Popular, None),
        vec![Action::AskExplore(ExploreList::Popular)]
    );
    assert_eq!(
        h.explore_changed(ExploreList::TopRated(Window::Year), None),
        vec![Action::AskExplore(ExploreList::TopRated(Window::Year))]
    );
    assert!(
        h.explore_changed(ExploreList::TopRated(Window::Week), None)
            .is_empty()
    );
    // TV's lists change alike, shown or not: its shown ones asked, another window not
    assert_eq!(
        h.explore_changed(ExploreList::PopularShows, None),
        vec![Action::AskExplore(ExploreList::PopularShows)]
    );
    assert_eq!(
        h.explore_changed(ExploreList::TopRatedShows(Window::Year), None),
        vec![Action::AskExplore(ExploreList::TopRatedShows(Window::Year))]
    );
    assert!(
        h.explore_changed(ExploreList::TopRatedShows(Window::AllTime), None)
            .is_empty()
    );
    // still loading when it fails: it says so, and the films come later
    h.explore_answered(ExploreList::Popular, list(100, 5));
    assert_eq!(h.explore.items(crate::explore::POPULAR).len(), 5);
    // unreachable later: what was shown stays
    assert!(
        h.explore_changed(ExploreList::Popular, Some(ExploreError::Unreachable))
            .is_empty()
    );
    assert_eq!(h.explore.items(crate::explore::POPULAR).len(), 5);
    // a refusal for the window shown, nothing kept: said
    h.explore_answered(
        ExploreList::TopRated(Window::Year),
        Err(ExploreError::KeyRefused),
    );
    assert_eq!(
        h.explore.shelf(crate::explore::TOP),
        &crate::explore::Shelf::Failed(ExploreError::KeyRefused)
    );
    // TV's failure is TV's: the films stay, TV says why
    h.explore_answered(ExploreList::PopularShows, Err(ExploreError::Unreachable));
    h.explore_changed(
        ExploreList::TopRatedShows(Window::Year),
        Some(ExploreError::Unreachable),
    );
    assert_eq!(h.explore.items(crate::explore::POPULAR).len(), 5);
    assert_eq!(
        h.explore.shelf_of(1, crate::explore::POPULAR),
        &crate::explore::Shelf::Failed(ExploreError::Unreachable)
    );
    press(&mut h, &[Key::Up, Key::Up, Key::Up]);
    assert_eq!(h.focus, SWITCH);
    press(&mut h, &[Key::Right]);
    assert_eq!(h.explore.hero_item(), None);
    // nothing of TV's to show: Down passes the hero
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
}

#[test]
fn the_focus_is_kept_in_reach_when_a_list_shrinks() {
    let mut h = on_explore(10);
    press(
        &mut h,
        &[
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Right,
            Key::Right,
            Key::Right,
        ],
    );
    assert_eq!(h.focus, tile(0, 3));
    h.explore_answered(ExploreList::Popular, list(300, 2));
    assert_eq!(h.focus, tile(0, 1));
    // Popular empty, Top rated's films still there: the hero shows one of them
    h.explore_answered(ExploreList::Popular, list(400, 0));
    assert_eq!(h.focus, PLAY);
    // nothing at all: the switch
    h.explore_answered(ExploreList::TopRated(Window::Year), list(400, 0));
    assert_eq!(h.focus, SWITCH);
}

#[test]
fn ratings_changed_asks_again_the_library_items_of_its_kind() {
    let (mut h, _) = on_tv(0, vec![show(900, Some(1001))]);
    h.explore_answered(ExploreList::Popular, answer(vec![film(100, Some(2))]));
    h.item_answered(&library_show(1001), NOW);
    h.item_answered(&crate::testing::films(1, 4).remove(1), NOW);
    assert_eq!(h.rated_items(Kind::Shows), vec![ItemId(1001)]);
    assert_eq!(h.rated_items(Kind::Films), vec![ItemId(2)]);
}

#[test]
fn the_rating_icons_follow_their_setting() {
    let mut core = tern_api::fake::FakeCore::new();
    let mut h = Home::with_settings(core.settings());
    assert!(!h.ratings_mono);
    core.send(tern_api::Request::Settings(
        tern_api::settings::SettingsRequest::Set {
            id: tern_api::settings::SettingsId(1),
            key: tern_api::settings::SettingKey::new(crate::ratings::ICONS_KEY),
            value: tern_api::settings::Value::Choice("mono".to_string()),
        },
    ));
    h.take_switches(&core.settings());
    assert!(h.ratings_mono);
}
