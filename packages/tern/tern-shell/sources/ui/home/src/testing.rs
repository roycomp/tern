// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! For the tests: made-up library items, and a shelf's rows answered as the core would.

use std::time::Duration;

use tern_api::fake::FakeCore;
use tern_api::library::{
    Details, Item, ItemId, Kind, LibraryError, LibraryEvent, LibraryRequest, NotYet, QueryId, Row,
    Season, ShowEpisodes, Title, UserState, Version,
};
use tern_api::{CoreEvent, Request};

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

/// A film of two versions: the plain one, and an Extended one in progress standing for
/// it (as the fake core's "Lantern Bay").
pub fn two_versions() -> Item {
    let mut film = films(40, 1).remove(0);
    film.id = ItemId(41);
    let plain = Version {
        item: ItemId(40),
        label: "Film 000 (1990)".into(),
        edition: None,
        tags: Vec::new(),
        runtime: None,
        state: UserState::default(),
    };
    let extended = Version {
        item: ItemId(41),
        label: "Extended".into(),
        edition: Some("Extended".into()),
        tags: Vec::new(),
        runtime: Some(Duration::from_secs(131 * 60)),
        state: UserState {
            resume: Some(Duration::from_secs(30 * 60)),
            duration: Some(Duration::from_secs(131 * 60)),
            watched: false,
        },
    };
    film.state = extended.state;
    film.details = Some(Box::new(Details {
        versions: vec![plain, extended],
        ..Details::default()
    }));
    film
}

/// The fake core with its films of several versions and its collections added
/// (`FakeLibrary::add_versions_and_collections`).
pub fn fake_core() -> FakeCore {
    let mut core = FakeCore::new();
    core.library_mut().add_versions_and_collections();
    core
}

/// The fake core's answer to a row of films.
pub fn fake_row(core: &mut FakeCore, row: Row) -> Result<Vec<Item>, LibraryError> {
    core.send(Request::Library(LibraryRequest::Row {
        id: QueryId(9_000),
        row,
        kind: Kind::Films,
        limit: crate::library::ROW_LIMIT,
    }));
    core.take_ready()
        .into_iter()
        .find_map(|e| {
            if let CoreEvent::Library(LibraryEvent::Row { items, .. }) = e {
                Some(items)
            } else {
                None
            }
        })
        .unwrap_or(Err(LibraryError::Unreachable))
}

/// Home with the fake core's films in Movies' rows, as the core answers them (a film's
/// versions as one, a collection in its films' place), the focus on the hero.
pub fn fake_home(core: &mut FakeCore) -> Home {
    let mut h = Home::with_settings(core.settings());
    for row in crate::library::row_order(Kind::Films, crate::library::DEFAULT_TOP) {
        let items = fake_row(core, row);
        h.rows_answered(Kind::Films, row, items);
    }
    if h.hero().is_some() {
        h.focus = crate::home::Focus::Hero(crate::home::HeroButton::Play);
    }
    h
}

/// The core's answer to a show's episodes: its own item and `seasons`.
pub fn show_answer(item: Item, seasons: Vec<Season>) -> Result<Box<ShowEpisodes>, LibraryError> {
    Ok(Box::new(ShowEpisodes { item, seasons }))
}
