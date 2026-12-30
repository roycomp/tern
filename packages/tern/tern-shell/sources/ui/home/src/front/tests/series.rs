// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A series opened from TV's Recently added, whose tile is its newest episode's item: its
//! options are the whole series', through the front and the API's fake core.

use tern_api::library::fake::{SHOW, show_item};
use tern_api::library::{Item, ItemKind, Row as LibRow};

use super::*;
use crate::home::Focus;
use crate::options::Choice;

/// TV with the focus on a series of Recently added, its item.
fn on_recently_added() -> (Rig, Item) {
    let mut r = Rig::new();
    r.rest();
    r.key(Key::Up);
    r.key(Key::Right);
    r.rest();
    // the fake's one show is in progress, so in Continue alone: as if it weren't
    let none = Ok(Vec::new());
    r.front
        .home
        .rows_answered(Kind::Shows, LibRow::Continue, none);
    let row = |r: &Rig| {
        let rows = &r.front.home.shown().expect("the shelf").rows;
        let row = rows.iter().position(|w| w.which == LibRow::RecentlyAdded);
        row.map(|at| (at, rows[at].lead))
    };
    let (at, lead) = row(&r).expect("Recently added");
    r.front.home.focus = Focus::Row { row: at, col: lead };
    let item = r.front.home.shown().expect("the shelf").rows[at].items[lead].clone();
    assert_eq!((item.kind(), item.show), (ItemKind::Episode, Some(SHOW)));
    (r, item)
}

/// What was asked of the library since the last call, but for lists and pictures.
fn asked(r: &mut Rig) -> Vec<LibraryRequest> {
    r.core
        .take_requests()
        .into_iter()
        .filter_map(|q| {
            if let Request::Library(l) = q {
                Some(l)
            } else {
                None
            }
        })
        .filter(|l| {
            matches!(
                l,
                LibraryRequest::SetWatched { .. }
                    | LibraryRequest::Remove { .. }
                    | LibraryRequest::Artwork { .. }
            )
        })
        .collect()
}

/// To the series' Options bubble from the list, and OK on it.
fn open_options(r: &mut Rig) {
    for _ in 0..20 {
        if r.front.home.show.as_ref().is_some_and(|v| v.bubble) {
            break;
        }
        let chooser = r.front.home.show.as_ref().is_some_and(|v| v.chooser);
        r.key(if chooser { Key::Left } else { Key::Up });
    }
    r.key(Key::Select);
}

fn word(r: &Rig) -> &'static str {
    let m = r.front.home.show.as_ref().and_then(|v| v.menu.as_ref());
    m.expect("the series' options").word(Choice::Watched)
}

#[test]
fn a_series_opened_from_recently_added_is_marked_and_unmarked_whole() {
    let (mut r, tile) = on_recently_added();
    r.key(Key::Select);
    // before the answer: the tile's item, and nothing to be asked of the series
    let v = r.front.home.show.as_ref().expect("the series");
    assert_eq!((v.item.id, v.own()), (tile.id, None));
    r.turn();
    let v = r.front.home.show.as_ref().expect("the series");
    assert_eq!(v.own().map(|i| i.id), Some(show_item()));
    asked(&mut r);
    let marks = |r: &Rig| -> Vec<bool> {
        let v = r.front.home.show.as_ref().expect("the series");
        let eps = v.seasons.iter().flat_map(|s| s.episodes.iter());
        eps.map(|e| e.state.watched).collect()
    };
    assert_eq!(marks(&r), [true, false, false]);
    for watched in [true, false] {
        open_options(&mut r);
        let says = ["Mark series as unwatched", "Mark series as watched"];
        assert_eq!(word(&r), says[usize::from(watched)]);
        r.key(Key::Select);
        r.rest();
        let item = show_item();
        assert_eq!(
            asked(&mut r),
            [LibraryRequest::SetWatched { item, watched }]
        );
        assert_eq!(marks(&r), [watched; 3], "every episode follows");
        let core = r.core.library().items();
        let mut of_show = core.iter().filter(|i| i.show == Some(SHOW));
        assert!(of_show.all(|i| i.state.watched == watched));
    }
}

#[test]
fn a_series_opened_from_recently_added_is_removed_whole() {
    let (mut r, _) = on_recently_added();
    r.key(Key::Select);
    r.turn();
    asked(&mut r);
    open_options(&mut r);
    for k in [Key::Down, Key::Down, Key::Select, Key::Select] {
        r.key(k);
    }
    r.rest();
    assert_eq!(
        asked(&mut r),
        [LibraryRequest::Remove { item: show_item() }]
    );
    assert!(r.front.home.show.is_none(), "its view closed");
    let left = r.core.library().items();
    assert!(left.iter().all(|i| i.show != Some(SHOW)), "none left");
}

/// The screen as it opens keeps its background when the show's own item comes.
#[test]
fn the_backdrop_does_not_change_as_the_show_s_own_item_comes() {
    let (mut r, _) = on_recently_added();
    r.rest();
    r.key(Key::Select);
    let backdrop = |r: &Rig| {
        let v = r.front.home.show.as_ref().expect("the series");
        v.item.artwork.as_deref().and_then(|a| a.backdrop)
    };
    let was = backdrop(&r);
    assert!(was.is_some());
    r.rest();
    assert!(
        r.front
            .home
            .show
            .as_ref()
            .is_some_and(|v| v.own().is_some())
    );
    assert_eq!(backdrop(&r), was);
}
