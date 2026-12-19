// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions and collections on the library's threads
//! (docs/decisions/0018-versions-and-collections.md), with a scratch store matched through
//! a connection of the test's own (made-up titles and ids): each film once in the rows and
//! the list with its versions, the version played last standing for it, a collection with
//! two films on the box in their place and one with one not shown, the films in progress
//! as films, a collection's films and the one its `Play` opens, and what is refused of it.

use super::*;
use crate::api::library as conv;
use tern_api::library::{Details, Item, ItemId, SearchEntry, SearchQuery, TmdbSearch};
use tern_library::store::meta::{CollectionRecord, TitleKind, TitleRecord};

const NOW: i64 = 1_800_000_000;

fn films() -> Fs {
    Fs::with(&[
        ("/media/videos/Lantern Bay (2012).mkv", 3_000_000_000),
        (
            "/media/videos/Lantern Bay (2012) - Extended.mkv",
            4_000_000_000,
        ),
        ("/media/videos/Loft (2008).mkv", 2_000_000_000),
        ("/media/videos/Loft Returns (2011).mkv", 2_000_000_000),
        ("/media/videos/Harbour Dawn (2015).mkv", 2_000_000_000),
        ("/media/videos/Paper Boat (2009).mkv", 2_000_000_000),
    ])
}

/// Every film matched as a TMDB round leaves it: "Lantern Bay"'s two files one film, two
/// films of "The Loft Trilogy" (900) and one of "The Harbour Saga" (901).
fn match_all(scratch: &Scratch) {
    let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
    let collection = |tmdb, name: &str| {
        Some(CollectionRecord {
            tmdb,
            name: name.into(),
            poster: None,
            backdrop: None,
        })
    };
    for t in lib.groups_to_match(NOW, "en-US", 20).expect("groups") {
        let (tmdb, date, collection) = match t.name.as_str() {
            "Lantern Bay" => (51, "2012-05-01", None),
            "Loft" => (52, "2008-03-01", collection(900, "The Loft Trilogy")),
            "Loft Returns" => (53, "2011-03-01", collection(900, "The Loft Trilogy")),
            "Harbour Dawn" => (54, "2015-08-01", collection(901, "The Harbour Saga")),
            "Paper Boat" => (55, "2009-01-01", None),
            other => panic!("not one of the films: {other}"),
        };
        let rec = TitleRecord {
            tmdb,
            imdb: None,
            title: t.name.clone(),
            original_title: None,
            year: date.get(..4).and_then(|y| y.parse().ok()),
            date: Some(date.into()),
            overview: None,
            runtime: Some(100),
            genres: vec!["Drama".into()],
            certification: None,
            poster: None,
            backdrop: None,
            logo: None,
            cast: Vec::new(),
            directors: Vec::new(),
            writers: Vec::new(),
            collection,
        };
        let title = lib
            .put_title(TitleKind::Film, &rec, "en-US", NOW)
            .expect("title");
        lib.set_matched(t.id, title, NOW).expect("matched");
    }
}

fn details(i: &Item) -> &Details {
    i.details.as_deref().expect("details")
}

impl Rig {
    fn details_of(&mut self, item: ItemId) -> Result<Item, LibraryError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Details { id, item })
            .expect("asked");
        self.wait("details", |n| match n {
            LibraryNote::Event(LibraryEvent::Details { id: i, details, .. }, _) if *i == id => {
                Some(details.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
        })
    }
}

#[test]
fn a_film_s_versions_and_its_collection_in_the_rows_lists_and_details() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut r = Rig::start(config(&scratch, &films()));
    r.scanned();
    match_all(&scratch);
    let file_at = |path: &str| {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        lib.file_at(Path::new(path))
            .ok()
            .flatten()
            .expect("the file")
    };
    let plain = file_at("/media/videos/Lantern Bay (2012).mkv");
    let extended = file_at("/media/videos/Lantern Bay (2012) - Extended.mkv");
    let loft = conv::collection_item_id(900);

    // the list by title: each film once, the collection at its own name, the lone film of
    // its collection as itself
    let list = r.all(Kind::Films, Sort::Title).expect("a list");
    assert_eq!(
        titles(&list.items),
        [
            "Harbour Dawn",
            "Lantern Bay",
            "Paper Boat",
            "The Loft Trilogy"
        ]
    );
    let bay = &list.items[1];
    assert_eq!(
        bay.id,
        conv::item_id(plain),
        "never played: the first in order"
    );
    let labels: Vec<&str> = bay.versions().iter().map(|v| v.label.as_str()).collect();
    assert_eq!(labels, ["Lantern Bay (2012)", "Extended"]);
    assert_eq!(bay.versions()[1].edition.as_deref(), Some("Extended"));
    let entry = &list.items[3];
    assert_eq!(entry.id, loft);
    let c = entry.collection().expect("a collection's entry");
    assert_eq!((c.tmdb_id, c.films, c.members.len()), (900, 2, 0));
    assert_eq!(details(entry).genres, ["Drama"]);
    assert!(list.items[0].collection().is_none());
    assert_eq!(details(&list.items[0]).in_collection, None);

    // the extended version played: it stands for the film, the plain one keeps its own state
    {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        lib.save_progress(extended, 600_000, Some(7_800_000), NOW)
            .expect("saved");
    }
    let (recent, files) = r.row(Row::RecentlyAdded, Kind::Films);
    let recent = recent.expect("a row");
    assert_eq!(titles(&recent).len(), 4, "{:?}", titles(&recent));
    let bay = recent
        .iter()
        .find(|i| titles(std::slice::from_ref(i)) == ["Lantern Bay"])
        .expect("the film");
    assert_eq!(bay.id, conv::item_id(extended));
    assert_eq!(bay.state.resume, Some(Duration::from_secs(600)));
    assert_eq!(bay.versions()[0].state.resume, None);
    assert_eq!(bay.versions()[1].runtime, Some(Duration::from_secs(7_800)));
    assert!(
        files.iter().all(|(i, _)| *i != loft),
        "an entry has no file"
    );
    // the plain one played through the worker: it stands for the film now, every row of
    // films said changed
    r.host.save(Save {
        path: PathBuf::from("/media/videos/Lantern Bay (2012).mkv"),
        item: Some(conv::item_id(plain)),
        recording: Recording::Resume(Duration::from_secs(60)),
        duration: Some(Duration::from_secs(6000)),
        first: true,
    });
    let told = r.item_told(conv::item_id(plain));
    assert_eq!(told.versions().len(), 2);
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Films }));
    let (recent, _) = r.row(Row::RecentlyAdded, Kind::Films);
    assert!(
        recent
            .expect("a row")
            .iter()
            .any(|i| i.id == conv::item_id(plain))
    );
    // played again: the extended one
    {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        lib.save_progress(extended, 600_000, Some(7_800_000), NOW + 10)
            .expect("saved");
    }
    // the films in progress: the film, not a collection
    let (resume, _) = r.row(Row::Resume, Kind::Films);
    assert_eq!(titles(&resume.expect("a row")), ["Lantern Bay"]);
    let (cont, _) = r.row(Row::Continue, Kind::Films);
    assert_eq!(cont.expect("a row")[0].id, conv::item_id(extended));

    // the collection's films in release order, each naming its entry
    let entry = r.details_of(loft).expect("the collection");
    let members = &entry.collection().expect("a collection").members;
    assert_eq!(titles(members), ["Loft", "Loft Returns"]);
    assert!(
        members
            .iter()
            .all(|m| details(m).in_collection == Some(loft))
    );
    // a version's details: the film with its versions
    let v = r.details_of(conv::item_id(plain)).expect("the version");
    assert_eq!(v.versions().len(), 2);
    // the entry plays its first film not watched; its marks are its films'
    let (path, playing) = r.resolve_item(loft).expect("a film");
    assert_eq!(path, Path::new("/media/videos/Loft (2008).mkv"));
    assert_eq!(titles(&[playing]), ["Loft"]);
    assert_eq!(
        r.refused(LibraryRequest::SetWatched {
            item: loft,
            watched: true
        }),
        LibraryError::NoSuchItem
    );
    assert_eq!(
        r.refused(LibraryRequest::Remove { item: loft }),
        LibraryError::NoSuchItem
    );
    // a collection not shown has no entry
    assert_eq!(
        r.details_of(conv::collection_item_id(901)),
        Err(LibraryError::NoSuchItem)
    );

    // a search finds the collection in its films' place, once
    let id = r.id();
    r.host
        .ask(LibraryRequest::Search {
            id,
            query: SearchQuery::from("loft"),
        })
        .expect("asked");
    let found = r.wait("a search", |n| match n {
        LibraryNote::Event(
            LibraryEvent::Search {
                id: i,
                results: Ok(found),
            },
            _,
        ) if *i == id && found.tmdb != TmdbSearch::Pending => Some(found.clone()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
    });
    let local: Vec<ItemId> = found
        .entries
        .iter()
        .filter_map(|e| match e {
            SearchEntry::Local(i) => Some(i.id),
            SearchEntry::Remote(_) => None,
        })
        .collect();
    assert_eq!(local, [loft]);
}
