// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The store on scratch files under the system's temp folder: its schema, its refusals,
//! the user's state and the rows' queries.

use super::*;
use crate::recognise::recognise;
use crate::sqlite::Connection;
use crate::testutil::{Scratch, no_sqlite};

fn open(s: &Scratch) -> Library {
    Library::open(&s.0).expect("open")
}

/// A file added and recognised as its path says, first seen at `seen`.
fn add(lib: &mut Library, place: PlaceId, rel: &str, mtime_s: i64, seen: i64) -> FileId {
    let id = lib
        .add_file(place, rel.as_bytes(), 1000, mtime_s * 1_000_000_000, seen)
        .expect("add");
    lib.put_recognised(id, &recognise(rel, PlaceKind::Auto))
        .expect("recognised");
    id
}

#[test]
fn a_new_library_has_the_schema_wal_and_tern_s_id() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-new");
    let mut lib = open(&s);
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    assert_eq!(lib.journal_mode().as_deref(), Ok("wal"));
    assert_eq!(lib.pragma_int("PRAGMA application_id"), Ok(APPLICATION_ID));
    assert_eq!(lib.pragma_int("PRAGMA foreign_keys"), Ok(1));
    drop(lib);
    // opened again: nothing to migrate, nothing written
    let mut lib = open(&s);
    assert_eq!(lib.total_changes(), 0);
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
}

#[test]
fn refuses_shares_relative_paths_links_and_strangers() {
    if no_sqlite() {
        return;
    }
    for p in [
        "library.sqlite",
        "/storage/network/films/library.sqlite",
        "/storage/network/library.sqlite",
        "/tmp/../tmp/library.sqlite",
    ] {
        match Library::open(Path::new(p)) {
            Err(Error::Refused { .. }) => {}
            other => panic!("{p}: {:?}", other.err()),
        }
    }
    let missing = std::env::temp_dir().join("tern-library-no-such-folder/library.sqlite");
    assert!(matches!(
        Library::open(&missing),
        Err(Error::Refused { .. })
    ));
    // the database file a symbolic link: not followed
    let target = Scratch::new("store-link-target");
    let link = Scratch::new("store-link");
    std::os::unix::fs::symlink(&target.0, &link.0).expect("link");
    assert!(matches!(Library::open(&link.0), Err(Error::Sqlite(_))));
    assert!(!target.0.exists(), "nothing made through the link");
    // another program's database
    let other = Scratch::new("store-other");
    Connection::open_writable(&other.0)
        .expect("open")
        .execute_batch("CREATE TABLE notes (t TEXT);")
        .expect("table");
    assert_eq!(
        Library::open(&other.0).err(),
        Some(Error::NotOurs { application_id: 0 })
    );
    // a newer program's library is left alone
    let newer = Scratch::new("store-newer");
    drop(open(&newer));
    Connection::open_writable(&newer.0)
        .expect("open")
        .execute_batch("PRAGMA user_version = 99;")
        .expect("version");
    assert_eq!(
        Library::open(&newer.0).err(),
        Some(Error::TooNew {
            found: 99,
            known: MIGRATIONS.len() as i64
        })
    );
}

#[test]
fn places_are_kept_once_with_their_kind() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-places");
    let mut lib = open(&s);
    let a = lib.place(Path::new("/storage/videos")).expect("place");
    let before = lib.total_changes();
    assert_eq!(lib.place(Path::new("/storage/videos")), Ok(a));
    assert_eq!(
        lib.total_changes(),
        before,
        "an existing place costs no write"
    );
    let b = lib.place(Path::new("/var/media/drive")).expect("place");
    assert_ne!(a, b);
    let f = add(&mut lib, b, "Harbour Lights S01E01.mkv", 10, 10);
    assert_eq!(lib.place_kind(b), Ok(PlaceKind::Auto));
    lib.set_place_kind(b, PlaceKind::Shows).expect("kind");
    assert_eq!(lib.place_kind(b), Ok(PlaceKind::Shows));
    // its files are recognised again at the next scan
    let known = lib.known_files(b).expect("known");
    assert_eq!(known.len(), 1);
    assert_eq!((known[0].id, known[0].rules), (f, Some(0)));
    let places = lib.places().expect("places");
    assert_eq!(
        places.iter().map(|p| p.root.clone()).collect::<Vec<_>>(),
        [
            PathBuf::from("/storage/videos"),
            PathBuf::from("/var/media/drive")
        ]
    );
}

#[test]
fn resume_points_and_watched_marks() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-state");
    let mut lib = open(&s);
    let p = lib.place(Path::new("/storage/videos")).expect("place");
    let a = add(&mut lib, p, "Ten Lanterns (1999).mkv", 100, 100);
    let b = add(&mut lib, p, "Quiet Meadow (2004).mkv", 100, 100);
    assert_eq!(lib.state(a), Ok(State::default()));
    lib.save_progress(a, 61_000, Some(5_400_000), 1000)
        .expect("save");
    lib.save_progress(b, 5_000, None, 2000).expect("save");
    let rows = lib.in_progress(10).expect("rows");
    assert_eq!(rows.iter().map(|i| i.file).collect::<Vec<_>>(), [b, a]);
    assert_eq!(rows[1].state.position_ms, 61_000);
    assert_eq!(
        rows[1].path,
        PathBuf::from("/storage/videos/Ten Lanterns (1999).mkv")
    );
    // a later save keeps the duration it doesn't know
    lib.save_progress(a, 62_000, None, 3000).expect("save");
    assert_eq!(
        lib.state(a),
        Ok(State {
            position_ms: 62_000,
            duration_ms: Some(5_400_000),
            watched: false,
            last_played: Some(3000),
            play_count: 0
        })
    );
    // finished: back to the start, watched, counted; out of the resume row
    lib.set_watched(a, true, 4000).expect("watched");
    let st = lib.state(a).expect("state");
    assert_eq!((st.position_ms, st.watched, st.play_count), (0, true, 1));
    assert_eq!(
        lib.in_progress(10)
            .expect("rows")
            .iter()
            .map(|i| i.file)
            .collect::<Vec<_>>(),
        [b]
    );
    lib.set_watched(a, true, 5000).expect("again");
    assert_eq!(lib.state(a).expect("state").play_count, 2);
    // played again: a position of the start keeps the mark, a resume point takes it away
    lib.save_progress(a, 0, None, 5100).expect("save");
    assert!(lib.state(a).expect("state").watched);
    lib.save_progress(a, 2_400_000, None, 5200).expect("save");
    let st = lib.state(a).expect("state");
    assert_eq!((st.position_ms, st.watched), (2_400_000, false));
    assert_eq!(
        lib.in_progress(10)
            .expect("rows")
            .iter()
            .map(|i| i.file)
            .collect::<Vec<_>>(),
        [a, b],
        "back in the resume row, at its front"
    );
    lib.set_watched(a, true, 5300).expect("watched");
    lib.set_watched(a, false, 6000).expect("unwatched");
    let st = lib.state(a).expect("state");
    assert_eq!((st.watched, st.play_count), (false, 3));
    assert_eq!(lib.in_progress(1).expect("rows").len(), 1, "the limit");
    // found by its full path
    assert_eq!(
        lib.file_at(Path::new("/storage/videos/Quiet Meadow (2004).mkv")),
        Ok(Some(b))
    );
    assert_eq!(lib.file_at(Path::new("/storage/videos/none.mkv")), Ok(None));
    assert_eq!(lib.file_at(Path::new("/elsewhere/x.mkv")), Ok(None));
}

#[test]
fn rows_films_shows_and_the_unrecognised() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-rows");
    let mut lib = open(&s);
    let p = lib.place(Path::new("/storage/videos")).expect("place");
    let q = lib.place(Path::new("/var/media/drive")).expect("place");
    // a first scan dates by modified time; a later file by the scan's time
    let old = add(&mut lib, p, "Ten Lanterns (1999) - cd1.avi", 300, 300);
    let old2 = add(&mut lib, p, "Ten Lanterns (1999) - cd2.avi", 300, 300);
    let mid = add(&mut lib, p, "Quiet Meadow (2004).mkv", 500, 500);
    let ed = add(
        &mut lib,
        q,
        "quiet meadow (2004) - Director's Cut.mkv",
        50,
        50,
    );
    let e2 = add(
        &mut lib,
        p,
        "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
        400,
        400,
    );
    let e1 = add(
        &mut lib,
        q,
        "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        100,
        9000,
    );
    let s0 = add(
        &mut lib,
        p,
        "Harbour Lights/Specials/Harbour Lights S00E01.mkv",
        10,
        10,
    );
    let x = add(&mut lib, p, "[Grp] [1080p].mkv", 20, 20);
    let gone = add(&mut lib, p, "Paper Comets (1999).mkv", 600, 600);
    lib.set_missing(gone, 700).expect("missing");

    let recent: Vec<FileId> = lib
        .recently_added(4)
        .expect("rows")
        .iter()
        .map(|i| i.file)
        .collect();
    assert_eq!(recent, [e1, mid, e2, old2]);

    let films = lib.films().expect("films");
    let titles: Vec<(String, Option<u16>, Vec<FileId>)> = films
        .iter()
        .map(|f| {
            (
                f.title.clone(),
                f.year,
                f.files.iter().map(|i| i.file).collect(),
            )
        })
        .collect();
    assert_eq!(
        titles,
        [
            ("Quiet Meadow".to_string(), Some(2004), vec![mid, ed]),
            ("Ten Lanterns".to_string(), Some(1999), vec![old, old2]),
        ]
    );
    let Recognised::Film(f) = &films[1].files[1].what else {
        panic!("a film");
    };
    assert_eq!(f.part, Some(2));

    let shows = lib.shows().expect("shows");
    assert_eq!(shows.len(), 1);
    assert_eq!(shows[0].name, "Harbour Lights");
    assert_eq!(
        shows[0].episodes.iter().map(|i| i.file).collect::<Vec<_>>(),
        [s0, e1, e2]
    );
    assert_eq!(
        shows[0].episodes[1].path,
        PathBuf::from("/var/media/drive/Harbour Lights/Season 1/Harbour Lights S01E01.mkv")
    );

    let others = lib.unrecognised().expect("others");
    assert_eq!(others.iter().map(|i| i.file).collect::<Vec<_>>(), [x]);

    // dropped after staying gone: the file and its state
    lib.save_progress(gone, 1000, None, 650).expect("save");
    assert_eq!(lib.drop_missing(700), Ok(0), "not before its time");
    assert_eq!(lib.drop_missing(701), Ok(1));
    assert_eq!(lib.state(gone), Ok(State::default()));
    assert_eq!(lib.known_files(p).expect("known").len(), 6);
}

#[test]
fn what_is_kept_reads_back_the_same() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-roundtrip");
    let mut lib = open(&s);
    let p = lib.place(Path::new("/storage/videos")).expect("place");
    for rel in [
        "Silver Thread (2015) [imdbid-tt0000680] {tmdb-680} - Final Cut.mkv",
        "Harbour Lights (2005) [tvdbid-79001]/Season 1/Harbour Lights S01E01-E03 Pilot.mkv",
        "Evening Bulletin/Evening Bulletin 2021-03-15 Guests.mkv",
        "[Grp] [1080p].mkv",
    ] {
        let id = add(&mut lib, p, rel, 1, 1);
        let item = lib
            .recently_added(100)
            .expect("rows")
            .into_iter()
            .find(|i| i.file == id)
            .expect("the file");
        assert_eq!(item.what, recognise(rel, PlaceKind::Auto), "{rel}");
    }
}

#[test]
fn a_failed_transaction_leaves_nothing() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-rollback");
    let mut lib = open(&s);
    let p = lib.place(Path::new("/storage/videos")).expect("place");
    let r = lib.transaction(|lib| {
        lib.add_file(p, b"a.mkv", 1, 1, 1)?;
        // the same path again: refused, so the whole transaction goes
        lib.add_file(p, b"a.mkv", 1, 1, 1)?;
        Ok(())
    });
    assert!(matches!(r, Err(Error::Sqlite(_))), "{r:?}");
    assert!(lib.known_files(p).expect("known").is_empty());
    assert!(!lib.conn.in_transaction());
}

#[test]
fn the_library_can_move_to_the_scanner_s_thread() {
    fn send<T: Send>() {}
    send::<Library>();
    send::<crate::sqlite::Statement>();
}

/// The API's rows (step 1b): by kind, an unrecognised file filed by its place's setting (or
/// what a scan found it holds, else with the films), in progress last played first, the full
/// list's orders, an item with its missing mark, the resume point cleared, a file played
/// before a scan found it adopted.
#[test]
fn rows_by_kind_lists_and_adoption() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-rows-1b");
    let mut lib = open(&s);
    let films = lib.place(Path::new("/storage/videos")).expect("place");
    let shows = lib.place(Path::new("/var/media/drive")).expect("place");
    let lanterns = add(&mut lib, films, "Ten Lanterns (1999).mkv", 300, 300);
    let meadow = add(&mut lib, films, "Quiet Meadow (2004).mkv", 500, 500);
    let x = add(&mut lib, shows, "[Grp] [1080p].mkv", 20, 20);
    let e1 = add(
        &mut lib,
        shows,
        "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        100,
        100,
    );
    let ids = |items: Vec<Item>| items.iter().map(|i| i.file).collect::<Vec<_>>();
    // an unknown with nothing said of its place: a film
    assert_eq!(
        ids(lib.list(Kind::Films, Order::Title, 10).expect("list")),
        [x, meadow, lanterns]
    );
    lib.set_place_kind(shows, PlaceKind::Shows).expect("set");
    assert_eq!(
        ids(lib.list(Kind::Shows, Order::Title, 10).expect("list")),
        [x, e1]
    );
    assert_eq!(lib.kind_of(x), Ok(Some(Kind::Shows)));
    assert_eq!(
        ids(lib.list(Kind::Films, Order::Year, 10).expect("list")),
        [meadow, lanterns],
        "newest first"
    );
    assert_eq!(
        ids(lib.list(Kind::Films, Order::Added, 10).expect("list")),
        [meadow, lanterns]
    );
    assert_eq!(
        ids(lib.recent_row(Kind::Films, 1).expect("row")),
        [meadow],
        "the limit"
    );
    // in progress: the last played first; a watched one isn't
    lib.save_progress(lanterns, 600_000, Some(5_400_000), 1000)
        .expect("save");
    lib.save_progress(meadow, 900_000, None, 2000)
        .expect("save");
    assert_eq!(
        ids(lib.resume_row(Kind::Films, 10).expect("row")),
        [meadow, lanterns]
    );
    lib.set_watched(meadow, true, 3000).expect("watched");
    assert_eq!(
        ids(lib.resume_row(Kind::Films, 10).expect("row")),
        [lanterns]
    );
    lib.clear_resume(lanterns).expect("cleared");
    assert!(lib.resume_row(Kind::Films, 10).expect("row").is_empty());
    // an item, and whether its file is missing
    lib.set_missing(e1, 50).expect("missing");
    let (item, missing) = lib.item(e1).expect("read").expect("an item");
    assert!(missing && item.file == e1);
    assert_eq!(lib.item(FileId(999)), Ok(None));
    assert!(
        lib.list(Kind::Shows, Order::Title, 10)
            .expect("list")
            .iter()
            .all(|i| i.file != e1),
        "a missing file isn't listed"
    );
    // a file played from the browser before a scan found it: adopted into its place
    let (place, rel) = lib
        .place_of(Path::new("/storage/videos/Films/Paper Boat (2009).mkv"))
        .expect("read")
        .expect("in a place");
    assert_eq!(
        (place.id, rel.as_path()),
        (films, Path::new("Films/Paper Boat (2009).mkv"))
    );
    let boat = lib
        .adopt(films, &rel, 10, 1, 4000, &mut |_| true)
        .expect("adopt")
        .expect("adopted");
    assert_eq!(
        lib.adopt(films, &rel, 10, 1, 4000, &mut |_| true),
        Ok(Some(boat)),
        "once"
    );
    assert_eq!(lib.kind_of(boat), Ok(Some(Kind::Films)));
    assert_eq!(lib.place_of(Path::new("/elsewhere/x.mkv")), Ok(None));
    // a sample folder's file isn't the library's
    assert_eq!(
        lib.adopt(
            films,
            Path::new("Films/Sample/x.mkv"),
            10,
            1,
            4000,
            &mut |_| true
        ),
        Ok(None)
    );
}

/// A file moved or renamed in its place and played from the browser before a scan: its old
/// row (and the user's state on it), as a scan would pair it; a row whose file is still there,
/// or two that can't be told apart, are not taken.
#[test]
fn a_moved_file_played_before_a_scan_keeps_its_row() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-adopt-moved");
    let mut lib = open(&s);
    let p = lib.place(Path::new("/storage/videos")).expect("place");
    let mtime = 7 * 1_000_000_000;
    let old = lib
        .add_file(p, b"Films/Ten Lanterns.mkv", 500, mtime, 100)
        .expect("add");
    lib.save_progress(old, 600_000, None, 200).expect("save");
    // the old path still has its file: a new row
    let asked = std::cell::RefCell::new(Vec::new());
    let mut still = |p: &Path| {
        asked.borrow_mut().push(p.to_path_buf());
        true
    };
    let copy = lib
        .adopt(
            p,
            Path::new("Copies/Ten Lanterns.mkv"),
            500,
            mtime,
            300,
            &mut still,
        )
        .expect("adopt")
        .expect("adopted");
    assert_ne!(copy, old);
    assert_eq!(
        asked.borrow().as_slice(),
        [PathBuf::from("/storage/videos/Films/Ten Lanterns.mkv")]
    );
    // gone from its path (and the copy still there): the old row, moved, its state kept
    let mut gone = |p: &Path| !p.ends_with("Films/Ten Lanterns.mkv");
    let moved = lib
        .adopt(
            p,
            Path::new("Films/Ten Lanterns (1999).mkv"),
            500,
            mtime,
            400,
            &mut gone,
        )
        .expect("adopt");
    assert_eq!(moved, Some(old));
    assert_eq!(
        lib.file_at(Path::new("/storage/videos/Films/Ten Lanterns (1999).mkv")),
        Ok(Some(old))
    );
    assert_eq!(lib.state(old).expect("state").position_ms, 600_000);
    let (item, _) = lib.item(old).expect("read").expect("the item");
    assert!(matches!(item.what, Recognised::Film(ref f) if f.year == Some(1999)));
    // two missing rows of the same size and time, neither named as it: a new row
    let a = lib.add_file(p, b"x/a.mkv", 9, 1, 100).expect("add");
    let b = lib.add_file(p, b"x/b.mkv", 9, 1, 100).expect("add");
    lib.set_missing(a, 150).expect("missing");
    lib.set_missing(b, 150).expect("missing");
    let c = lib
        .adopt(p, Path::new("y/c.mkv"), 9, 1, 500, &mut |_| true)
        .expect("adopt")
        .expect("adopted");
    assert!(c != a && c != b);
    // ...but the one named as it is taken
    let b2 = lib
        .adopt(p, Path::new("z/b.mkv"), 9, 1, 500, &mut |_| true)
        .expect("adopt");
    assert_eq!(b2, Some(b));
}

/// A library of schema 2 (ids reusable) brought to 3: every file keeps its id, what it was
/// recognised as and the user's state (the table made anew deletes nothing that refers to
/// it); then an id dropped is never given again.
#[test]
fn schema_3_keeps_every_file_and_never_reuses_an_id() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-v2");
    {
        let conn = Connection::open_writable(&s.0).expect("open");
        conn.execute_batch(MIGRATIONS[0]).expect("step 1");
        conn.execute_batch(MIGRATIONS[1]).expect("step 2");
        conn.execute_batch(&format!(
            "PRAGMA user_version = 2; PRAGMA application_id = {APPLICATION_ID};
             INSERT INTO places (id, root) VALUES (1, CAST('/storage/videos' AS BLOB));
             INSERT INTO files (id, place, path, size, mtime, first_seen)
                 VALUES (4, 1, CAST('a.mkv' AS BLOB), 1, 1, 1),
                        (9, 1, CAST('b.mkv' AS BLOB), 2, 2, 2);
             INSERT INTO recognised (file, rules, kind, title) VALUES (9, 1, 1, 'B');
             INSERT INTO user_state (file, position_ms, watched) VALUES (9, 600000, 0);"
        ))
        .expect("a schema 2 library");
    }
    let mut lib = open(&s);
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    assert_eq!(lib.pragma_int("PRAGMA foreign_keys"), Ok(1));
    assert_eq!(
        lib.file_at(Path::new("/storage/videos/b.mkv")),
        Ok(Some(FileId(9)))
    );
    assert_eq!(lib.state(FileId(9)).expect("state").position_ms, 600_000);
    assert!(lib.item(FileId(9)).expect("read").is_some());
    // the highest id dropped: a new file gets the next one, not it
    lib.set_missing(FileId(9), 10).expect("missing");
    assert_eq!(lib.drop_missing(20), Ok(1));
    assert_eq!(
        lib.state(FileId(9)),
        Ok(State::default()),
        "its state went with it"
    );
    let next = lib
        .add_file(PlaceId(1), b"c.mkv", 3, 3, 30)
        .expect("a new file");
    assert_eq!(next, FileId(10));
    // a library made new, the same
    let fresh = Scratch::new("store-v3");
    let mut lib = open(&fresh);
    let p = lib.place(Path::new("/storage/videos")).expect("place");
    let a = lib.add_file(p, b"a.mkv", 1, 1, 1).expect("add");
    lib.set_missing(a, 10).expect("missing");
    lib.drop_missing(20).expect("dropped");
    assert!(lib.add_file(p, b"b.mkv", 1, 1, 1).expect("add") > a);
}

/// A library of schema 9 brought to the last: steps 10 and 11 run over its Explore list,
/// and step 12 drops it (it held everything, not what is available: fetched again when
/// asked); the ratings stay.
#[test]
fn schema_12_drops_the_explore_lists_kept_before() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-v9");
    {
        let conn = Connection::open_writable(&s.0).expect("open");
        for step in &MIGRATIONS[..9] {
            conn.execute_batch(step).expect("a step");
        }
        conn.execute_batch(&format!(
            "PRAGMA user_version = 9; PRAGMA application_id = {APPLICATION_ID};
             INSERT INTO explore_lists (list, language, by, fetched)
                 VALUES ('top/week/imdb', 'en-US', 'imdb', 5);
             INSERT INTO explore_items (list, rank, tmdb, title)
                 VALUES ('top/week/imdb', 1, 910001, 'Glass Harbour');
             INSERT INTO ratings (kind, tmdb, imdb, fetched) VALUES (1, 910001, 81, 5),
                 (2, 910001, 20, 5);"
        ))
        .expect("a schema 9 library");
    }
    let mut lib = open(&s);
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    assert_eq!(lib.explore_list("top/week/imdb"), Ok(None));
    assert_eq!(
        lib.ratings_of(meta::TitleKind::Film, 910_001)
            .expect("read")
            .and_then(|r| r.imdb)
            .map(|s| s.value),
        Some(81)
    );
}

/// Step 13: the scores kept before are taken as given at their row's `fetched`, so an
/// answer without one of them keeps it.
#[test]
fn schema_13_dates_the_scores_kept_by_their_fetch() {
    if no_sqlite() {
        return;
    }
    const AT: i64 = 1_900_000_000;
    let s = Scratch::new("store-v12");
    {
        let conn = Connection::open_writable(&s.0).expect("open");
        for step in &MIGRATIONS[..12] {
            conn.execute_batch(step).expect("a step");
        }
        conn.execute_batch(&format!(
            "PRAGMA user_version = 12; PRAGMA application_id = {APPLICATION_ID};
             INSERT INTO ratings (kind, tmdb, imdb, rt_critics, rt_critics_votes, fetched)
                 VALUES (1, 910001, 72, 74, 250, {AT});"
        ))
        .expect("a schema 12 library");
    }
    let mut lib = open(&s);
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    let imdb_only = ratings::RatingsRecord {
        imdb: Some(ratings::ScoreRecord {
            value: 73,
            votes: None,
        }),
        ..ratings::RatingsRecord::default()
    };
    lib.put_ratings(meta::TitleKind::Film, 910_001, &imdb_only, AT + 3600)
        .expect("put");
    let got = lib
        .ratings_of(meta::TitleKind::Film, 910_001)
        .expect("read")
        .expect("kept");
    assert_eq!(got.imdb.map(|s| s.value), Some(73));
    assert_eq!(
        got.rt_critics,
        Some(ratings::ScoreRecord {
            value: 74,
            votes: Some(250)
        })
    );
    assert_eq!(got.rt_audience, None);
}

#[test]
fn tv_rows_are_one_per_show() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-rows-tv");
    let mut lib = open(&s);
    let shows = lib.place(Path::new("/var/media/drive")).expect("place");
    lib.set_place_kind(shows, PlaceKind::Shows).expect("set");
    let ids: Vec<FileId> = [
        "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
        "Harbour Lights/Season 1/Harbour Lights S01E03.mkv",
        "Paper Boats/Season 2/Paper Boats S02E01.mkv",
        "Paper Boats/Season 2/Paper Boats S02E02.mkv",
    ]
    .into_iter()
    .zip(100..)
    .map(|(rel, t)| add(&mut lib, shows, rel, t, t))
    .collect();
    let files = |items: Vec<Item>| items.iter().map(|i| i.file).collect::<Vec<_>>();
    assert_eq!(
        files(lib.recent_shows_row(10).expect("row")),
        [ids[4], ids[2]],
        "one per show, the show with the newest file first"
    );
    assert_eq!(files(lib.recent_shows_row(1).expect("row")), [ids[4]]);

    assert!(
        lib.continue_row(10, 5000).expect("row").is_empty(),
        "nothing played"
    );
    // an episode in progress: itself
    lib.save_progress(ids[0], 60_000, Some(1_800_000), 1000)
        .expect("save");
    assert_eq!(files(lib.continue_row(10, 5000).expect("row")), [ids[0]]);
    // watched: the next of its show; the other show, played later, comes first
    lib.set_watched(ids[0], true, 2000).expect("watched");
    lib.save_progress(ids[3], 90_000, Some(1_800_000), 3000)
        .expect("save");
    assert_eq!(
        files(lib.continue_row(10, 5000).expect("row")),
        [ids[3], ids[1]]
    );
    // the last of a show watched: nothing left of it, and it is left out
    lib.set_watched(ids[3], true, 3500).expect("watched");
    lib.set_watched(ids[4], true, 4000).expect("watched");
    assert_eq!(files(lib.continue_row(10, 5000).expect("row")), [ids[1]]);
}

/// A show whose last episode on the box is watched stays in TV's Continue while its season's
/// next is to come or came out within the week; not for a season's first, nor for one with no
/// day yet.
#[test]
fn a_show_waits_in_continue_for_its_season_s_next_episode() {
    if no_sqlite() {
        return;
    }
    const DAY: i64 = 86_400;
    // Sunday 3 January 2027, and its evening in New York: Monday, UTC
    let sunday = Date::from_iso("2027-01-03").expect("a day").days() * DAY;
    let airs = sunday + DAY + 2 * 3600;
    let s = Scratch::new("store-awaited");
    let mut lib = open(&s);
    let place = lib.place(Path::new("/var/media/drive")).expect("place");
    lib.set_place_kind(place, PlaceKind::Shows).expect("set");
    let ids: Vec<FileId> = ["S01E01", "S01E02"]
        .into_iter()
        .zip(100..)
        .map(|(n, t)| {
            let rel = format!("Harbour Lights/Season 1/Harbour Lights {n}.mkv");
            add(&mut lib, place, &rel, t, t)
        })
        .collect();
    let now = sunday - 5 * DAY;
    let title = meta::TitleRecord {
        tmdb: 701,
        title: "Harbour Lights".into(),
        ..meta::TitleRecord::default()
    };
    let t = lib
        .put_title(meta::TitleKind::Show, &title, "en-US", now)
        .expect("title");
    let g = lib.show_list(Order::Title, 10).expect("shows")[0].group;
    lib.set_matched(g, t, now).expect("matched");
    let season = |lib: &mut Library, third: Option<(&str, Option<&str>)>| {
        let one = |number, name: &str, date: Option<&str>| meta::EpisodeRecord {
            number,
            name: Some(name.into()),
            date: date.map(Into::into),
            ..meta::EpisodeRecord::default()
        };
        let mut episodes = vec![
            one(1, "Low Tide", Some("2026-12-20")),
            one(2, "The Keeper", Some("2026-12-27")),
        ];
        episodes.extend(third.map(|(name, date)| one(3, name, date)));
        let record = meta::SeasonRecord {
            number: 1,
            episodes,
            ..meta::SeasonRecord::default()
        };
        lib.put_season(t, &record, "en-US", now).expect("season");
    };
    let row = |lib: &mut Library, now: i64| {
        let items = lib.continue_row(10, now).expect("row");
        items
            .into_iter()
            .map(|i| (i.file, i.awaited.map(|a| *a)))
            .collect::<Vec<_>>()
    };
    season(&mut lib, Some(("Episode 3", Some("2027-01-03"))));
    lib.set_watched(ids[0], true, now - 20).expect("watched");
    assert_eq!(row(&mut lib, now), [(ids[1], None)], "one left to watch");
    lib.set_watched(ids[1], true, now - 10).expect("watched");
    let mut third = rows::Awaited {
        season: 1,
        episode: 3,
        name: None,
        date: Date::from_iso("2027-01-03").expect("a day"),
        at: None,
    };
    assert_eq!(row(&mut lib, now), [(ids[1], Some(third.clone()))]);
    // out and not on the box: a week more, from the end of its day
    let end = sunday + DAY + rows::AWAITED_LATE;
    assert_eq!(row(&mut lib, end - 1), [(ids[1], Some(third.clone()))]);
    assert_eq!(row(&mut lib, end), []);

    // Sonarr's time, unless it is another day's altogether
    assert_eq!(lib.put_air_times(&[(701, 1, 3, airs)]), Ok(true));
    assert_eq!(lib.put_air_times(&[(701, 1, 3, airs)]), Ok(false));
    third.at = Some(airs);
    assert_eq!(row(&mut lib, now), [(ids[1], Some(third.clone()))]);
    assert_eq!(lib.put_air_times(&[(701, 1, 3, airs + 9 * DAY)]), Ok(true));
    third.at = None;
    assert_eq!(row(&mut lib, now), [(ids[1], Some(third.clone()))]);

    // a name of its own is given
    season(&mut lib, Some(("Fog Bank", Some("2027-01-03"))));
    third.name = Some("Fog Bank".into());
    assert_eq!(row(&mut lib, now), [(ids[1], Some(third))]);
    // no day yet, or the season is all there: left out
    season(&mut lib, Some(("Fog Bank", None)));
    assert_eq!(row(&mut lib, now), []);
    season(&mut lib, None);
    let second = meta::SeasonRecord {
        number: 2,
        episodes: vec![meta::EpisodeRecord {
            number: 1,
            date: Some("2027-01-03".into()),
            ..meta::EpisodeRecord::default()
        }],
        ..meta::SeasonRecord::default()
    };
    lib.put_season(t, &second, "en-US", now).expect("season");
    assert_eq!(row(&mut lib, now), [], "a new season's first");
}

/// The logos TMDB has as `.svg`, given up before they were asked as `.png`, are due again; a
/// picture given up for another reason isn't.
#[test]
fn schema_18_tries_the_drawn_logos_again() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-v17");
    {
        let conn = Connection::open_writable(&s.0).expect("open");
        for step in &MIGRATIONS[..17] {
            conn.execute_batch(step).expect("a step");
        }
        conn.execute_batch(&format!(
            "PRAGMA user_version = 17; PRAGMA application_id = {APPLICATION_ID};
             INSERT INTO pictures (id, path, size, failures) VALUES
                 (1, '/a.svg', 'w500', 3), (2, '/b.png', 'w500', 3);"
        ))
        .expect("a schema 17 library");
    }
    let mut lib = open(&s);
    let failures = "SELECT failures FROM pictures ORDER BY id";
    let got = lib.stmt(failures).expect("sql").query(&[], |r| r.int(0));
    assert_eq!(got, Ok(vec![0, 3]));
}

/// A show left in two groups by an older version is one, with every episode; another show, a
/// film in two groups (its versions fold by title) and a show not matched stay as they were.
#[test]
fn schema_19_joins_a_show_in_two_groups() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("store-v18");
    {
        let conn = Connection::open_writable(&s.0).expect("open");
        for step in &MIGRATIONS[..18] {
            conn.execute_batch(step).expect("a step");
        }
        conn.execute_batch(&format!(
            "PRAGMA user_version = 18; PRAGMA application_id = {APPLICATION_ID};
             INSERT INTO places (id, root) VALUES (1, X'2F6D');
             INSERT INTO titles (id, kind, tmdb, title, language, fetched) VALUES
                 (1, 2, 701, 'Harbour Lights', 'en-US', 0), (2, 2, 702, 'Night Ferry', 'en-US', 0),
                 (3, 1, 501, 'The Paper Boat', 'en-US', 0);
             INSERT INTO groups (id, kind, key, name, state, title) VALUES
                 (1, 2, '2|harbour lights|', 'Harbour Lights', 1, 1),
                 (2, 2, '2|night ferry|', 'Night Ferry', 1, 2),
                 (3, 2, '2|tmdb:701', 'Harbour Lights', 1, 1),
                 (4, 1, '1|the paper boat|', 'The Paper Boat', 1, 3),
                 (5, 1, '1|tmdb:501', 'The Paper Boat', 1, 3),
                 (6, 2, '2|quiet meadow|', 'Quiet Meadow', 0, NULL);"
        ))
        .expect("a schema 18 library");
        for (id, kind, grp) in [
            (1, 2, 1),
            (2, 2, 3),
            (3, 2, 2),
            (4, 1, 4),
            (5, 1, 5),
            (6, 2, 6),
        ] {
            conn.execute_batch(&format!(
                "INSERT INTO files (id, place, path, size, mtime, first_seen)
                     VALUES ({id}, 1, X'0{id}', 1, 0, 0);
                 INSERT INTO recognised (file, rules, kind, title, grp)
                     VALUES ({id}, 1, {kind}, 'x', {grp});"
            ))
            .expect("a file");
        }
    }
    let mut lib = open(&s);
    let groups = "SELECT grp FROM recognised ORDER BY file";
    let got = lib.stmt(groups).expect("sql").query(&[], |r| r.int(0));
    assert_eq!(got, Ok(vec![1, 1, 2, 4, 5, 6]));
}
