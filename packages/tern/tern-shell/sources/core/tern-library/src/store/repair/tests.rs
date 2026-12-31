// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The check and the repair on scratch databases whose pages the tests spoil as a card does,
//! and a power cut before each thing the repair writes.

use std::cell::Cell as Counter;

use super::super::{Error, MIGRATIONS};
use super::*;
use crate::testutil::no_sqlite;

thread_local! {
    /// The writes left before the power goes; none: it doesn't.
    static LEFT: Counter<Option<u32>> = const { Counter::new(None) };
}

struct PowerCut;

/// Called before each thing the repair writes: the power goes when none is left.
pub(super) fn cut() {
    LEFT.with(|left| match left.get() {
        Some(0) => std::panic::panic_any(PowerCut),
        n => left.set(n.map(|n| n - 1)),
    });
}

/// A scratch folder of its own, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let real = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
        let dir = real.join(format!("tern-repair-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).expect("a folder");
        Dir(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("library.sqlite")
    }

    fn cache(&self) -> Cache {
        Cache::new(self.0.join("pictures"))
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.0)
            .expect("listed")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The repair as the UI asks it and the next start does it.
    fn repair(&self) -> Repair {
        ask(&self.db()).expect("asked");
        at_start(&self.db(), &self.cache())
            .expect("a repair")
            .expect("done")
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every table with rows, those that grow on several pages.
const ROWS: &str = "
    CREATE TEMP TABLE n (i INTEGER PRIMARY KEY);
    INSERT INTO n WITH RECURSIVE c (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 600)
        SELECT i FROM c;
    INSERT INTO places (root, kind) VALUES (x'2f6d656469612f61', 1), (x'2f6d656469612f62', 2);
    INSERT INTO files (place, path, size, mtime, first_seen, missing_since)
        SELECT 1 + i % 2, CAST('Folder ' || i || '/A name ' || i || '.mkv' AS BLOB), i * 1000,
        i * 7, i * 3, CASE WHEN i % 50 = 0 THEN i END FROM n;
    INSERT INTO pictures (path, size, file, bytes, fetched, last_used)
        SELECT '/picture-' || i || '.jpg', 'w342', 'aa/' || i, i, i * 5, i * 5 FROM n;
    INSERT INTO titles (kind, tmdb, title, overview, poster, backdrop, language, fetched,
        poster_picked, collection)
        SELECT 1 + i % 2, i, 'Title ' || i, printf('%.200c', 'x'), i, i + 200, 'en', 1000,
        i % 10 = 0, CASE WHEN i % 20 = 1 THEN i END FROM n WHERE i <= 200;
    INSERT INTO groups (kind, key, name, state, title, tried)
        SELECT 1 + i % 2, 'key ' || i, 'Title ' || i, 1, i, 1000 FROM n WHERE i <= 200;
    INSERT INTO recognised (file, rules, kind, title, grp)
        SELECT i, 1, 1 + i % 2, 'Title ' || i, 1 + i % 200 FROM n;
    INSERT INTO user_state (file, position_ms, watched, last_played, play_count)
        SELECT i, i * 11, i % 3 = 0, i * 13, i % 4 FROM n;
    INSERT INTO seasons (title, number, name, poster, language, fetched)
        SELECT id, 1, 'Season 1', 400 + id, 'en', 1000 FROM titles;
    INSERT INTO episodes (title, season, number, name, still)
        SELECT 1 + i % 200, 1, i, 'Episode ' || i, i FROM n;
    INSERT INTO people (id, name) SELECT i * 1000, 'Person ' || i FROM n;
    INSERT INTO credits (title, role, ord, person, profile)
        SELECT 1 + i % 200, 0, i, i * 1000, 601 - i FROM n;
    INSERT INTO state VALUES ('backdrop_size', 'w1280'), ('introdb', '1 2');
    INSERT INTO ratings (kind, tmdb, imdb, fetched) SELECT kind, tmdb, 70, 1000 FROM titles;
    INSERT INTO explore_lists (list, language, fetched, kind) VALUES ('popular', 'en', 1000, 1);
    INSERT INTO explore_items (list, rank, tmdb, title, poster)
        SELECT 'popular', i, i, 'Title ' || i, i FROM n WHERE i <= 100;
    INSERT INTO arr_hints (file, film, tmdb) SELECT i, 1, i FROM n;
    INSERT INTO collections (tmdb, name, language, fetched)
        SELECT collection, 'Collection ' || collection, 'en', 1000 FROM titles
        WHERE collection IS NOT NULL;
    INSERT INTO runtimes (file, size, mtime, runtime_ms) SELECT i, i, i, i FROM n;
    INSERT INTO air_times (tmdb, season, episode, at) SELECT i, 1, i, i FROM n;
    INSERT INTO waiting_marks (path, path_only, size, kind, which, name, position_ms, watched,
        play_count)
        SELECT CAST('/media/c/Gone ' || i || '.mkv' AS BLOB), 0, i, 1, '', 'Gone ' || i, i, 0, 0
        FROM n;
    INSERT INTO waiting_choices (what, key, value)
        SELECT 1, CAST('/media/c/Gone ' || i || '.mkv' AS BLOB), printf('%d', i) FROM n;
    DELETE FROM pictures WHERE id = 600;
    DROP TABLE n;";

/// A library with rows in every table, closed.
fn filled(tag: &str) -> Dir {
    let dir = Dir::new(tag);
    let lib = Library::open(&dir.db()).expect("open");
    // the last picture's row goes and what named it, its id never to be used again
    lib.conn.execute_batch(ROWS).expect("rows");
    drop(lib);
    dir
}

type Dump = BTreeMap<String, BTreeMap<i64, String>>;

/// Every row of every table by its id, SQLite's sequences and the schema with them.
fn dump(path: &Path) -> Dump {
    let lib = Library::connect(path).expect("open");
    let all = |sql: &str| -> Vec<(i64, String)> {
        lib.conn
            .prepare(sql)
            .expect("prepared")
            .query(&[], |r| Ok((r.int(0)?, r.text(1)?)))
            .expect("read")
    };
    let tables: Vec<String> = all("SELECT 0, name FROM sqlite_schema WHERE type = 'table'")
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    let mut out: Dump = tables
        .iter()
        .map(|t| {
            let cols: Vec<String> = columns(&lib.conn, "main", t)
                .expect("columns")
                .into_iter()
                .map(|(name, _)| format!("quote(\"{name}\")"))
                .collect();
            let sql = format!(
                "SELECT rowid, {} FROM \"{t}\" NOT INDEXED",
                cols.join(" || ',' || ")
            );
            (t.clone(), all(&sql).into_iter().collect())
        })
        .collect();
    let mut set = |name: &str, sql: &str| {
        let mut rows: Vec<String> = all(sql).into_iter().map(|(_, r)| r).collect();
        rows.sort();
        let rows = rows.into_iter().enumerate();
        out.insert(name.into(), rows.map(|(i, r)| (i as i64, r)).collect());
    };
    set(
        "sqlite_sequence",
        "SELECT 0, name || ' ' || seq FROM sqlite_sequence",
    );
    set(
        "(schema)",
        "SELECT 0, type || name || coalesce(sql, '') FROM sqlite_schema",
    );
    set(
        "(version)",
        "SELECT 0, user_version FROM pragma_user_version",
    );
    out
}

/// The database's page size.
const PAGE: usize = 4096;

/// The leaves of the table or index `name`, in order (the file format's b-tree pages).
fn leaves(path: &Path, name: &str) -> Vec<usize> {
    let mut lib = Library::connect(path).expect("open");
    let root = lib
        .stmt("SELECT rootpage FROM sqlite_schema WHERE name = ?1")
        .expect("prepared")
        .query_one(&[Value::Text(name)], |r| r.int(0))
        .expect("read")
        .expect("a table");
    drop(lib);
    let bytes = std::fs::read(path).expect("read");
    let mut out = Vec::new();
    let mut to_do = vec![usize::try_from(root).expect("a page")];
    while let Some(page) = to_do.pop() {
        assert_ne!(page, 1, "the schema's page isn't a table's");
        let p = &bytes[(page - 1) * PAGE..page * PAGE];
        let short = |at: usize| usize::from(u16::from_be_bytes([p[at], p[at + 1]]));
        let long =
            |at: usize| u32::from_be_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]]) as usize;
        match p[0] {
            // interior: a child for each cell, and the last
            2 | 5 => {
                to_do.push(long(8));
                to_do.extend((0..short(3)).rev().map(|i| long(short(12 + 2 * i))));
            }
            10 | 13 => out.push(page),
            other => panic!("page {page} of {name}: {other}"),
        }
    }
    out
}

/// The page spoilt, as the card gave it back.
fn spoil(path: &Path, page: usize) {
    let mut bytes = std::fs::read(path).expect("read");
    for (i, b) in bytes[(page - 1) * PAGE..page * PAGE].iter_mut().enumerate() {
        *b = (i * 167 + 41) as u8;
    }
    std::fs::write(path, bytes).expect("written");
}

fn check(path: &Path) -> Health {
    Library::open(path).expect("open").check().expect("checked")
}

/// The rows of `table` in `before` that aren't the same in `after`.
fn changed(before: &Dump, after: &Dump, table: &str) -> Vec<i64> {
    let (b, a) = (&before[table], &after[table]);
    assert!(
        a.keys().all(|id| b.contains_key(id)),
        "{table}: a row of its own"
    );
    b.iter()
        .filter(|(id, row)| a.get(id) != Some(row))
        .map(|(id, _)| *id)
        .collect()
}

#[test]
fn a_sound_one_is_said_so_and_comes_out_of_a_repair_the_same() {
    if no_sqlite() {
        return;
    }
    let dir = filled("sound");
    let before = dump(&dir.db());
    assert!(before.values().all(|rows| !rows.is_empty()));
    assert_eq!(check(&dir.db()), Health::Sound);
    assert_eq!(dump(&dir.db()), before, "a check changes nothing");
    assert!(at_start(&dir.db(), &dir.cache()).is_none(), "none asked");
    assert_eq!(dir.repair(), Repair::default());
    assert_eq!(dump(&dir.db()), before);
    assert_eq!(check(&dir.db()), Health::Sound);
    // the old one kept, nothing else left; said once
    assert_eq!(dir.files(), ["library.sqlite", "library.sqlite.damaged"]);
    assert_eq!(dump(&beside(&dir.db(), DAMAGED)), before);
    assert!(at_start(&dir.db(), &dir.cache()).is_none());
    // a new library, with no row yet, too
    let dir = Dir::new("empty");
    drop(Library::open(&dir.db()).expect("open"));
    let before = dump(&dir.db());
    assert_eq!(dir.repair(), Repair::default());
    assert_eq!(dump(&dir.db()), before);
}

/// Each table with one page spoilt in turn, its middle one: the check finds it, and the
/// repaired library is sound, has every other row, and says how many it hasn't.
#[test]
fn one_bad_page_costs_its_own_rows_only() {
    if no_sqlite() {
        return;
    }
    let dir = filled("each");
    let before = dump(&dir.db());
    let whole = std::fs::read(dir.db()).expect("read");
    let tables: Vec<&String> = before
        .keys()
        .filter(|t| !t.starts_with('(') && !t.starts_with("sqlite_"))
        .collect();
    assert_eq!(tables.len(), 21, "{tables:?}");
    for table in tables {
        std::fs::write(dir.db(), &whole).expect("written");
        let pages = leaves(&dir.db(), table);
        spoil(&dir.db(), pages[pages.len() / 2]);
        let marks = !USERS.contains(&table.as_str());
        assert_eq!(check(&dir.db()), Health::Damaged { marks }, "{table}");
        let did = dir.repair();
        assert_eq!(check(&dir.db()), Health::Sound, "{table}");
        let after = dump(&dir.db());
        assert_eq!(after["(schema)"], before["(schema)"], "{table}");
        assert_eq!(
            after["sqlite_sequence"], before["sqlite_sequence"],
            "{table}"
        );
        let lost = changed(&before, &after, table);
        // the user's part: whole unless its own page is the bad one
        if table != "user_state" {
            assert_eq!(after["user_state"], before["user_state"], "{table}");
        }
        if !MARKS.contains(&table.as_str()) {
            assert_eq!(did.marks_lost, MarksLost::Files(0), "{table}");
        }
        match table.as_str() {
            "user_state" | "waiting_marks" => {
                assert_eq!(did.marks_lost, MarksLost::Files(lost.len() as u32));
                assert!(lost.len() < 300 && did.refetched == 0, "{did:?}");
            }
            // made again whole, but for what a scan says
            "files" | "places" => {
                assert_eq!(did.refetched, 0, "{table}: {did:?}");
                assert_eq!(after[table].len(), before[table].len(), "{table}");
                assert!(did.rebuilt > 0, "{table}");
            }
            "pictures" => {
                assert_eq!(did.rebuilt, did.refetched);
                assert_eq!(after[table].len(), before[table].len());
                assert_eq!(after["titles"], before["titles"]);
            }
            // a page of one table only: the rest of it is there
            _ => assert!(did.refetched > 0 && !lost.is_empty(), "{table}: {did:?}"),
        }
        let every: usize = pages.len();
        assert!(every == 1 || lost.len() < before[table].len(), "{table}");
    }
}

/// The first and the last page bad, in a table with no index too: the rows between are kept.
#[test]
fn the_rows_between_two_bad_pages_are_kept() {
    if no_sqlite() {
        return;
    }
    for table in ["people", "user_state", "episodes"] {
        let dir = filled(&format!("between-{table}"));
        let before = dump(&dir.db());
        let pages = leaves(&dir.db(), table);
        assert!(pages.len() >= 3, "{table}: {pages:?}");
        spoil(&dir.db(), pages[0]);
        spoil(&dir.db(), pages[pages.len() - 1]);
        dir.repair();
        let lost = changed(&before, &dump(&dir.db()), table);
        let ids: Vec<i64> = before[table].keys().copied().collect();
        // two runs of ids, and nothing between
        let runs = lost
            .iter()
            .map(|id| ids.iter().position(|i| i == id).expect("one of them"))
            .collect::<Vec<_>>()
            .chunk_by(|a, b| a + 1 == *b)
            .count();
        assert_eq!(runs, 2, "{table}: {lost:?}");
    }
}

#[test]
fn a_lost_picture_comes_back_from_its_key_with_the_cache_s_file() {
    if no_sqlite() {
        return;
    }
    let dir = filled("pictures");
    let pages = leaves(&dir.db(), "pictures");
    let before = dump(&dir.db());
    spoil(&dir.db(), pages[1]);
    // the cache has the file of the picture 100, whichever page that is on
    let name = file_name("w342", "/picture-100.jpg");
    for i in 1..600 {
        let file = file_name("w342", &format!("/picture-{i}.jpg"));
        if i % 2 == 0 {
            dir.cache().save(&file, &[7; 33]).expect("saved");
        }
    }
    let did = dir.repair();
    assert!(did.rebuilt > 10, "{did:?}");
    assert!(did.refetched.abs_diff(did.rebuilt / 2) <= 1, "{did:?}");
    let after = dump(&dir.db());
    let lost = changed(&before, &after, "pictures");
    assert_eq!(lost.len(), did.rebuilt as usize);
    for id in lost {
        let row = &after["pictures"][&id];
        assert!(
            row.contains(&format!("'/picture-{id}.jpg','w342'")),
            "{row}"
        );
        let file = file_name("w342", &format!("/picture-{id}.jpg"));
        if id % 2 == 0 {
            assert!(row.contains(&format!("'{file}',33,")), "{row}");
        } else {
            assert!(row.ends_with(",NULL,0,NULL,NULL,0,0"), "{row}");
        }
    }
    assert!(
        dir.cache().read(&name).is_ok(),
        "the cache is left as it is"
    );
    assert_eq!(after["titles"], before["titles"], "nothing named goes");
}

/// The pictures' page and their key's both spoilt: what named the lost ones does without, and
/// its title is due, no other.
#[test]
fn a_title_that_lost_something_is_due_again() {
    if no_sqlite() {
        return;
    }
    let dir = filled("due");
    let before = dump(&dir.db());
    spoil(&dir.db(), leaves(&dir.db(), "pictures")[0]);
    for page in leaves(&dir.db(), "sqlite_autoindex_pictures_1") {
        spoil(&dir.db(), page);
    }
    let did = dir.repair();
    assert_eq!((did.marks_lost, did.rebuilt), (MarksLost::Files(0), 0));
    let mut lib = Library::open(&dir.db()).expect("open");
    let ids = |sql: &'static str| -> BTreeSet<i64> {
        let mut q = lib.conn.prepare(sql).expect("prepared");
        q.query(&[], |r| r.int(0))
            .expect("read")
            .into_iter()
            .collect()
    };
    let due = ids("SELECT id FROM titles WHERE fetched = 0");
    let without = ids("SELECT id FROM titles WHERE poster IS NULL \
         UNION SELECT title FROM episodes WHERE still IS NULL \
         UNION SELECT title FROM credits WHERE profile IS NULL");
    assert!(!due.is_empty() && due.len() < 200);
    assert_eq!(due, without);
    assert_eq!(ids("SELECT title FROM groups WHERE tried IS NULL"), due);
    assert_eq!(ids("SELECT title FROM seasons WHERE fetched = 0"), due);
    assert_eq!(ids("SELECT count(*) FROM explore_lists"), [0].into());
    lib.check().expect("checked");
    let after = dump(&dir.db());
    for table in ["files", "user_state", "recognised", "people", "ratings"] {
        assert_eq!(after[table], before[table], "{table}");
    }
}

/// A file whose row and keys are lost takes its mark with it, said so; one without its group
/// is recognised again.
#[test]
fn what_hangs_on_a_lost_row_goes_or_is_found_again() {
    if no_sqlite() {
        return;
    }
    let dir = filled("hang");
    let before = dump(&dir.db());
    let pages = leaves(&dir.db(), "files");
    spoil(&dir.db(), pages[pages.len() - 1]);
    for page in leaves(&dir.db(), "sqlite_autoindex_files_1") {
        spoil(&dir.db(), page);
    }
    assert_eq!(check(&dir.db()), Health::Damaged { marks: false });
    let did = dir.repair();
    let after = dump(&dir.db());
    let gone = before["files"].len() - after["files"].len();
    assert!(gone > 0);
    assert_eq!(did.marks_lost, MarksLost::Files(gone as u32));
    assert_eq!(after["user_state"].len(), after["files"].len());
    assert_eq!(
        after["sqlite_sequence"], before["sqlite_sequence"],
        "no id used again"
    );

    let dir = filled("groups");
    spoil(&dir.db(), leaves(&dir.db(), "groups")[0]);
    let did = dir.repair();
    assert_eq!(did.marks_lost, MarksLost::Files(0));
    let mut lib = Library::open(&dir.db()).expect("open");
    let odd = lib
        .pragma_int("SELECT count(*) FROM recognised WHERE (grp IS NULL) != (rules = 0)")
        .expect("read");
    let again = lib
        .pragma_int("SELECT count(*) FROM recognised WHERE rules = 0")
        .expect("read");
    assert!(odd == 0 && again > 0, "{odd} {again}");
}

/// Nothing of the user's marks reads, nor their index: all of them, not one.
#[test]
fn marks_none_of_which_reads_are_all_lost() {
    if no_sqlite() {
        return;
    }
    let dir = filled("none");
    for name in ["user_state", "user_state_by_last_played"] {
        for page in leaves(&dir.db(), name) {
            spoil(&dir.db(), page);
        }
    }
    assert_eq!(dir.repair().marks_lost, MarksLost::All);
    assert_eq!(check(&dir.db()), Health::Sound);
}

#[test]
fn one_that_is_no_database_any_more_starts_anew_and_is_kept() {
    if no_sqlite() {
        return;
    }
    let dir = filled("page1");
    spoil(&dir.db(), 1);
    let spoilt = std::fs::read(dir.db()).expect("read");
    let e = Library::open(&dir.db()).err().expect("not opened");
    assert!(e.damage(), "{e}");
    assert_eq!(
        dir.repair(),
        Repair {
            marks_lost: MarksLost::Anew,
            ..Repair::default()
        }
    );
    let mut lib = Library::open(&dir.db()).expect("open");
    assert_eq!(lib.places(), Ok(vec![]));
    assert_eq!(lib.check(), Ok(Health::Sound));
    let kept = beside(&dir.db(), DAMAGED);
    assert_eq!(std::fs::read(kept).expect("kept"), spoilt);
}

/// Pages picked by chance spoilt by chance, one to twenty-five of them, whole or from past
/// their start, as one written in part: whatever SQLite makes of them (garbage also reads as a
/// row of a size no memory holds), the repair is done, and it says how many marks it lost;
/// those it kept are as they were.
#[test]
fn whatever_is_spoilt_the_repair_is_done_and_says_the_marks_it_lost() {
    if no_sqlite() {
        return;
    }
    let dir = filled("chance");
    let good = std::fs::read(dir.db()).expect("read");
    let all_marks = |dump: &mut Dump| MARKS.map(|t| dump.remove(t).expect("marks"));
    let marks = all_marks(&mut dump(&dir.db()));
    // in part never one of the marks' or of their indexes': one that still reads as a mark
    // can't be told from one
    let of_marks = [
        "user_state",
        "user_state_by_last_played",
        "waiting_marks",
        "waiting_marks_by_which",
        "sqlite_autoindex_waiting_marks_1",
    ]
    .map(|t| leaves(&dir.db(), t))
    .concat();
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut chance = move |below: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % below as u64).expect("small")
    };
    for run in 0..60 {
        let mut bytes = good.clone();
        for _ in 0..[1, 2, 5, 25][run % 4] {
            let n = 1 + chance(good.len() / PAGE - 1);
            let page = PAGE * n;
            let zeros = chance(4) == 0;
            let part = chance(2) == 0 && !of_marks.contains(&(n + 1));
            let from = if part { chance(PAGE / 2) } else { 0 };
            for b in &mut bytes[page + from..page + PAGE] {
                *b = if zeros { 0 } else { chance(256) as u8 };
            }
        }
        std::fs::write(dir.db(), bytes).expect("written");
        ask(&dir.db()).expect("asked");
        let done = at_start(&dir.db(), &dir.cache()).expect("a repair");
        let done = done.unwrap_or_else(|e| panic!("run {run}: {e}"));
        assert_eq!(check(&dir.db()), Health::Sound, "run {run}");
        let kept_all = all_marks(&mut dump(&dir.db()));
        let mut lost = 0;
        for (marks, kept) in marks.iter().zip(&kept_all) {
            assert!(kept.iter().all(|(id, m)| marks.get(id) == Some(m)), "{run}");
            lost += marks.len() - kept.len();
        }
        // of the library's files, not those that wait
        let kept = &kept_all[0];
        match done.marks_lost {
            MarksLost::Files(n) => assert_eq!(n as usize, lost, "run {run}"),
            MarksLost::Some => assert!(lost > 0 && !kept.is_empty(), "run {run}"),
            MarksLost::All | MarksLost::Anew => assert!(kept.is_empty(), "run {run}"),
        }
    }
}

/// One an older program left: repaired at its schema, then brought up to date.
#[test]
fn an_older_schema_is_repaired_then_brought_up_to_date() {
    if no_sqlite() {
        return;
    }
    let dir = Dir::new("older");
    let mut lib = Library::connect(&dir.db()).expect("open");
    lib.migrate(0, 13).expect("schema 13");
    lib.conn
        .execute_batch(
            "INSERT INTO places (id, root) VALUES (1, x'2f61');
             INSERT INTO files (id, place, path, size, mtime, first_seen)
                 WITH RECURSIVE c (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < 400)
                 SELECT i, 1, CAST('A name ' || i AS BLOB), i, i, i FROM c;
             INSERT INTO user_state (file, position_ms) SELECT id, id FROM files;",
        )
        .expect("rows");
    drop(lib);
    spoil(&dir.db(), leaves(&dir.db(), "files")[1]);
    let did = dir.repair();
    assert!(
        did.rebuilt > 0 && did.marks_lost == MarksLost::Files(0),
        "{did:?}"
    );
    let mut lib = Library::open(&dir.db()).expect("open");
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    assert_eq!(lib.pragma_int("SELECT count(*) FROM files"), Ok(400));
    assert_eq!(
        lib.pragma_int("SELECT sum(position_ms) FROM user_state"),
        Ok(80_200)
    );
}

/// What isn't this program's to repair stays as it is, and the request is over.
#[test]
fn a_repair_that_can_t_be_done_leaves_the_old_one() {
    if no_sqlite() {
        return;
    }
    let dir = filled("newer");
    let lib = Library::open(&dir.db()).expect("open");
    lib.conn
        .execute_batch("PRAGMA user_version = 99")
        .expect("set");
    drop(lib);
    let was = std::fs::read(dir.db()).expect("read");
    ask(&dir.db()).expect("asked");
    assert!(pending(&dir.db()));
    let went = at_start(&dir.db(), &dir.cache()).expect("asked");
    assert!(went.is_err());
    assert!(!pending(&dir.db()));
    assert_eq!(std::fs::read(dir.db()).expect("read"), was);
    assert_eq!(dir.files(), ["library.sqlite"]);
    assert!(at_start(&dir.db(), &dir.cache()).is_none(), "said once");
    // begun, and ended by the program's own end: not tried again
    let dir = filled("begun");
    mark(&dir.db(), Step::Begun).expect("marked");
    std::fs::write(beside(&dir.db(), NEW), b"half").expect("written");
    assert!(at_start(&dir.db(), &dir.cache()).is_some_and(|r| r.is_err()));
    assert_eq!(dir.files(), ["library.sqlite"]);
    // no database, nor under the shares
    let dir = Dir::new("nothing");
    ask(&dir.db()).expect("asked");
    assert!(at_start(&dir.db(), &dir.cache()).is_some_and(|r| r.is_err()));
    assert_eq!(dir.files(), Vec::<String>::new());
    let share = Path::new("/storage/network/films/library.sqlite");
    assert!(ask(share).is_err());
    assert!(at_start(share, &dir.cache()).is_none());
    assert!(matches!(
        Library::connect(share),
        Err(Error::Refused { .. })
    ));
}

/// The old one put back when the new one can't take its name.
#[test]
fn a_move_that_fails_is_undone() {
    if no_sqlite() {
        return;
    }
    let dir = filled("undone");
    let before = dump(&dir.db());
    // a folder where the old one's is to go
    std::fs::create_dir(beside(&dir.db(), "-wal")).expect("a folder");
    std::fs::write(beside(&dir.db(), "-wal/x"), b"x").expect("in it");
    std::fs::create_dir_all(beside(&dir.db(), ".damaged-wal/y")).expect("a folder");
    std::fs::write(beside(&dir.db(), NEW), b"new").expect("written");
    assert!(swap(&dir.db()).is_err());
    std::fs::remove_dir_all(beside(&dir.db(), "-wal")).expect("removed");
    assert_eq!(dump(&dir.db()), before);
    assert!(!beside(&dir.db(), DAMAGED).exists());
}

/// The power cut before each thing the repair writes, the old one with its last commits only
/// in its `-wal`: at the next start the library is the old one or the new one, with every
/// mark, and nothing of the repair is left after it.
#[test]
fn a_power_cut_at_any_point_leaves_one_whole_library() {
    if no_sqlite() {
        return;
    }
    let dir = filled("cut");
    // as the program leaves it when it is killed: the last commits in the `-wal`
    let mut lib = Library::open(&dir.db()).expect("open");
    lib.stmt("UPDATE user_state SET position_ms = 1 + file")
        .and_then(|q| Ok(q.execute(&[])?))
        .expect("marked");
    let kept = Dir::new("cut-kept");
    for side in ["", "-wal"] {
        std::fs::copy(beside(&dir.db(), side), beside(&kept.db(), side)).expect("copied");
    }
    let marks = dump(&dir.db())["user_state"].clone();
    drop(lib);
    drop(dir);
    let (mut old, mut new) = (0, 0);
    for writes in 0.. {
        let dir = Dir::new("cut-at");
        for side in ["", "-wal"] {
            std::fs::copy(beside(&kept.db(), side), beside(&dir.db(), side)).expect("copied");
        }
        // a former repair's
        std::fs::write(beside(&dir.db(), DAMAGED), b"former").expect("written");
        ask(&dir.db()).expect("asked");
        LEFT.set(Some(writes));
        let went = std::panic::catch_unwind(|| at_start(&dir.db(), &dir.cache()));
        LEFT.set(None);
        let through = went.is_ok();
        // the new one never beside an old `-wal`
        let is_new = !beside(&dir.db(), NEW).exists() && beside(&dir.db(), DAMAGED).exists() && {
            let damaged = std::fs::read(beside(&dir.db(), DAMAGED)).expect("read");
            damaged != b"former"
        };
        assert!(!(is_new && beside(&dir.db(), "-wal").exists()), "{writes}");
        // the next start
        let said = at_start(&dir.db(), &dir.cache());
        let after = dump(&dir.db());
        assert_eq!(after["user_state"], marks, "{writes}");
        assert_eq!(check(&dir.db()), Health::Sound, "{writes}");
        let left = dir.files();
        assert!(
            left.iter()
                .all(|f| f == "library.sqlite" || f.contains(".damaged")),
            "{writes}: {left:?}"
        );
        match &said {
            Some(Ok(r)) => assert_eq!(*r, Repair::default(), "{writes}"),
            Some(Err(_)) => old += 1,
            None => assert!(through, "{writes}: a repair cut short is said"),
        }
        new += u32::from(matches!(said, Some(Ok(_))));
        assert!(at_start(&dir.db(), &dir.cache()).is_none(), "{writes}");
        if through {
            break;
        }
    }
    assert!(
        old > 3 && new > 3,
        "cut before and after the new one was made: {old} {new}"
    );
}

/// The repair tried on a real one, named by `TERN_REPAIR_DB` (never kept here): works on a
/// copy of it. Prints counts only.
#[test]
#[ignore = "needs a damaged library: TERN_REPAIR_DB"]
fn a_real_one() {
    let from = std::env::var_os("TERN_REPAIR_DB").expect("TERN_REPAIR_DB");
    let dir = Dir::new("real");
    std::fs::copy(&from, dir.db()).expect("copied");
    println!("check: {:?}", check(&dir.db()));
    let began = std::time::Instant::now();
    println!("repair: {:?} in {:?}", dir.repair(), began.elapsed());
    println!("check: {:?}", check(&dir.db()));
    if let Some(to) = std::env::var_os("TERN_REPAIR_TO") {
        std::fs::copy(dir.db(), to).expect("copied");
    }
}
