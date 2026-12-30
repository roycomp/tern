// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Explore's hero for a title not in the library, as decisions: its state asked once it has
//! settled on it, kept for the session, its buttons' keys, and how OK on a poster opens.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{Kind, RequestError, RequestOutcome, SeasonPick, TitleState};

use super::*;
use crate::testing::{explored, films, on_explore, on_sonarr, started};

const MS: Duration = Duration::from_millis(1);

/// Home and its clock, ticked every few milliseconds as the front's loop does.
struct Rig {
    h: Home,
    now: Duration,
}

impl Rig {
    fn new(h: Home) -> Rig {
        Rig {
            h,
            now: Duration::from_secs(100),
        }
    }

    /// `n` not in the library, both rows of the films' half.
    fn films(n: u64) -> Rig {
        let items = |from: u64| (from..from + n).map(|t| explored(Kind::Films, t, None));
        Rig::new(on_explore(
            Kind::Films,
            items(100).collect(),
            items(200).collect(),
        ))
    }

    fn key(&mut self, k: Key) -> Vec<Action> {
        self.h.key(k, false, self.now)
    }

    /// `ms` milliseconds passing: the titles whose state was asked.
    fn pass(&mut self, ms: u64) -> Vec<u64> {
        let mut asked = Vec::new();
        for _ in 0..ms / 10 {
            self.now += 10 * MS;
            for a in self.h.tick(self.now).1 {
                if let Action::ArrTitleState(_, t) = a {
                    asked.push(t);
                }
            }
        }
        asked
    }

    fn answer(&mut self, tmdb: u64, state: TitleState) -> bool {
        let kind = self.h.explore.kind();
        let seasons = match kind {
            Kind::Films => Vec::new(),
            Kind::Shows => vec![on_sonarr(1, 8, 8), on_sonarr(2, 8, 0)],
        };
        self.h
            .arr_title_state(kind, tmdb, Ok(state), seasons, self.now)
    }

    fn label(&self, tmdb: u64) -> (String, bool) {
        let b = self.h.requests.button(self.h.explore.kind(), tmdb);
        (b.label, b.active)
    }

    fn hero(&self) -> Option<u64> {
        self.h.explore.hero_item().map(|e| e.tmdb_id)
    }
}

fn tile(row: usize, col: usize) -> Focus {
    Focus::Explore(ExploreAt::Tile { row, col })
}

const REQUEST: Focus = Focus::Hero(HeroButton::Play);
const MORE: Focus = Focus::Hero(HeroButton::More);
const DETAILS: Focus = Focus::Hero(HeroButton::Details);

fn said(label: &str, active: bool) -> (String, bool) {
    (label.to_string(), active)
}

#[test]
fn a_title_s_state_is_asked_once_the_hero_has_settled_on_it_and_never_per_poster_passed() {
    let mut b = Rig::films(20);
    // the hero at a title: settled, asked once
    assert_eq!(b.pass(350), []);
    let first = b.hero().expect("a title");
    assert_eq!(b.pass(1000), [first]);
    b.answer(first, TitleState::NotThere);
    assert_eq!(b.pass(3000), [], "nothing more while nothing changes");
    // onto the posters and along them, a key every 300 ms: the hero follows each, none asked
    b.key(Key::Down);
    b.key(Key::Down);
    for _ in 0..8 {
        b.key(Key::Right);
        assert_eq!(b.pass(300), []);
    }
    assert_eq!(b.h.focus, tile(explore::POPULAR, 8));
    assert_eq!(b.hero(), Some(108));
    // at rest: that one, once
    assert_eq!(b.pass(5000), [108]);
    // its answer not there yet: the next title settled on waits for it, a while at most
    b.key(Key::Right);
    assert_eq!(b.pass(1500), [109], "the wait is over: {:?}", b.now);
    b.answer(109, TitleState::NotThere);
    b.key(Key::Right);
    assert_eq!(b.pass(700), [110]);
    b.key(Key::Right);
    assert_eq!(b.pass(1000), [], "one at a time");
    b.answer(110, TitleState::NotThere);
    assert_eq!(b.pass(100), [111]);
}

#[test]
fn nothing_is_asked_while_explore_doesn_t_show_and_a_download_is_followed_while_it_does() {
    let mut b = Rig::films(3);
    b.key(Key::Down);
    assert_eq!(b.h.focus, REQUEST, "the first button, taking no OK yet");
    assert_eq!(b.pass(1000), [100]);
    let half = TitleState::Downloading {
        percent: 45,
        eta: None,
        episodes: None,
    };
    assert!(b.answer(100, half.clone()));
    assert_eq!(b.label(100), said("Downloading 45%", false));
    assert_eq!(b.pass(11_000), [100], "every 5 s, one answer at a time");
    b.answer(100, half);
    // Settings over it, the player, another tab: nothing
    b.h.overlay = Some(Overlay::Settings);
    assert_eq!(b.pass(20_000), []);
    b.h.overlay = None;
    // back: what was last answered shows at once, and is asked anew
    assert_eq!(b.label(100), said("Downloading 45%", false));
    assert_eq!(b.pass(1000), [100]);
    b.h.tab = Tab::Movies;
    assert_eq!(b.pass(20_000), []);
}

#[test]
fn a_title_never_answered_takes_no_ok_until_its_answer_or_a_short_wait() {
    let mut b = Rig::films(3);
    b.key(Key::Down);
    // before anything: dimmed, and OK does nothing
    assert_eq!(b.label(100), said("Request", false));
    assert!(b.key(Key::Select).is_empty());
    assert!(!b.h.requests.requesting(Kind::Films, 100));
    // the answer: never an active Request on the way to "Requested"
    b.pass(500);
    assert_eq!(b.label(100), said("Request", false));
    assert!(b.answer(100, TitleState::Wanted));
    assert_eq!(b.label(100), said("Requested", false));
    // the next title's never comes: Request after the wait, a frame drawn for it
    b.key(Key::Right);
    b.key(Key::Right);
    let hero = b.hero().expect("a title");
    assert_ne!(hero, 100);
    assert_eq!(b.label(hero), said("Request", false));
    let mut drawn = 0;
    for _ in 0..300 {
        b.now += 10 * MS;
        drawn += usize::from(b.h.tick(b.now).0);
        let next = b.h.next_deadline(b.now);
        assert!(next.is_none_or(|at| at > b.now), "no busy loop");
    }
    assert_eq!(drawn, 1);
    assert_eq!(b.label(hero), said("Request", true));
    // and the first one's is kept for the session
    b.key(Key::Left);
    b.key(Key::Left);
    b.key(Key::Left);
    assert_eq!(b.hero(), Some(100));
    assert_eq!(b.label(100), said("Requested", false));
}

#[test]
fn opening_the_title_s_screen_and_going_back_keep_its_state() {
    let mut b = Rig::films(3);
    b.key(Key::Down);
    b.pass(1000);
    b.answer(100, TitleState::Wanted);
    b.key(Key::Right);
    assert_eq!(b.h.focus, DETAILS);
    b.key(Key::Select);
    let d = b.h.explore_detail.as_ref().expect("its screen");
    assert!(d.from_hero && d.open && d.on_details);
    assert_eq!(b.label(100), said("Requested", false));
    assert_eq!(b.pass(2000), [], "known already: not asked again");
    b.key(Key::Back);
    assert!(b.h.explore_detail.is_none());
    assert_eq!(b.h.focus, DETAILS);
    assert_eq!(b.label(100), said("Requested", false));
    assert_eq!(b.pass(2000), []);
    // from a poster the hero hasn't followed yet: its own, asked at once
    b.key(Key::Down);
    b.key(Key::Right);
    b.key(Key::Select);
    assert_eq!(
        b.h.explore_detail.as_ref().map(|d| d.item.tmdb_id),
        Some(101)
    );
    assert_eq!(b.pass(100), [101]);
}

#[test]
fn ok_on_the_hero_s_request_asks_for_the_film_and_the_hero_stays_until_the_answer() {
    let mut b = Rig::films(5);
    b.key(Key::Down);
    b.pass(500);
    b.answer(100, TitleState::NotThere);
    // the Play key keeps its message
    assert!(b.key(Key::Play).is_empty());
    assert!(b.h.toast.as_ref().is_some_and(|t| t.text.contains("isn't")));
    assert_eq!(b.key(Key::Select), [Action::RequestTitle(Kind::Films, 100)]);
    assert_eq!(b.label(100), said("Requesting\u{2026}", false));
    assert!(b.key(Key::Select).is_empty());
    // the focus on the bar: a hero would rotate now, not one whose request is on its way
    b.key(Key::Up);
    b.key(Key::Up);
    assert!(matches!(b.h.focus, Focus::Bar(_)));
    b.pass(60_000);
    assert_eq!(b.hero(), Some(100));
    assert!(
        b.h.title_requested(Kind::Films, 100, Ok(RequestOutcome::Added)),
        "it shows"
    );
    assert_eq!(b.label(100), said("Requested", false));
    b.pass(60_000);
    assert_ne!(b.hero(), Some(100), "and on it goes");
    // refused: why, and Request again
    b.key(Key::Down);
    b.key(Key::Down);
    let t = b.hero().expect("a title");
    b.pass(500);
    b.answer(t, TitleState::NotThere);
    b.key(Key::Select);
    let why = RequestError::Refused("Root folder is missing".into());
    assert!(b.h.title_requested(Kind::Films, t, Err(why)));
    assert_eq!(b.label(t), said("Request", true));
}

/// The shows' half, the hero a show of which Sonarr has the first season only, its state
/// answered; the focus on Request.
fn partly() -> Rig {
    let items = |from: u64| (from..from + 5).map(|t| explored(Kind::Shows, t, None));
    let mut b = Rig::new(on_explore(
        Kind::Shows,
        items(300).collect(),
        items(400).collect(),
    ));
    b.key(Key::Down);
    b.pass(500);
    b.answer(300, TitleState::Wanted);
    b
}

#[test]
fn left_and_right_go_over_every_button_the_hero_has() {
    // two: Request and Details
    let mut b = Rig::films(3);
    b.key(Key::Down);
    for (k, to) in [
        (Key::Right, DETAILS),
        (Key::Left, REQUEST),
        (Key::Right, DETAILS),
    ] {
        b.key(k);
        assert_eq!(b.h.focus, to);
    }
    // three, once Sonarr says a season is missing: Request more between them, none skipped
    let mut b = partly();
    assert_eq!(b.h.focus, REQUEST, "it says Requested, and has the focus");
    assert_eq!(b.label(300), said("Requested", false));
    for (k, to) in [
        (Key::Right, MORE),
        (Key::Right, DETAILS),
        (Key::Left, MORE),
        (Key::Left, REQUEST),
        (Key::Right, MORE),
    ] {
        b.key(k);
        assert_eq!(b.h.focus, to);
    }
    // it goes (every season asked for elsewhere): the focus on a button that is there
    b.h.arr_news(Kind::Shows, 300);
    assert_eq!(b.pass(100), [300]);
    let all = vec![on_sonarr(1, 8, 8), on_sonarr(2, 8, 8)];
    let state = TitleState::Downloaded { episodes: None };
    b.h.arr_title_state(Kind::Shows, 300, Ok(state), all, b.now);
    assert_eq!(b.h.focus, REQUEST);
}

#[test]
fn the_focus_stays_on_a_button_when_the_hero_s_title_comes_into_the_library_or_goes() {
    use tern_api::library::{Explore, ExploreList};
    let mut b = partly();
    b.key(Key::Right);
    assert_eq!(b.h.focus, MORE);
    // the list answered again: the hero's show is the library's now (Play and Details)
    let list = |own: Option<u64>| {
        let mut items: Vec<_> = (300..305).map(|t| explored(Kind::Shows, t, None)).collect();
        items[0] = explored(Kind::Shows, 300, own);
        Ok(Explore {
            items,
            by: None,
            refreshing: false,
        })
    };
    b.h.explore_answered(ExploreList::PopularShows, list(Some(77)));
    assert_eq!(b.h.focus, REQUEST, "Play, where Request was");
    assert_eq!(b.pass(2000), [], "the library's: nothing to ask");
    b.key(Key::Right);
    assert_eq!(b.h.focus, DETAILS);
    // and out of it again: Details is there too
    b.h.explore_answered(ExploreList::PopularShows, list(None));
    assert_eq!(b.h.focus, DETAILS);
}

#[test]
fn a_show_s_seasons_open_over_the_hero_and_back_closes_them() {
    let mut b = partly();
    b.key(Key::Right);
    assert!(b.key(Key::Select).is_empty());
    let labels = |b: &Rig| -> Vec<String> {
        let p = b.h.requests.pick.as_ref();
        p.map_or_else(Vec::new, |p| {
            p.rows.iter().map(|r| r.label.clone()).collect()
        })
    };
    assert_eq!(labels(&b), [crate::seasons::ALL, "Season 2"]);
    // the hero holds, and goes on being followed
    b.pass(60_000);
    assert_eq!(b.hero(), Some(300));
    assert!(b.h.requests.pick.is_some());
    // Back closes the list only
    b.key(Key::Back);
    assert!(b.h.requests.pick.is_none());
    assert_eq!(b.h.focus, MORE);
    // a season chosen: asked, Request more gone until the answer, the focus on Request
    b.key(Key::Select);
    b.key(Key::Down);
    assert_eq!(
        b.key(Key::Select),
        [Action::RequestSeasons(300, SeasonPick::Only(vec![2]))]
    );
    assert_eq!(b.h.focus, REQUEST);
    assert_eq!(b.label(300), said("Requesting\u{2026}", false));
    // a show Sonarr hasn't: Request itself opens them
    let mut b = partly();
    b.key(Key::Right);
    b.key(Key::Right);
    b.key(Key::Right);
    let t = b.hero().expect("the next");
    b.pass(500);
    b.answer(t, TitleState::NotThere);
    b.key(Key::Left);
    assert_eq!(b.h.focus, REQUEST);
    b.key(Key::Select);
    assert_eq!(
        labels(&b).first().map(String::as_str),
        Some(crate::seasons::ALL)
    );
}

#[test]
fn ok_on_a_poster_slides_its_hero_down_from_both_rows_and_halves_once_the_hero_shows_it() {
    for kind in [Kind::Films, Kind::Shows] {
        for row in [explore::POPULAR, explore::TOP] {
            let items = |from: u64| (from..from + 5).map(|t| explored(kind, t, None));
            let mut b = Rig::new(on_explore(kind, items(300).collect(), items(400).collect()));
            b.h.focus = tile(row, 2);
            // before the hero has followed the focus: the cross-fade
            b.pass(50);
            b.key(Key::Select);
            assert!(b.h.explore_detail.as_ref().is_some_and(|d| !d.slides));
            b.key(Key::Back);
            b.pass(400);
            b.key(Key::Select);
            let d = b.h.explore_detail.as_ref().expect("its screen");
            assert!(d.slides && !d.open && !d.from_hero, "{kind:?} {row}");
            b.key(Key::Back);
            assert_eq!(b.h.focus, tile(row, 2));
        }
    }
    // a film the library has: its own hero, the same, in progress too
    let own = vec![
        explored(Kind::Films, 100, Some(501)),
        explored(Kind::Films, 101, Some(502)),
    ];
    let mut b = Rig::new(on_explore(Kind::Films, own.clone(), own));
    let item = films(501, 1).remove(0);
    b.h.item_answered(&item, b.now);
    b.h.focus = tile(explore::POPULAR, 0);
    b.pass(400);
    b.key(Key::Select);
    assert!(b.h.detail.as_ref().is_some_and(|d| d.slides && !d.open));
    b.key(Key::Back);
    // one whose item comes after OK: as it opens
    b.key(Key::Right);
    b.pass(400);
    assert_eq!(
        b.key(Key::Select),
        [Action::AskItem(tern_api::library::ItemId(502))]
    );
    b.h.item_answered(&films(502, 1).remove(0), b.now);
    assert!(b.h.detail.as_ref().is_some_and(|d| d.slides));
    b.key(Key::Back);
    b.h.item_answered(&started(films(502, 1), 30).remove(0), b.now);
    b.key(Key::Select);
    assert!(b.h.playing.is_none());
    assert!(b.h.detail.as_ref().is_some_and(|d| d.slides && !d.open));
}
