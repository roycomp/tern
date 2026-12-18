// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! For the tests: made-up library items, and a shelf's rows answered as the core would.

use std::time::Duration;

use tern_api::fake::FakeCore;
use tern_api::library::{Item, ItemId, Kind, LibraryError, NotYet, Row, Title, UserState};

use crate::home::Home;

/// `n` made-up films, ids from `from`: "Film 000" and on, each with a year.
pub fn films(from: u64, n: usize) -> Vec<Item> {
    (0..n as u64)
        .map(|i| Item {
            id: ItemId(from + i),
            title: Title::Film {
                title: format!("Film {i:03}"),
                edition: None,
                part: None,
            },
            year: Some(1990 + (i % 30) as u16),
            state: UserState::default(),
            artwork: None,
            show: None,
            matched: tern_api::library::MatchState::NotAsked,
            details: None,
            show_details: None,
        })
        .collect()
}

/// The same films, each stopped `mins` minutes in, of two hours.
pub fn started(mut items: Vec<Item>, mins: u64) -> Vec<Item> {
    for i in &mut items {
        i.state.resume = Some(Duration::from_secs(mins * 60));
        i.state.duration = Some(Duration::from_secs(7200));
    }
    items
}

/// A shelf's three rows answered: Resume and Recently added with these (an empty one is
/// left out), the year's best "not yet" unless given.
pub fn stock(
    h: &mut Home,
    kind: Kind,
    resume: Vec<Item>,
    recent: Vec<Item>,
    top: Option<Vec<Item>>,
) {
    h.rows_answered(
        kind,
        crate::library::row_order(kind, crate::library::DEFAULT_TOP)[0],
        Ok(resume),
    );
    h.rows_answered(kind, Row::RecentlyAdded, Ok(recent));
    h.rows_answered(
        kind,
        Row::TopRated(crate::library::DEFAULT_TOP),
        top.ok_or(LibraryError::NotYet(NotYet::Ratings)),
    );
    // as after one Down from the bar at the start: the tests begin on the hero
    if h.focus == crate::home::Focus::Bar(crate::home::Item::Movies) && h.hero().is_some() {
        h.focus = crate::home::Focus::Hero(crate::home::HeroButton::Play);
    }
}

/// Home with the fake core's settings, `movies` films recently added and `tv` on the TV
/// shelf, nothing in progress.
pub fn home_with(movies: usize, tv: usize) -> Home {
    let mut h = Home::with_settings(FakeCore::new().settings());
    stock(&mut h, Kind::Films, Vec::new(), films(1, movies), None);
    stock(&mut h, Kind::Shows, Vec::new(), films(1000, tv), None);
    h
}
