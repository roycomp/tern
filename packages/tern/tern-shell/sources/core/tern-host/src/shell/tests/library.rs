// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library in the loop: an item played from its resume point, where it stopped recorded
//! as it plays, the `Play`'s refusals, and the answers without a library.

use super::*;
use crate::library::tests::{Fs, Scratch, config_for_shell, no_sqlite};
use tern_api::library::{
    Item, ItemId, Kind, LibraryError, LibraryEvent, LibraryRequest, QueryId, Row, StoreRepair,
};

impl Rig {
    pub(super) fn library_told(&self) -> Vec<LibraryEvent> {
        self.core_events()
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Library(l) => Some(l),
                _ => None,
            })
            .collect()
    }

    /// Asks a row and waits for its answer.
    pub(super) fn row(&mut self, id: u64, row: Row) -> Result<Vec<Item>, LibraryError> {
        let id = QueryId(id);
        self.ask(LibraryRequest::Row {
            id,
            row,
            kind: Kind::Films,
            limit: 50,
        });
        let answer = |r: &Rig| {
            r.library_told().into_iter().find_map(|e| match e {
                LibraryEvent::Row { id: i, items, .. } if i == id => Some(items),
                _ => None,
            })
        };
        self.until("a row", |r| answer(r).is_some());
        answer(self).expect("an answer")
    }

    /// The item as the core last told it.
    fn item_now(&self, id: ItemId) -> Option<Item> {
        self.library_told().into_iter().rev().find_map(|e| match e {
            LibraryEvent::Item { item } if item.id == id => Some(item),
            _ => None,
        })
    }

    pub(super) fn play_item(&mut self, session: SessionId, item: ItemId) {
        let core = self.ui.core();
        core.ask(LibraryRequest::Play { session, item }.into());
        core.ask(PlaybackRequest::Play { session }.into());
        self.turn();
    }

    fn position(&self) -> Duration {
        self.shell.status().position
    }

    /// The items said to play under `session`, and whether each came just before the
    /// session's `Opening`.
    fn playing(&self, session: SessionId) -> Vec<(Item, bool)> {
        let events = self.core_events();
        let opening = CoreEvent::from(PlaybackEvent::Opening { session });
        events
            .iter()
            .enumerate()
            .filter_map(|(at, e)| match e {
                CoreEvent::Library(LibraryEvent::Playing { session: s, item }) if *s == session => {
                    Some((item.clone(), events.get(at + 1) == Some(&opening)))
                }
                _ => None,
            })
            .collect()
    }
}

#[test]
fn without_a_library_its_requests_are_answered_no_library() {
    let mut r = Rig::new(Options::default());
    r.ready();
    assert_eq!(r.row(1, Row::Resume), Err(LibraryError::NoLibrary));
    r.ask(LibraryRequest::Scan);
    r.until("the refusal", |r| {
        r.library_told().contains(&LibraryEvent::Refused {
            request: LibraryRequest::Scan,
            refusal: LibraryError::NoLibrary,
        })
    });
}

#[test]
fn an_item_plays_from_where_it_stopped_less_5_s() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Films/a.mkv", 4_000_000_000)]);
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    let items = r.row(1, Row::RecentlyAdded).expect("a row");
    assert_eq!(items.len(), 1);
    let item = items[0].id;
    assert_eq!(items[0].state.resume, None);

    // played, sought into the film, paused: the pause records where it is
    let s1 = SessionId(1);
    r.play_item(s1, item);
    r.until("playing", |r| {
        r.heard(&PlaybackEvent::Started { session: s1 })
    });
    // the item said to play, as the row gave it, just before its `Opening`
    assert_eq!(r.playing(s1), [(items[0].clone(), true)]);
    // no resume point: no seek of the core's
    assert!(!r.heard(&PlaybackEvent::Seeking { session: s1 }));
    r.ask(PlaybackRequest::SeekBy {
        session: s1,
        millis: 600_000,
    });
    r.until("the seek", |r| {
        r.heard(&PlaybackEvent::Seeked { session: s1 })
    });
    // (the fake plays far faster than real time: paused once past the seek's point)
    r.until("past the point", |r| {
        r.position() >= Duration::from_secs(600)
    });
    r.ask(PlaybackRequest::Pause { session: s1 });
    r.until("the pause recorded", |r| {
        r.item_now(item)
            .and_then(|i| i.state.resume)
            .is_some_and(|at| at >= Duration::from_secs(600))
    });
    let told = r.library_told();
    assert!(told.contains(&LibraryEvent::RowChanged {
        row: Row::Resume,
        kind: Kind::Films
    }));
    let resume = r
        .item_now(item)
        .and_then(|i| i.state.resume)
        .expect("a resume point");

    // stopped: recorded again, then the resume row has it
    r.ask(PlaybackRequest::Stop { session: s1 });
    r.until("the end", |r| {
        r.heard(&PlaybackEvent::Ended {
            session: s1,
            end: End::Stopped,
        })
    });
    let row = r.row(2, Row::Resume).expect("a row");
    assert_eq!(row.iter().map(|i| i.id).collect::<Vec<_>>(), [item]);

    // played again: opened, then sought by the core to 5 s before the point
    let s2 = SessionId(2);
    r.play_item(s2, item);
    r.until("the core's seek", |r| {
        r.heard(&PlaybackEvent::Seeked { session: s2 })
    });
    // its first frames after the seek: from 5 s before the point on (the fake runs fast,
    // so only the lower bound holds)
    r.until("a position", |r| r.position() > Duration::ZERO);
    let at = r.position();
    assert!(
        at + Duration::from_secs(5) >= resume,
        "at {at:?}, the point {resume:?}"
    );
    let told = r.shell.told().to_vec();
    let opening = told
        .iter()
        .position(|e| *e == PlaybackEvent::Opening { session: s2 })
        .expect("opening");
    let seeking = told
        .iter()
        .position(|e| *e == PlaybackEvent::Seeking { session: s2 })
        .expect("seeking");
    assert!(opening < seeking);

    // a Play under the session that plays: the Open's refusal, as the Play's; and the file
    // that plays isn't sought to the item's resume point
    let seeks = |r: &Rig| {
        r.shell
            .told()
            .iter()
            .filter(|e| **e == PlaybackEvent::Seeking { session: s2 })
            .count()
    };
    assert_eq!(seeks(&r), 1);
    r.ask(LibraryRequest::Play { session: s2, item });
    r.until("the refusal", |r| {
        r.library_told().contains(&LibraryEvent::Refused {
            request: LibraryRequest::Play { session: s2, item },
            refusal: LibraryError::Playback(Refusal::InUse),
        })
    });
    for _ in 0..20 {
        r.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(seeks(&r), 1, "no seek of the file playing");
    assert_eq!(
        r.playing(s2).len(),
        1,
        "the refused Play said nothing playing"
    );

    // an item the core doesn't know: looked up, refused; the request after it waited for it
    // and is refused as its session never began
    let s3 = SessionId(3);
    r.play_item(s3, ItemId(999));
    r.until("the look-up's refusal", |r| {
        r.library_told().contains(&LibraryEvent::Refused {
            request: LibraryRequest::Play {
                session: s3,
                item: ItemId(999),
            },
            refusal: LibraryError::NoSuchItem,
        })
    });
    r.until("the waiting request refused", |r| {
        r.heard(&PlaybackEvent::Refused {
            request: PlaybackRequest::Play { session: s3 },
            refusal: Refusal::NotCurrent,
        })
    });
    // the file playing goes on
    assert_eq!(r.shell.sessions.current(), Some(s2));
    assert!(r.playing(s3).is_empty());
}

/// A show's item plays its next episode and says which, as the lists give it; an episode's
/// item says itself.
#[test]
fn a_shows_item_says_the_episode_it_plays() {
    use tern_api::library::{ItemKind, Sort, Title};
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[
        (
            "/media/videos/Harbour Lights/Season 01/Harbour Lights - S01E01.mkv",
            900_000_000,
        ),
        (
            "/media/videos/Harbour Lights/Season 01/Harbour Lights - S01E02.mkv",
            900_000_000,
        ),
    ]);
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    let id = QueryId(1);
    r.ask(LibraryRequest::All {
        id,
        kind: Kind::Shows,
        sort: Sort::Title,
    });
    let shows = |r: &Rig| {
        r.library_told().into_iter().find_map(|e| match e {
            LibraryEvent::All {
                id: i,
                list: Ok(list),
                ..
            } if i == id => Some(list.items),
            _ => None,
        })
    };
    r.until("the shows", |r| shows(r).is_some());
    let show = shows(&r).and_then(|s| s.first().cloned()).expect("a show");
    assert_eq!(show.kind(), ItemKind::Show);
    let sid = show.show.expect("its show");
    r.ask(LibraryRequest::Episodes {
        id: QueryId(2),
        show: sid,
    });
    let episodes = |r: &Rig| {
        r.library_told().into_iter().find_map(|e| match e {
            LibraryEvent::Episodes {
                id: QueryId(2),
                episodes: Ok(show),
                ..
            } => Some(show.seasons),
            _ => None,
        })
    };
    r.until("the episodes", |r| episodes(r).is_some());
    let first = episodes(&r)
        .and_then(|s| s.first().and_then(|s| s.episodes.first().cloned()))
        .expect("an episode");
    assert!(
        matches!(&first.title, Title::Episode { season: Some(1), episodes, .. } if episodes == &[1])
    );

    // the show's item: its first episode not watched, said just before the `Opening`
    let s1 = SessionId(1);
    r.play_item(s1, show.id);
    r.until("playing", |r| {
        r.heard(&PlaybackEvent::Started { session: s1 })
    });
    assert_eq!(r.playing(s1), [(first.clone(), true)]);

    // the episode's own item: itself
    let s2 = SessionId(2);
    r.play_item(s2, first.id);
    r.until("playing", |r| {
        r.heard(&PlaybackEvent::Started { session: s2 })
    });
    let said = r.playing(s2);
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].0.id, first.id);
    assert!(said[0].1);
}

#[test]
fn a_file_played_from_the_browser_is_recorded_too() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Films/a.mkv", 4_000_000_000)]);
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    let s = r.open(film("a.mkv"));
    r.until("playing", |r| {
        r.heard(&PlaybackEvent::Started { session: s })
    });
    r.command(|session| PlaybackRequest::SeekBy {
        session,
        millis: 1_200_000,
    });
    r.until("the seek", |r| {
        r.heard(&PlaybackEvent::Seeked { session: s })
    });
    r.until("past the point", |r| {
        r.position() >= Duration::from_secs(1200)
    });
    // 30 s of the loop's clock on: a timed record
    r.wait(Duration::from_secs(31));
    r.until("the record", |r| {
        r.library_told().iter().any(|e| {
            matches!(e, LibraryEvent::Item { item } if item.state.resume.is_some_and(|at| at >= Duration::from_secs(1200)))
        })
    });
}

/// A file replaced by another open is recorded where it was (its session's end comes after
/// the new one began, and the record is made as the new one begins).
#[test]
fn a_file_replaced_by_another_keeps_where_it_was() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[
        ("/media/videos/Films/a.mkv", 4_000_000_000),
        ("/media/videos/Films/b.mkv", 3_000_000_000),
    ]);
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    assert_eq!(r.row(1, Row::RecentlyAdded).map(|i| i.len()), Ok(2));
    // the item of a.mkv, by the file the loop keeps for it
    let a = r
        .shell
        .items
        .iter()
        .find(|(_, (path, _))| *path == film("a.mkv"))
        .map(|(id, _)| *id)
        .expect("a.mkv's item");
    let s = r.open(film("a.mkv"));
    r.until("playing", |r| {
        r.heard(&PlaybackEvent::Started { session: s })
    });
    r.command(|session| PlaybackRequest::SeekBy {
        session,
        millis: 1_200_000,
    });
    r.until("the seek", |r| {
        r.heard(&PlaybackEvent::Seeked { session: s })
    });
    r.until("past the point", |r| {
        r.position() >= Duration::from_secs(1200)
    });
    // no pause, no 30 s: only the replacement records it
    let b = r.open(film("b.mkv"));
    r.until("the next file", |r| {
        r.heard(&PlaybackEvent::Started { session: b })
    });
    r.until("a.mkv's record", |r| {
        r.item_now(a)
            .and_then(|i| i.state.resume)
            .is_some_and(|at| at >= Duration::from_secs(1200))
    });
}

/// The requests waiting for an item being looked up are refused `NotCurrent` when another
/// file opens first, or another look-up replaces it: none goes unanswered.
#[test]
fn requests_waiting_for_a_look_up_are_answered_when_it_is_replaced() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Films/a.mkv", 4_000_000_000)]);
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    let core = r.ui.core();
    // an item not seen in this run, then a file opened by its path before it is found
    let s1 = SessionId(11);
    core.ask(
        LibraryRequest::Play {
            session: s1,
            item: ItemId(999),
        }
        .into(),
    );
    core.ask(PlaybackRequest::Play { session: s1 }.into());
    // another look-up replaces the first
    let s2 = SessionId(12);
    core.ask(
        LibraryRequest::Play {
            session: s2,
            item: ItemId(998),
        }
        .into(),
    );
    core.ask(PlaybackRequest::Pause { session: s2 }.into());
    let s3 = SessionId(13);
    core.ask(
        PlaybackRequest::Open {
            session: s3,
            path: film("a.mkv"),
        }
        .into(),
    );
    r.turn();
    r.until("both waiting requests refused", |r| {
        r.heard(&PlaybackEvent::Refused {
            request: PlaybackRequest::Play { session: s1 },
            refusal: Refusal::NotCurrent,
        }) && r.heard(&PlaybackEvent::Refused {
            request: PlaybackRequest::Pause { session: s2 },
            refusal: Refusal::NotCurrent,
        })
    });
    // the look-ups' answers come: their Plays refused, the file opened plays on
    r.until("the Plays refused", |r| {
        let told = r.library_told();
        [(s1, ItemId(999)), (s2, ItemId(998))]
            .iter()
            .all(|&(session, item)| {
                told.iter().any(|e| {
                    matches!(e, LibraryEvent::Refused {
                    request: LibraryRequest::Play { session: s, item: i },
                    ..
                } if *s == session && *i == item)
                })
            })
    });
    assert_eq!(r.shell.sessions.current(), Some(s3));
}

/// A media source removed through the loop: answered with the list, then `Changed`; its
/// place's titles out of the library at once, the other places' kept; nothing on the disk
/// touched.
#[test]
fn a_source_removed_takes_its_titles_out_of_the_library() {
    use crate::sources::tests::Files;
    use tern_api::library::Sort;
    use tern_api::sources::{SourceName, SourcesEvent, SourcesId, SourcesRequest};
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[
        ("/media/videos/Paper Boat (2009).mkv", 3_000_000_000),
        (
            "/media/network/films/Ten Lanterns (1999).mkv",
            4_000_000_000,
        ),
    ]);
    let (files, keeper) = Files::new(
        line!(),
        "[films]\ntype=nfs\nhost=nas.example.test\npath=/srv/films\n",
        "/media/network",
    );
    let mut r = Rig::new(Options {
        library: Some(crate::library::tests::config(&scratch, &fs)),
        sources: Some(keeper),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    let films = |r: &mut Rig, id: u64| {
        let id = QueryId(id);
        r.ask(LibraryRequest::All {
            id,
            kind: Kind::Films,
            sort: Sort::Title,
        });
        let answer = |r: &Rig| {
            r.library_told().into_iter().find_map(|e| match e {
                LibraryEvent::All { id: i, list, .. } if i == id => Some(list),
                _ => None,
            })
        };
        r.until("the films", |r| answer(r).is_some());
        answer(r).expect("an answer").expect("a list").items.len()
    };
    assert_eq!(films(&mut r, 1), 2);
    r.ask(SourcesRequest::Remove {
        id: SourcesId(5),
        name: SourceName::new("films").expect("valid"),
    });
    let told = |r: &Rig| -> Vec<SourcesEvent> {
        r.core_events()
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Sources(s) => Some(s),
                _ => None,
            })
            .collect()
    };
    r.until("the answer", |r| told(r).len() == 2);
    assert_eq!(
        told(&r),
        [
            SourcesEvent::Sources {
                id: SourcesId(5),
                sources: Ok(Vec::new()),
            },
            SourcesEvent::Changed,
        ]
    );
    r.until("the list changed", |r| {
        r.library_told()
            .contains(&LibraryEvent::ListChanged { kind: Kind::Films })
    });
    assert_eq!(films(&mut r, 2), 1);
    assert_eq!(files.conf().as_deref(), Some(""));
}

/// A source added or changed: the library scans [`SCAN_AFTER`] after the latest change, once
/// for changes that come close together, on the loop's clock; a refused change or a removal
/// asks none.
#[test]
fn a_source_added_or_changed_is_scanned_after_a_while() {
    use crate::sources::tests::Files;
    use tern_api::sources::{
        SCAN_AFTER, SourceDraft, SourceKind, SourceName, SourcesEvent, SourcesId, SourcesRequest,
    };
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Paper Boat (2009).mkv", 3_000_000_000)]);
    let (_files, keeper) = Files::new(line!(), "", "/media/network");
    let mut r = Rig::new(Options {
        library: Some(crate::library::tests::config(&scratch, &fs)),
        sources: Some(keeper),
        ..Options::default()
    });
    r.ready();
    let scans = |r: &Rig| {
        r.library_told()
            .iter()
            .filter(|e| matches!(e, LibraryEvent::Scanned { .. }))
            .count()
    };
    r.until("the first scan", |r| scans(r) == 1);
    let answers = |r: &Rig| {
        r.core_events()
            .iter()
            .filter(|e| matches!(e, CoreEvent::Sources(SourcesEvent::Sources { .. })))
            .count()
    };
    let draft = |path: &str| SourceDraft {
        name: SourceName::new("films").expect("valid"),
        kind: SourceKind::Nfs,
        host: "nas.example.test".into(),
        path: path.into(),
        user: None,
        password: None,
    };
    // the share appears once the helper has made its automount
    fs.add(
        "/media/network/films/Ten Lanterns (1999).mkv",
        4_000_000_000,
    );
    r.ask(SourcesRequest::Add {
        id: SourcesId(1),
        draft: draft("/srv/films"),
    });
    r.until("added", |r| answers(r) == 1);
    r.wait(Duration::from_secs(2));
    // changed 2 s later: the scan waits for 3 s after this one
    r.ask(SourcesRequest::Update {
        id: SourcesId(2),
        name: SourceName::new("films").expect("valid"),
        draft: draft("/srv/films2"),
    });
    r.until("changed", |r| answers(r) == 2);
    // refused, and a list: no scan of their own
    r.ask(SourcesRequest::Add {
        id: SourcesId(3),
        draft: draft("/srv/films"),
    });
    r.ask(SourcesRequest::List { id: SourcesId(4) });
    r.until("answered", |r| answers(r) == 4);
    r.wait(SCAN_AFTER - Duration::from_millis(100));
    std::thread::sleep(Duration::from_millis(100));
    r.turn();
    assert_eq!(scans(&r), 1, "not yet");
    r.wait(Duration::from_millis(100));
    r.until("the scan", |r| scans(r) == 2);
    for _ in 0..20 {
        r.wait(Duration::from_secs(1));
    }
    std::thread::sleep(Duration::from_millis(100));
    r.turn();
    assert_eq!(scans(&r), 2, "one scan for both changes");
    let id = QueryId(9);
    r.ask(LibraryRequest::All {
        id,
        kind: Kind::Films,
        sort: tern_api::library::Sort::Title,
    });
    let answer = |r: &Rig| {
        r.library_told().into_iter().find_map(|e| match e {
            LibraryEvent::All { id: i, list, .. } if i == id => Some(list),
            _ => None,
        })
    };
    r.until("the films", |r| answer(r).is_some());
    assert_eq!(
        answer(&r).expect("an answer").expect("a list").items.len(),
        2,
        "the new share's film found"
    );
}

/// A source added that the system missed (no automount made for it): the list is written again
/// until it is there, and a scan then finds its files; one never set up is given up on.
#[test]
fn a_source_the_system_missed_is_asked_for_again_and_scanned_once_there() {
    use crate::sources::tests::Files;
    use tern_api::sources::{SourceDraft, SourceKind, SourceName, SourcesId, SourcesRequest};
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Paper Boat (2009).mkv", 3_000_000_000)]);
    let (files, keeper) = Files::new(line!(), "", "/media/network");
    files.mounts("");
    let mut r = Rig::new(Options {
        library: Some(crate::library::tests::config(&scratch, &fs)),
        sources: Some(keeper),
        ..Options::default()
    });
    r.ready();
    let scans = |r: &Rig| {
        (r.library_told().iter())
            .filter(|e| matches!(e, LibraryEvent::Scanned { .. }))
            .count()
    };
    r.until("the first scan", |r| scans(r) == 1);
    let add = |id: u64, name: &str| SourcesRequest::Add {
        id: SourcesId(id),
        draft: SourceDraft {
            name: SourceName::new(name).expect("valid"),
            kind: SourceKind::Nfs,
            host: "nas.example.test".into(),
            path: "/srv/media".into(),
            user: None,
            password: None,
        },
    };
    let second = Duration::from_secs(1);
    r.ask(add(1, "films"));
    r.until("added", |_| {
        files.conf().is_some_and(|c| c.contains("[films]"))
    });
    let (first, text) = (files.conf_file(), files.conf());
    r.wait(second);
    assert_eq!(files.conf_file(), first, "the helper is given its time");
    r.wait(second);
    let again = files.conf_file();
    assert_ne!(again, first, "asked again after 2 s");
    assert_eq!(files.conf(), text);
    r.wait(second);
    r.until("the change's own scan", |r| scans(r) == 2);
    // set up now: found at the next look, its files by a scan of its own, and no more writes
    let auto = "40 30 0:40 / /media/network/films rw - autofs systemd-1 rw\n";
    files.mounts(auto);
    fs.add(
        "/media/network/films/Ten Lanterns (1999).mkv",
        4_000_000_000,
    );
    r.wait(second);
    r.wait(second);
    r.until("the late source's scan", |r| scans(r) == 3);
    for _ in 0..60 {
        r.wait(second);
    }
    assert_eq!(files.conf_file(), again);
    assert_eq!(scans(&r), 3);
    // one that never comes: three more writes, then none
    r.ask(add(2, "shows"));
    r.until("added", |_| {
        files.conf().is_some_and(|c| c.contains("[shows]"))
    });
    let (mut last, mut writes) = (files.conf_file(), 0);
    for _ in 0..120 {
        r.wait(second);
        let now = files.conf_file();
        writes += usize::from(now != last);
        last = now;
    }
    assert_eq!(writes, 3);
}

/// The marks of the episode that plays, said once, right after its `Media`; the next episode
/// played over it from its credits on opens at once, and it is watched; a switch off leaves
/// its part out; none for a film.
#[test]
fn an_episodes_marks_come_after_its_media_and_the_next_opens_at_once() {
    use tern_api::library::{Marks, Title};
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    crate::library::tests::marks::keep(&scratch);
    let dir = "/media/videos/Harbour Lights {imdb-tt0000002}/Season 01";
    let paths = [1, 2].map(|n| format!("{dir}/Harbour Lights - S01E0{n}.mkv"));
    let fs = Fs::with(&[
        (&paths[0], 900_000_000),
        (&paths[1], 900_000_000),
        ("/media/videos/Films/a.mkv", 4_000_000_000),
    ]);
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        ..Options::default()
    });
    r.ready();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    // the marks said under `session`, each with whether the session's `Media` came before
    let marks = |r: &Rig, session: SessionId| -> Vec<(Marks, bool)> {
        let mut read = false;
        let mut said = Vec::new();
        for e in r.core_events() {
            match e {
                CoreEvent::Playback(PlaybackEvent::Media { session: s, .. }) if s == session => {
                    read = true;
                }
                CoreEvent::Library(LibraryEvent::Marks { session: s, marks }) if s == session => {
                    said.push((*marks, read));
                }
                _ => {}
            }
        }
        said
    };
    let secs = Duration::from_secs;
    // the show's item: its first episode plays
    let id = QueryId(1);
    r.ask(LibraryRequest::All {
        id,
        kind: Kind::Shows,
        sort: tern_api::library::Sort::Title,
    });
    let shows = |r: &Rig| {
        r.library_told().into_iter().find_map(|e| match e {
            LibraryEvent::All {
                id: i,
                list: Ok(list),
                ..
            } if i == id => Some(list.items),
            _ => None,
        })
    };
    r.until("the shows", |r| shows(r).is_some());
    let show = shows(&r).and_then(|s| s.first().cloned()).expect("a show");
    let s1 = SessionId(1);
    r.play_item(s1, show.id);
    r.until("its marks", |r| !marks(r, s1).is_empty());
    let (first, after_media) = marks(&r, s1).remove(0);
    assert!(after_media);
    assert_eq!(first.intro, Some((secs(95), secs(150))));
    assert_eq!(first.credits, Some(secs(30_000)));
    let next = first.next.expect("the second episode");
    assert!(matches!(&next.title, Title::Episode { episodes, .. } if episodes == &[2]));
    let played = r.playing(s1).remove(0).0;
    assert!(!played.state.watched);

    // into its credits, then the next over it: opened in the same turn, without a look-up
    r.ask(PlaybackRequest::SeekBy {
        session: s1,
        millis: 30_000_000,
    });
    r.until("past the credits' start", |r| r.position() >= secs(30_000));
    let s2 = SessionId(2);
    r.play_item(s2, next.id);
    assert_eq!(r.shell.sessions.current(), Some(s2));
    assert!(r.shell.looking_up.is_none());
    r.until("the first watched", |r| {
        r.item_now(played.id).is_some_and(|i| i.state.watched)
    });
    // the last on the box: nothing follows, no title sequence is known
    r.until("its marks", |r| !marks(r, s2).is_empty());
    let (last, _) = marks(&r, s2).remove(0);
    assert_eq!((last.intro, last.next), (None, None));
    assert!(last.credits.is_some_and(|c| c > secs(30_000)));

    // both switches off: the credits alone
    for key in ["player.up_next", "player.skip_intro"] {
        r.set(|id| ApiSettingsRequest::Set {
            id,
            key: SettingKey::new(key),
            value: Value::Switch(false),
        });
    }
    let s3 = SessionId(3);
    r.play_item(s3, played.id);
    r.until("its marks", |r| !marks(r, s3).is_empty());
    let off = Marks {
        intro: None,
        credits: Some(secs(30_000)),
        next: None,
    };
    assert_eq!(marks(&r, s3), [(off, true)]);

    // a film, and an episode's file opened by its path: none
    let film_item = r.row(9, Row::RecentlyAdded).expect("a row")[0].id;
    let s4 = SessionId(4);
    r.play_item(s4, film_item);
    r.until("the film plays", |r| {
        r.heard(&PlaybackEvent::Started { session: s4 })
    });
    for _ in 0..20 {
        r.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(marks(&r, s4).is_empty());
    // said once for each of the others
    for s in [s1, s2, s3] {
        assert_eq!(marks(&r, s).len(), 1, "{s:?}");
    }
}

/// The player hears that another episode follows as the marks are said, so the screen stays
/// in its output between the two; not when none does, and a full queue costs only that.
#[test]
fn the_player_is_told_that_an_episode_follows() {
    use crate::library::marks::{Facts, Gathering};
    use tern_api::library::fake::FakeLibrary;
    use tern_api::playback::fake::sample_media;
    let next = FakeLibrary::new().item(ItemId(6)).expect("an episode");
    let followed = Facts {
        next: Some((PathBuf::from("/m/2.mkv"), next)),
        ..Facts::default()
    };
    for (facts, room, told) in [
        (followed.clone(), 1, true),
        (followed, 0, false),
        (Facts::default(), 1, false),
    ] {
        let mut r = Rig::new(Options::default());
        let queue = r.queue();
        let session = SessionId(1);
        r.playing_on(&queue, session);
        queue.room(room);
        let open = r.shell.sessions.current_open().expect("a session");
        let mut g = Gathering::new(session, open, true, true);
        g.media(&sample_media("Harbour Lights S01E01.mkv"));
        g.facts(facts);
        r.shell.marks = Some(g);
        r.shell.say_marks();
        assert_eq!(queue.taken().contains(&"followed"), told, "room {room}");
        // said to the UI in every case, and the file plays on
        r.sync();
        let said = |e: &LibraryEvent| matches!(e, LibraryEvent::Marks { .. });
        assert_eq!(r.library_told().iter().filter(|e| said(e)).count(), 1);
        assert!(r.shell.sessions.playing());
    }
}

/// A repair of the store: refused while a file is open; else the UI is told, no file begins
/// any more, and [`REPAIR_AFTER`] later the program ends for systemd to start it again, which
/// says how it went.
#[test]
fn a_repair_of_the_store_restarts_the_program() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Films/a.mkv", 4_000_000_000)]);
    let rig = || {
        let mut r = Rig::new(Options {
            library: Some(config_for_shell(&scratch, &fs)),
            ..Options::default()
        });
        r.ready();
        r
    };
    let mut r = rig();
    r.until("the first scan", |r| {
        r.library_told()
            .iter()
            .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
    });
    let item = r.row(1, Row::RecentlyAdded).expect("a row")[0].id;
    let refused = |r: &Rig| {
        let busy = LibraryEvent::Refused {
            request: LibraryRequest::RepairStore,
            refusal: LibraryError::Busy,
        };
        r.library_told().iter().filter(|e| **e == busy).count()
    };
    let s = SessionId(1);
    r.play_item(s, item);
    r.ask(LibraryRequest::RepairStore);
    r.until("the refusal", |r| refused(r) == 1);
    r.ask(PlaybackRequest::Stop { session: s });
    r.until("the end", |r| r.shell.sessions.current().is_none());

    r.ask(LibraryRequest::RepairStore);
    r.ask(LibraryRequest::RepairStore);
    r.until("one under way", |r| refused(r) == 2);
    r.until("the answer", |r| {
        r.library_told().contains(&LibraryEvent::StoreRepairing)
    });
    // no file begins meanwhile
    let s = SessionId(2);
    r.play_item(s, item);
    r.until("the refusal", |r| {
        r.library_told().contains(&LibraryEvent::Refused {
            request: LibraryRequest::Play { session: s, item },
            refusal: LibraryError::Playback(Refusal::NoPlayer),
        })
    });
    r.wait(REPAIR_AFTER - Duration::from_millis(1));
    assert_eq!(r.shell.ending(), None);
    r.wait(Duration::from_millis(1));
    assert_eq!(r.shell.ending(), Some(ExitCode::from(REPAIR_THE_STORE)));
    let (code, ..) = run_until_the_ui_ends(r);
    assert_eq!(code, ExitCode::from(REPAIR_THE_STORE));

    let mut r = rig();
    let said = |r: &Rig| {
        r.library_told()
            .into_iter()
            .filter(|e| matches!(e, LibraryEvent::StoreRepaired { .. }))
            .collect::<Vec<_>>()
    };
    r.until("how it went", |r| !said(r).is_empty());
    r.row(2, Row::RecentlyAdded).expect("a row");
    let repair = Some(StoreRepair::default());
    assert_eq!(said(&r), [LibraryEvent::StoreRepaired { repair }]);
}
