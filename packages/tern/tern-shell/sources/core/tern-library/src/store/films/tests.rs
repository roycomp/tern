// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions and the collections shown, on scratch files (invented titles only):
//! one film in three files of two groups, a film in two parts, a collection with two of its
//! films on the box and one with one, a film matched to nothing.

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::sqlite::Connection;
use crate::store::meta::{CollectionRecord, PictureRef, TitleRecord};
use crate::store::{Kind, MIGRATIONS, PlaceId};
use crate::testutil::{Scratch, no_sqlite};
use std::path::Path;

const NOW: i64 = 1_900_000_000;
const DAY: i64 = 24 * 3600;
const LOFT: i64 = 9001;
const LONE: i64 = 9002;

fn add(lib: &mut Library, place: PlaceId, rel: &str, seen: i64) -> FileId {
    let id = lib
        .add_file(place, rel.as_bytes(), 1000, 0, seen)
        .expect("add");
    lib.put_recognised(id, &recognise(rel, PlaceKind::Auto))
        .expect("recognised");
    id
}

/// A film's details as TMDB would give them: its id, title, release date, collection.
fn record(tmdb: i64, title: &str, date: &str, collection: Option<(i64, &str)>) -> TitleRecord {
    TitleRecord {
        tmdb,
        title: title.into(),
        year: date.get(..4).and_then(|y| y.parse().ok()),
        date: Some(date.into()),
        genres: vec![format!("Genre of {title}")],
        poster: Some(PictureRef {
            path: format!("/p{tmdb}.jpg"),
            size: "w342",
        }),
        collection: collection.map(|(id, name)| CollectionRecord {
            tmdb: id,
            name: name.into(),
            poster: Some(PictureRef {
                path: format!("/c{id}.jpg"),
                size: "w342",
            }),
            backdrop: None,
        }),
        ..TitleRecord::default()
    }
}

/// The files, each `(name, first seen)`.
const FILES: [(&str, i64); 10] = [
    ("Ten Lanterns (1999).mkv", 1),
    ("Loft One (2001).mkv", 2),
    ("Quiet Meadow (2004).mkv", 3),
    ("Ten Lanterns [tmdbid-601].mkv", 4),
    ("Ten Lanterns (1999) - Extended 2160p.mkv", 5),
    ("Loft Two (2004).mkv", 6),
    ("Lone Harbour (2010).mkv", 7),
    ("Paper Boat (2011) cd1.mkv", 8),
    ("Paper Boat (2011) cd2.mkv", 9),
    ("Nobody Knows Me (1990).mkv", 10),
];

/// The library of [`FILES`], every group matched as its name says (the last one matched to
/// nothing); the files' ids in [`FILES`]' order.
fn library(s: &Scratch) -> (Library, Vec<FileId>) {
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    let ids = FILES
        .iter()
        .map(|(rel, seen)| add(&mut lib, place, rel, *seen))
        .collect();
    for task in lib.groups_to_match(NOW, "en-US", 20).expect("tasks") {
        let r = match task.name.as_str() {
            "Ten Lanterns" => record(601, "Ten Lanterns", "1999-03-01", None),
            "Loft One" => record(
                611,
                "Loft One",
                "2001-05-01",
                Some((LOFT, "Loft Collection")),
            ),
            "Loft Two" => record(
                612,
                "Loft Two",
                "2004-06-01",
                Some((LOFT, "Loft Collection")),
            ),
            "Lone Harbour" => record(
                621,
                "Lone Harbour",
                "2010-01-01",
                Some((LONE, "Harbour Collection")),
            ),
            "Quiet Meadow" => record(602, "Quiet Meadow", "2004-02-01", None),
            "Paper Boat" => record(603, "Paper Boat", "2011-04-02", None),
            _ => {
                lib.set_unmatched(task.id, NOW).expect("unmatched");
                continue;
            }
        };
        let t = lib
            .put_title(TitleKind::Film, &r, "en-US", NOW)
            .expect("title");
        lib.set_matched(task.id, t, NOW).expect("matched");
    }
    (lib, ids)
}

/// What an entry is called: a film's file name, or the collection's name and its films.
fn said(e: &Entry) -> String {
    match e {
        Entry::Film(i) => name_of(i),
        Entry::Collection(c) => format!("[{} {}]", c.name, c.films),
    }
}

#[test]
fn a_film_s_files_are_one_entry_with_its_versions_and_parts_stay_apart() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-versions");
    let (mut lib, ids) = library(&s);
    let recent = lib.recent_films(50).expect("recent");
    assert_eq!(
        recent.iter().map(said).collect::<Vec<_>>(),
        [
            "Nobody Knows Me (1990)",
            "Paper Boat (2011) cd2",
            "Paper Boat (2011) cd1",
            "Lone Harbour (2010)",
            "[Loft Collection 2]",
            // the newest of its files places it; the first version stands for it
            "Ten Lanterns (1999)",
            "Quiet Meadow (2004)",
        ]
    );
    let Entry::Film(lanterns) = &recent[5] else {
        panic!("a film");
    };
    assert_eq!(lanterns.file, ids[0]);
    let v: Vec<(FileId, &str, Option<&str>)> = lanterns
        .versions
        .iter()
        .map(|v| (v.file, v.label.as_str(), v.edition.as_deref()))
        .collect();
    assert_eq!(
        v,
        [
            (ids[0], "Ten Lanterns (1999)", None),
            (ids[3], "Ten Lanterns [tmdbid-601]", None),
            (ids[4], "Extended 2160p", Some("Extended")),
        ]
    );
    assert_eq!(lanterns.versions[2].tags, ["2160p"]);
    // a part is no version; a film alone has none listed
    for e in &recent[..4] {
        let Entry::Film(i) = e else { panic!("a film") };
        assert!(i.versions.is_empty(), "{}", name_of(i));
        assert_eq!(i.collection, None);
    }
    // one item asked by its id has its versions too, whichever it is
    let (one, _) = lib.item(ids[4]).expect("read").expect("there");
    assert_eq!(one.versions.len(), 3);
    // the full list by title: each film once, the collection at its own name
    let list = lib.film_list(Order::Title, 100).expect("list").0;
    assert_eq!(
        list.iter().map(said).collect::<Vec<_>>(),
        [
            "[Loft Collection 2]",
            "Lone Harbour (2010)",
            "Nobody Knows Me (1990)",
            "Paper Boat (2011) cd1",
            "Paper Boat (2011) cd2",
            "Quiet Meadow (2004)",
            "Ten Lanterns (1999)",
        ]
    );
    // by year: the collection where its newest film is
    let list = lib.film_list(Order::Year, 100).expect("list").0;
    assert_eq!(
        list.iter().map(said).collect::<Vec<_>>(),
        [
            "Paper Boat (2011) cd1",
            "Paper Boat (2011) cd2",
            "Lone Harbour (2010)",
            "[Loft Collection 2]",
            "Quiet Meadow (2004)",
            "Ten Lanterns (1999)",
            "Nobody Knows Me (1990)",
        ]
    );
    // the list's length and whether there is more: 7 entries
    let (two, more) = lib.film_list(Order::Title, 2).expect("list");
    assert_eq!((two.len(), more), (2, true));
    let (seven, more) = lib.film_list(Order::Title, 7).expect("list");
    assert_eq!((seven.len(), more), (7, false));
    let (_, more) = lib.film_list(Order::Year, 6).expect("list");
    assert!(more);
}

#[test]
fn the_version_played_last_stands_for_the_film_and_marks_stay_per_file() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-played");
    let (mut lib, ids) = library(&s);
    let lanterns = |lib: &mut Library| {
        lib.film_list(Order::Title, 100)
            .expect("list")
            .0
            .into_iter()
            .find_map(|e| match e {
                Entry::Film(i) if name_of(&i).starts_with("Ten Lanterns") => Some(i),
                _ => None,
            })
            .expect("the film")
    };
    // the extended cut started: it stands for the film, in progress
    lib.save_progress(ids[4], 600_000, Some(9_000_000), NOW)
        .expect("progress");
    let film = lanterns(&mut lib);
    assert_eq!(film.file, ids[4]);
    assert_eq!(film.state.position_ms, 600_000);
    let resume = lib.resume_films(10).expect("resume");
    assert_eq!(resume.iter().map(|i| i.file).collect::<Vec<_>>(), [ids[4]]);
    assert_eq!(resume[0].versions.len(), 3);
    // then the plain one watched to its end: the film is watched, out of the films in
    // progress, while the extended cut keeps its own resume point
    lib.set_watched(ids[0], true, NOW + 10).expect("watched");
    let film = lanterns(&mut lib);
    assert_eq!(film.file, ids[0]);
    assert!(film.state.watched);
    assert!(lib.resume_films(10).expect("resume").is_empty());
    assert_eq!(lib.state(ids[4]).expect("state").position_ms, 600_000);
    let extended = film
        .versions
        .iter()
        .find(|v| v.file == ids[4])
        .expect("listed");
    assert_eq!(extended.state.position_ms, 600_000);
    assert!(!extended.state.watched);
    // the extended cut resumed: in progress again, as that version
    lib.save_progress(ids[4], 700_000, None, NOW + 20)
        .expect("progress");
    let resume = lib.resume_films(10).expect("resume");
    assert_eq!(resume.iter().map(|i| i.file).collect::<Vec<_>>(), [ids[4]]);
    // a film of a collection in progress is the film, never the collection, and says it
    lib.save_progress(ids[1], 300_000, None, NOW + 30)
        .expect("progress");
    let resume = lib.resume_films(10).expect("resume");
    assert_eq!(
        resume.iter().map(|i| i.file).collect::<Vec<_>>(),
        [ids[1], ids[4]]
    );
    assert_eq!(
        resume[0].collection,
        Some(CollectionRef {
            tmdb: LOFT,
            name: "Loft Collection".into()
        })
    );
}

#[test]
fn a_collection_s_films_in_release_order_and_the_one_it_plays() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-collection");
    let (mut lib, ids) = library(&s);
    let (c, films) = lib.collection_films(LOFT).expect("read").expect("shown");
    assert_eq!(
        (c.name.as_str(), c.films, c.parts),
        ("Loft Collection", 2, None)
    );
    assert_eq!(c.genres, ["Genre of Loft One", "Genre of Loft Two"]);
    assert!(c.poster.is_some());
    assert_eq!(
        films.iter().map(|f| f.file).collect::<Vec<_>>(),
        [ids[1], ids[5]]
    );
    // one film on the box: not shown
    assert_eq!(lib.collection_films(LONE).expect("read"), None);
    assert_eq!(lib.collection_pick(LONE).expect("read"), None);
    // nothing played: the first; the first watched: the next; one in progress: that one
    assert_eq!(
        lib.collection_pick(LOFT).expect("pick").map(|i| i.file),
        Some(ids[1])
    );
    lib.set_watched(ids[1], true, NOW).expect("watched");
    assert_eq!(
        lib.collection_pick(LOFT).expect("pick").map(|i| i.file),
        Some(ids[5])
    );
    lib.save_progress(ids[1], 120_000, None, NOW + 5)
        .expect("progress");
    assert_eq!(
        lib.collection_pick(LOFT).expect("pick").map(|i| i.file),
        Some(ids[1])
    );
    // a search's films: the collection in its films' place, once
    let shown = lib.shown_collections().expect("shown");
    let found = [ids[5], ids[2], ids[1]];
    assert_eq!(
        lib.film_entries(&shown, &found)
            .expect("entries")
            .iter()
            .map(said)
            .collect::<Vec<_>>(),
        ["[Loft Collection 2]", "Quiet Meadow (2004)"]
    );
    // a film of it gone missing: the collection isn't shown any more
    lib.set_missing(ids[5], NOW).expect("missing");
    assert_eq!(lib.collection_films(LOFT).expect("read"), None);
    let recent = lib.recent_films(50).expect("recent");
    assert!(recent.iter().map(said).any(|n| n == "Loft One (2001)"));
    assert!(!recent.iter().any(|e| matches!(e, Entry::Collection(_))));
}

#[test]
fn a_collection_s_details_are_fetched_once_and_kept() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-fetch");
    let (mut lib, _) = library(&s);
    let since = NOW - 150 * DAY;
    // only the shown collection is due
    assert_eq!(lib.collections_to_fetch("en-US", since, 10), Ok(vec![LOFT]));
    let details = CollectionDetails {
        tmdb: LOFT,
        name: "The Loft Films".into(),
        overview: Some("Three films in one house.".into()),
        poster: None,
        backdrop: Some(PictureRef {
            path: "/cb.jpg".into(),
            size: "original",
        }),
        logo: None,
        parts: 3,
    };
    lib.put_collection(&details, "en-US", NOW).expect("kept");
    assert_eq!(lib.collections_to_fetch("en-US", since, 10), Ok(vec![]));
    let (c, _) = lib.collection_films(LOFT).expect("read").expect("shown");
    assert_eq!(c.name, "The Loft Films");
    assert_eq!(c.overview.as_deref(), Some("Three films in one house."));
    assert_eq!(c.parts, Some(3));
    // the film's poster kept where the details gave none; their backdrop taken
    assert!(c.poster.is_some() && c.backdrop.is_some());
    // a film fetched again doesn't undo what the collection's own details said
    let again = record(
        611,
        "Loft One",
        "2001-05-01",
        Some((LOFT, "Loft Collection")),
    );
    lib.put_title(TitleKind::Film, &again, "en-US", NOW + 1)
        .expect("title");
    let (c, _) = lib.collection_films(LOFT).expect("read").expect("shown");
    assert_eq!(c.name, "The Loft Films");
    // due again when old, or in another language
    assert_eq!(
        lib.collections_to_fetch("en-US", NOW + 1, 10),
        Ok(vec![LOFT])
    );
    assert_eq!(lib.collections_to_fetch("de-DE", since, 10), Ok(vec![LOFT]));
    // an answer TMDB had nothing for: not asked again until due
    lib.collection_failed(LOFT, "de-DE", NOW + 2)
        .expect("failed");
    assert_eq!(lib.collections_to_fetch("de-DE", since, 10), Ok(vec![]));
    let (c, _) = lib.collection_films(LOFT).expect("read").expect("shown");
    assert_eq!(c.overview.as_deref(), Some("Three films in one house."));
    // a film fetched again without its collection leaves it: not shown any more
    let alone = record(612, "Loft Two", "2004-06-01", None);
    lib.put_title(TitleKind::Film, &alone, "en-US", NOW + 3)
        .expect("title");
    assert_eq!(lib.collection_films(LOFT).expect("read"), None);
    // the collection's pictures are named: kept while unused rows are dropped
    lib.drop_unused_pictures(&[]).expect("dropped");
    let named = lib
        .stmt("SELECT count(*) FROM collections c JOIN pictures p ON p.id = c.backdrop")
        .expect("statement")
        .query_one(&[], |r| r.int(0))
        .expect("read");
    assert_eq!(named, Some(1));
}

/// Schema 16: a library of schema 15 gets its collections table, and every matched film is
/// due to be fetched again (for its collection), a show not.
#[test]
fn schema_16_fetches_every_film_again_for_its_collection() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-v16");
    {
        let (mut lib, _) = library(&s);
        let place = lib.place(Path::new("/m")).expect("place");
        add(
            &mut lib,
            place,
            "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
            11,
        );
        for task in lib.groups_to_match(NOW, "en-US", 20).expect("tasks") {
            let show = TitleRecord {
                tmdb: 701,
                title: "Harbour Lights".into(),
                ..TitleRecord::default()
            };
            let t = lib
                .put_title(TitleKind::Show, &show, "en-US", NOW)
                .expect("title");
            lib.set_matched(task.id, t, NOW).expect("matched");
        }
        assert_eq!(
            lib.groups_to_match(NOW, "en-US", 20).map(|t| t.len()),
            Ok(0)
        );
    }
    Connection::open_writable(&s.0)
        .expect("open")
        .execute_batch(
            "DROP TABLE runtimes; DROP TABLE air_times;
             DROP TABLE waiting_marks; DROP TABLE waiting_choices;
             DROP TABLE collections;
             DROP INDEX titles_by_collection;
             ALTER TABLE titles DROP COLUMN collection;
             PRAGMA user_version = 15;",
        )
        .expect("schema 15");
    let mut lib = Library::open(&s.0).expect("migrated");
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    let due = lib.groups_to_match(NOW + 1, "en-US", 20).expect("tasks");
    let mut names: Vec<&str> = due.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "Loft One",
            "Loft Two",
            "Lone Harbour",
            "Paper Boat",
            "Quiet Meadow",
            "Ten Lanterns",
            "Ten Lanterns"
        ]
    );
    assert!(due.iter().all(|t| t.kind == TitleKind::Film));
    // nothing shown until the films' details name their collections again
    assert!(
        !lib.recent_films(50)
            .expect("recent")
            .iter()
            .any(|e| matches!(e, Entry::Collection(_)))
    );
    assert_eq!(
        lib.list(Kind::Films, Order::Title, 100).map(|l| l.len()),
        Ok(10)
    );
}

/// A row reads what it shows: its files a page at a time, a title's versions and credits for
/// each entry it keeps, never the whole library.
#[test]
fn a_row_reads_in_proportion_to_its_length_not_the_library() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-reads");
    let mut lib = Library::open(&s.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    const FILMS: usize = 300;
    for k in 0..FILMS {
        let rel = format!("Film {k:03} (2000).mkv");
        add(&mut lib, place, &rel, i64::try_from(k).expect("small"));
    }
    for task in lib.groups_to_match(NOW, "en-US", FILMS).expect("tasks") {
        let k: i64 = task
            .name
            .trim_start_matches("Film ")
            .parse()
            .expect("a number");
        let r = record(1000 + k, &task.name, "2000-01-01", None);
        let title = lib
            .put_title(TitleKind::Film, &r, "en-US", NOW)
            .expect("title");
        lib.set_matched(task.id, title, NOW).expect("matched");
    }
    let limit = 5;
    lib.reads = crate::store::Reads::default();
    let recent = lib.recent_films(limit).expect("recent");
    assert_eq!(recent.len(), limit);
    let r = lib.reads;
    assert!(r.rows <= 2 * limit + 16, "{r:?}");
    assert!(r.titles <= limit && r.credits <= limit, "{r:?}");
    // the films in progress
    for k in 0..20_i64 {
        lib.save_progress(FileId(k + 1), 60_000, None, NOW + k)
            .expect("progress");
    }
    lib.reads = crate::store::Reads::default();
    assert_eq!(lib.resume_films(limit).expect("resume").len(), limit);
    let r = lib.reads;
    assert!(r.rows <= 2 * limit + 16 && r.titles <= 2 * limit, "{r:?}");
    assert!(r.credits <= limit, "{r:?}");
    // the list reads every file once, but versions and credits only for what it keeps
    lib.reads = crate::store::Reads::default();
    let (list, more) = lib.film_list(Order::Added, 10).expect("list");
    assert_eq!((list.len(), more), (10, true));
    let r = lib.reads;
    assert!(r.rows <= 20 && r.titles == 0 && r.credits <= 10, "{r:?}");
}

/// The versions' lengths: only the files of films with two or more versions are to be
/// probed (not a film alone, a part, a film matched to nothing); a length kept fills its
/// version while the file stays as it was read, a file changed since is to be probed again
/// and a length read before the change isn't kept; a file with none isn't asked again.
#[test]
fn the_versions_lengths_are_probed_once_per_file_as_it_is() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("films-runtimes");
    let (mut lib, ids) = library(&s);
    let to_probe = lib.versions_to_probe(50).expect("to probe");
    // Ten Lanterns' three files only (Paper Boat's parts are two films of one version each)
    assert_eq!(
        to_probe.iter().map(|v| v.file).collect::<Vec<_>>(),
        [ids[0], ids[3], ids[4]]
    );
    assert_eq!(
        to_probe[2].path,
        Path::new("/m/Ten Lanterns (1999) - Extended 2160p.mkv")
    );
    assert_eq!((to_probe[0].size, to_probe[0].mtime_ns), (1000, 0));
    assert_eq!(lib.versions_to_probe(1).expect("one").len(), 1);

    assert_eq!(lib.put_runtime(ids[0], 1000, 0, Some(5_880_000)), Ok(true));
    assert_eq!(lib.put_runtime(ids[3], 1000, 0, None), Ok(true));
    // read before a change: not kept
    assert_eq!(lib.put_runtime(ids[4], 999, 0, Some(1)), Ok(false));
    assert_eq!(
        lib.versions_to_probe(50)
            .expect("to probe")
            .iter()
            .map(|v| v.file)
            .collect::<Vec<_>>(),
        [ids[4]]
    );
    assert_eq!(lib.put_runtime(ids[4], 1000, 0, Some(7_000_000)), Ok(true));
    assert!(lib.versions_to_probe(50).expect("none").is_empty());
    let item = lib.item(ids[0]).expect("item").expect("there").0;
    let lanterns = lib.with_versions(vec![item]).expect("versions").remove(0);
    assert_eq!(
        lanterns
            .versions
            .iter()
            .map(|v| v.runtime_ms)
            .collect::<Vec<_>>(),
        [Some(5_880_000), None, Some(7_000_000)]
    );
    // the rows' entries carry them too
    let recent = lib.recent_films(50).expect("recent");
    let Some(Entry::Film(row)) = recent.iter().find(|e| said(e) == "Ten Lanterns (1999)") else {
        panic!("Ten Lanterns in the row");
    };
    assert_eq!(row.versions[2].runtime_ms, Some(7_000_000));

    // the extended file replaced: probed again, its old length no longer said
    lib.update_file(ids[4], 2000, 5).expect("changed");
    assert_eq!(
        lib.versions_to_probe(50)
            .expect("to probe")
            .iter()
            .map(|v| (v.file, v.size, v.mtime_ns))
            .collect::<Vec<_>>(),
        [(ids[4], 2000, 5)]
    );
    let item = lib.item(ids[0]).expect("item").expect("there").0;
    let lanterns = lib.with_versions(vec![item]).expect("versions").remove(0);
    assert_eq!(lanterns.versions[2].runtime_ms, None);
    // a file missing isn't probed
    lib.set_missing(ids[4], NOW).expect("missing");
    assert!(lib.versions_to_probe(50).expect("none").is_empty());
}
