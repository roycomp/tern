// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show's seasons asked of Sonarr, through the API's fake core (its fake Sonarr set up):
//! the list a new show's Request opens, Request more on a show partly there (Explore's title
//! screen and the TV's show screen), and the buttons after each answer.

use std::time::Duration;

use tern_api::CoreEvent;
use tern_api::fake::FakeCore;
use tern_api::input::Key;
use tern_api::library::fake::SEASONS_PARTLY;
use tern_api::library::{
    self as lib, ExploreItem, Kind, LibraryEvent, LibraryRequest, Ratings, SeasonPick, Sort,
};

use super::*;
use crate::testing::home_with;

const NOW: Duration = Duration::from_secs(50);

/// A show not in the library (Explore's), by its TMDB id.
fn explored(tmdb: u64) -> ExploreItem {
    ExploreItem {
        kind: Kind::Shows,
        tmdb_id: tmdb,
        title: format!("Explored {tmdb}"),
        year: Some(2024),
        overview: None,
        poster: None,
        backdrop: None,
        ratings: Ratings::default(),
        rank: 1,
        in_library: None,
    }
}

/// What Home asked, carried to the fake core and its answers back to Home; the library's
/// requests (not Sonarr's) as they were sent.
fn serve(core: &mut FakeCore, h: &mut Home, actions: Vec<Action>) -> Vec<LibraryRequest> {
    let mut sent = Vec::new();
    for a in actions {
        let id = lib::QueryId(7);
        let r = if let Action::ArrTitleState(kind, tmdb_id) = a {
            LibraryRequest::ArrTitleState { id, kind, tmdb_id }
        } else if let Action::RequestSeasons(tmdb_id, seasons) = a {
            LibraryRequest::RequestSeasons {
                id,
                tmdb_id,
                seasons,
            }
        } else if let Action::RequestTitle(kind, tmdb_id) = a {
            LibraryRequest::RequestTitle { id, kind, tmdb_id }
        } else if let Action::AskEpisodes(show) = a {
            LibraryRequest::Episodes { id, show }
        } else {
            continue;
        };
        sent.push(r.clone());
        core.send(tern_api::Request::Library(r));
        for e in core.take_ready() {
            if let CoreEvent::Library(LibraryEvent::ArrTitleState {
                kind,
                tmdb_id,
                state,
                seasons,
                ..
            }) = e
            {
                h.arr_title_state(kind, tmdb_id, state, seasons, NOW);
            } else if let CoreEvent::Library(LibraryEvent::TitleRequested {
                kind,
                tmdb_id,
                result,
                ..
            }) = e
            {
                h.title_requested(kind, tmdb_id, result);
            } else if let CoreEvent::Library(LibraryEvent::Episodes { show, episodes, .. }) = e {
                h.episodes_answered(show, episodes.map(|e| e.seasons));
            }
        }
    }
    sent
}

/// Keys, then a tick, each served.
fn keys(core: &mut FakeCore, h: &mut Home, ks: &[Key]) -> Vec<LibraryRequest> {
    let mut sent = Vec::new();
    for k in ks {
        let a = h.key(*k, false, NOW);
        sent.extend(serve(core, h, a));
        let (_, a) = h.tick(NOW);
        sent.extend(serve(core, h, a));
    }
    sent
}

fn rows(h: &Home) -> Vec<(String, String)> {
    h.requests.pick.as_ref().map_or_else(Vec::new, |p| {
        p.rows
            .iter()
            .map(|r| (r.label.clone(), r.state.clone()))
            .collect()
    })
}

fn row(label: &str, state: &str) -> (String, String) {
    (label.to_string(), state.to_string())
}

fn seasons_asked(sent: &[LibraryRequest]) -> Vec<(u64, SeasonPick)> {
    sent.iter()
        .filter_map(|r| {
            if let LibraryRequest::RequestSeasons {
                tmdb_id, seasons, ..
            } = r
            {
                Some((*tmdb_id, seasons.clone()))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_new_show_s_request_offers_all_seasons_or_one() {
    let mut core = FakeCore::new();
    core.library_mut().set_sonarr(true);
    let mut h = home_with(3, 3);
    h.explore_detail = Some(crate::explore::ExploreDetail::open(explored(920_001)));
    let (_, a) = h.tick(NOW);
    serve(&mut core, &mut h, a);
    assert!(!h.requests.more(Kind::Shows, 920_001), "not on Sonarr");
    // OK on Request: the seasons, TMDB's, not a request yet
    assert!(keys(&mut core, &mut h, &[Key::Select]).is_empty());
    assert_eq!(
        rows(&h),
        [
            row(crate::seasons::ALL, "And those to come"),
            row("Season 1", "8 episodes"),
            row("Specials", "2 episodes"),
        ]
    );
    // Back closes the list, not the screen
    keys(&mut core, &mut h, &[Key::Back]);
    assert!(h.requests.pick.is_none() && h.explore_detail.is_some());
    // the first season only
    let sent = keys(&mut core, &mut h, &[Key::Select, Key::Down, Key::Select]);
    assert_eq!(seasons_asked(&sent), [(920_001, SeasonPick::Only(vec![1]))]);
    // answered, the state asked again: Sonarr has it, wanted; Request more for the rest
    assert!(sent.iter().any(|r| matches!(
        r,
        LibraryRequest::ArrTitleState {
            tmdb_id: 920_001,
            ..
        }
    )));
    assert_eq!(h.requests.button(Kind::Shows, 920_001).label, "Requested");
    assert!(h.requests.more(Kind::Shows, 920_001));
    keys(&mut core, &mut h, &[Key::Select]);
    assert_eq!(
        rows(&h),
        [
            row(crate::seasons::ALL, "And those to come"),
            row("Season 1", "0 of 8"),
            row("Specials", "Not requested"),
        ]
    );
}

#[test]
fn request_more_on_explore_lists_the_seasons_not_there_and_follows_the_answer() {
    let mut core = FakeCore::new();
    core.library_mut().set_sonarr(true);
    let mut h = home_with(3, 3);
    h.explore_detail = Some(crate::explore::ExploreDetail::open(explored(
        SEASONS_PARTLY,
    )));
    let (_, a) = h.tick(NOW);
    serve(&mut core, &mut h, a);
    assert!(h.requests.more(Kind::Shows, SEASONS_PARTLY));
    assert!(!h.requests.button(Kind::Shows, SEASONS_PARTLY).active);
    keys(&mut core, &mut h, &[Key::Select]);
    assert_eq!(
        rows(&h),
        [
            row(crate::seasons::ALL, "And those to come"),
            row("Season 2", "Downloading \u{b7} 4 of 8"),
            row("Season 3", "Not requested"),
            row("Season 4", "Not requested"),
            row("Specials", "Not requested"),
        ]
    );
    let sent = keys(&mut core, &mut h, &[Key::Down, Key::Down, Key::Select]);
    assert_eq!(
        seasons_asked(&sent),
        [(SEASONS_PARTLY, SeasonPick::Only(vec![3]))]
    );
    // Sonarr's new state: season 3 monitored, none of it there yet
    keys(&mut core, &mut h, &[Key::Select]);
    assert!(rows(&h).contains(&row("Season 3", "0 of 10")));
    // Back: the list, then the screen
    keys(&mut core, &mut h, &[Key::Back]);
    assert!(h.explore_detail.is_some());
    keys(&mut core, &mut h, &[Key::Back]);
    assert!(h.explore_detail.is_none() && h.requests.pick.is_none());
}

#[test]
fn a_library_show_with_seasons_not_there_has_request_more_at_its_bar_s_right() {
    let mut core = FakeCore::new();
    core.library_mut().set_sonarr(true);
    let mut h = home_with(3, 3);
    // the show opened from the TV's full list
    keys(&mut core, &mut h, &[Key::Up, Key::Right, Key::Select]);
    let show = core.library().show();
    h.all_answered(
        Kind::Shows,
        Sort::Title,
        Ok(lib::List {
            items: vec![show],
            truncated: false,
        }),
    );
    keys(&mut core, &mut h, &[Key::Select]);
    assert!(h.show.is_some());
    assert!(
        h.show_more(),
        "Sonarr has season 2 and the specials not there"
    );
    // up to the bar, Right past its last season: Request more
    for _ in 0..20 {
        if h.show.as_ref().is_some_and(|v| v.chooser) {
            break;
        }
        keys(&mut core, &mut h, &[Key::Up]);
    }
    assert!(h.show.as_ref().is_some_and(|v| v.chooser));
    let n = h.show.as_ref().map_or(0, |v| v.seasons.len());
    keys(&mut core, &mut h, &vec![Key::Right; n]);
    assert!(h.show.as_ref().is_some_and(|v| v.more && !v.chooser));
    keys(&mut core, &mut h, &[Key::Select]);
    assert_eq!(
        rows(&h),
        [
            row(crate::seasons::ALL, "And those to come"),
            row("Season 2", "Not requested"),
            row("Specials", "Not requested"),
        ]
    );
    // the list over the show takes the keys: Back closes it, the show stays
    keys(&mut core, &mut h, &[Key::Back]);
    assert!(h.show.is_some() && h.requests.pick.is_none());
    let sent = keys(&mut core, &mut h, &[Key::Select, Key::Select]);
    assert_eq!(seasons_asked(&sent), [(900_001, SeasonPick::All)]);
    // every season monitored now: Request more stays for what isn't there yet
    keys(&mut core, &mut h, &[Key::Select]);
    assert!(rows(&h).contains(&row("Season 2", "0 of 6")));
    // Left from Request more: the bar; Back closes the show, nothing more asked
    keys(&mut core, &mut h, &[Key::Back, Key::Left]);
    assert!(h.show.as_ref().is_some_and(|v| v.chooser && !v.more));
    keys(&mut core, &mut h, &[Key::Back]);
    assert!(h.show.is_none());
    let (_, a) = h.tick(NOW + Duration::from_secs(60));
    assert!(
        !a.iter().any(|a| matches!(a, Action::ArrTitleState(..))),
        "{a:?}"
    );
}
