// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's store: one SQLite database on the box's own storage ([`DEFAULT_PATH`], beside
//! the settings store), never on a share.
//!
//! Tables (schema version 20, [`MIGRATIONS`]: one step per version):
//! - `places`: a place's root folder on the box (bytes, as the file system has it, its
//!   components normalised: no trailing or doubled `/`), what it holds as the user said
//!   ([`PlaceKind`], `kind`), what its files mostly are (`detected`, counted after each whole
//!   scan; step 2), and whether a whole scan has been through it (`scanned`; step 2);
//! - `files`: a video file in a place (its id never used again for another: `AUTOINCREMENT`,
//!   step 3): its path relative to the root (bytes), size, modified time (ns), when a scan
//!   first saw it (`first_seen`, s) and since when it is missing (`missing_since`, s; NULL
//!   while there);
//! - `recognised`: what a file was recognised as ([`Recognised`]), with the rules' version;
//! - `user_state`: the user's state per file: resume position, duration, watched, last
//!   played, play count.
//! - Step 4 (TMDB, `meta`): `groups`, what is matched as one (a film's files by title and year,
//!   or by an id in their names; a show's episodes by its name and year), each recognised file
//!   in one (`recognised.grp`), with its match state and the title it was matched to;
//!   `titles` (a film or a show as TMDB has it: ids, title, year, overview, runtime, genres,
//!   certification, its pictures, the language it was fetched in and when; whether the user
//!   picked its poster or its backdrop, `poster_picked` and `backdrop_picked`, step 6),
//!   `seasons`, `episodes`, `people` and `credits` (the top-billed cast and the directors),
//!   `pictures` (TMDB's picture paths at the size fetched, the cache's file of each, its size
//!   and when it was last used).
//! - Step 5 made the unmatched due again (the matcher tries more names); step 7 moved the
//!   backdrops from 1280 wide to TMDB's own files (`original`), to be fetched again.
//! - Step 8: `state`, what the library's rows are at, by key: `backdrop_size`, the image
//!   server's size the titles' backdrops are at (none: `original`, where step 7 left them;
//!   [`Library::use_backdrop_size`] moves them to another).
//! - Step 9 (MDBList, `ratings`): `ratings`, a film's or a show's scores by its kind and TMDB
//!   id (IMDb's, Rotten Tomatoes' critics' and audience's, each on a scale of 100 with its
//!   votes) and when they were fetched (kept 7 days at most, MDBList's terms); Explore's lists
//!   kept on the box, `explore_lists` (a list's key, its language, the score it is in the
//!   order of if any, when it was fetched) and
//!   `explore_items` (each film of it in its order: TMDB id, title, year, overview, its
//!   poster's and backdrop's pictures, which are no library title's).
//! - Step 10: Explore's lists of shows beside the films': `explore_lists.kind`, what a list
//!   holds (1 films, the lists kept before; 2 shows), its items' TMDB ids of that kind.
//! - Step 11: backdrops without text come first now (`tmdb::api`): every title whose
//!   backdrop the user didn't pick (`backdrop_picked`) is due to be fetched again at once
//!   (its `fetched` 0, its groups' `tried` cleared), at the fetcher's pace; its old backdrop
//!   stays shown until the new one comes ([`Library::put_title`]).
//! - Step 12: Explore's lists hold only what is available in a country now (`crate::explore`),
//!   kept with their scope in `explore_lists.language` (the language, the country, the
//!   English switch: `crate::explore::scope`): the lists kept before, of everything, go
//!   (fetched again when a UI asks).
//! - Step 13: each score's own time (`imdb_at`, `rt_critics_at`, `rt_audience_at`: when an
//!   answer last carried it), so that an answer without a source keeps the score had
//!   ([`Library::put_ratings`]); the scores kept are taken as given at their row's `fetched`.
//! - Step 14 (ADR-0016): `arr_hints`, the ids a Radarr or Sonarr gave for a file (whether a
//!   film's, its TMDB id, its TVDB id), kept with its row so that a later recognition of the
//!   file (changed, moved, new rules) keeps them ([`crate::scan::Hint`]).
//! - Step 15: a title's people are its cast (`credits.role` 0), directors or a show's
//!   creators (1) and a film's writers (2), each of the cast with their portrait
//!   (`credits.profile`, a picture row fetched only when a UI asks); the table made anew, and
//!   every matched title due to be fetched again (as step 11) for its 20 of the cast and its
//!   writers.
//! - Step 16 (ADR-0018, `films`): `titles.collection`, a film's TMDB collection, and
//!   `collections`: each one a film named (its TMDB id, name, poster and backdrop as the film's
//!   details gave them), and once its own details are fetched (`fetched`, in `language`) its
//!   overview, how many films TMDB counts in it (`parts`), and its pictures chosen as a
//!   title's are (a logo when TMDB has one); every matched film due to be fetched again (as
//!   step 15) for its collection.
//! - Step 17: `runtimes`, a film's versions' lengths as their files' probe read them.
//! - Step 18: `air_times`, when the coming episodes air (UTC), by the show's TMDB id, as the
//!   user's Sonarr has it ([`Library::put_air_times`]); the logos TMDB has as `.svg`, which
//!   were given up as unreadable, due again (asked as `.png` now: `tmdb::api::picture`).
//! - Step 19: the episodes of a show that was in two groups are in one ([`meta`]'s comment).
//! - Step 20 (ADR-0023, [`backup`]): what a restored backup has for files, folders and titles
//!   that aren't in the library: `waiting_marks` (a file's marks, and all that says which title
//!   it is; `path_only`: they wait for that path only) and `waiting_choices` (`what` 1: when a
//!   file was added, by its path; 2: what a folder was said to hold, by its path; 3: a title's
//!   artwork picked, by its kind and TMDB id).
//!
//! `state` also has `introdb` ([`Library::introdb`]): where IntroDB's data, a file beside the
//! pictures, stands.
//!
//! **The user's state survives** because it hangs on the file's row (`files.id`), and the
//! scanner keeps that row: a rescan finds the same place and path (a changed size or time
//! updates the row, it doesn't replace it); a file moved or renamed within its place is the
//! row of a path that went away with the same size and modified time (a rename keeps the
//! time), given the new path (`scan`); a file gone is only marked missing, and comes back
//! to its row when it reappears, at its old path or another; only [`Library::drop_missing`]
//! deletes, after a time the caller chooses. A file moved to another place is a new file.
//!
//! The database: WAL (readers don't wait for the scanner's writes), `synchronous = NORMAL`
//! (with WAL a power cut loses at most the last commits, never the file), foreign keys on,
//! `trusted_schema` off, temp tables in memory, the WAL trimmed to 4 MiB after checkpoints;
//! its `application_id` is Tern's, and a file with another is refused; a schema newer than
//! this program's is refused, not touched. Every statement is prepared once and kept.
//!
//! [`Library::open`] refuses a relative path, one under the shares (`/storage/network`) by
//! its text or by its folder's real path, and a database file that is a symbolic link
//! (`SQLITE_OPEN_NOFOLLOW`); the folder must exist (the settings store makes
//! `/storage/.config/tern-shell`). SQLite itself makes the database's `-wal` and `-shm` files
//! beside it. A damaged database is checked and made anew by [`repair`].

use std::collections::HashMap;

/// A recognised file's group key in SQL, over `recognised`'s own columns (named by the
/// table's, so that a subquery over `groups`, which has a `kind` and a `year`, doesn't take
/// its own): what
/// [`meta::group_key`] makes in Rust (`lower` folds ASCII only, as `to_ascii_lowercase`).
macro_rules! group_key_sql {
    () => {
        "(recognised.kind || '|' || CASE WHEN recognised.tmdb IS NOT NULL \
         THEN 'tmdb:' || recognised.tmdb WHEN recognised.imdb IS NOT NULL \
         THEN 'imdb:' || recognised.imdb \
         ELSE lower(recognised.title) || '|' || coalesce(recognised.year, '') END)"
    };
}
/// A title's ratings' columns as the queries name them (`rt.`, the `ratings` table joined on
/// the title's kind and TMDB id): what `ratings::read_ratings` reads.
macro_rules! ratings_cols {
    () => {
        "rt.imdb, rt.imdb_votes, rt.rt_critics, rt.rt_critics_votes, rt.rt_audience, \
         rt.rt_audience_votes"
    };
}
/// The order of the library's ratings ([`ratings::audience`]: IMDb's users' score), as SQL
/// over `rt.`: the best first, more votes first among equals, those without one last.
macro_rules! by_audience {
    () => {
        "rt.imdb IS NULL, rt.imdb DESC, coalesce(rt.imdb_votes, 0) DESC"
    };
}
use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::recognise::{Date, Episode, Film, Ids, PlaceKind, RULES, Recognised};
use crate::sqlite::{self, Connection, Statement, Value};

/// Where the program keeps the library: beside the settings store
/// (`tern_core::store::STORE_PATH`), on the box's own card. A parameter of [`Library::open`];
/// the host passes this one.
pub const DEFAULT_PATH: &str = "/storage/.config/tern-shell/library.sqlite";

/// `PRAGMA application_id`: "Tern" in ASCII.
pub const APPLICATION_ID: i64 = 0x5465_726E;

/// The schema, one step per version: version `n` is the first `n` steps.
pub const MIGRATIONS: &[&str] = &[
    // 1: places, files, recognised, user_state
    "CREATE TABLE places (
        id INTEGER PRIMARY KEY,
        root BLOB NOT NULL UNIQUE,
        kind INTEGER NOT NULL DEFAULT 0 CHECK (kind IN (0, 1, 2))
    ) STRICT;
    CREATE TABLE files (
        id INTEGER PRIMARY KEY,
        place INTEGER NOT NULL REFERENCES places (id) ON DELETE CASCADE,
        path BLOB NOT NULL,
        size INTEGER NOT NULL,
        mtime INTEGER NOT NULL,
        first_seen INTEGER NOT NULL,
        missing_since INTEGER,
        UNIQUE (place, path)
    ) STRICT;
    CREATE INDEX files_by_stat ON files (place, size, mtime);
    CREATE INDEX files_by_first_seen ON files (first_seen DESC, mtime DESC);
    CREATE TABLE recognised (
        file INTEGER PRIMARY KEY REFERENCES files (id) ON DELETE CASCADE,
        rules INTEGER NOT NULL,
        kind INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),
        title TEXT NOT NULL,
        year INTEGER,
        edition TEXT,
        part INTEGER,
        season INTEGER,
        episode INTEGER,
        episodes TEXT NOT NULL DEFAULT '',
        title_hint TEXT,
        air_date TEXT,
        tmdb INTEGER,
        imdb TEXT,
        tvdb INTEGER
    ) STRICT;
    CREATE INDEX recognised_by_title ON recognised (kind, title COLLATE NOCASE, year);
    CREATE TABLE user_state (
        file INTEGER PRIMARY KEY REFERENCES files (id) ON DELETE CASCADE,
        position_ms INTEGER NOT NULL DEFAULT 0,
        duration_ms INTEGER,
        watched INTEGER NOT NULL DEFAULT 0 CHECK (watched IN (0, 1)),
        last_played INTEGER,
        play_count INTEGER NOT NULL DEFAULT 0
    ) STRICT;
    CREATE INDEX user_state_by_last_played ON user_state (last_played DESC);",
    // 2: a place's first whole scan done (`scanned`), and what its files are mostly
    // (`detected`: 0 neither, 1 films, 2 episodes), counted after each whole scan
    "ALTER TABLE places ADD COLUMN scanned INTEGER NOT NULL DEFAULT 0 CHECK (scanned IN (0, 1));
    ALTER TABLE places ADD COLUMN detected INTEGER NOT NULL DEFAULT 0
        CHECK (detected IN (0, 1, 2));",
    // 3: a file's id never used again (`AUTOINCREMENT`): an id a UI kept names no other file
    // after its file's row was dropped. The table made anew and its rows copied, ids kept
    // (SQLite's way to change a table: foreign keys off around it, checked before commit).
    "CREATE TABLE files_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        place INTEGER NOT NULL REFERENCES places (id) ON DELETE CASCADE,
        path BLOB NOT NULL,
        size INTEGER NOT NULL,
        mtime INTEGER NOT NULL,
        first_seen INTEGER NOT NULL,
        missing_since INTEGER,
        UNIQUE (place, path)
    ) STRICT;
    INSERT INTO files_new (id, place, path, size, mtime, first_seen, missing_since)
        SELECT id, place, path, size, mtime, first_seen, missing_since FROM files;
    DROP TABLE files;
    ALTER TABLE files_new RENAME TO files;
    CREATE INDEX files_by_stat ON files (place, size, mtime);
    CREATE INDEX files_by_first_seen ON files (first_seen DESC, mtime DESC);",
    // 4: TMDB (step 2): the groups matched as one, the titles, seasons, episodes, people and
    // pictures; every recognised film and episode put in its group (`meta::GROUP_KEY_SQL`,
    // the same key `meta::group_key` makes)
    concat!(
        "CREATE TABLE pictures (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        path TEXT NOT NULL,
        size TEXT NOT NULL,
        file TEXT,
        bytes INTEGER NOT NULL DEFAULT 0,
        fetched INTEGER,
        last_used INTEGER,
        failures INTEGER NOT NULL DEFAULT 0,
        wanted INTEGER NOT NULL DEFAULT 0 CHECK (wanted IN (0, 1)),
        UNIQUE (path, size)
    ) STRICT;
    CREATE INDEX pictures_by_use ON pictures (last_used) WHERE file IS NOT NULL;
    CREATE TABLE titles (
        id INTEGER PRIMARY KEY,
        kind INTEGER NOT NULL CHECK (kind IN (1, 2)),
        tmdb INTEGER NOT NULL,
        imdb TEXT,
        title TEXT NOT NULL,
        original_title TEXT,
        year INTEGER,
        date TEXT,
        overview TEXT,
        runtime INTEGER,
        genres TEXT NOT NULL DEFAULT '',
        certification TEXT,
        poster INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        backdrop INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        logo INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        language TEXT NOT NULL,
        fetched INTEGER NOT NULL,
        UNIQUE (kind, tmdb)
    ) STRICT;
    CREATE TABLE groups (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind INTEGER NOT NULL CHECK (kind IN (1, 2)),
        key TEXT NOT NULL UNIQUE,
        name TEXT NOT NULL,
        year INTEGER,
        tmdb_hint INTEGER,
        imdb_hint TEXT,
        state INTEGER NOT NULL DEFAULT 0 CHECK (state IN (0, 1, 2)),
        title INTEGER REFERENCES titles (id) ON DELETE SET NULL,
        tried INTEGER
    ) STRICT;
    CREATE TABLE seasons (
        title INTEGER NOT NULL REFERENCES titles (id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        name TEXT,
        overview TEXT,
        date TEXT,
        poster INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        language TEXT NOT NULL,
        fetched INTEGER NOT NULL,
        PRIMARY KEY (title, number)
    ) STRICT;
    CREATE TABLE episodes (
        title INTEGER NOT NULL REFERENCES titles (id) ON DELETE CASCADE,
        season INTEGER NOT NULL,
        number INTEGER NOT NULL,
        name TEXT,
        overview TEXT,
        date TEXT,
        runtime INTEGER,
        still INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        PRIMARY KEY (title, season, number)
    ) STRICT;
    CREATE TABLE people (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL
    ) STRICT;
    CREATE TABLE credits (
        title INTEGER NOT NULL REFERENCES titles (id) ON DELETE CASCADE,
        role INTEGER NOT NULL CHECK (role IN (0, 1)),
        ord INTEGER NOT NULL,
        person INTEGER NOT NULL REFERENCES people (id),
        character TEXT,
        PRIMARY KEY (title, role, ord)
    ) STRICT;
    ALTER TABLE recognised ADD COLUMN grp INTEGER REFERENCES groups (id) ON DELETE SET NULL;
    CREATE INDEX recognised_by_group ON recognised (grp);
    INSERT INTO groups (kind, key, name, year, tmdb_hint, imdb_hint)
        SELECT recognised.kind, ",
        group_key_sql!(),
        ", min(title), min(year), min(tmdb), min(imdb) FROM recognised
        WHERE recognised.kind IN (1, 2) GROUP BY ",
        group_key_sql!(),
        ";
    UPDATE recognised SET grp = (SELECT g.id FROM groups g WHERE g.key = ",
        group_key_sql!(),
        ") WHERE recognised.kind IN (1, 2);"
    ),
    // 5: the matcher tries more names for a title (its folders', other spellings): the
    // unmatched are due again at once, not after their week
    "UPDATE groups SET tried = NULL WHERE state = 2",
    // 6: a poster or a backdrop the user chose stays when the title is fetched again
    "ALTER TABLE titles ADD COLUMN poster_picked INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE titles ADD COLUMN backdrop_picked INTEGER NOT NULL DEFAULT 0",
    // 7: backdrops are TMDB's own files now, not 1280 wide: the ones there count as never
    // fetched (their files go at the next round as too old, and the titles' are fetched
    // again in the background)
    "UPDATE pictures SET size = 'original', fetched = NULL WHERE size = 'w1280'",
    // 8: the size the titles' backdrops are at (a setting now), kept to tell when the setting
    // changes; none yet is `original`, where step 7 left them
    "CREATE TABLE state (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) STRICT;",
    // 9: MDBList's ratings by title (kind and TMDB id), and Explore's lists kept on the box
    "CREATE TABLE ratings (
        kind INTEGER NOT NULL CHECK (kind IN (1, 2)),
        tmdb INTEGER NOT NULL,
        imdb INTEGER,
        imdb_votes INTEGER,
        rt_critics INTEGER,
        rt_critics_votes INTEGER,
        rt_audience INTEGER,
        rt_audience_votes INTEGER,
        fetched INTEGER NOT NULL,
        PRIMARY KEY (kind, tmdb)
    ) STRICT;
    CREATE TABLE explore_lists (
        list TEXT PRIMARY KEY,
        language TEXT NOT NULL,
        by TEXT,
        fetched INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE explore_items (
        list TEXT NOT NULL REFERENCES explore_lists (list) ON DELETE CASCADE,
        rank INTEGER NOT NULL,
        tmdb INTEGER NOT NULL,
        title TEXT NOT NULL,
        year INTEGER,
        overview TEXT,
        poster INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        backdrop INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        PRIMARY KEY (list, rank)
    ) STRICT;
    CREATE INDEX explore_by_tmdb ON explore_items (tmdb);",
    // 10: Explore's lists of shows: a list's kind (the films' kept before are films')
    "ALTER TABLE explore_lists ADD COLUMN kind INTEGER NOT NULL DEFAULT 1 \
     CHECK (kind IN (1, 2));",
    // 11: backdrops without text first (TMDB tags those with the title drawn on them with a
    // language): each title whose backdrop the user didn't pick fetched again, due at once
    // (a refresh tried within the day included); its backdrop chosen anew, the old one
    // shown until the new one comes (`Library::put_title`)
    "UPDATE groups SET tried = NULL WHERE state = 1 AND title IN \
     (SELECT id FROM titles WHERE backdrop_picked = 0);
    UPDATE titles SET fetched = 0 WHERE backdrop_picked = 0;",
    // 12: Explore's lists of what is available only, each kept with its scope (the
    // language, the country, the English switch): those kept before go
    "DELETE FROM explore_items;
    DELETE FROM explore_lists;",
    // 13: each score's own time, when an answer last carried it: an answer without a source
    // keeps the score had (`Library::put_ratings`); those kept taken as given at `fetched`
    "ALTER TABLE ratings ADD COLUMN imdb_at INTEGER;
    ALTER TABLE ratings ADD COLUMN rt_critics_at INTEGER;
    ALTER TABLE ratings ADD COLUMN rt_audience_at INTEGER;
    UPDATE ratings SET imdb_at = CASE WHEN imdb IS NULL THEN NULL ELSE fetched END,
        rt_critics_at = CASE WHEN rt_critics IS NULL THEN NULL ELSE fetched END,
        rt_audience_at = CASE WHEN rt_audience IS NULL THEN NULL ELSE fetched END;",
    // 14: the ids an instance gave for a file (ADR-0016), kept across its recognitions
    "CREATE TABLE arr_hints (
        file INTEGER PRIMARY KEY REFERENCES files (id) ON DELETE CASCADE,
        film INTEGER NOT NULL CHECK (film IN (0, 1)),
        tmdb INTEGER,
        tvdb INTEGER
    ) STRICT;",
    // 15: writers (role 2) and the cast's portraits; every matched title fetched again for
    // them, due at once (a refresh tried within the day included), its pictures kept
    "CREATE TABLE credits_new (
        title INTEGER NOT NULL REFERENCES titles (id) ON DELETE CASCADE,
        role INTEGER NOT NULL CHECK (role IN (0, 1, 2)),
        ord INTEGER NOT NULL,
        person INTEGER NOT NULL REFERENCES people (id),
        character TEXT,
        profile INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        PRIMARY KEY (title, role, ord)
    ) STRICT;
    INSERT INTO credits_new (title, role, ord, person, character)
        SELECT title, role, ord, person, character FROM credits;
    DROP TABLE credits;
    ALTER TABLE credits_new RENAME TO credits;
    UPDATE groups SET tried = NULL WHERE state = 1;
    UPDATE titles SET fetched = 0;",
    // 16: collections (ADR-0018): a film's TMDB collection (`titles.collection`), each
    // collection's name, pictures and, once its own details are fetched, overview and count
    // of films; every matched film fetched again for its collection, due at once
    "ALTER TABLE titles ADD COLUMN collection INTEGER;
    CREATE INDEX titles_by_collection ON titles (collection) WHERE collection IS NOT NULL;
    CREATE TABLE collections (
        tmdb INTEGER PRIMARY KEY,
        name TEXT NOT NULL,
        overview TEXT,
        poster INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        backdrop INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        logo INTEGER REFERENCES pictures (id) ON DELETE SET NULL,
        parts INTEGER,
        language TEXT NOT NULL,
        fetched INTEGER
    ) STRICT;
    UPDATE groups SET tried = NULL WHERE state = 1 AND kind = 1;
    UPDATE titles SET fetched = 0 WHERE kind = 1;",
    // 17: a film's versions' lengths as the file's probe read them (ADR-0018), each with
    // the size and time it was read at (a file changed since is read again); no length:
    // read, and it has none (not media)
    "CREATE TABLE runtimes (
        file INTEGER PRIMARY KEY REFERENCES files (id) ON DELETE CASCADE,
        size INTEGER NOT NULL,
        mtime INTEGER NOT NULL,
        runtime_ms INTEGER
    ) STRICT;",
    // 18: when the coming episodes air, as Sonarr has it (Continue's shows waiting for their
    // next one); the logos given up because they were asked as .svg tried again
    "CREATE TABLE air_times (
        tmdb INTEGER NOT NULL,
        season INTEGER NOT NULL,
        episode INTEGER NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (tmdb, season, episode)
    ) STRICT;
    UPDATE pictures SET failures = 0 WHERE file IS NULL AND path LIKE '%.svg';",
    // 19: a show in two groups (some of its files known by name, others by an instance's
    // ids) is one: its files are the lowest group's, as `Library::set_matched` has it now
    "UPDATE recognised SET grp = (SELECT min(o.id) FROM groups g JOIN groups o
        ON o.kind = 2 AND o.title = g.title WHERE g.id = recognised.grp)
        WHERE grp IN (SELECT g.id FROM groups g WHERE g.kind = 2 AND EXISTS (
            SELECT 1 FROM groups o WHERE o.kind = 2 AND o.title = g.title AND o.id < g.id));",
    // 20: what a restored backup has for what isn't in the library (ADR-0023)
    "CREATE TABLE waiting_marks (
        id INTEGER PRIMARY KEY,
        path BLOB NOT NULL UNIQUE,
        path_only INTEGER NOT NULL CHECK (path_only IN (0, 1)),
        size INTEGER NOT NULL,
        kind INTEGER NOT NULL CHECK (kind IN (0, 1, 2)),
        which TEXT NOT NULL,
        edition TEXT,
        tmdb INTEGER,
        name TEXT NOT NULL,
        year INTEGER,
        title TEXT,
        title_year INTEGER,
        position_ms INTEGER NOT NULL,
        duration_ms INTEGER,
        watched INTEGER NOT NULL CHECK (watched IN (0, 1)),
        last_played INTEGER,
        play_count INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX waiting_marks_by_which ON waiting_marks (which, kind);
    CREATE TABLE waiting_choices (
        id INTEGER PRIMARY KEY,
        what INTEGER NOT NULL CHECK (what IN (1, 2, 3)),
        key BLOB NOT NULL,
        value TEXT NOT NULL,
        UNIQUE (what, key)
    ) STRICT;",
];

/// The connection's settings, at every open.
const PRAGMAS: &str = "PRAGMA foreign_keys = ON;
    PRAGMA trusted_schema = OFF;
    PRAGMA synchronous = NORMAL;
    PRAGMA temp_store = MEMORY;
    PRAGMA journal_size_limit = 4194304;";

/// How long a statement waits for another connection's write lock.
const BUSY_MS: i32 = 5000;

/// Why the library can't be opened or used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Sqlite(sqlite::Error),
    /// Not a place for the library: a relative path, under the shares, a missing folder.
    Refused {
        path: PathBuf,
        why: &'static str,
    },
    /// The file is another program's SQLite database.
    NotOurs {
        application_id: i64,
    },
    /// Made by a newer program: version `found`, this one knows `known`.
    TooNew {
        found: i64,
        known: i64,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Sqlite(e) => write!(f, "{e}"),
            Error::Refused { path, why } => write!(f, "{}: {why}", path.display()),
            Error::NotOurs { application_id } => {
                write!(
                    f,
                    "another program's database (application id {application_id:#x})"
                )
            }
            Error::TooNew { found, known } => {
                write!(
                    f,
                    "library schema {found} is newer than this program's {known}"
                )
            }
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Whether the database itself is damaged ([`sqlite::Error::damage`]).
    pub fn damage(&self) -> bool {
        matches!(self, Error::Sqlite(e) if e.damage())
    }
}

impl From<sqlite::Error> for Error {
    fn from(e: sqlite::Error) -> Error {
        Error::Sqlite(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlaceId(pub i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub id: PlaceId,
    pub root: PathBuf,
    pub kind: PlaceKind,
}

/// A file as the store knows it, for the scanner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownFile {
    pub id: FileId,
    /// Relative to the place's root, as the file system has it.
    pub rel: Vec<u8>,
    pub size: u64,
    pub mtime_ns: i64,
    pub missing: bool,
    /// The rules' version it was recognised with; `None` if it wasn't.
    pub rules: Option<i64>,
}

/// The user's state for a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Where to resume, ms; 0 from the start.
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    pub watched: bool,
    /// When it last played (s since the epoch).
    pub last_played: Option<i64>,
    pub play_count: i64,
}

/// A file of the library with what it is and the user's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub file: FileId,
    /// The file's full path on the box (the place's root and the relative path).
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    pub first_seen: i64,
    pub what: Recognised,
    pub state: State,
    /// Its group (what is matched as one) and where that is with TMDB; none for a file not
    /// recognised.
    pub group: Option<(meta::GroupId, meta::MatchCode)>,
    /// What TMDB says of its film or show, once matched.
    pub title: Option<meta::TitleMeta>,
    /// An episode's own, once its season was fetched.
    pub episode: Option<meta::EpisodeMeta>,
    /// A matched film's versions, when it has two or more on the box (`films`); filled by
    /// [`Library::with_versions`] and the films' rows, empty otherwise.
    pub versions: Vec<films::Version>,
    /// A matched film's collection, when that is shown (`films`); filled as `versions`.
    pub collection: Option<films::CollectionRef>,
    /// The episode its show waits for ([`Library::continue_row`] only).
    pub awaited: Option<Box<rows::Awaited>>,
}

/// A film's files (versions, editions, parts), by title and year.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilmTitle {
    pub title: String,
    pub year: Option<u16>,
    pub files: Vec<Item>,
}

/// A show's episode files in order (season, episode, date).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Show {
    pub name: String,
    pub year: Option<u16>,
    pub episodes: Vec<Item>,
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

/// The library's database.
pub struct Library {
    conn: Connection,
    stmts: HashMap<&'static str, Statement>,
    /// What the films' rows read (tests count it: a row's reads grow with its length, not
    /// with the library).
    #[cfg(test)]
    pub(crate) reads: Reads,
}

/// What was read for the films' rows and lists, in tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reads {
    /// Files' rows read in a row's or a list's order.
    pub(crate) rows: usize,
    /// A title's files read (its versions).
    pub(crate) titles: usize,
    /// A title's credits read.
    pub(crate) credits: usize,
}

/// The columns every [`Item`] is read from, and the joins; a query adds its `WHERE` and
/// `ORDER BY`.
macro_rules! item_query {
    ($rest:expr) => {
        concat!(
            "SELECT f.id, p.root, f.path, f.size, f.mtime, f.first_seen, \
             r.kind, r.title, r.year, r.edition, r.part, r.season, r.episodes, r.title_hint, \
             r.air_date, r.tmdb, r.imdb, r.tvdb, \
             s.position_ms, s.duration_ms, s.watched, s.last_played, s.play_count, \
             g.id, g.state, t.id, t.tmdb, t.imdb, t.title, t.original_title, t.year, t.date, \
             t.overview, t.runtime, t.genres, t.certification, t.poster, t.backdrop, t.logo, \
             t.kind, e.name, e.overview, e.date, e.runtime, e.still, ",
            ratings_cols!(),
            " FROM files f JOIN places p ON p.id = f.place \
             LEFT JOIN recognised r ON r.file = f.id \
             LEFT JOIN user_state s ON s.file = f.id \
             LEFT JOIN groups g ON g.id = r.grp \
             LEFT JOIN titles t ON t.id = g.title \
             LEFT JOIN episodes e ON e.title = t.id AND r.kind = 2 AND e.season = r.season \
             AND e.number = r.episode \
             LEFT JOIN ratings rt ON rt.kind = t.kind AND rt.tmdb = t.tmdb ",
            $rest
        )
    };
}

fn small<T: TryFrom<i64>>(v: Option<i64>) -> Option<T> {
    v.and_then(|v| T::try_from(v).ok())
}

/// A file's full path: its place's root and its path there.
fn full_path(root: &[u8], rel: &[u8]) -> PathBuf {
    let mut full = root.to_vec();
    if !full.ends_with(b"/") {
        full.push(b'/');
    }
    full.extend_from_slice(rel);
    PathBuf::from(OsString::from_vec(full))
}

fn read_item(r: &sqlite::Row<'_>) -> sqlite::Result<Item> {
    let root = r.blob(1)?;
    let rel = r.blob(2)?;
    let path = full_path(&root, &rel);
    let ids = Ids {
        tmdb: small(r.opt_int(15)?),
        imdb: r.opt_text(16)?,
        tvdb: small(r.opt_int(17)?),
    };
    let title = r.text(7)?;
    let what = match r.opt_int(6)? {
        Some(1) => Recognised::Film(Film {
            title,
            year: small(r.opt_int(8)?),
            edition: r.opt_text(9)?,
            part: small(r.opt_int(10)?),
            ids,
        }),
        Some(2) => Recognised::Episode(Episode {
            show: title,
            year: small(r.opt_int(8)?),
            season: small(r.opt_int(11)?),
            episodes: r
                .text(12)?
                .split(',')
                .filter_map(|n| n.parse().ok())
                .collect(),
            title_hint: r.opt_text(13)?,
            date: r.opt_text(14)?.as_deref().and_then(Date::from_iso),
            ids,
        }),
        Some(_) => Recognised::Unknown { name: title },
        // not recognised yet: its file's name
        None => Recognised::Unknown {
            name: String::from_utf8_lossy(rel.rsplit(|&b| b == b'/').next().unwrap_or(&rel))
                .into_owned(),
        },
    };
    let group = match (r.opt_int(23)?, r.opt_int(24)?) {
        (Some(g), Some(state)) => Some((meta::GroupId(g), meta::MatchCode::from_code(state))),
        _ => None,
    };
    Ok(Item {
        file: FileId(r.int(0)?),
        path,
        size: to_u64(r.int(3)?),
        mtime_ns: r.int(4)?,
        first_seen: r.int(5)?,
        what,
        state: State {
            position_ms: r.opt_int(18)?.unwrap_or(0),
            duration_ms: r.opt_int(19)?,
            watched: r.opt_int(20)?.unwrap_or(0) != 0,
            last_played: r.opt_int(21)?,
            play_count: r.opt_int(22)?.unwrap_or(0),
        },
        group,
        title: meta::read_title(r, 25, 45)?,
        episode: meta::read_episode(r, 40)?,
        versions: Vec::new(),
        collection: None,
        awaited: None,
    })
}

/// Whether `path` may hold the library: absolute, no `.` or `..`, not under the shares by
/// its text nor by its folder's real path, its folder there.
fn check_path(path: &Path) -> Result<()> {
    let refuse = |why| Error::Refused {
        path: path.to_path_buf(),
        why,
    };
    if !tern_core::store::writable_path(path) {
        return Err(refuse(
            "a relative path or one under the shares: not a place for the library \
             (Tern never writes to a network share)",
        ));
    }
    let dir = path.parent().ok_or_else(|| refuse("no folder"))?;
    let real = std::fs::canonicalize(dir).map_err(|_| refuse("its folder isn't there"))?;
    if real.starts_with(tern_core::store::NETWORK_SHARES) {
        return Err(refuse(
            "its folder leads under the shares (Tern never writes to a network share)",
        ));
    }
    Ok(())
}

/// `path` with its components normalised (no trailing, doubled or `.` separators): how a
/// place's root is kept and compared.
pub fn normal(path: &Path) -> PathBuf {
    path.components().collect()
}

impl Library {
    /// Opens (or makes) the library at `path`, brings its schema up to date, and sets the
    /// connection up (the module's top comment).
    pub fn open(path: &Path) -> Result<Library> {
        let mut lib = Library::connect(path)?;
        let version = lib.our_version()?;
        // WAL before the first write; it stays set in the file
        let _ = lib.pragma_text("PRAGMA journal_mode = WAL")?;
        lib.migrate(version, MIGRATIONS.len())?;
        Ok(lib)
    }

    /// A connection to the file at `path` (made if missing) with the library's settings, its
    /// content as it is.
    fn connect(path: &Path) -> Result<Library> {
        check_path(path)?;
        let conn = Connection::open_writable(path)?;
        conn.set_busy_timeout(BUSY_MS)?;
        conn.execute_batch(PRAGMAS)?;
        Ok(Library {
            conn,
            stmts: HashMap::new(),
            #[cfg(test)]
            reads: Reads::default(),
        })
    }

    /// The schema's version (0: an empty file), once the file is found to be a library this
    /// program knows.
    fn our_version(&mut self) -> Result<i64> {
        let app = self.pragma_int("PRAGMA application_id")?;
        let version = self.schema_version()?;
        if app != APPLICATION_ID && (app != 0 || version != 0 || self.has_tables()?) {
            return Err(Error::NotOurs {
                application_id: app,
            });
        }
        let known = i64::try_from(MIGRATIONS.len()).unwrap_or(i64::MAX);
        if version > known {
            return Err(Error::TooNew {
                found: version,
                known,
            });
        }
        Ok(version)
    }

    fn pragma_int(&mut self, sql: &'static str) -> Result<i64> {
        Ok(self.stmt(sql)?.query_one(&[], |r| r.int(0))?.unwrap_or(0))
    }

    fn pragma_text(&mut self, sql: &'static str) -> Result<String> {
        Ok(self
            .stmt(sql)?
            .query_one(&[], |r| r.text(0))?
            .unwrap_or_default())
    }

    fn has_tables(&mut self) -> Result<bool> {
        Ok(self.pragma_int("SELECT count(*) FROM sqlite_schema")? > 0)
    }

    /// The schema's version (`PRAGMA user_version`).
    pub fn schema_version(&mut self) -> Result<i64> {
        self.pragma_int("PRAGMA user_version")
    }

    /// The journal mode in use (`wal`, unless the file system refused it).
    pub fn journal_mode(&mut self) -> Result<String> {
        self.pragma_text("PRAGMA journal_mode")
    }

    /// Brings the schema from version `from` to version `to`, each step in a transaction of
    /// its own. Foreign keys are off meanwhile (a step may make a table anew,
    /// whose drop would otherwise delete what refers to it), and every step is checked
    /// against them before it commits.
    fn migrate(&mut self, from: i64, to: usize) -> Result<()> {
        let from = usize::try_from(from).unwrap_or(0);
        if from >= to {
            return Ok(());
        }
        // a pragma that does nothing inside a transaction: before it
        self.conn.execute_batch("PRAGMA foreign_keys = OFF")?;
        let done = self.migrate_steps(from, to);
        let on = self.conn.execute_batch("PRAGMA foreign_keys = ON");
        done?;
        Ok(on?)
    }

    fn migrate_steps(&mut self, from: usize, to: usize) -> Result<()> {
        for (n, step) in MIGRATIONS.iter().enumerate().take(to).skip(from) {
            self.transaction(|lib| {
                lib.conn.execute_batch(step)?;
                let broken = lib
                    .stmt("PRAGMA foreign_key_check")?
                    .query(&[], |r| r.text(0))?;
                if let Some(table) = broken.first() {
                    return Err(Error::Sqlite(sqlite::Error {
                        code: sqlite::SQLITE_CONSTRAINT,
                        message: format!("schema step {}: a broken reference in {table}", n + 1),
                    }));
                }
                // a pragma takes no parameter: the number is the program's own
                lib.conn
                    .execute_batch(&format!("PRAGMA user_version = {}", n + 1))?;
                if n == 0 {
                    lib.conn
                        .execute_batch(&format!("PRAGMA application_id = {APPLICATION_ID}"))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The statement for `sql`, prepared the first time.
    fn stmt(&mut self, sql: &'static str) -> Result<&mut Statement> {
        if !self.stmts.contains_key(sql) {
            let s = self.conn.prepare(sql)?;
            self.stmts.insert(sql, s);
        }
        self.stmts.get_mut(sql).ok_or(Error::Sqlite(sqlite::Error {
            code: sqlite::SQLITE_MISUSE,
            message: "statement cache".to_string(),
        }))
    }

    /// Runs `f` in one write transaction: committed if it returns `Ok`, rolled back if not.
    /// Not nested.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut Library) -> Result<T>) -> Result<T> {
        self.conn.begin()?;
        match f(self) {
            Ok(v) => match self.conn.commit() {
                Ok(()) => Ok(v),
                Err(e) => {
                    let _ = self.conn.rollback();
                    Err(e.into())
                }
            },
            Err(e) => {
                let _ = self.conn.rollback();
                Err(e)
            }
        }
    }

    /// Rows changed since the library was opened (for tests and the log).
    pub fn total_changes(&self) -> i64 {
        self.conn.total_changes()
    }

    // ---- places ----

    /// The place whose root is `root`, added if new. `/x/`, `/x//` and `/x` are one place.
    pub fn place(&mut self, root: &Path) -> Result<PlaceId> {
        let root = normal(root);
        let bytes = root.as_os_str().as_bytes();
        if let Some(id) = self
            .stmt("SELECT id FROM places WHERE root = ?1")?
            .query_one(&[Value::Blob(bytes)], |r| r.int(0))?
        {
            return Ok(PlaceId(id));
        }
        // with what a restored backup says it holds, if one does ([`backup`])
        self.stmt(
            "INSERT INTO places (root, kind) VALUES (?1, coalesce((SELECT CAST(value AS INTEGER) \
             FROM waiting_choices WHERE what = 2 AND key = ?1), 0))",
        )?
        .execute(&[Value::Blob(bytes)])?;
        let id = PlaceId(self.conn.last_insert_rowid());
        self.stmt("DELETE FROM waiting_choices WHERE what = 2 AND key = ?1")?
            .execute(&[Value::Blob(bytes)])?;
        Ok(id)
    }

    pub fn places(&mut self) -> Result<Vec<Place>> {
        Ok(self
            .stmt("SELECT id, root, kind FROM places ORDER BY id")?
            .query(&[], |r| {
                Ok(Place {
                    id: PlaceId(r.int(0)?),
                    root: PathBuf::from(OsString::from_vec(r.blob(1)?)),
                    kind: PlaceKind::from_code(r.int(2)?),
                })
            })?)
    }

    /// Takes the place whose root is `root`, and every place below it, out of the library,
    /// in one transaction: their rows go, and with them what the box knows of their files
    /// (their recognition and the user's state; a title left with no file is as after an
    /// item's removal). The files themselves are never touched. How many files' rows went.
    /// A media source removed (ADR-0014): its place is its mount's folder.
    pub fn forget_place(&mut self, root: &Path) -> Result<usize> {
        let root = normal(root);
        let ids: Vec<PlaceId> = self
            .places()?
            .into_iter()
            .filter(|p| p.root.starts_with(&root))
            .map(|p| p.id)
            .collect();
        self.transaction(|lib| lib.drop_places(&ids))
    }

    fn drop_places(&mut self, ids: &[PlaceId]) -> Result<usize> {
        let mut files = 0;
        for id in ids {
            files += self
                .stmt("DELETE FROM files WHERE place = ?1")?
                .execute(&[Value::Int(id.0)])?;
            self.stmt("DELETE FROM places WHERE id = ?1")?
                .execute(&[Value::Int(id.0)])?;
        }
        Ok(files)
    }

    /// Says what a place holds (the per-place setting); files are recognised again at the
    /// next scan.
    pub fn set_place_kind(&mut self, place: PlaceId, kind: PlaceKind) -> Result<()> {
        self.transaction(|lib| lib.say_kind(place, kind).map(drop))
    }

    /// Whether it changed. In the caller's transaction.
    fn say_kind(&mut self, place: PlaceId, kind: PlaceKind) -> Result<bool> {
        let changed = self
            .stmt("UPDATE places SET kind = ?2 WHERE id = ?1 AND kind != ?2")?
            .execute(&[Value::Int(place.0), Value::Int(kind.code())])?;
        if changed > 0 {
            self.stmt(
                "UPDATE recognised SET rules = 0 \
                 WHERE file IN (SELECT id FROM files WHERE place = ?1)",
            )?
            .execute(&[Value::Int(place.0)])?;
        }
        Ok(changed > 0)
    }

    /// Whether a whole scan has been through the place ([`crate::scan::scan`]).
    pub fn place_scanned(&mut self, place: PlaceId) -> Result<bool> {
        Ok(self
            .stmt("SELECT scanned FROM places WHERE id = ?1")?
            .query_one(&[Value::Int(place.0)], |r| r.int(0))?
            .unwrap_or(0)
            != 0)
    }

    /// A whole scan has been through the place: new files are dated by the scan's time.
    pub fn mark_scanned(&mut self, place: PlaceId) -> Result<()> {
        self.drop_waiting_dates(place)?;
        self.stmt("UPDATE places SET scanned = 1 WHERE id = ?1 AND scanned = 0")?
            .execute(&[Value::Int(place.0)])?;
        Ok(())
    }

    /// Counts what the place's files there are recognised as and keeps the majority
    /// (`places.detected`: films, episodes, or neither on a tie or none); returns it. It
    /// files the place's unrecognised files under films or TV while the place's own setting
    /// is `Auto`; it doesn't change how a file is recognised (a place of both kinds, a
    /// `Films` and a `TV Shows` folder side by side, stays right file by file).
    pub fn detect_kind(&mut self, place: PlaceId) -> Result<PlaceKind> {
        let counts = self
            .stmt(
                "SELECT coalesce(sum(r.kind = 1), 0), coalesce(sum(r.kind = 2), 0) \
                 FROM files f JOIN recognised r ON r.file = f.id \
                 WHERE f.place = ?1 AND f.missing_since IS NULL",
            )?
            .query_one(&[Value::Int(place.0)], |r| Ok((r.int(0)?, r.int(1)?)))?
            .unwrap_or((0, 0));
        let kind = match counts {
            (films, episodes) if films > episodes => PlaceKind::Films,
            (films, episodes) if episodes > films => PlaceKind::Shows,
            _ => PlaceKind::Auto,
        };
        self.stmt("UPDATE places SET detected = ?2 WHERE id = ?1 AND detected != ?2")?
            .execute(&[Value::Int(place.0), Value::Int(kind.code())])?;
        Ok(kind)
    }

    pub fn place_kind(&mut self, place: PlaceId) -> Result<PlaceKind> {
        Ok(PlaceKind::from_code(
            self.stmt("SELECT kind FROM places WHERE id = ?1")?
                .query_one(&[Value::Int(place.0)], |r| r.int(0))?
                .unwrap_or(0),
        ))
    }

    // ---- the scanner's ----

    /// Every file of `place`, there or missing.
    pub fn known_files(&mut self, place: PlaceId) -> Result<Vec<KnownFile>> {
        Ok(self
            .stmt(
                "SELECT f.id, f.path, f.size, f.mtime, f.missing_since IS NOT NULL, r.rules \
                 FROM files f LEFT JOIN recognised r ON r.file = f.id WHERE f.place = ?1",
            )?
            .query(&[Value::Int(place.0)], |r| {
                Ok(KnownFile {
                    id: FileId(r.int(0)?),
                    rel: r.blob(1)?,
                    size: to_u64(r.int(2)?),
                    mtime_ns: r.int(3)?,
                    missing: r.int(4)? != 0,
                    rules: r.opt_int(5)?,
                })
            })?)
    }

    pub(crate) fn add_file(
        &mut self,
        place: PlaceId,
        rel: &[u8],
        size: u64,
        mtime_ns: i64,
        first_seen: i64,
    ) -> Result<FileId> {
        let first_seen = self.settle_added(place, rel, first_seen)?;
        self.stmt(
            "INSERT INTO files (place, path, size, mtime, first_seen) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(&[
            Value::Int(place.0),
            Value::Blob(rel),
            Value::Int(to_i64(size)),
            Value::Int(mtime_ns),
            Value::Int(first_seen),
        ])?;
        Ok(FileId(self.conn.last_insert_rowid()))
    }

    /// A file seen again: its size and time, and there. A file whose size changed in place is
    /// another file (re-encoded, replaced): its resume point goes (its watched mark stays).
    pub(crate) fn update_file(&mut self, id: FileId, size: u64, mtime_ns: i64) -> Result<()> {
        self.stmt(
            "UPDATE user_state SET position_ms = 0, duration_ms = NULL \
             WHERE file = ?1 AND (SELECT size FROM files WHERE id = ?1) != ?2",
        )?
        .execute(&[Value::Int(id.0), Value::Int(to_i64(size))])?;
        self.stmt("UPDATE files SET size = ?2, mtime = ?3, missing_since = NULL WHERE id = ?1")?
            .execute(&[
                Value::Int(id.0),
                Value::Int(to_i64(size)),
                Value::Int(mtime_ns),
            ])?;
        Ok(())
    }

    /// A missing file seen again, unchanged.
    pub(crate) fn update_back(&mut self, id: FileId) -> Result<()> {
        self.stmt("UPDATE files SET missing_since = NULL WHERE id = ?1")?
            .execute(&[Value::Int(id.0)])?;
        self.settle(id)
    }

    /// A file found at a new path in its place.
    pub(crate) fn move_file(
        &mut self,
        id: FileId,
        rel: &[u8],
        size: u64,
        mtime_ns: i64,
    ) -> Result<()> {
        self.stmt(
            "UPDATE files SET path = ?2, size = ?3, mtime = ?4, missing_since = NULL WHERE id = ?1",
        )?
        .execute(&[
            Value::Int(id.0),
            Value::Blob(rel),
            Value::Int(to_i64(size)),
            Value::Int(mtime_ns),
        ])?;
        Ok(())
    }

    pub(crate) fn set_missing(&mut self, id: FileId, since: i64) -> Result<()> {
        self.stmt("UPDATE files SET missing_since = ?2 WHERE id = ?1 AND missing_since IS NULL")?
            .execute(&[Value::Int(id.0), Value::Int(since)])?;
        Ok(())
    }

    /// Keeps what `file` was recognised as, and puts on it the marks that wait for it.
    pub(crate) fn put_recognised(&mut self, file: FileId, what: &Recognised) -> Result<()> {
        let empty = Ids::default();
        #[allow(clippy::type_complexity)]
        let (kind, title, year, edition, part, season, episodes, hint, date, ids): (
            i64,
            &str,
            Option<u16>,
            Option<&str>,
            Option<u8>,
            Option<u16>,
            &[u16],
            Option<&str>,
            Option<Date>,
            &Ids,
        ) = match what {
            Recognised::Film(f) => (
                1,
                &f.title,
                f.year,
                f.edition.as_deref(),
                f.part,
                None,
                &[],
                None,
                None,
                &f.ids,
            ),
            Recognised::Episode(e) => (
                2,
                &e.show,
                e.year,
                None,
                None,
                e.season,
                &e.episodes,
                e.title_hint.as_deref(),
                e.date,
                &e.ids,
            ),
            Recognised::Unknown { name } => {
                (0, name, None, None, None, None, &[], None, None, &empty)
            }
        };
        let joined = episodes
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let iso = date.map(|d| d.iso());
        let int = |v: Option<i64>| v.map_or(Value::Null, Value::Int);
        fn text(v: Option<&str>) -> Value<'_> {
            v.map_or(Value::Null, Value::Text)
        }
        let grp = match meta::group_key(what) {
            Some(k) => Some(self.group_for(&k)?),
            None => None,
        };
        let params = [
            Value::Int(file.0),
            Value::Int(RULES),
            Value::Int(kind),
            Value::Text(title),
            int(year.map(i64::from)),
            text(edition),
            int(part.map(i64::from)),
            int(season.map(i64::from)),
            int(episodes.first().map(|&n| i64::from(n))),
            Value::Text(&joined),
            text(hint),
            text(iso.as_deref()),
            int(ids.tmdb.map(i64::from)),
            text(ids.imdb.as_deref()),
            int(ids.tvdb.map(i64::from)),
            int(grp.map(|g| g.0)),
        ];
        self.stmt(
            "INSERT OR REPLACE INTO recognised (file, rules, kind, title, year, edition, part, \
             season, episode, episodes, title_hint, air_date, tmdb, imdb, tvdb, grp) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )?
        .execute(&params)?;
        self.settle(file)
    }

    /// Deletes the files missing since before `before` (s), with their state; how many.
    pub fn drop_missing(&mut self, before: i64) -> Result<usize> {
        self.transaction(|lib| {
            Ok(lib
                .stmt("DELETE FROM files WHERE missing_since IS NOT NULL AND missing_since < ?1")?
                .execute(&[Value::Int(before)])?)
        })
    }

    // ---- the user's state ----

    /// The file at `path` (a place's root and below), if the library has it.
    pub fn file_at(&mut self, path: &Path) -> Result<Option<FileId>> {
        let path = normal(path);
        for place in self.places()? {
            let Ok(rel) = path.strip_prefix(&place.root) else {
                continue;
            };
            let found = self
                .stmt("SELECT id FROM files WHERE place = ?1 AND path = ?2")?
                .query_one(
                    &[
                        Value::Int(place.id.0),
                        Value::Blob(rel.as_os_str().as_bytes()),
                    ],
                    |r| r.int(0),
                )?;
            if let Some(id) = found {
                return Ok(Some(FileId(id)));
            }
        }
        Ok(None)
    }

    /// Where `file` stopped (at a pause, a stop, every so often while it plays), at `now`. A
    /// resume point (`position_ms` above 0) takes a watched mark away: the file is being
    /// watched again.
    pub fn save_progress(
        &mut self,
        file: FileId,
        position_ms: i64,
        duration_ms: Option<i64>,
        now: i64,
    ) -> Result<()> {
        self.stmt(
            "INSERT INTO user_state (file, position_ms, duration_ms, last_played) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (file) DO UPDATE SET position_ms = excluded.position_ms, \
             duration_ms = coalesce(excluded.duration_ms, duration_ms), \
             watched = CASE WHEN excluded.position_ms > 0 THEN 0 ELSE watched END, \
             last_played = excluded.last_played",
        )?
        .execute(&[
            Value::Int(file.0),
            Value::Int(position_ms.max(0)),
            duration_ms.map_or(Value::Null, Value::Int),
            Value::Int(now),
        ])?;
        Ok(())
    }

    /// Marks `file` watched (played to its end: back to the start, one more play, at `now`)
    /// or not.
    pub fn set_watched(&mut self, file: FileId, watched: bool, now: i64) -> Result<()> {
        if watched {
            self.stmt(
                "INSERT INTO user_state (file, position_ms, watched, last_played, play_count) \
                 VALUES (?1, 0, 1, ?2, 1) \
                 ON CONFLICT (file) DO UPDATE SET position_ms = 0, watched = 1, \
                 last_played = excluded.last_played, play_count = play_count + 1",
            )?
            .execute(&[Value::Int(file.0), Value::Int(now)])?;
        } else {
            self.stmt(
                "INSERT INTO user_state (file, watched) VALUES (?1, 0) \
                 ON CONFLICT (file) DO UPDATE SET watched = 0",
            )?
            .execute(&[Value::Int(file.0)])?;
        }
        Ok(())
    }

    /// The user's state for `file` (the default if none yet).
    pub fn state(&mut self, file: FileId) -> Result<State> {
        Ok(self
            .stmt(
                "SELECT position_ms, duration_ms, watched, last_played, play_count \
                 FROM user_state WHERE file = ?1",
            )?
            .query_one(&[Value::Int(file.0)], |r| {
                Ok(State {
                    position_ms: r.int(0)?,
                    duration_ms: r.opt_int(1)?,
                    watched: r.int(2)? != 0,
                    last_played: r.opt_int(3)?,
                    play_count: r.int(4)?,
                })
            })?
            .unwrap_or_default())
    }

    // ---- what the rows need ----

    /// Files started and not finished, the last played first: the resume row.
    pub fn in_progress(&mut self, limit: usize) -> Result<Vec<Item>> {
        Ok(self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND s.position_ms > 0 AND s.watched = 0 \
                 ORDER BY s.last_played DESC, f.id DESC LIMIT ?1"
            ))?
            .query(&[Value::Int(to_i64(limit as u64))], read_item)?)
    }

    /// The files added last: by when a scan first saw them, then by their modified time (a
    /// place's first scan dates its files by their times: `scan`).
    pub fn recently_added(&mut self, limit: usize) -> Result<Vec<Item>> {
        Ok(self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL \
                 ORDER BY f.first_seen DESC, f.mtime DESC, f.id DESC LIMIT ?1"
            ))?
            .query(&[Value::Int(to_i64(limit as u64))], read_item)?)
    }

    /// Every film, by title (without regard to case) and year, its files together.
    pub fn films(&mut self) -> Result<Vec<FilmTitle>> {
        let items = self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND r.kind = 1 \
                 ORDER BY r.title COLLATE NOCASE, r.year, r.edition, r.part, f.path"
            ))?
            .query(&[], read_item)?;
        let mut out: Vec<FilmTitle> = Vec::new();
        for item in items {
            let Recognised::Film(f) = &item.what else {
                continue;
            };
            let (title, year) = (f.title.clone(), f.year);
            match out.last_mut() {
                Some(last)
                    if last.year == year && last.title.to_lowercase() == title.to_lowercase() =>
                {
                    last.files.push(item)
                }
                _ => out.push(FilmTitle {
                    title,
                    year,
                    files: vec![item],
                }),
            }
        }
        Ok(out)
    }

    /// Every show, by name (without regard to case) and year, its episodes in order.
    pub fn shows(&mut self) -> Result<Vec<Show>> {
        let items = self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND r.kind = 2 \
                 ORDER BY r.title COLLATE NOCASE, r.year, r.season, r.episode, r.air_date, f.path"
            ))?
            .query(&[], read_item)?;
        let mut out: Vec<Show> = Vec::new();
        for item in items {
            let Recognised::Episode(e) = &item.what else {
                continue;
            };
            let (name, year) = (e.show.clone(), e.year);
            match out.last_mut() {
                Some(last)
                    if last.year == year && last.name.to_lowercase() == name.to_lowercase() =>
                {
                    last.episodes.push(item)
                }
                _ => out.push(Show {
                    name,
                    year,
                    episodes: vec![item],
                }),
            }
        }
        Ok(out)
    }

    /// The files not recognised, by name: in the library under their own names.
    pub fn unrecognised(&mut self) -> Result<Vec<Item>> {
        Ok(self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND (r.kind = 0 OR r.kind IS NULL) \
                 ORDER BY r.title COLLATE NOCASE, f.path"
            ))?
            .query(&[], read_item)?)
    }
}

pub mod backup;
pub mod films;
mod marks;
pub mod meta;
pub mod ratings;
pub mod repair;
pub mod rows;
mod search;
pub mod told;

pub use rows::{Kind, MAX_ITEMS, Order, PlaceSummary, year_of};
pub use search::{SearchKey, SearchTarget};
pub use told::{ArrivalRow, FileAt, TOLD_KEYS};

#[cfg(test)]
mod tests;
