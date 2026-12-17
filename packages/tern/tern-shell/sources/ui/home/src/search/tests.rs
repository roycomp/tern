// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Search tab's decisions against made-up results (no real titles).

use std::time::Duration;

use tern_api::library::{ItemId, Kind, Ratings, Score, Title};

use super::*;
use crate::keyboard::Cap;

const NOW: Duration = Duration::from_secs(5);

fn local(id: u64, name: &str) -> SearchEntry {
    let mut i = crate::testing::films(id, 1).remove(0);
    i.title = Title::Film {
        title: name.to_string(),
        edition: None,
        part: None,
    };
    i.year = Some(2001);
    SearchEntry::Local(i)
}

fn remote(tmdb: u64, name: &str, vote: Option<u8>) -> SearchEntry {
    SearchEntry::Remote(SearchTitle {
        kind: Kind::Films,
        tmdb_id: tmdb,
        title: name.to_string(),
        original_title: None,
        year: Some(2019),
        overview: None,
        poster: None,
        backdrop: None,
        ratings: Ratings::default(),
        tmdb_vote: vote.map(|value| Score { value, votes: None }),
    })
}

fn results(entries: Vec<SearchEntry>, tmdb: TmdbSearch) -> Result<SearchResults, LibraryError> {
    Ok(SearchResults { entries, tmdb })
}

/// Five of the library's (two rows), three of TMDB's (a row of their own).
fn mixed() -> Vec<SearchEntry> {
    let mut e: Vec<SearchEntry> = (0..5).map(|i| local(10 + i, "Made-up Film")).collect();
    e.extend((0..3).map(|i| remote(500 + i, "Invented Title", Some(74))));
    e
}

fn press(v: &mut SearchView, keys: &[Press]) -> Vec<Step> {
    keys.iter().map(|p| v.press(*p, false, NOW)).collect()
}

fn asked(steps: &[Step]) -> Vec<Option<String>> {
    steps
        .iter()
        .filter_map(|s| match s {
            Step::Ask(q) => Some(q.as_ref().map(|q| q.as_str().to_string())),
            Step::Nothing | Step::Up | Step::Leave | Step::Open(_) | Step::Play(_) => None,
        })
        .collect()
}

#[test]
fn the_layout_has_the_letters_then_the_digits_and_no_done() {
    let caps: Vec<Cap> = keyboard::SEARCH
        .rows
        .iter()
        .flat_map(|r| r.iter().map(|(c, _)| *c))
        .collect();
    let chars: String = caps
        .iter()
        .filter_map(|c| match c {
            Cap::Char(ch) => Some(*ch),
            Cap::Space | Cap::Shift | Cap::Delete | Cap::Clear | Cap::Cancel | Cap::Done => None,
        })
        .collect();
    assert_eq!(chars, "abcdefghijklmnopqrstuvwxyz1234567890");
    for c in [Cap::Space, Cap::Delete, Cap::Clear] {
        assert!(caps.contains(&c), "{c:?}");
    }
    for c in [Cap::Done, Cap::Cancel, Cap::Shift] {
        assert!(!caps.contains(&c), "{c:?}");
    }
    // every row as wide as the others
    let widths: Vec<u8> = keyboard::SEARCH
        .rows
        .iter()
        .map(|r| r.iter().map(|(_, w)| *w).sum())
        .collect();
    assert!(widths.iter().all(|w| *w == 6), "{widths:?}");
    assert!(!SearchView::new().kb.mask);
}

#[test]
fn each_key_typed_asks_again_and_moving_asks_nothing() {
    let mut v = SearchView::new();
    // h (row 1), then a (row 0, first key)
    let steps = press(
        &mut v,
        &[
            Press::Down,
            Press::Right,
            Press::Ok,
            Press::Up,
            Press::Left,
            Press::Ok,
        ],
    );
    assert_eq!(asked(&steps), [Some("h".into()), Some("ha".into())]);
    assert_eq!(v.state, State::Waiting);
    // a digit from the remote, wherever the focus is
    assert_eq!(asked(&[v.char('7', NOW)]), [Some("ha7".into())]);
    // Space, Delete, Clear (the last row: Space, Delete, Clear)
    let down = [Press::Down; 6];
    press(&mut v, &down);
    assert_eq!((v.kb.row, v.kb.at), (6, 0));
    let steps = press(&mut v, &[Press::Ok, Press::Right, Press::Ok, Press::Ok]);
    assert_eq!(
        asked(&steps),
        [Some("ha7 ".into()), Some("ha7".into()), Some("ha".into())]
    );
    let steps = press(&mut v, &[Press::Right, Press::Ok]);
    assert_eq!(asked(&steps), [None]);
    assert_eq!(v.state, State::Idle);
    // Delete with nothing typed asks nothing
    let steps = press(&mut v, &[Press::Left, Press::Ok]);
    assert!(asked(&steps).is_empty());
    // the text is never in a step's or the view's Debug
    v.char('4', NOW);
    let shown = format!(
        "{:?} {:?}",
        v,
        Step::Ask(Some(SearchQuery::from("secret words")))
    );
    assert!(
        !shown.contains("secret") && !shown.contains("\"4\""),
        "{shown}"
    );
}

#[test]
fn right_from_a_row_s_end_reaches_the_results_and_left_comes_back() {
    let mut v = SearchView::new();
    // no results yet: Right at the row's end stays; Left at its start doesn't wrap round
    press(&mut v, &[Press::Left]);
    assert_eq!((v.at, v.kb.at), (At::Keys, 0));
    press(&mut v, &[Press::Right; 6]);
    assert_eq!((v.at, v.kb.at), (At::Keys, 5));
    v.char('1', NOW);
    assert!(v.answered(results(mixed(), TmdbSearch::Done)));
    press(&mut v, &[Press::Right]);
    assert_eq!(v.at, At::Result(0));
    // along the first row, down to the second's only one
    press(&mut v, &[Press::Right, Press::Down]);
    assert_eq!(v.at, At::Result(4));
    // Left from a row's first: the keyboard, where it was; Right again: the result left
    press(&mut v, &[Press::Left]);
    assert_eq!((v.at, v.kb.row, v.kb.at), (At::Keys, 0, 5));
    press(&mut v, &[Press::Right]);
    assert_eq!(v.at, At::Result(4));
    // Up from the first row: the bar; Back: leave
    assert_eq!(
        press(&mut v, &[Press::Up, Press::Up]),
        [Step::Nothing, Step::Up]
    );
    assert_eq!(press(&mut v, &[Press::Back]), [Step::Leave]);
    v.at = At::Keys;
    assert_eq!(press(&mut v, &[Press::Back]), [Step::Leave]);
    v.kb.row = 0;
    assert_eq!(press(&mut v, &[Press::Up]), [Step::Up]);
}

#[test]
fn the_library_s_results_come_first_and_tmdb_s_on_a_row_of_their_own() {
    let mut v = SearchView::new();
    v.char('1', NOW);
    v.answered(results(mixed(), TmdbSearch::Done));
    assert_eq!(v.split(), 5);
    assert_eq!(v.remote_row(), Some(2));
    assert_eq!(
        v.cells(),
        [
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 0),
            (2, 0),
            (2, 1),
            (2, 2)
        ]
    );
    // Down keeps the column as far as the row is long; Up comes back to the column
    v.at = At::Result(3);
    press(&mut v, &[Press::Down]);
    assert_eq!(v.at, At::Result(4));
    press(&mut v, &[Press::Down]);
    assert_eq!(v.at, At::Result(5));
    press(&mut v, &[Press::Right, Press::Right, Press::Right]);
    assert_eq!(v.at, At::Result(7));
    press(&mut v, &[Press::Up]);
    assert_eq!(v.at, At::Result(4));
    press(&mut v, &[Press::Down, Press::Down]);
    assert_eq!(v.at, At::Result(5));
    // OK opens, Play plays: the entry itself
    let e = v.entries[5].clone();
    assert_eq!(press(&mut v, &[Press::Ok]), [Step::Open(e.clone())]);
    assert_eq!(v.press(Press::Ok, true, NOW), Step::Play(e));
    // only TMDB's: no row of the library's, they start at the top
    let mut v = SearchView::new();
    v.char('1', NOW);
    v.answered(results(vec![remote(1, "Invented", None)], TmdbSearch::Done));
    assert_eq!(
        (v.split(), v.remote_row(), v.cells()),
        (0, Some(0), vec![(0, 0)])
    );
}

#[test]
fn answers_keep_the_results_until_the_next_and_the_focus_on_one_there() {
    let mut v = SearchView::new();
    v.char('1', NOW);
    v.answered(results(mixed(), TmdbSearch::Pending));
    v.at = At::Result(7);
    v.last = 7;
    // fewer: the focus on the last there
    assert!(v.answered(results(mixed()[..2].to_vec(), TmdbSearch::Done)));
    assert_eq!((v.at, v.last), (At::Result(1), 1));
    // the same again: nothing changed
    assert!(!v.answered(results(mixed()[..2].to_vec(), TmdbSearch::Done)));
    // typed on: the results shown stay until the answer
    v.char('2', NOW);
    assert_eq!((v.state, v.entries.len()), (State::Waiting, 2));
    assert_eq!(v.notice(), None);
    // none: the focus back on the keyboard
    v.answered(results(Vec::new(), TmdbSearch::Done));
    assert_eq!(v.at, At::Keys);
    assert_eq!(
        v.notice(),
        Some(("Nothing found".to_string(), String::new()))
    );
    // emptied: an answer still on its way changes nothing
    press(&mut v, &[Press::Down; 6]);
    press(&mut v, &[Press::Right, Press::Right, Press::Ok]);
    assert_eq!(v.state, State::Idle);
    assert!(!v.answered(results(mixed(), TmdbSearch::Done)));
    assert!(v.entries.is_empty());
}

#[test]
fn the_line_under_the_field_says_where_tmdb_stands() {
    let mut v = SearchView::new();
    assert_eq!(v.status(), None);
    let (title, body) = v.notice().expect("a hint with nothing typed");
    assert_eq!(title, "Search");
    assert!(body.contains("TMDB"), "{body}");
    v.char('1', NOW);
    let line = |v: &mut SearchView, t: TmdbSearch| {
        v.answered(results(mixed(), t));
        v.status()
    };
    assert_eq!(
        line(&mut v, TmdbSearch::Pending),
        Some(("Searching TMDB\u{2026}".to_string(), false))
    );
    assert_eq!(line(&mut v, TmdbSearch::Done), None);
    assert_eq!(
        line(&mut v, TmdbSearch::TooShort),
        Some(("Type 2 letters to search TMDB too".to_string(), true))
    );
    for (why, said) in [
        (TmdbUnavailable::NoKey, "Only your library: no TMDB key"),
        (TmdbUnavailable::KeyRefused, "TMDB refused the key"),
        (TmdbUnavailable::Unreachable, "TMDB not reachable"),
    ] {
        assert_eq!(
            line(&mut v, TmdbSearch::Unavailable(why)),
            Some((said.to_string(), false))
        );
    }
    // a failed search says why, in place of the results
    v.answered(Err(LibraryError::NoLibrary));
    let (title, body) = v.notice().expect("why");
    assert_eq!(title, "Search failed");
    assert!(body.starts_with(char::is_uppercase), "{body}");
    assert_eq!(v.status(), None);
}

#[test]
fn a_result_s_line_has_its_year_and_where_it_is() {
    assert_eq!(
        entry_detail(&local(1, "Made-up")),
        "2001  \u{b7}  In your library"
    );
    assert_eq!(
        entry_detail(&remote(1, "Invented", Some(74))),
        "2019  \u{b7}  TMDB 7.4"
    );
    assert_eq!(entry_detail(&remote(1, "Invented", None)), "2019");
    assert_eq!(entry_title(&remote(1, "Invented", None)), "Invented");
    let SearchEntry::Remote(t) = remote(9, "Invented", Some(80)) else {
        unreachable!()
    };
    let e = as_explore(&t);
    assert_eq!((e.kind, e.tmdb_id, e.in_library), (Kind::Films, 9, None));
    // a library item changed (watched) changes where it shows
    let mut v = SearchView::new();
    v.char('1', NOW);
    v.answered(results(vec![local(3, "Made-up")], TmdbSearch::Done));
    let SearchEntry::Local(mut item) = local(3, "Made-up") else {
        unreachable!()
    };
    item.state.watched = true;
    assert!(v.item_changed(&item));
    assert!(!v.item_changed(&item));
    let other = crate::testing::films(99, 1).remove(0);
    assert_ne!(other.id, ItemId(3));
    assert!(!v.item_changed(&other));
}
