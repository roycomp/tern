// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Radarr's and Sonarr's events need of the store (ADR-0016): a file's row found by
//! the last components of its path (a deleted file can't be found on the share any more),
//! the rows of a folder, the user's state carried from a replaced or renamed file's row to
//! its successor's, a row dropped at once once its file is known gone, and the catch-up's
//! place in each instance's history (kept in `state`, beside the library's other state).

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use super::{FileId, Library, PlaceId, Result, State, normal};
use crate::sqlite::Value;

/// A file's row, where it is.
#[derive(Clone, PartialEq, Eq)]
pub struct FileAt {
    pub id: FileId,
    pub place: PlaceId,
    /// The place's root.
    pub root: PathBuf,
    /// Below the root, as the file system has it.
    pub rel: Vec<u8>,
    pub missing: bool,
}

impl FileAt {
    /// Its full path on the box.
    pub fn path(&self) -> PathBuf {
        self.root
            .join(PathBuf::from(OsString::from_vec(self.rel.clone())))
    }
}

impl std::fmt::Debug for FileAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FileAt({:?}, {:?})", self.id, self.place)
    }
}

/// The ids an instance gave for a file: whether a film's, TMDB's, TVDB's.
pub type KeptHint = (bool, Option<u32>, Option<u32>);

/// The keys of `state` an instance's catch-up keeps its place in.
pub const TOLD_KEYS: [&str; 2] = ["arr_history_radarr", "arr_history_sonarr"];

fn read_at(r: &crate::sqlite::Row<'_>) -> crate::sqlite::Result<FileAt> {
    Ok(FileAt {
        id: FileId(r.int(0)?),
        place: PlaceId(r.int(1)?),
        root: PathBuf::from(OsString::from_vec(r.blob(2)?)),
        rel: r.blob(3)?,
        missing: r.int(4)? != 0,
    })
}

/// `a` then `b`, as one byte string.
fn cat(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = a.to_vec();
    out.extend_from_slice(b);
    out
}

/// A file's row as an arrival needs it ([`Library::arrival`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrivalRow {
    /// A film's, or an episode's (its show's).
    pub kind: super::meta::TitleKind,
    /// The title (a show's name) its file's name gave, and the year.
    pub name: String,
    pub year: Option<u16>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    pub missing: bool,
    /// The title it is matched to: TMDB's id, title and year.
    pub matched: Option<(i64, String, Option<u16>)>,
    /// The TMDB id the instance (or the file's name) gave.
    pub hinted: Option<i64>,
}

impl Library {
    /// The value kept under `key` (one of [`TOLD_KEYS`]).
    pub fn told_state(&mut self, key: &str) -> Result<Option<String>> {
        if !TOLD_KEYS.contains(&key) {
            return Ok(None);
        }
        Ok(self
            .stmt("SELECT value FROM state WHERE key = ?1")?
            .query_one(&[Value::Text(key)], |r| r.text(0))?)
    }

    /// Keeps `value` under `key` (one of [`TOLD_KEYS`]; any other is ignored).
    pub fn set_told_state(&mut self, key: &str, value: &str) -> Result<()> {
        if !TOLD_KEYS.contains(&key) {
            return Ok(());
        }
        self.stmt(
            "INSERT INTO state (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )?
        .execute(&[Value::Text(key), Value::Text(value)])?;
        Ok(())
    }

    /// The rows whose path in their place is `tail` or ends with `/` and `tail` (the last
    /// components of a path, `/` between them).
    pub fn files_ending(&mut self, tail: &[u8]) -> Result<Vec<FileAt>> {
        if tail.is_empty() {
            return Ok(Vec::new());
        }
        let slashed = cat(b"/", tail);
        Ok(self
            .stmt(
                "SELECT f.id, f.place, p.root, f.path, f.missing_since IS NOT NULL \
                 FROM files f JOIN places p ON p.id = f.place \
                 WHERE f.path = ?1 OR substr(f.path, -length(?2)) = ?2 ORDER BY f.id",
            )?
            .query(&[Value::Blob(tail), Value::Blob(&slashed)], read_at)?)
    }

    /// The rows of `place` below its folder `dir` (a path in the place; empty: all of them).
    pub fn files_below(&mut self, place: PlaceId, dir: &[u8]) -> Result<Vec<FileAt>> {
        let prefix = if dir.is_empty() {
            Vec::new()
        } else {
            cat(dir, b"/")
        };
        Ok(self
            .stmt(
                "SELECT f.id, f.place, p.root, f.path, f.missing_since IS NOT NULL \
                 FROM files f JOIN places p ON p.id = f.place \
                 WHERE f.place = ?1 AND substr(f.path, 1, length(?2)) = ?2 ORDER BY f.id",
            )?
            .query(&[Value::Int(place.0), Value::Blob(&prefix)], read_at)?)
    }

    /// The rows with a folder called `name` in their path (`name` itself one component or
    /// more, `/` between them).
    pub fn files_in_folders_named(&mut self, name: &[u8]) -> Result<Vec<FileAt>> {
        if name.is_empty() {
            return Ok(Vec::new());
        }
        let first = cat(name, b"/");
        let inner = cat(b"/", &first);
        Ok(self
            .stmt(
                "SELECT f.id, f.place, p.root, f.path, f.missing_since IS NOT NULL \
                 FROM files f JOIN places p ON p.id = f.place \
                 WHERE substr(f.path, 1, length(?1)) = ?1 OR instr(f.path, ?2) > 0 \
                 ORDER BY f.id",
            )?
            .query(&[Value::Blob(&first), Value::Blob(&inner)], read_at)?)
    }

    /// The row of the file at `path` on the box, where it is.
    pub fn file_at_path(&mut self, path: &std::path::Path) -> Result<Option<FileAt>> {
        let path = normal(path);
        for place in self.places()? {
            let Ok(rel) = path.strip_prefix(&place.root) else {
                continue;
            };
            let rel = std::os::unix::ffi::OsStrExt::as_bytes(rel.as_os_str()).to_vec();
            if let Some(id) = self.file_in(place.id, &rel)? {
                let missing = self
                    .stmt("SELECT missing_since IS NOT NULL FROM files WHERE id = ?1")?
                    .query_one(&[Value::Int(id.0)], |r| r.int(0))?
                    .unwrap_or(0)
                    != 0;
                return Ok(Some(FileAt {
                    id,
                    place: place.id,
                    root: place.root,
                    rel,
                    missing,
                }));
            }
        }
        Ok(None)
    }

    /// Carries the user's state of `from` (a file replaced or renamed) to `to`, its
    /// successor: watched if either was, the plays added, the later last play, and the
    /// resume point of the one played last (`from`'s when `to` has none). `to`'s length is
    /// its own. Whether `from` had any state. In the caller's transaction, if any.
    pub fn carry_state(&mut self, from: FileId, to: FileId) -> Result<bool> {
        if from == to {
            return Ok(false);
        }
        let read = |lib: &mut Library, id: FileId| -> Result<Option<State>> {
            Ok(lib
                .stmt(
                    "SELECT position_ms, duration_ms, watched, last_played, play_count \
                     FROM user_state WHERE file = ?1",
                )?
                .query_one(&[Value::Int(id.0)], |r| {
                    Ok(State {
                        position_ms: r.int(0)?,
                        duration_ms: r.opt_int(1)?,
                        watched: r.int(2)? != 0,
                        last_played: r.opt_int(3)?,
                        play_count: r.int(4)?,
                    })
                })?)
        };
        let Some(old) = read(self, from)? else {
            return Ok(false);
        };
        let new = read(self, to)?;
        let merged = match new {
            None => State {
                duration_ms: None,
                ..old
            },
            Some(n) => {
                let newer =
                    n.last_played.unwrap_or(i64::MIN) >= old.last_played.unwrap_or(i64::MIN);
                State {
                    position_ms: if newer {
                        n.position_ms
                    } else {
                        old.position_ms
                    },
                    duration_ms: n.duration_ms,
                    watched: n.watched || old.watched,
                    last_played: n.last_played.max(old.last_played),
                    play_count: n.play_count.saturating_add(old.play_count),
                }
            }
        };
        let position = if merged.watched && new.is_none() {
            0
        } else {
            merged.position_ms
        };
        self.stmt(
            "INSERT INTO user_state (file, position_ms, duration_ms, watched, last_played, \
             play_count) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (file) DO UPDATE SET position_ms = excluded.position_ms, \
             duration_ms = excluded.duration_ms, watched = excluded.watched, \
             last_played = excluded.last_played, play_count = excluded.play_count",
        )?
        .execute(&[
            Value::Int(to.0),
            Value::Int(position.max(0)),
            merged.duration_ms.map_or(Value::Null, Value::Int),
            Value::Int(i64::from(merged.watched)),
            merged.last_played.map_or(Value::Null, Value::Int),
            Value::Int(merged.play_count.max(0)),
        ])?;
        Ok(true)
    }

    /// The group of `file`, a film (or, `kind`, an episode), and the TMDB id it goes by: the
    /// one its name or an instance gave, else that of the title it is matched to; none when
    /// it is something else.
    pub(crate) fn match_of(
        &mut self,
        file: FileId,
        kind: super::meta::TitleKind,
    ) -> Result<Option<(super::meta::GroupId, Option<i64>)>> {
        Ok(self
            .stmt(
                "SELECT g.id, coalesce(r.tmdb, CASE WHEN g.state = 1 THEN t.tmdb END) \
                 FROM recognised r JOIN groups g ON g.id = r.grp \
                 LEFT JOIN titles t ON t.id = g.title WHERE r.file = ?1 AND r.kind = ?2",
            )?
            .query_one(&[Value::Int(file.0), Value::Int(kind.code())], |r| {
                Ok((super::meta::GroupId(r.int(0)?), r.opt_int(1)?))
            })?)
    }

    /// The rows of the files matched as one in `group`, there or not.
    pub(crate) fn rows_of_group(&mut self, group: super::meta::GroupId) -> Result<Vec<FileAt>> {
        Ok(self
            .stmt(
                "SELECT f.id, f.place, p.root, f.path, f.missing_since IS NOT NULL \
                 FROM recognised r JOIN files f ON f.id = r.file \
                 JOIN places p ON p.id = f.place WHERE r.grp = ?1 ORDER BY f.id",
            )?
            .query(&[Value::Int(group.0)], read_at)?)
    }

    /// Keeps the ids an instance gave for `file` (whether a film's, TMDB's, TVDB's).
    pub fn put_hint(
        &mut self,
        file: FileId,
        film: bool,
        tmdb: Option<u32>,
        tvdb: Option<u32>,
    ) -> Result<()> {
        let int = |v: Option<u32>| v.map_or(Value::Null, |n| Value::Int(i64::from(n)));
        self.stmt(
            "INSERT INTO arr_hints (file, film, tmdb, tvdb) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (file) DO UPDATE SET film = excluded.film, tmdb = excluded.tmdb, \
             tvdb = excluded.tvdb",
        )?
        .execute(&[
            Value::Int(file.0),
            Value::Int(i64::from(film)),
            int(tmdb),
            int(tvdb),
        ])?;
        Ok(())
    }

    /// Forgets the ids an instance gave for `file`.
    pub(crate) fn forget_hint(&mut self, file: FileId) -> Result<()> {
        self.stmt("DELETE FROM arr_hints WHERE file = ?1")?
            .execute(&[Value::Int(file.0)])?;
        Ok(())
    }

    /// The ids an instance gave for `file`, if any: (a film's, TMDB's, TVDB's).
    pub fn hint_of(&mut self, file: FileId) -> Result<Option<KeptHint>> {
        let small = |v: Option<i64>| v.and_then(|n| u32::try_from(n).ok());
        Ok(self
            .stmt("SELECT film, tmdb, tvdb FROM arr_hints WHERE file = ?1")?
            .query_one(&[Value::Int(file.0)], |r| {
                Ok((r.int(0)? != 0, small(r.opt_int(1)?), small(r.opt_int(2)?)))
            })?)
    }

    /// What an arrival needs of `file` (its row a Radarr's or Sonarr's import added): what
    /// it was recognised as and the title it is matched to; none when the row is gone or
    /// isn't a film or an episode.
    pub fn arrival(&mut self, file: FileId) -> Result<Option<ArrivalRow>> {
        let small = |v: Option<i64>| v.and_then(|n| u16::try_from(n).ok());
        Ok(self
            .stmt(
                "SELECT r.kind, r.title, r.year, r.season, r.episode, \
                 f.missing_since IS NOT NULL, coalesce(g.state, 0), t.tmdb, t.title, t.year, \
                 coalesce(h.tmdb, r.tmdb) \
                 FROM files f JOIN recognised r ON r.file = f.id \
                 LEFT JOIN groups g ON g.id = r.grp LEFT JOIN titles t ON t.id = g.title \
                 LEFT JOIN arr_hints h ON h.file = f.id \
                 WHERE f.id = ?1 AND r.kind IN (1, 2)",
            )?
            .query_one(&[Value::Int(file.0)], |r| {
                let matched = match (r.int(6)?, r.opt_int(7)?) {
                    (1, Some(tmdb)) => Some((tmdb, r.text(8)?, small(r.opt_int(9)?))),
                    _ => None,
                };
                Ok(ArrivalRow {
                    kind: if r.int(0)? == 1 {
                        super::meta::TitleKind::Film
                    } else {
                        super::meta::TitleKind::Show
                    },
                    name: r.text(1)?,
                    year: small(r.opt_int(2)?),
                    season: small(r.opt_int(3)?),
                    episode: small(r.opt_int(4)?),
                    missing: r.int(5)? != 0,
                    matched,
                    hinted: r.opt_int(10)?.filter(|n| *n > 0),
                })
            })?)
    }

    /// Deletes the row of `file` (its file known gone), with its recognition and the user's
    /// state. Whether it was there. In the caller's transaction, if any.
    pub fn drop_file(&mut self, file: FileId) -> Result<bool> {
        Ok(self
            .stmt("DELETE FROM files WHERE id = ?1")?
            .execute(&[Value::Int(file.0)])?
            > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Scratch, no_sqlite};

    /// A scratch library, unless SQLite is missing here.
    fn scratch_library(line: u32) -> Option<(Scratch, Library)> {
        if no_sqlite() {
            return None;
        }
        let s = Scratch::new(&format!("told-{line}"));
        let lib = Library::open(&s.0).expect("open");
        Some((s, lib))
    }

    #[test]
    fn rows_are_found_by_their_last_components_and_folders() {
        let Some((_dir, mut lib)) = scratch_library(line!()) else {
            return;
        };
        let a = lib.place(std::path::Path::new("/m/a")).expect("place");
        let b = lib.place(std::path::Path::new("/m/b")).expect("place");
        let f1 = lib
            .add_file(a, b"films/F (2020)/f.mkv", 1, 1, 1)
            .expect("add");
        let f2 = lib.add_file(b, b"F (2020)/f.mkv", 1, 1, 1).expect("add");
        let f3 = lib
            .add_file(a, b"films/XF (2020)/f.mkv", 1, 1, 1)
            .expect("add");
        let f4 = lib
            .add_file(a, b"films/F (2020)/g.mkv", 1, 1, 1)
            .expect("add");
        let ids = |v: Vec<FileAt>| v.into_iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(
            ids(lib.files_ending(b"F (2020)/f.mkv").expect("q")),
            vec![f1, f2]
        );
        assert_eq!(ids(lib.files_ending(b"").expect("q")), vec![]);
        assert_eq!(
            ids(lib.files_below(a, b"films/F (2020)").expect("q")),
            vec![f1, f4]
        );
        assert_eq!(ids(lib.files_below(a, b"").expect("q")).len(), 3);
        assert_eq!(
            ids(lib.files_in_folders_named(b"F (2020)").expect("q")),
            vec![f1, f2, f4],
            "not the folder whose name merely ends so"
        );
        let at = lib
            .file_at_path(std::path::Path::new("/m/b/F (2020)/f.mkv"))
            .expect("q")
            .expect("there");
        assert_eq!((at.id, at.place), (f2, b));
        assert_eq!(at.path(), PathBuf::from("/m/b/F (2020)/f.mkv"));
        assert!(!format!("{at:?}").contains("F (2020)"));
        let _ = f3;
    }

    #[test]
    fn the_state_is_carried_and_merged_and_a_row_dropped() {
        let Some((_dir, mut lib)) = scratch_library(line!()) else {
            return;
        };
        let p = lib.place(std::path::Path::new("/m/a")).expect("place");
        let old = lib.add_file(p, b"F/old.mkv", 1, 1, 1).expect("add");
        let new = lib.add_file(p, b"F/new.mkv", 2, 1, 1).expect("add");
        let other = lib.add_file(p, b"F/other.mkv", 3, 1, 1).expect("add");
        assert!(!lib.carry_state(new, old).expect("nothing to carry"));
        lib.save_progress(old, 60_000, Some(7_200_000), 100)
            .expect("save");
        lib.set_watched(old, true, 110).expect("watched");
        lib.save_progress(old, 30_000, Some(7_200_000), 120)
            .expect("save");
        let before = lib.state(old).expect("state");
        assert!(lib.carry_state(old, new).expect("carried"));
        let carried = lib.state(new).expect("state");
        assert_eq!(carried.position_ms, before.position_ms);
        assert_eq!(carried.watched, before.watched);
        assert_eq!(carried.play_count, before.play_count);
        assert_eq!(carried.last_played, Some(120));
        assert_eq!(carried.duration_ms, None, "another file's length");
        // into a row with a state of its own: merged
        lib.set_watched(other, true, 200).expect("watched");
        lib.set_watched(old, true, 150).expect("watched");
        assert!(lib.carry_state(old, other).expect("carried"));
        let merged = lib.state(other).expect("state");
        assert!(merged.watched);
        assert_eq!(merged.play_count, 3);
        assert_eq!(merged.last_played, Some(200));
        assert!(lib.drop_file(old).expect("dropped"));
        assert!(!lib.drop_file(old).expect("gone already"));
        assert_eq!(lib.state(old).expect("state"), State::default());
    }

    #[test]
    fn only_the_catch_up_s_keys_are_kept() {
        let Some((_dir, mut lib)) = scratch_library(line!()) else {
            return;
        };
        assert_eq!(lib.told_state(TOLD_KEYS[0]).expect("q"), None);
        lib.set_told_state(TOLD_KEYS[0], "5 2026-12-01T00:00:00Z")
            .expect("kept");
        lib.set_told_state(TOLD_KEYS[0], "6 2026-12-01T00:00:01Z")
            .expect("kept");
        assert_eq!(
            lib.told_state(TOLD_KEYS[0]).expect("q").as_deref(),
            Some("6 2026-12-01T00:00:01Z")
        );
        lib.set_told_state("backdrop_size", "x").expect("ignored");
        assert_eq!(lib.told_state("backdrop_size").expect("q"), None);
    }
}
