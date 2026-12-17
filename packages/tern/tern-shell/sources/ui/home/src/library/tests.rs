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
            | CoreEvent::Playback(_) => Vec::new(),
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
        | Update::Scanning(_)
        | Update::Scanned(_)
        | Update::Matching(_)
        | Update::Details { .. }
        | Update::Explore { .. }
        | Update::ExploreChanged { .. }
        | Update::ExploreDetails { .. }
        | Update::RatingsChanged(_)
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
    assert!(got.contains(&(Kind::Films, Row::TopOfYear, Ok(vec![]))));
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
    assert!(got.contains(&(Kind::Films, Row::TopOfYear, Ok(vec![ItemId(1)]))));
    // no ratings fetched yet: "not yet" is passed on (Home leaves the row out), never asked
    // again by itself
    let mut lib = FakeLibrary::new();
    lib.set_rated(false);
    let mut l = Library::new();
    let got = rows_from(&mut l, &mut lib);
    for kind in [Kind::Films, Kind::Shows] {
        assert!(got.contains(&(
            kind,
            Row::TopOfYear,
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
    let Some(Update::Episodes { show, seasons }) = got.first() else {
        panic!("the episodes: {got:?}");
    };
    assert_eq!(*show, SHOW);
    let seasons = seasons.as_ref().expect("the fake's show");
    assert_eq!(seasons[0].episodes.len(), 3);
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
