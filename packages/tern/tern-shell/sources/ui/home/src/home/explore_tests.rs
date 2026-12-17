// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Explore's page and its films' screens, against made-up lists.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{
    Details, Explore, ExploreError, ExploreItem, ExploreList, ItemId, LibraryRequest, RatingSource,
    Ratings, Score, Window,
};
use tern_api::playback::PlaybackRequest;

use super::*;
use crate::testing::home_with;

const NOW: Duration = Duration::from_secs(100);

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

/// A made-up Explore film; `library`: the library item it is.
fn film(tmdb: u64, library: Option<u64>) -> ExploreItem {
    ExploreItem {
        kind: tern_api::library::Kind::Films,
        tmdb_id: tmdb,
        title: format!("Explored {tmdb}"),
        year: Some(2026),
        overview: Some("A made-up film.".to_string()),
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

fn list(from: u64, n: u64) -> Result<Explore, ExploreError> {
    Ok(Explore {
        items: (from..from + n).map(|t| film(t, None)).collect(),
        by: Some(RatingSource::Imdb),
        refreshing: false,
    })
}

/// Home on its Explore tab (the focus on the bar), both lists answered with `n` films.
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

fn tile(row: usize, col: usize) -> Focus {
    Focus::Explore(ExploreAt::Tile { row, col })
}

#[test]
fn the_rows_keep_their_column_the_chooser_moves_the_window_and_back_goes_to_the_bar() {
    let mut h = on_explore(10);
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, tile(0, 0));
    press(&mut h, &[Key::Right, Key::Right]);
    assert_eq!(h.focus, tile(0, 2));
    // the hero follows the film the focus rests on
    h.tick(NOW);
    h.tick(NOW + HERO_FOLLOWS_AFTER);
    assert_eq!(h.explore.hero, Some(102));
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
    assert_eq!(h.explore.window, Window::AllTime);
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
    // the month's films not here yet: down from Popular is the chooser; up, Popular where
    // it was
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, tile(0, 2));
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Explore(ExploreAt::Window));
    press(&mut h, &[Key::Up]);
    assert_eq!(h.focus, tile(0, 2));
    // Back from a film: the bar
    press(&mut h, &[Key::Back]);
    assert_eq!(h.focus, Focus::Bar(Item::Explore));
}

#[test]
fn a_library_film_is_the_library_s_and_another_opens_its_own_screen() {
    let mut h = on_explore(0);
    let ours = h.explore.known.len();
    assert_eq!(ours, 0);
    // Popular: the library's film 2, then one the library hasn't
    let asked = h.explore_answered(
        ExploreList::Popular,
        Ok(Explore {
            items: vec![film(100, Some(2)), film(101, None)],
            by: None,
            refreshing: false,
        }),
    );
    assert_eq!(asked, vec![Action::AskItem(ItemId(2))]);
    let mine = crate::testing::films(1, 4).remove(1);
    let (_, a) = h.item_answered(&mine, NOW);
    assert!(a.is_empty());
    // OK: the film's own screen, as from Movies
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, tile(0, 0));
    press(&mut h, &[Key::Select]);
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(2)));
    press(&mut h, &[Key::Back]);
    assert!(h.detail.is_none());
    assert_eq!(h.focus, tile(0, 0));
    // the Play key plays it
    let a = press(&mut h, &[Key::Play]);
    assert!(matches!(
        a.as_slice(),
        [
            Action::Library(LibraryRequest::Play {
                item: ItemId(2),
                ..
            }),
            Action::Playback(PlaybackRequest::Play { .. }),
        ]
    ));
    // one not in the library: its own screen, its details asked; no Play
    let mut h = on_explore(3);
    press(&mut h, &[Key::Down, Key::Right]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskExploreDetails(101)]);
    assert_eq!(h.explore_detail.as_ref().map(|d| d.item.tmdb_id), Some(101));
    assert!(press(&mut h, &[Key::Play, Key::Left, Key::Down]).is_empty());
    assert!(h.explore_detail.is_some());
    // the fuller details come; another film's don't land on it
    let details = Box::new(Details {
        title: "Explored 101".to_string(),
        directors: vec!["A Director".to_string()],
        ..Details::default()
    });
    assert!(!h.explore_details_answered(999, Ok(details.clone())));
    assert!(h.explore_details_answered(101, Ok(details)));
    press(&mut h, &[Key::Back]);
    assert!(h.explore_detail.is_none());
    assert_eq!(h.focus, tile(0, 1));
    // the Play key on it says why nothing plays
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert!(
        h.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("isn't in your library"))
    );
}

#[test]
fn a_library_film_not_known_yet_opens_once_the_core_answers() {
    let mut h = on_explore(0);
    h.explore_answered(
        ExploreList::Popular,
        Ok(Explore {
            items: vec![film(100, Some(3))],
            by: None,
            refreshing: false,
        }),
    );
    press(&mut h, &[Key::Down]);
    let a = press(&mut h, &[Key::Select]);
    assert_eq!(a, vec![Action::AskItem(ItemId(3))]);
    assert!(h.detail.is_none());
    let mine = crate::testing::films(1, 4).remove(2);
    h.item_answered(&mine, NOW);
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(ItemId(3)));
}

#[test]
fn errors_say_why_and_a_changed_list_is_asked_again_when_shown() {
    let mut h = on_explore(0);
    h.explore_answered(ExploreList::Popular, Err(ExploreError::NoKey));
    assert_eq!(
        h.explore.shelf(crate::explore::POPULAR),
        &crate::explore::Shelf::Failed(ExploreError::NoKey)
    );
    // nothing to focus: Down reaches the chooser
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
}

#[test]
fn the_films_focus_is_kept_in_reach_when_a_list_shrinks() {
    let mut h = on_explore(10);
    press(&mut h, &[Key::Down, Key::Right, Key::Right, Key::Right]);
    assert_eq!(h.focus, tile(0, 3));
    h.explore_answered(ExploreList::Popular, list(300, 2));
    assert_eq!(h.focus, tile(0, 1));
    h.explore_answered(ExploreList::Popular, list(400, 0));
    assert!(!matches!(
        h.focus,
        Focus::Explore(ExploreAt::Tile { row: 0, .. })
    ));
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
