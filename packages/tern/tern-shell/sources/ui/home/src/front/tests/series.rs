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

/// From the tile to the series' episodes: OK (its hero), Details, Episodes; the show's own
/// item there.
fn open_episodes(r: &mut Rig) {
    r.key(Key::Select);
    r.turn();
    for k in [Key::Right, Key::Select, Key::Right, Key::Select] {
        r.key(k);
    }
    assert!(r.front.home.show.is_some(), "its episodes");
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
    let page = |r: &Rig| r.front.home.detail.as_ref().and_then(|d| d.series.clone());
    let v = page(&r).expect("the series");
    assert_eq!((v.item.id, v.own()), (tile.id, None));
    r.turn();
    let v = page(&r).expect("the series");
    assert_eq!(v.own().map(|i| i.id), Some(show_item()));
    r.key(Key::Back);
    assert!(page(&r).is_none());
    open_episodes(&mut r);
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
    open_episodes(&mut r);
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
        let v = r.front.home.detail.as_ref().expect("the series");
        v.item.artwork.as_deref().and_then(|a| a.backdrop)
    };
    let was = backdrop(&r);
    assert!(was.is_some());
    r.rest();
    let own = r.front.home.detail.as_ref().and_then(|d| d.own());
    assert_eq!(own, Some(show_item()));
    assert_eq!(backdrop(&r), was);
}

/// Through the fake core, whose one show was added last by its third episode: Play on it as a
/// whole series, its first episode `watched` or not and the others never, from each of the
/// three places, plays the episode `next`.
fn plays_from_everywhere(watched: bool, next: usize) {
    for at in 0..3 {
        let (mut r, tile) = on_recently_added();
        let core = r.core.library().items();
        let of_show = core.iter().filter(|i| i.show == Some(SHOW));
        let episodes: Vec<_> = of_show.map(|i| i.id).collect();
        // (the second is in progress: marked, it is so no more)
        for (e, watched) in [(1, true), (1, false), (2, false), (0, watched)] {
            let item = episodes[e];
            let mark = LibraryRequest::SetWatched { item, watched };
            r.front.act(vec![crate::home::Action::Library(mark)]);
        }
        r.rest();
        // (marking told of its rows: out of Continue again)
        let none = Ok(Vec::new());
        let row = LibRow::Continue;
        r.front.home.rows_answered(Kind::Shows, row, none);
        assert_ne!(tile.id, episodes[next], "not what the tile is");
        let key = [Key::Select, Key::Play, Key::Select][at];
        match at {
            0 => {
                r.key(Key::Up);
                assert!(matches!(r.front.home.focus, Focus::Hero(_)));
            }
            1 => {}
            // pressed before the answer to its screen
            _ => r.key(Key::Select),
        }
        r.key(key);
        assert!(r.front.home.playing.is_none());
        // the show asked for, then its item played
        r.turn();
        r.turn();
        assert!(r.asked_to_play(show_item()), "{at}");
        assert!(!r.asked_to_play(tile.id), "{at}");
        let playing = r.front.home.playing.as_ref().expect("it plays");
        assert_eq!(playing.heading.item, Some(episodes[next]), "{at}");
    }
}

#[test]
fn a_series_never_watched_starts_at_its_first_episode() {
    plays_from_everywhere(false, 0);
}

#[test]
fn a_series_partly_watched_and_not_in_continue_plays_the_first_not_watched() {
    plays_from_everywhere(true, 1);
}
