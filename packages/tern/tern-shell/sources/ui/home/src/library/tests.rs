// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use tern_api::CoreEvent;
use tern_api::fake::{FakeCore, FakeSessions};
use tern_api::library::fake::FakeLibrary;
use tern_api::library::{Date, ItemId, NotYet};

use super::*;

const NOW: Duration = Duration::from_secs(10);

/// The core's events given to the library: what it said of them.
fn feed(l: &mut Library, events: Vec<CoreEvent>) -> Vec<Update> {
    events
        .into_iter()
        .flat_map(|e| match e {
            CoreEvent::Library(e) => l.on_event(e, NOW),
            CoreEvent::Input(_)
            | CoreEvent::Browse(_)
            | CoreEvent::Tv(_)
            | CoreEvent::Settings(_)
            | CoreEvent::Power(_)
            | CoreEvent::Playback(_)
            // the media sources are Settings' (`crate::sources`)
            | CoreEvent::Sources(_)
            // the setup is the wizard's (`crate::wizard`)
            | CoreEvent::Setup(_) | CoreEvent::Backup(_)
            | CoreEvent::Subtitles(_) => Vec::new(),
        })
        .collect()
}

/// The library's requests carried to the fake core, its answers given back.
fn round(l: &mut Library, core: &mut FakeCore) -> Vec<Update> {
    for r in l.take_requests() {
        core.send(r);
    }
    feed(l, core.take_ready())
}

fn ids(u: &Update) -> Option<(Kind, Row, Result<Vec<ItemId>, LibraryError>)> {
    match u {
        Update::Row { kind, row, items } => Some((
            *kind,
            *row,
            items
                .as_ref()
                .map(|i| i.iter().map(|i| i.id).collect())
                .map_err(|e| *e),
        )),
        Update::All { .. }
        | Update::Episodes { .. }
        | Update::Item(_)
        | Update::Artwork { .. }
        | Update::ListChanged(_)
        | Update::EpisodesChanged(_)
        | Update::Scanning(_)
        | Update::Scanned(_)
        | Update::Matching(_)
        | Update::Details { .. }
        | Update::Explore { .. }
        | Update::ExploreChanged { .. }
        | Update::ExploreDetails { .. }
        | Update::RatingsChanged(_)
        | Update::Search(_)
        | Update::ArtworkReset { .. }
        | Update::StoreChecked(_)
        | Update::StoreRepairing
        | Update::StoreRepaired(_)
        | Update::Playing { .. }
        | Update::Marks { .. }
        | Update::TitleRequested { .. }
        | Update::ArrStatus(_)
        | Update::HookPreview { .. }
        | Update::HookDone { .. }
        | Update::ArrTitleState { .. }
        | Update::ArrChoices { .. }
        | Update::ArrNews { .. }
        | Update::FileInfo { .. }
        | Update::Arrived(_)
        | Update::Refused { .. } => None,
    }
}

#[test]
fn every_shelf_s_rows_are_asked_at_the_start_with_fifty_each() {
    let mut core = FakeCore::new();
    let mut l = Library::new();
    let asked = l.take_requests();
    assert_eq!(asked.len(), 6);
    assert!(
        asked
            .iter()
            .all(|r| matches!(r, Request::Library(LibraryRequest::Row { limit: 50, .. })))
    );
    for r in asked {
        core.send(r);
    }
    let got: Vec<_> = feed(&mut l, core.take_ready())
        .iter()
        .filter_map(ids)
        .collect();
    assert_eq!(got.len(), 6);
    assert!(got.contains(&(Kind::Films, Row::Resume, Ok(vec![ItemId(4), ItemId(1)]))));
    assert!(got.contains(&(Kind::Shows, Row::RecentlyAdded, Ok(vec![ItemId(7)]))));
    // rated, but nothing of the fake's came out in the 12 months before its today
    assert!(got.contains(&(Kind::Films, Row::TopRated(Window::Year), Ok(vec![]))));
    assert_eq!(l.next_deadline(), None);
}

/// The library's row requests answered by `lib` alone (as the core would), its answers given
/// back as `ids`.
fn rows_from(
    l: &mut Library,
    lib: &mut FakeLibrary,
) -> Vec<(Kind, Row, Result<Vec<ItemId>, LibraryError>)> {
    let mut s = FakeSessions::new();
    let events: Vec<CoreEvent> = l
        .take_requests()
        .iter()
        .flat_map(|r| {
            let Request::Library(r) = r else {
                panic!("{r:?}");
            };
            lib.request(r, &mut s)
        })
        .collect();
    feed(l, events).iter().filter_map(ids).collect()
}

#[test]
fn the_year_s_best_is_passed_on_and_not_yet_before_any_ratings() {
    // a film of the year with a score: in the row
    let mut lib = FakeLibrary::new();
    lib.set_today(Date {
        year: 1999,
        month: 12,
        day: 31,
    });
    let mut l = Library::new();
    let got = rows_from(&mut l, &mut lib);
    assert!(got.contains(&(
        Kind::Films,
        Row::TopRated(Window::Year),
        Ok(vec![ItemId(1)])
    )));
    // no ratings fetched yet: "not yet" is passed on (Home leaves the row out), never asked
    // again by itself
    let mut lib = FakeLibrary::new();
    lib.set_rated(false);
    let mut l = Library::new();
    let got = rows_from(&mut l, &mut lib);
    for kind in [Kind::Films, Kind::Shows] {
        assert!(got.contains(&(
            kind,
            Row::TopRated(Window::Year),
            Err(LibraryError::NotYet(NotYet::Ratings))
        )));
    }
    assert!(l.take_requests().is_empty());
    assert_eq!(l.next_deadline(), None);
}

#[test]
fn an_older_answer_is_dropped_and_a_changed_row_is_asked_again() {
    let mut l = Library::new();
    let first = l.take_requests();
    let id_of = |r: &Request| {
        let Request::Library(LibraryRequest::Row { id, .. }) = r else {
            panic!("{r:?}");
        };
        *id
    };
    let old = id_of(&first[0]);
    // the core says the films' Resume row changed: asked again, under a new id
    assert!(
        l.on_event(
            LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: Kind::Films
            },
            NOW
        )
        .is_empty()
    );
    let again = l.take_requests();
    assert_eq!(again.len(), 1);
    let new = id_of(&again[0]);
    assert_ne!(old, new);
    let answer = |id| LibraryEvent::Row {
        id,
        row: Row::Resume,
        kind: Kind::Films,
        items: Ok(Vec::new()),
    };
    assert!(l.on_event(answer(old), NOW).is_empty(), "the older answer");
    assert_eq!(l.on_event(answer(new), NOW).len(), 1);
    assert!(l.on_event(answer(new), NOW).is_empty(), "answered once");
    // a row Home doesn't show changed: nothing asked
    l.on_event(
        LibraryEvent::RowChanged {
            row: Row::Continue,
            kind: Kind::Films,
        },
        NOW,
    );
    assert!(l.take_requests().is_empty());
}

#[test]
fn a_busy_core_is_asked_again_a_moment_later() {
    let mut l = Library::new();
    let first = l.take_requests();
    let Request::Library(request) = first[1].clone() else {
        panic!("a library request");
    };
    let LibraryRequest::Row { id, row, kind, .. } = request.clone() else {
        panic!("a row");
    };
    let busy = LibraryEvent::Row {
        id,
        row,
        kind,
        items: Err(LibraryError::Busy),
    };
    assert!(l.on_event(busy, NOW).is_empty(), "nothing shown of it");
    assert_eq!(l.next_deadline(), Some(NOW + RETRY_AFTER));
    l.tick(NOW);
    assert!(l.take_requests().is_empty());
    l.tick(NOW + RETRY_AFTER);
    let again = l.take_requests();
    assert!(matches!(
        again.as_slice(),
        [Request::Library(LibraryRequest::Row { row: r, kind: k, .. })] if (*r, *k) == (row, kind)
    ));
    assert_eq!(l.next_deadline(), None);
    // never seen by the core (its queue full): the same
    let Request::Library(request) = again[0].clone() else {
        panic!("a library request");
    };
    assert!(
        l.on_event(
            LibraryEvent::Refused {
                request,
                refusal: LibraryError::Backlog
            },
            NOW
        )
        .is_empty()
    );
    assert!(l.next_deadline().is_some());
    assert_eq!(l.take_lines().len(), 1, "said once");
}

#[test]
fn a_scan_s_end_asks_every_row_again_and_a_closed_list_is_forgotten() {
    let mut core = FakeCore::new();
    let mut l = Library::new();
    round(&mut l, &mut core);
    core.send(Request::Library(LibraryRequest::Scan));
    let got = feed(&mut l, core.take_ready());
    assert!(matches!(got.first(), Some(Update::Scanning(_))));
    assert!(matches!(got.last(), Some(Update::Scanned(c)) if c.files == 8));
    assert_eq!(l.take_requests().len(), 6);
    // the full list: asked, closed before its answer: the answer dropped
    l.ask_all(Kind::Films, Sort::Year);
    let asked = l.take_requests();
    l.forget_all();
    for r in asked {
        core.send(r);
    }
    let late = feed(&mut l, core.take_ready());
    assert!(late.is_empty(), "{late:?}");
    // asked and kept: the list, in that order
    l.ask_all(Kind::Films, Sort::Title);
    let got = round(&mut l, &mut core);
    assert!(matches!(
        got.as_slice(),
        [Update::All { kind: Kind::Films, sort: Sort::Title, list: Ok(list) }] if list.items.len() == 5
    ));
    // a play refused is Home's to say
    let play = LibraryRequest::Play {
        session: tern_api::playback::SessionId(1),
        item: tern_api::library::fake::unknown_item(),
    };
    core.send(Request::Library(play.clone()));
    let got = round(&mut l, &mut core);
    assert_eq!(
        got,
        vec![Update::Refused {
            request: play,
            refusal: LibraryError::NoSuchItem
        }]
    );
}

#[test]
fn a_show_s_episodes_are_asked_answered_and_an_older_answer_dropped() {
    use tern_api::library::fake::SHOW;
    let mut core = FakeCore::new();
    let mut l = Library::new();
    round(&mut l, &mut core);
    l.ask_episodes(SHOW);
    let got = round(&mut l, &mut core);
    let Some(Update::Episodes { show, episodes }) = got.first() else {
        panic!("the episodes: {got:?}");
    };
    assert_eq!(*show, SHOW);
    let answered = episodes.as_ref().expect("the fake's show");
    assert_eq!(answered.item.id, tern_api::library::fake::show_item());
    assert_eq!(answered.seasons[0].episodes.len(), 3);
    // asked twice: only the last answer is kept; closed: none
    l.ask_episodes(SHOW);
    let older = l.take_requests();
    l.ask_episodes(SHOW);
    for r in older {
        core.send(r);
    }
    let got = round(&mut l, &mut core);
    assert_eq!(got.len(), 1, "{got:?}");
    l.ask_episodes(SHOW);
    l.forget_episodes();
    assert!(round(&mut l, &mut core).is_empty());
    // a picture's refusal isn't the library's
    let refused = LibraryEvent::Refused {
        request: LibraryRequest::Picture {
            id: QueryId(1 << 41),
            picture: tern_api::library::PictureId(11),
            max_width: 10,
            max_height: 10,
        },
        refusal: LibraryError::Backlog,
    };
    assert!(l.on_event(refused, Duration::ZERO).is_empty());
}

/// The searches asked, answered by `lib` alone: what was said of them.
fn searched(l: &mut Library, lib: &mut FakeLibrary) -> Vec<Update> {
    let mut s = FakeSessions::new();
    let events: Vec<CoreEvent> = l
        .take_requests()
        .iter()
        .flat_map(|r| {
            let Request::Library(r) = r else {
                panic!("{r:?}");
            };
            lib.request(r, &mut s)
        })
        .collect();
    feed(l, events)
}

/// A search's answer: its titles' names, local or TMDB's, and TMDB's state.
fn search_names(u: &Update) -> (Vec<String>, tern_api::library::TmdbSearch) {
    use tern_api::library::SearchEntry;
    let Update::Search(Ok(r)) = u else {
        panic!("a search's answer: {u:?}");
    };
    let names = r
        .entries
        .iter()
        .map(|e| match e {
            SearchEntry::Local(i) => format!("local {}", words::tile_lines(i).0),
            SearchEntry::Remote(t) => format!("tmdb {}", t.title),
        })
        .collect();
    (names, r.tmdb)
}

#[test]
fn only_the_last_search_s_answers_are_kept() {
    use tern_api::library::{SearchQuery, TmdbSearch, TmdbUnavailable};
    let mut lib = FakeLibrary::new();
    let mut l = Library::new();
    rows_from(&mut l, &mut lib);
    // answered at once by the library, then with TMDB's: a title both have comes once
    l.ask_search(Some(SearchQuery::from("lantern")));
    let got = searched(&mut l, &mut lib);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(
        search_names(&got[0]),
        (vec!["local Ten Lanterns".to_string()], TmdbSearch::Pending)
    );
    assert_eq!(
        search_names(&got[1]),
        (
            vec![
                "local Ten Lanterns".to_string(),
                "tmdb Lantern Moth".to_string()
            ],
            TmdbSearch::Done
        )
    );
    // two asked before either is answered: the first's answers dropped
    l.ask_search(Some(SearchQuery::from("har")));
    let older = l.take_requests();
    l.ask_search(Some(SearchQuery::from("harbour")));
    let mut s = FakeSessions::new();
    let late: Vec<CoreEvent> = older
        .iter()
        .flat_map(|r| {
            let Request::Library(r) = r else {
                panic!("{r:?}");
            };
            lib.request(r, &mut s)
        })
        .collect();
    assert!(feed(&mut l, late).is_empty());
    let got = searched(&mut l, &mut lib);
    assert_eq!(got.len(), 2);
    // TMDB unavailable: the library's alone, said so
    lib.set_search_tmdb(Some(TmdbUnavailable::NoKey));
    l.ask_search(Some(SearchQuery::from("station")));
    let got = searched(&mut l, &mut lib);
    assert_eq!(
        search_names(&got[0]),
        (
            vec!["local Orbit Station 2049".to_string()],
            TmdbSearch::Unavailable(TmdbUnavailable::NoKey)
        )
    );
    // nothing typed: an empty search under a newer id (the core drops the query it held for
    // TMDB), its answer ignored, and an answer to the older one on its way dropped
    l.ask_search(Some(SearchQuery::from("paper")));
    let on_its_way = l.take_requests();
    let [Request::Library(LibraryRequest::Search { id: old, .. })] = &on_its_way[..] else {
        panic!("a search: {on_its_way:?}");
    };
    l.ask_search(None);
    let emptied = l.take_requests();
    let [Request::Library(LibraryRequest::Search { id: new, query })] = &emptied[..] else {
        panic!("an empty search: {emptied:?}");
    };
    assert!(new.0 > old.0, "{new:?} after {old:?}");
    assert_eq!(query.as_str(), "");
    let late: Vec<CoreEvent> = on_its_way
        .iter()
        .chain(&emptied)
        .flat_map(|r| {
            let Request::Library(r) = r else {
                panic!("{r:?}");
            };
            lib.request(r, &mut s)
        })
        .collect();
    assert!(feed(&mut l, late).is_empty());
}

#[test]
fn a_search_the_core_was_too_busy_for_is_asked_again_and_the_text_never_logged() {
    use tern_api::library::{SearchQuery, SearchResults};
    let mut l = Library::new();
    l.take_requests();
    l.ask_search(Some(SearchQuery::from("a private phrase")));
    let Some(Request::Library(LibraryRequest::Search { id, .. })) = l.take_requests().pop() else {
        panic!("a search");
    };
    let busy = LibraryEvent::Search {
        id,
        results: Err(LibraryError::Backlog),
    };
    assert!(l.on_event(busy, NOW).is_empty());
    assert_eq!(l.next_deadline(), Some(NOW + RETRY_AFTER));
    l.tick(NOW + RETRY_AFTER);
    let again = l.take_requests();
    let [Request::Library(LibraryRequest::Search { id: id2, query })] = &again[..] else {
        panic!("asked again: {again:?}");
    };
    assert_ne!(*id2, id);
    assert_eq!(query.as_str(), "a private phrase");
    assert_eq!(l.next_deadline(), None);
    // a refusal of the last one is a failed search; of an older one, nothing
    let refused = |id| LibraryEvent::Refused {
        request: LibraryRequest::Search {
            id,
            query: SearchQuery::from("a private phrase"),
        },
        refusal: LibraryError::NoLibrary,
    };
    assert!(l.on_event(refused(id), NOW).is_empty());
    assert_eq!(
        l.on_event(refused(*id2), NOW),
        vec![Update::Search(Err(LibraryError::NoLibrary))]
    );
    let ok = LibraryEvent::Search {
        id: *id2,
        results: Ok(SearchResults {
            entries: Vec::new(),
            tmdb: tern_api::library::TmdbSearch::Done,
        }),
    };
    assert_eq!(l.on_event(ok, NOW).len(), 1);
    let lines = l.take_lines().join("\n");
    assert!(!lines.contains("private"), "{lines}");
}

#[test]
fn top_rated_is_asked_in_the_window_chosen_the_other_s_answer_dropped() {
    let mut l = Library::new();
    l.take_requests();
    l.set_top(Kind::Films, Window::Week);
    // the same window again asks nothing
    l.set_top(Kind::Films, Window::Week);
    let asked = l.take_requests();
    let [
        Request::Library(LibraryRequest::Row {
            id,
            row: Row::TopRated(Window::Week),
            kind: Kind::Films,
            ..
        }),
    ] = asked.as_slice()
    else {
        panic!("{asked:?}");
    };
    let id = *id;
    assert_eq!(l.top(Kind::Films), Window::Week);
    assert_eq!(l.top(Kind::Shows), crate::library::DEFAULT_TOP);
    // a change of another window's row isn't asked; this window's is
    l.on_event(
        LibraryEvent::RowChanged {
            row: Row::TopRated(Window::Year),
            kind: Kind::Films,
        },
        Duration::ZERO,
    );
    assert!(l.take_requests().is_empty());
    l.on_event(
        LibraryEvent::RowChanged {
            row: Row::TopRated(Window::Week),
            kind: Kind::Films,
        },
        Duration::ZERO,
    );
    assert_eq!(l.take_requests().len(), 1);
    // the first ask's answer (superseded) is dropped
    let got = l.on_event(
        LibraryEvent::Row {
            id,
            row: Row::TopRated(Window::Week),
            kind: Kind::Films,
            items: Ok(Vec::new()),
        },
        Duration::ZERO,
    );
    assert!(got.is_empty());
}

#[test]
fn an_arrival_is_passed_on_once() {
    let mut l = Library::new();
    let a = tern_api::library::Arrival {
        kind: Kind::Shows,
        tmdb_id: 5,
        title: "A Show".into(),
        year: None,
        episode: Some((1, 2)),
        count: 3,
        item: ItemId(9),
        requested: false,
    };
    let got = l.on_event(LibraryEvent::Arrived { arrival: a.clone() }, Duration::ZERO);
    assert_eq!(got, vec![Update::Arrived(a)]);
}

#[test]
fn a_file_s_information_is_asked_answered_and_asked_again_when_the_core_was_busy() {
    let mut l = Library::new();
    l.take_requests();
    l.ask_file_info(ItemId(4));
    let asked = l.take_requests();
    let [Request::Library(LibraryRequest::FileInfo { id, item })] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(*item, ItemId(4));
    // busy: asked again a moment later, nothing passed on
    let got = l.on_event(
        LibraryEvent::FileInfo {
            id: *id,
            item: ItemId(4),
            info: Err(LibraryError::Busy),
        },
        Duration::ZERO,
    );
    assert!(got.is_empty());
    l.tick(RETRY_AFTER);
    let asked = l.take_requests();
    let [Request::Library(LibraryRequest::FileInfo { id, .. })] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    // a probe's failure is passed on
    let got = l.on_event(
        LibraryEvent::FileInfo {
            id: *id,
            item: ItemId(4),
            info: Err(LibraryError::Probe(
                tern_api::library::ProbeError::Unreadable,
            )),
        },
        Duration::ZERO,
    );
    assert_eq!(
        got,
        vec![Update::FileInfo {
            item: ItemId(4),
            info: Err(LibraryError::Probe(
                tern_api::library::ProbeError::Unreadable
            )),
        }]
    );
}
