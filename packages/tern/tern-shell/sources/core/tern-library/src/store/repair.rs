// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's database checked, and made anew from what still reads of it: a card can give
//! back a page of it as garbage, and SQLite then fails on whatever needs that page, for good.
//!
//! **The check** ([`Library::check`]) changes nothing: SQLite's own `integrity_check` and
//! `foreign_key_check`, and when they find something, whether the user's own part reads whole
//! (what was watched and where each file was left, the files and places that hangs on, the
//! titles, whose posters the user may have picked, and what a restored backup has waiting).
//!
//! **The repair** is asked for while the program runs ([`ask`]) and done as it starts next
//! ([`at_start`]), before anything opens the database. A new file is made beside the old one by
//! Tern's own [`super::MIGRATIONS`], at the old one's schema, and each table's rows are copied
//! with their ids: all at once, or, where a page doesn't read, one at a time past it (`walk`), so
//! that a bad page costs its own rows only. Which rows those were is known from the table's
//! indexes; a place, a file and a picture are made again from them ([`IN_INDEXES`]). What
//! referred to a lost row loses the reference or goes, as the schema says, and a title that
//! lost something is due to be fetched again. The new file is taken only when it passes the
//! check, opened as the library is.
//!
//! **The files**, all beside the database: `.repair`, the marker (a [`Step`]); `.new`, the
//! new one while it is made; `.damaged`, the old one, kept (one: a former one goes).
//!
//! **A power cut** at any point leaves the old one or the new one, whole:
//! - while the new one is made and checked, the old one is in its place and only read (SQLite
//!   may take the commits left in its `-wal` in, as at any opening). The marker says so first
//!   ([`Step::Begun`]), so a repair that ended the program isn't tried again;
//! - the old one is moved away only once the new one is on the card, and its marker with it
//!   ([`Step::Made`]). It goes first, then its `-wal` and the others, then the new one takes
//!   its name: an old one is never in its place without its `-wal`, nor the new one beside it;
//! - no database in its place and a new one beside it is thus a move cut short: [`at_start`]
//!   ends it, before anything could make an empty one.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::path::{Path, PathBuf};

use super::meta::PictureId;
use super::{Library, check_path};
use crate::pictures::{Cache, file_name};
use crate::sqlite::{self, Connection, SQLITE_CONSTRAINT, Value};

const MARKER: &str = ".repair";
const NEW: &str = ".new";
const DAMAGED: &str = ".damaged";
/// SQLite's own files beside a database.
const SIDES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// The tables of the user's own part.
const USERS: [&str; 6] = [
    "places",
    "files",
    "user_state",
    "titles",
    "waiting_marks",
    "waiting_choices",
];
/// Those with the user's marks, a row a file.
const MARKS: [&str; 2] = ["user_state", "waiting_marks"];
/// The tables whose rows can be made again from their indexes: these hold all of a row but
/// what the program finds out again (whether a file is missing, a picture's file), and a
/// place's kind.
const IN_INDEXES: [&str; 3] = ["places", "files", "pictures"];
/// The tables whose rows are a title's (their column `title`): fetched again with it.
const OF_A_TITLE: [&str; 3] = ["seasons", "episodes", "credits"];

/// Ids tried in a row past a page that doesn't read, before the rest of the table is given up
/// (the steps grow: about three million ids).
const MISSES: i64 = 20_000;

/// What a check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// All of it reads, and its parts agree.
    Sound,
    /// Some doesn't; `marks`: whether the user's own part reads whole.
    Damaged { marks: bool },
}

/// The user's marks a repair lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarksLost {
    /// Those of this many files.
    Files(u32),
    /// Some, and what would say how many doesn't read either.
    Some,
    /// All there were.
    All,
    /// All, as nothing of the old database read: the new one starts empty.
    Anew,
}

impl Default for MarksLost {
    fn default() -> MarksLost {
        MarksLost::Files(0)
    }
}

/// What a repair did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repair {
    /// Rows of what is fetched or found out again that were lost.
    pub refetched: u32,
    pub marks_lost: MarksLost,
    /// Rows made again from the indexes (for the log).
    pub rebuilt: u32,
}

/// Why a repair wasn't done: for the log.
pub type Failure = Box<dyn std::error::Error + Send + Sync>;

/// How far a repair is, as the marker says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Asked,
    /// Tried: whatever comes, not again.
    Begun,
    /// The new one is whole and on the card: it takes the old one's place.
    Made(Repair),
}

impl Step {
    fn text(self) -> String {
        match self {
            Step::Asked => "asked\n".into(),
            Step::Begun => "begun\n".into(),
            Step::Made(r) => {
                let marks = match r.marks_lost {
                    MarksLost::Files(n) => n.to_string(),
                    MarksLost::Some => "some".into(),
                    MarksLost::All => "all".into(),
                    MarksLost::Anew => "anew".into(),
                };
                format!("made {} {marks} {}\n", r.refetched, r.rebuilt)
            }
        }
    }

    /// A marker that can't be read is one of a repair begun: not tried again.
    fn parse(text: &str) -> Step {
        let words: Vec<&str> = text.split_whitespace().collect();
        let n = |i: usize| words.get(i).and_then(|w| w.parse().ok());
        let marks = match words.get(2) {
            Some(&"some") => Some(MarksLost::Some),
            Some(&"all") => Some(MarksLost::All),
            Some(&"anew") => Some(MarksLost::Anew),
            _ => n(2).map(MarksLost::Files),
        };
        match (words.first(), n(1), marks, n(3)) {
            (Some(&"asked"), ..) => Step::Asked,
            (Some(&"made"), Some(refetched), Some(marks_lost), Some(rebuilt)) => {
                Step::Made(Repair {
                    refetched,
                    marks_lost,
                    rebuilt,
                })
            }
            _ => Step::Begun,
        }
    }
}

/// `path` with `suffix` after its name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(suffix);
    PathBuf::from(p)
}

// What is written on the card, each a point a power cut can come before (the tests cut there).

fn mark(path: &Path, step: Step) -> std::io::Result<()> {
    cut();
    tern_core::store::save(&beside(path, MARKER), &step.text())
}

fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    cut();
    tern_core::store::rename(from, to)
}

fn remove(path: &Path) -> std::io::Result<()> {
    cut();
    tern_core::store::remove(path)
}

#[cfg(not(test))]
fn cut() {}
#[cfg(test)]
use tests::cut;

/// Asks for a repair of the database at `path` when the program starts next.
pub fn ask(path: &Path) -> std::io::Result<()> {
    mark(path, Step::Asked)
}

/// Whether a repair of the database at `path` is asked for or under way: it isn't to be
/// opened but by who has it open already.
pub fn pending(path: &Path) -> bool {
    beside(path, MARKER).exists()
}

/// Before anything opens the database at `path`: a repair asked for is done, one cut short
/// is ended. How it went, once for each asked; none when none was. `cache` is where the
/// pictures' files are.
pub fn at_start(path: &Path, cache: &Cache) -> Option<Result<Repair, Failure>> {
    check_path(path).ok()?;
    let (marker, new) = (beside(path, MARKER), beside(path, NEW));
    let step = match std::fs::read(&marker) {
        Ok(b) => Some(Step::parse(&String::from_utf8_lossy(&b))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(Step::Begun),
    };
    let cut_short = !path.exists() && new.exists();
    let went = match step {
        Some(Step::Asked) if !cut_short => begin(path, cache),
        Some(Step::Made(r)) => swap(path).map(|()| r),
        // its marker lost with it: what was lost isn't known any more
        _ if cut_short => swap(path).map(|()| Repair::default()),
        Some(Step::Asked | Step::Begun) => Err("the program ended while it was made".into()),
        None => return None,
    };
    // over, unless the new one is still all there is (the next start tries to move it again)
    if path.exists() || !new.exists() {
        let _ = discard(&new).and_then(|()| remove(&marker));
        let _ = path
            .parent()
            .map(|d| File::open(d).and_then(|d| d.sync_all()));
    }
    Some(went)
}

fn begin(path: &Path, cache: &Cache) -> Result<Repair, Failure> {
    if !path.exists() {
        return Err("there is no database".into());
    }
    let new = beside(path, NEW);
    mark(path, Step::Begun)?;
    discard(&new)?;
    let repair = make(path, &new, cache)?;
    // a former damaged one goes now: from here on the name is this one's
    discard(&beside(path, DAMAGED))?;
    mark(path, Step::Made(repair))?;
    swap(path)?;
    Ok(repair)
}

/// The database at `path` and SQLite's files beside it removed.
fn discard(path: &Path) -> std::io::Result<()> {
    for side in SIDES {
        remove(&beside(path, side))?;
    }
    remove(path)
}

/// The new one put in the old one's place, which is kept as `.damaged` (the module's
/// comment); one cut short is gone on with. Failing, the old one is put back.
fn swap(path: &Path) -> Result<(), Failure> {
    let (new, damaged) = (beside(path, NEW), beside(path, DAMAGED));
    if !new.exists() {
        // moved already: only the marker was left
        return path
            .exists()
            .then_some(())
            .ok_or("the new one is gone".into());
    }
    let sides = || std::iter::once("").chain(SIDES);
    let moved = sides()
        .map(|side| (beside(path, side), beside(&damaged, side)))
        .filter(|(from, _)| from.exists())
        .try_for_each(|(from, to)| rename(&from, &to))
        .and_then(|()| rename(&new, path));
    if let Err(e) = moved {
        // the database last: until then the next start would end the move
        for side in SIDES.into_iter().chain([""]) {
            let (from, to) = (beside(&damaged, side), beside(path, side));
            if from.exists() && !to.exists() {
                rename(&from, &to)?;
            }
        }
        return Err(e.into());
    }
    Ok(())
}

/// The database `new` made from what reads of `old`, checked and on the card.
fn make(old: &Path, new: &Path, cache: &Cache) -> Result<Repair, Failure> {
    let mut due = Due::default();
    let repair = match version_of(old)? {
        Some(version) => salvage(old, new, version, cache, &mut due)?,
        // nothing reads: a new, empty library
        None => Repair {
            marks_lost: MarksLost::Anew,
            ..Repair::default()
        },
    };
    let mut lib = Library::open(new)?;
    due.apply(&mut lib)?;
    if lib.check()? != Health::Sound {
        return Err("the new one isn't sound".into());
    }
    drop(lib);
    // closed by its last connection, all of it is in the one file
    if beside(new, "-wal").exists() {
        return Err("the new one didn't close".into());
    }
    File::open(new)?.sync_all()?;
    cut();
    Ok(repair)
}

/// The version of `old`'s schema; none when it can't be read as a database at all.
fn version_of(old: &Path) -> Result<Option<usize>, Failure> {
    let read = Library::connect(old).and_then(|mut lib| {
        let version = lib.our_version()?;
        Ok((version, lib.has_tables()?))
    });
    match read {
        Ok((0, true)) => Err("a library without its schema's version".into()),
        Ok((version, _)) => Ok(Some(usize::try_from(version)?)),
        Err(e) if e.damage() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// What `r` read, or none where the damage is in the way: a page that doesn't read, or a row
/// read from one that can't be a row of the table.
fn readable<T>(r: sqlite::Result<T>) -> sqlite::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.damage() || e.primary() == SQLITE_CONSTRAINT => Ok(None),
        Err(e) => Err(e),
    }
}

/// A value of a lost row, as an index holds it.
enum Cell {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}

impl Cell {
    fn value(&self) -> Value<'_> {
        match self {
            Cell::Null => Value::Null,
            Cell::Int(v) => Value::Int(*v),
            Cell::Text(v) => Value::Text(v),
            Cell::Blob(v) => Value::Blob(v),
        }
    }
}

/// Rows a table doesn't have: by their ids, the columns its indexes have of each.
#[derive(Default)]
struct Lost {
    rows: BTreeMap<i64, BTreeMap<String, Cell>>,
    /// Some may be missing here: no index reads to its end.
    unknown: bool,
}

/// `table`'s columns in `db` (`main` or `old`), with their declared types.
fn columns(c: &Connection, db: &str, table: &str) -> sqlite::Result<Vec<(String, String)>> {
    c.prepare(&format!("PRAGMA {db}.table_info(\"{table}\")"))?
        .query(&[], |r| Ok((r.text(1)?, r.text(2)?)))
}

/// `names` quoted, each with `after`, as a list.
fn listed<'a>(names: impl IntoIterator<Item = &'a String>, after: &str) -> String {
    let quoted: Vec<String> = names
        .into_iter()
        .map(|n| format!("\"{n}\"{after}"))
        .collect();
    quoted.join(", ")
}

/// The rows the indexes of `table` in `db` have and `table` in `main` doesn't. An index that
/// doesn't read to its end is read from both.
fn only_indexed(c: &Connection, db: &str, table: &str) -> sqlite::Result<Lost> {
    let types: HashMap<String, String> = columns(c, db, table)?.into_iter().collect();
    let mut lost = Lost {
        unknown: true,
        ..Lost::default()
    };
    // those of a part of the rows only can't tell
    let indexes = c
        .prepare(&format!("PRAGMA {db}.index_list(\"{table}\")"))?
        .query(&[], |r| Ok((r.text(1)?, r.int(4)? != 0)))?;
    for (index, _) in indexes.into_iter().filter(|(_, partial)| !partial) {
        let names = c
            .prepare(&format!("PRAGMA {db}.index_info(\"{index}\")"))?
            .query(&[], |r| r.text(2))?;
        for order in ["", " DESC"] {
            let mut q = c.prepare(&format!(
                "SELECT rowid, {} FROM {db}.\"{table}\" INDEXED BY \"{index}\" \
                 WHERE rowid NOT IN (SELECT rowid FROM main.\"{table}\") ORDER BY {}",
                listed(&names, ""),
                listed(&names, order)
            ))?;
            let read = q.query(&[], |r| {
                let row = lost.rows.entry(r.int(0)?).or_default();
                for (i, name) in names.iter().enumerate() {
                    let i = i + 1;
                    let cell = match (r.opt_int(i)?, types.get(name).map(String::as_str)) {
                        (None, _) => Cell::Null,
                        (Some(v), Some("INTEGER")) => Cell::Int(v),
                        (Some(_), Some("BLOB")) => Cell::Blob(r.blob(i)?),
                        (Some(_), _) => Cell::Text(r.text(i)?),
                    };
                    row.insert(name.clone(), cell);
                }
                Ok(())
            });
            if readable(read)?.is_some() {
                lost.unknown = false;
                break;
            }
        }
    }
    Ok(lost)
}

/// Copies the rows of `table` that read, from `old` to `main`; those that don't.
fn copy(c: &Connection, table: &str) -> sqlite::Result<Lost> {
    let names: Vec<String> = columns(c, "main", table)?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let names = listed(&names, "");
    let all = format!(
        "INSERT INTO main.\"{table}\" (rowid, {names}) \
         SELECT rowid, {names} FROM old.\"{table}\" NOT INDEXED"
    );
    let mut one = c.prepare(&format!("{all} WHERE rowid = ?1"))?;
    let whole = readable(c.prepare(&all)?.execute(&[]))?.is_some();
    if !whole {
        walk(c, table, &mut one)?;
    }
    let mut lost = only_indexed(c, "old", table)?;
    lost.unknown &= !whole;
    // one the walk stepped over
    let mut found = Vec::new();
    for &id in lost.rows.keys() {
        if readable(one.execute(&[Value::Int(id)]))?.is_some_and(|n| n > 0) {
            found.push(id);
        }
    }
    for id in found {
        lost.rows.remove(&id);
    }
    Ok(lost)
}

/// The rows of `old`'s `table` copied one at a time (`one`): from each to the next, and past a
/// page that doesn't read by trying the ids after it (Tern's are all above 0).
fn walk(c: &Connection, table: &str, one: &mut sqlite::Statement) -> sqlite::Result<()> {
    let mut next = c.prepare(&format!(
        "SELECT rowid FROM old.\"{table}\" NOT INDEXED WHERE rowid >= ?1 ORDER BY rowid LIMIT 1"
    ))?;
    let (mut at, mut misses) = (i64::MIN, 0);
    while misses < MISSES {
        match readable(next.query_one(&[Value::Int(at)], |r| r.int(0)))? {
            Some(None) => return Ok(()),
            Some(Some(id)) => {
                let _ = readable(one.execute(&[Value::Int(id)]))?;
                misses = 0;
                let Some(after) = id.checked_add(1) else {
                    return Ok(());
                };
                at = after;
            }
            None => {
                misses += 1;
                at = at.max(0).saturating_add(1 + misses / 64);
            }
        }
    }
    Ok(())
}

/// What is to be fetched again for the rows that were lost.
#[derive(Default)]
struct Due {
    titles: BTreeSet<i64>,
    /// A title's rows were lost, and which title's isn't known.
    every_title: bool,
    /// Collections were lost: the films in one that isn't there.
    collections: bool,
    /// Something of Explore's lists was.
    lists: bool,
}

impl Due {
    /// As the schema's steps 15 and 16 do it: due at once, at the fetcher's pace.
    fn apply(mut self, lib: &mut Library) -> super::Result<()> {
        if self.collections {
            self.titles.extend(
                lib.stmt(
                    "SELECT id FROM titles WHERE collection IS NOT NULL \
                     AND collection NOT IN (SELECT tmdb FROM collections)",
                )?
                .query(&[], |r| r.int(0))?,
            );
        }
        let mut titles: Vec<Value<'_>> = self.titles.into_iter().map(Value::Int).collect();
        if self.every_title {
            titles = vec![Value::Null];
        }
        for title in titles {
            for sql in [
                "UPDATE titles SET fetched = 0 WHERE ?1 IS NULL OR id = ?1",
                "UPDATE seasons SET fetched = 0 WHERE ?1 IS NULL OR title = ?1",
                "UPDATE groups SET tried = NULL WHERE state = 1 AND (?1 IS NULL OR title = ?1)",
            ] {
                lib.stmt(sql)?.execute(&[title])?;
            }
        }
        if self.lists {
            lib.stmt("DELETE FROM explore_lists")?.execute(&[])?;
        }
        Ok(())
    }
}

impl Repair {
    /// `n` rows of `table` lost.
    fn count(&mut self, table: &str, n: usize) {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        match (MARKS.contains(&table), &mut self.marks_lost) {
            (true, MarksLost::Files(of)) => *of = of.saturating_add(n),
            // more than can be counted already
            (true, _) => {}
            (false, _) => self.refetched = self.refetched.saturating_add(n),
        }
    }
}

/// The library `new` at schema `version`, with what reads of `old`'s rows.
fn salvage(
    old: &Path,
    new: &Path,
    version: usize,
    cache: &Cache,
    due: &mut Due,
) -> Result<Repair, Failure> {
    let mut lib = Library::connect(new)?;
    // no use before it is whole: flushed once, at the end. No transaction around it all: SQLite
    // writes nothing more in one that met damage
    lib.conn
        .execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;")?;
    lib.migrate(0, version)?;
    lib.conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    let named = |what: &str| {
        lib.conn
            .prepare(what)?
            .query(&[], |r| Ok((r.text(0)?, r.text(1)?)))
    };
    let tables =
        named("SELECT name, '' FROM main.sqlite_schema WHERE type = 'table' ORDER BY rowid")?;
    // the indexes after the rows (those of a key are the table's own)
    let indexes = named(
        "SELECT name, sql FROM main.sqlite_schema WHERE type = 'index' AND sql IS NOT NULL \
         ORDER BY rowid",
    )?;
    for (name, _) in &indexes {
        lib.conn
            .execute_batch(&format!("DROP INDEX main.\"{name}\""))?;
    }
    let from = old.to_str().ok_or("a path that isn't UTF-8")?;
    lib.conn
        .prepare("ATTACH ?1 AS old")?
        .execute(&[Value::Text(from)])?;
    let mut repair = Repair::default();
    for (table, _) in &tables {
        // SQLite's own (`sqlite_sequence`): not of rows with ids that matter
        if table.starts_with("sqlite_") {
            continue;
        }
        let mut lost = copy(&lib.conn, table)?;
        if IN_INDEXES.contains(&table.as_str()) {
            make_again(&mut lib, table, &mut lost, cache, &mut repair)?;
        }
        if lost.rows.is_empty() && !lost.unknown {
            continue;
        }
        // one at least, where only that some were is known
        repair.count(table, lost.rows.len().max(1));
        let none_read = || -> sqlite::Result<bool> {
            let mut q = lib
                .conn
                .prepare(&format!("SELECT 1 FROM main.\"{table}\" LIMIT 1"))?;
            Ok(q.query_one(&[], |r| r.int(0))?.is_none())
        };
        if table == "user_state" && lost.unknown {
            repair.marks_lost = match none_read()? {
                true => MarksLost::All,
                false => MarksLost::Some,
            };
        }
        if table == "waiting_marks" && lost.unknown && repair.marks_lost != MarksLost::All {
            repair.marks_lost = MarksLost::Some;
        }
        if OF_A_TITLE.contains(&table.as_str()) {
            due.every_title |= lost.unknown;
            for row in lost.rows.values() {
                match row.get("title") {
                    Some(Cell::Int(title)) => _ = due.titles.insert(*title),
                    _ => due.every_title = true,
                }
            }
        }
        due.collections |= table == "collections";
        due.lists |= table.starts_with("explore_");
    }
    if tables.iter().any(|(t, _)| t == "sqlite_sequence") {
        sequences(&lib.conn)?;
    }
    references(&lib.conn, &mut repair, due)?;
    for (_, sql) in &indexes {
        lib.conn.execute_batch(sql)?;
    }
    Ok(repair)
}

/// The lost rows of `table` made again from what its indexes have of them; a picture with the
/// cache's file of it, if that is there. Those that can't be stay in `lost`.
fn make_again(
    lib: &mut Library,
    table: &str,
    lost: &mut Lost,
    cache: &Cache,
    repair: &mut Repair,
) -> super::Result<()> {
    let mut made = Vec::new();
    for (&id, row) in &lost.rows {
        let marks: String = (0..row.len()).map(|i| format!(", ?{}", i + 2)).collect();
        let values: Vec<Value<'_>> = std::iter::once(Value::Int(id))
            .chain(row.values().map(Cell::value))
            .collect();
        let sql = format!(
            "INSERT INTO main.\"{table}\" (rowid, {}) VALUES (?1{marks})",
            listed(row.keys(), "")
        );
        if readable(lib.conn.prepare(&sql)?.execute(&values))?.is_none() {
            continue;
        }
        made.push(id);
        repair.rebuilt += 1;
        if let (Some(Cell::Text(path)), Some(Cell::Text(size))) = (row.get("path"), row.get("size"))
        {
            let file = file_name(size, path);
            match cache.stat(&file) {
                Ok((bytes, at)) => lib.picture_fetched(PictureId(id), &file, bytes, at)?,
                Err(_) => repair.count(table, 1),
            }
        }
    }
    for id in made {
        lost.rows.remove(&id);
    }
    Ok(())
}

/// The last id each table gave (`AUTOINCREMENT`): the old one's, or its highest row's.
fn sequences(c: &Connection) -> sqlite::Result<()> {
    let mut last: BTreeMap<String, i64> = BTreeMap::new();
    for db in ["main", "old"] {
        let read = c
            .prepare(&format!("SELECT name, seq FROM {db}.sqlite_sequence"))?
            .query(&[], |r| {
                let (name, seq) = (r.text(0)?, r.int(1)?);
                // a table with no row yet has one of 0 or none: as the old one has it
                if db == "old" || seq > 0 {
                    let kept = last.entry(name).or_insert(seq);
                    *kept = seq.max(*kept);
                }
                Ok(())
            });
        let _ = readable(read)?;
    }
    c.execute_batch("DELETE FROM main.sqlite_sequence")?;
    let mut put = c.prepare("INSERT INTO main.sqlite_sequence (name, seq) VALUES (?1, ?2)")?;
    for (name, seq) in &last {
        put.execute(&[Value::Text(name), Value::Int(*seq)])?;
    }
    Ok(())
}

/// What refers to a row that isn't there: the reference set to none where the schema says so
/// (`ON DELETE SET NULL`), the row dropped otherwise; again until nothing does (a row dropped
/// may have been referred to).
fn references(c: &Connection, repair: &mut Repair, due: &mut Due) -> Result<(), Failure> {
    // places, files, what is a file's: the schema is no deeper than this
    for _ in 0..8 {
        let broken = c
            .prepare("PRAGMA main.foreign_key_check")?
            .query(&[], |r| Ok((r.text(0)?, r.int(1)?, r.int(3)?)))?;
        if broken.is_empty() {
            return Ok(());
        }
        for (table, row, key) in broken {
            let (column, set_null) = c
                .prepare(&format!("PRAGMA main.foreign_key_list(\"{table}\")"))?
                .query(&[], |r| {
                    Ok((r.int(0)?, r.text(3)?, r.text(6)? == "SET NULL"))
                })?
                .into_iter()
                .find_map(|(id, column, null)| (id == key).then_some((column, null)))
                .ok_or("a reference the schema doesn't have")?;
            let run = |sql: &str| c.prepare(sql)?.execute(&[Value::Int(row)]);
            if table == "titles" {
                due.titles.insert(row);
            } else if OF_A_TITLE.contains(&table.as_str()) {
                due.titles.extend(
                    c.prepare(&format!(
                        "SELECT title FROM main.\"{table}\" WHERE rowid = ?1"
                    ))?
                    .query(&[Value::Int(row)], |r| r.int(0))?,
                );
            }
            due.lists |= table.starts_with("explore_");
            if set_null {
                run(&format!(
                    "UPDATE main.\"{table}\" SET \"{column}\" = NULL WHERE rowid = ?1"
                ))?;
            } else {
                let n = run(&format!("DELETE FROM main.\"{table}\" WHERE rowid = ?1"))?;
                repair.count(&table, n);
            }
            match table.as_str() {
                // recognised again by the next scan, which gives it its group
                "recognised" => _ = run("UPDATE main.recognised SET rules = 0 WHERE file = ?1")?,
                "collections" => {
                    _ = run("UPDATE main.collections SET fetched = NULL WHERE tmdb = ?1")?;
                }
                _ => {}
            }
        }
    }
    Err("references that stay broken".into())
}

impl Library {
    /// Reads the whole database and says how it is, changing nothing. Damage met on the way is
    /// what was looked for, not an error.
    pub fn check(&mut self) -> super::Result<Health> {
        let c = &self.conn;
        let whole = c
            .prepare("PRAGMA integrity_check")
            .and_then(|mut q| q.query(&[], |r| r.text(0)));
        let whole = readable(whole)?.is_some_and(|said| said == ["ok"]);
        let broken = c
            .prepare("PRAGMA foreign_key_check")
            .and_then(|mut q| q.query(&[], |r| r.text(0)));
        if whole && readable(broken)?.is_some_and(|tables| tables.is_empty()) {
            return Ok(Health::Sound);
        }
        for table in USERS {
            if !self.reads_whole(table)? {
                return Ok(Health::Damaged { marks: false });
            }
        }
        Ok(Health::Damaged { marks: true })
    }

    /// Whether every row of `table` reads, its indexes know of no other, and none is without
    /// the row it goes with (a repair drops such a one).
    fn reads_whole(&self, table: &str) -> super::Result<bool> {
        let c = &self.conn;
        let read = c
            .prepare(&format!("SELECT * FROM main.\"{table}\" NOT INDEXED"))
            .and_then(|mut q| q.query(&[], |_| Ok(())));
        let more = readable(only_indexed(c, "main", table))?;
        if readable(read)?.is_none() || more.is_none_or(|lost| !lost.rows.is_empty()) {
            return Ok(false);
        }
        // a title's references are to pictures only, which it does without
        if table == "titles" {
            return Ok(true);
        }
        let alone = c
            .prepare(&format!("PRAGMA foreign_key_check(\"{table}\")"))
            .and_then(|mut q| q.query(&[], |_| Ok(())));
        Ok(readable(alone)?.is_some_and(|rows| rows.is_empty()))
    }
}

#[cfg(test)]
mod tests;
