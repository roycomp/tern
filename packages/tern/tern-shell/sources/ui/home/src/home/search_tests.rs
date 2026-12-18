// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Search tab in Home: reached from the quad-bar, typed into, its results opened (never
//! played by OK) and left by Back, against made-up results (no real titles).

use tern_api::library::{Ratings, SearchTitle, ShowId, Title, TmdbSearch};

use super::*;
use crate::search::At;
use crate::testing::{home_with, started};

const NOW: Duration = Duration::from_secs(50);

fn press(h: &mut Home, keys: &[Key]) -> Vec<Action> {
    keys.iter().flat_map(|k| h.key(*k, false, NOW)).collect()
}

/// The texts searched.
fn searched(actions: &[Action]) -> Vec<Option<String>> {
    actions
        .iter()
        .filter_map(|a| {
            if let Action::Search(q) = a {
                Some(q.as_ref().map(|q| q.as_str().to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// A film of the library's, stopped partway.
fn film_in_progress() -> lib::Item {
    started(crate::testing::films(30, 1), 40).remove(0)
}

/// A show of the library's.
fn show() -> lib::Item {
    let mut i = crate::testing::films(40, 1).remove(0);
    i.title = Title::Show {
        name: "A Made-up Show".to_string(),
        episodes: 8,
        seasons: 1,
    };
    i.show = Some(ShowId(40));
    i
}

fn remote(tmdb: u64) -> SearchEntry {
    SearchEntry::Remote(SearchTitle {
        kind: Kind::Films,
        tmdb_id: tmdb,
        title: "An Invented Title".to_string(),
        original_title: None,
        year: Some(2020),
        overview: None,
        poster: None,
        backdrop: None,
        ratings: Ratings::default(),
        tmdb_vote: None,
    })
}

/// Home on the Search tab with "h" typed (from the Movies tab), the focus on the keyboard.
fn typed() -> Home {
    let mut h = home_with(4, 0);
    press(&mut h, &[Key::Up, Key::Left]);
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Search), Tab::Search));
    // OK on the icon: the keyboard
    assert!(press(&mut h, &[Key::Select]).is_empty());
    assert_eq!((h.focus, h.search.at), (Focus::Search, At::Keys));
    let a = press(&mut h, &[Key::Down, Key::Right, Key::Select]);
    assert_eq!(searched(&a), [Some("h".to_string())]);
    h
}

/// The same with an answer: a film in progress, a show, a TMDB title; the focus on the
/// results' first.
fn answered() -> Home {
    let mut h = typed();
    assert!(h.search_answered(Ok(SearchResults {
        entries: vec![
            SearchEntry::Local(film_in_progress()),
            SearchEntry::Local(show()),
            remote(77),
        ],
        tmdb: TmdbSearch::Done,
    })));
    // from the keyboard's row's end, over to the results
    press(&mut h, &[Key::Right; 5]);
    assert_eq!(h.search.at, At::Result(0));
    h
}

#[test]
fn typing_searches_and_back_returns_to_the_tab_before_with_the_query_cleared() {
    let mut h = typed();
    // the remote's digits type too
    let d = Key::number(4).expect("a digit");
    let a = press(&mut h, &[d]);
    assert_eq!(searched(&a), [Some("h4".to_string())]);
    // a held digit's repeats type nothing
    assert!(h.key(d, true, NOW).is_empty());
    // Up from the keyboard's top row: the quad-bar, the query kept; Down: back on the keys
    press(&mut h, &[Key::Up, Key::Up]);
    assert_eq!(h.focus, Focus::Bar(Item::Search));
    assert_eq!(h.search.text(), "h4");
    press(&mut h, &[Key::Down]);
    assert_eq!(h.focus, Focus::Search);
    // Back: Movies, the tab shown before, the search dropped
    let a = press(&mut h, &[Key::Back]);
    assert_eq!(searched(&a), [None]);
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Movies), Tab::Movies));
    assert_eq!(h.search.text(), "");
    // reached from Explore's... the bar passes Movies on its way: back to Movies too; Back
    // on the bar on Search leaves it the same way
    press(&mut h, &[Key::Left]);
    assert_eq!(h.tab, Tab::Search);
    assert!(press(&mut h, &[Key::Back]).is_empty());
    assert_eq!((h.focus, h.tab), (Focus::Bar(Item::Movies), Tab::Movies));
}

#[test]
fn ok_on_a_result_opens_its_screen_never_plays_and_back_keeps_the_tab() {
    let mut h = answered();
    // the film in progress: its own screen, not playing
    let a = press(&mut h, &[Key::Select]);
    assert!(crate::home::tests::only_its_file(&a), "{a:?}");
    assert!(h.playing.is_none());
    assert_eq!(h.detail.as_ref().map(|d| d.item.id), Some(lib::ItemId(30)));
    // an info screen isn't leaving the tab: the query stays live, no search dropped
    let a = press(&mut h, &[Key::Back]);
    assert!(searched(&a).is_empty(), "{a:?}");
    assert!(h.detail.is_none());
    assert_eq!(
        (h.tab, h.focus, h.search.at),
        (Tab::Search, Focus::Search, At::Result(0))
    );
    assert_eq!((h.search.text().as_str(), h.search.entries.len()), ("h", 3));
    // the show: its seasons and episodes asked
    let a = press(&mut h, &[Key::Right, Key::Select]);
    assert_eq!(a, [Action::AskEpisodes(ShowId(40))]);
    assert!(h.show.is_some());
    let a = press(&mut h, &[Key::Back]);
    assert_eq!(a, [Action::CloseEpisodes]);
    assert_eq!(h.search.at, At::Result(1));
    // TMDB's, on its own row: the "Not in your library" screen, its details asked
    let a = press(&mut h, &[Key::Down, Key::Select]);
    assert_eq!(a, [Action::AskExploreDetails(Kind::Films, 77)]);
    assert_eq!(h.explore_detail.as_ref().map(|d| d.item.tmdb_id), Some(77));
    let a = press(&mut h, &[Key::Back]);
    assert!(searched(&a).is_empty(), "{a:?}");
    assert!(h.explore_detail.is_none());
    assert_eq!((h.tab, h.search.at), (Tab::Search, At::Result(2)));
}

#[test]
fn play_on_a_result_plays_the_library_s_and_says_tmdb_s_isn_t_there() {
    let mut h = answered();
    press(&mut h, &[Key::Down]);
    assert_eq!(h.search.at, At::Result(2));
    assert!(press(&mut h, &[Key::Play]).is_empty());
    assert!(h.playing.is_none());
    let said = h.toast.as_ref().map(|t| t.text.clone()).unwrap_or_default();
    assert!(said.contains("isn't in your library"), "{said}");
    press(&mut h, &[Key::Up]);
    let a = press(&mut h, &[Key::Play]);
    assert!(
        matches!(
            a.first(),
            Some(Action::Library(LibraryRequest::Play { item, .. })) if *item == lib::ItemId(30)
        ),
        "{a:?}"
    );
}

#[test]
fn a_result_changed_in_the_library_changes_in_place() {
    let mut h = answered();
    let mut f = film_in_progress();
    f.state.watched = true;
    assert!(h.item_changed(&f));
    let SearchEntry::Local(shown) = &h.search.entries[0] else {
        panic!("the film");
    };
    assert!(shown.state.watched);
    // a failed search says so in place of the results, the focus back on the keyboard
    assert!(h.search_answered(Err(LibraryError::NoLibrary)));
    assert_eq!(h.search.at, At::Keys);
    assert!(h.search.notice().is_some());
}

#[test]
fn clearing_the_text_or_switching_tab_drops_the_query() {
    // Delete back to nothing: the query dropped (an empty search sent)
    let mut h = typed();
    press(&mut h, &[Key::Down; 5]);
    assert_eq!(h.search.kb.row, 6);
    let a = press(&mut h, &[Key::Left, Key::Left, Key::Right, Key::Select]);
    assert_eq!(searched(&a), [None]);
    assert_eq!(h.search.text(), "");
    // another tab from the quad-bar: the search left, its query dropped
    let mut h = typed();
    press(&mut h, &[Key::Up, Key::Up]);
    assert_eq!(h.focus, Focus::Bar(Item::Search));
    let a = press(&mut h, &[Key::Right]);
    assert_eq!(searched(&a), [None]);
    assert_eq!((h.tab, h.search.text().as_str()), (Tab::Movies, ""));
    // with nothing typed, nothing to drop
    press(&mut h, &[Key::Left]);
    assert_eq!(h.tab, Tab::Search);
    assert!(searched(&press(&mut h, &[Key::Right])).is_empty());
}
