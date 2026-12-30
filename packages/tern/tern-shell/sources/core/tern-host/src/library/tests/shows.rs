// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show as a whole: opened from an episode's item (what a TV row gives for a show), marked,
//! its resume points cleared and taken out by the item its `Episodes` answer carries.

use super::*;
use tern_api::library::{Item, ItemKind};

/// A show with specials, two seasons and an episode known by its date only.
fn whole_show() -> Fs {
    let fs = seasons();
    fs.add(
        "/media/network/tv/Harbour Lights/Harbour Lights 2021.03.14.mkv",
        900_000_000,
    );
    fs
}

/// Every season of [`whole_show`], its episodes all watched or none.
fn all(watched: bool) -> Vec<Watched> {
    vec![
        (Some(0), vec![watched]),
        (Some(1), vec![watched; 2]),
        (Some(2), vec![watched]),
        (None, vec![watched]),
    ]
}

impl Rig {
    /// TV's row, its items alone.
    fn tv(&mut self, row: Row) -> Vec<Item> {
        self.row(row, Kind::Shows).0.expect("a row")
    }

    /// The show opened from the item "Recently added" gives for it: that item, and the
    /// answer to its episodes.
    fn opened(&mut self) -> (Item, Box<ShowEpisodes>) {
        let row = self.tv(Row::RecentlyAdded);
        assert_eq!(row.len(), 1, "one item for the show");
        let item = row[0].clone();
        assert_eq!(item.kind(), ItemKind::Episode);
        let show = self.show(item.show.expect("its show")).expect("the show");
        (item, show)
    }

    /// Resume points in the special, in season 2 and in the episode known by its date.
    fn begin_three(&mut self, show: &ShowEpisodes) {
        for season in [0, 2, 3] {
            let item = show.seasons[season].episodes[0].id;
            let (path, _) = self.resolve(item).expect("its file");
            self.host.save(Save {
                path,
                item: Some(item),
                recording: Recording::Resume(Duration::from_secs(600)),
                duration: None,
                first: false,
            });
            assert!(self.item_told(item).state.resume.is_some());
        }
        assert_eq!(self.tv(Row::Resume).len(), 3);
    }

    /// Asks `r`, a mark on the show, and waits for its end: the episodes told, one by one.
    fn marks(&mut self, r: LibraryRequest, show: &Item) -> Vec<Item> {
        self.heard.clear();
        self.host.ask(r).expect("asked");
        let changed = LibraryEvent::EpisodesChanged {
            show: show.show.expect("a show"),
        };
        assert!(self.told(&changed));
        assert!(self.told(&LibraryEvent::RowChanged {
            row: Row::Resume,
            kind: Kind::Shows
        }));
        assert!(self.told(&LibraryEvent::ItemChanged { item: show.clone() }));
        self.items_told()
    }

    /// The items told changed since `heard` was cleared.
    fn items_told(&self) -> Vec<Item> {
        self.heard
            .iter()
            .filter_map(|n| match n {
                LibraryNote::Event(LibraryEvent::Item { item }, _) => Some(item.clone()),
                LibraryNote::Event(..)
                | LibraryNote::Resolved { .. }
                | LibraryNote::Follows { .. } => None,
            })
            .collect()
    }
}

/// The show's `Episodes` answer carries the show's own item, whatever item it was opened
/// from: marked by it, every episode is (the specials and the one known by its date too),
/// their resume points go and nothing is left to continue; the row's item is one episode.
#[test]
fn a_show_opened_from_a_row_is_marked_whole() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut r = Rig::start(config(&scratch, &whole_show()));
    r.scanned();
    let (recent, show) = r.opened();
    let sid = recent.show.expect("its show");
    let listed = r.all(Kind::Shows, Sort::Title).expect("shows").items;
    assert_eq!(show.item, listed[0]);
    assert_ne!(show.item.id, recent.id);
    assert_eq!(r.seasons_of(sid), Ok(all(false)));

    // the row's own item: that episode alone
    r.host
        .ask(LibraryRequest::SetWatched {
            item: recent.id,
            watched: true,
        })
        .expect("asked");
    assert!(r.item_told(recent.id).state.watched);
    let marked = r.seasons_of(sid).expect("its seasons");
    let count = marked.iter().flat_map(|(_, w)| w).filter(|w| **w).count();
    assert_eq!(count, 1);

    // the show's: watched
    r.begin_three(&show);
    let mark = |watched| LibraryRequest::SetWatched {
        item: show.item.id,
        watched,
    };
    let told = r.marks(mark(true), &show.item);
    assert_eq!(told.len(), 5);
    assert!(
        told.iter()
            .all(|i| i.state.watched && i.state.resume.is_none())
    );
    assert_eq!(r.seasons_of(sid), Ok(all(true)));
    assert_eq!(r.tv(Row::Resume), []);
    assert_eq!(r.tv(Row::Continue), []);
    // nothing left: the first again
    let first = show.seasons[0].episodes[0].id;
    let (_, next) = r.resolve_item(show.item.id).expect("the next episode");
    assert_eq!((next.id, next.state.resume), (first, None));

    // and not watched, as it was: nothing to continue either
    let told = r.marks(mark(false), &show.item);
    assert_eq!(told.len(), 5);
    assert_eq!(r.seasons_of(sid), Ok(all(false)));
    assert_eq!(r.tv(Row::Resume), []);
    assert_eq!(r.tv(Row::Continue), []);
    let (_, next) = r.resolve_item(show.item.id).expect("the next episode");
    assert_eq!(next.id, first);

    // the resume points of all of it, the marks left as they are
    r.begin_three(&show);
    let clear = LibraryRequest::ClearResume { item: show.item.id };
    let told = r.marks(clear, &show.item);
    assert_eq!(told.len(), 5);
    assert!(told.iter().all(|i| i.state.resume.is_none()));
    assert_eq!(r.tv(Row::Resume), []);
}

/// A request for the whole show is one transaction: one episode the store refuses, and none
/// is marked, cleared or removed, nor said changed.
#[test]
fn a_show_is_all_or_nothing() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut r = Rig::start(config(&scratch, &whole_show()));
    r.scanned();
    let (recent, show) = r.opened();
    let sid = recent.show.expect("its show");
    r.begin_three(&show);
    let begun = r.show(sid).expect("the show");
    // the last one the core comes to, which has a resume point or not
    let last = |of: &dyn Fn(&Item) -> bool| {
        let eps = begun.seasons.iter().flat_map(|s| &s.episodes);
        eps.filter(|e| of(e)).map(|e| e.id.0).max().expect("one")
    };
    let (any, resumed) = (last(&|_| true), last(&|e| e.state.resume.is_some()));
    let item = show.item.id;
    let other = beside(&scratch);
    for (on, row, ask) in [
        (
            "INSERT ON user_state",
            format!("NEW.file = {any}"),
            LibraryRequest::SetWatched {
                item,
                watched: true,
            },
        ),
        (
            "UPDATE ON user_state",
            format!("NEW.file = {resumed}"),
            LibraryRequest::ClearResume { item },
        ),
        (
            "DELETE ON files",
            format!("OLD.id = {any}"),
            LibraryRequest::Remove { item },
        ),
    ] {
        other
            .execute_batch(&format!(
                "CREATE TRIGGER stuck BEFORE {on} WHEN {row} \
                 BEGIN SELECT RAISE(ABORT, 'stuck'); END"
            ))
            .expect("the trigger");
        r.heard.clear();
        let refusal = r.refused(ask.clone());
        assert!(matches!(refusal, LibraryError::Store { .. }), "{refusal:?}");
        assert_eq!(r.items_told(), [], "{ask:?}");
        assert_eq!(r.show(sid).as_ref(), Ok(&begun), "{ask:?}");
        other.execute_batch("DROP TRIGGER stuck").expect("dropped");
    }
    // the store well again: all of it
    let told = r.marks(
        LibraryRequest::SetWatched {
            item,
            watched: true,
        },
        &show.item,
    );
    assert_eq!(told.len(), 5);
    assert_eq!(r.seasons_of(sid), Ok(all(true)));
}

/// The show taken out by its answered item: every episode of it, out of every row and the
/// list, and nothing of it to play or mark; the files stay, found again by the next scan.
#[test]
fn a_show_opened_from_a_row_is_removed_whole() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = whole_show();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let (recent, show) = r.opened();
    let sid = recent.show.expect("its show");
    r.begin_three(&show);
    let item = show.item.id;
    r.heard.clear();
    r.host.ask(LibraryRequest::Remove { item }).expect("asked");
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Shows }));
    for row in [Row::RecentlyAdded, Row::Continue, Row::Resume] {
        assert_eq!(r.tv(row), [], "{row:?}");
    }
    let shows = r.all(Kind::Shows, Sort::Title).expect("shows").items;
    assert_eq!(shows, []);
    assert_eq!(r.show(sid), Err(LibraryError::NoSuchItem));
    assert_eq!(r.resolve(item), Err(LibraryError::NoSuchItem));
    assert_eq!(r.resolve(recent.id), Err(LibraryError::NoSuchItem));
    for ask in [
        LibraryRequest::SetWatched {
            item,
            watched: true,
        },
        LibraryRequest::ClearResume { item },
        LibraryRequest::Remove { item },
    ] {
        assert_eq!(r.refused(ask), LibraryError::NoSuchItem);
    }
    assert_eq!(fs.lock().files.len(), 5);
    r.heard.clear();
    r.host.scan();
    assert_eq!(r.scanned().new, 5);
    let (_, show) = r.opened();
    assert!(matches!(show.item.title, Title::Show { episodes: 5, .. }));
}
