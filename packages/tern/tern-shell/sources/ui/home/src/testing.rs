// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! For the tests: made-up library items, and a shelf's rows answered as the core would.

use std::time::Duration;

use tern_api::fake::FakeCore;
use tern_api::input::Key;
use tern_api::library::{
    ArrSeason, Artwork, Awaited, Date, Details, Explore, ExploreItem, ExploreList, Item, ItemId,
    Kind, LibraryError, LibraryEvent, LibraryRequest, MatchState, NotYet, PictureId, QueryId,
    RatingSource, Ratings, Row, Score, Season, ShowEpisodes, ShowId, Title, UserState, Version,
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

/// Episode `n` of season 1 of the made-up show `show` ("Show 7"), its id `id`, matched: its
/// own title and overview, its show's.
pub fn episode(id: u64, show: u64, n: u16) -> Item {
    let mut i = films(id, 1).remove(0);
    i.title = Title::Episode {
        show: format!("Show {show}"),
        season: Some(1),
        episodes: vec![n],
        hint: None,
        aired: None,
    };
    i.year = None;
    i.show = Some(ShowId(show));
    i.matched = MatchState::Matched;
    i.details = Some(Box::new(Details {
        title: format!("Part {n}"),
        overview: Some(format!("What happens in part {n}.")),
        runtime: Some(Duration::from_secs(48 * 60)),
        ..Details::default()
    }));
    i.show_details = Some(Box::new(show_details(show)));
    i
}

/// What TMDB says of the made-up show `show`.
fn show_details(show: u64) -> Details {
    Details {
        title: format!("Show {show}"),
        year: Some(2024),
        overview: Some("What the series is about.".to_string()),
        genres: vec!["Drama".to_string()],
        creators: vec!["Ada Quill".to_string()],
        tmdb_id: Some(9_000 + show),
        ..Details::default()
    }
}

/// The made-up show `show`'s own item, its id `id`, and its answer: one season of `n`
/// episodes, ids from `id + 1`, the first `seen` of them watched.
pub fn show_with(id: u64, show: u64, n: u16, seen: u16) -> (Item, Vec<Season>) {
    let mut own = episode(id, show, 1);
    own.title = Title::Show {
        name: format!("Show {show}"),
        episodes: u32::from(n),
        seasons: 1,
    };
    own.details = own.show_details.take();
    let episodes = (1..=n)
        .map(|e| {
            let mut i = episode(id + u64::from(e), show, e);
            i.state.watched = e <= seen;
            i
        })
        .collect();
    let season = Season {
        number: Some(1),
        name: None,
        poster: None,
        episodes,
    };
    (own, vec![season])
}

/// Episode 2 of the made-up show `show`, watched, as the core's Continue gives it while the
/// show waits for its episode 3, "Part 3", on `date` (at `at`, if Sonarr said).
pub fn waiting(id: u64, show: u64, date: Date, at: Option<u64>) -> Item {
    let mut i = episode(id, show, 2);
    i.state.watched = true;
    if let Some(d) = i.show_details.as_mut() {
        d.awaited = Some(Box::new(Awaited {
            season: 1,
            episode: 3,
            name: Some("Part 3".to_string()),
            date,
            at,
        }));
    }
    i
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

/// A made-up title of Explore's of `kind`, with everything its hero shows but a logo
/// (Explore's titles have none); `library`: the library item it is.
pub fn explored(kind: Kind, tmdb: u64, library: Option<u64>) -> ExploreItem {
    ExploreItem {
        kind,
        tmdb_id: tmdb,
        title: format!("Explored {tmdb}"),
        year: Some(2026),
        overview: Some("A made-up overview that runs over more than two lines. ".repeat(6)),
        poster: None,
        backdrop: Some(PictureId(70_000 + tmdb)),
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

/// The library's film `id` with the artwork a hero shows: a logo and a backdrop.
pub fn film_with_art(id: u64) -> Item {
    let mut film = films(id, 1).remove(0);
    film.artwork = Some(Box::new(Artwork {
        logo: Some(PictureId(80_000 + id)),
        backdrop: Some(PictureId(90_000 + id)),
        ..Artwork::default()
    }));
    film
}

/// Home on Explore's half of `kind`, the focus on the switch, its Popular and its Top rated
/// answered with these.
pub fn on_explore(kind: Kind, popular: Vec<ExploreItem>, top: Vec<ExploreItem>) -> Home {
    let now = Duration::ZERO;
    let mut h = home_with(4, 0);
    for k in [Key::Up, Key::Right, Key::Right, Key::Down] {
        h.key(k, false, now);
    }
    if kind == Kind::Shows {
        h.key(Key::Right, false, now);
    }
    let answer = |items| {
        Ok(Explore {
            items,
            by: Some(RatingSource::Imdb),
            refreshing: false,
        })
    };
    let window = h.explore.window();
    h.explore_answered(ExploreList::popular(kind), answer(popular));
    h.explore_answered(ExploreList::top_rated(kind, window), answer(top));
    h
}

/// A show's season on Sonarr: `files` of its `total` episodes there.
pub fn on_sonarr(number: u16, total: u32, files: u32) -> ArrSeason {
    ArrSeason {
        number,
        special: number == 0,
        episodes: if files > 0 { total } else { 0 },
        total,
        files,
        monitored: files > 0,
        downloading: 0,
        complete: files == total,
    }
}

/// The core's answer to a show's episodes: its own item and `seasons`.
pub fn show_answer(item: Item, seasons: Vec<Season>) -> Result<Box<ShowEpisodes>, LibraryError> {
    Ok(Box::new(ShowEpisodes { item, seasons }))
}
