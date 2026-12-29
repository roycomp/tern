// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the API's library asks of the store (docs/decisions/0013-the-library.md, step 1b):
//! the rows and the full list per kind, one item by its id, a played file added between scans,
//! a resume point cleared, the places with what they hold.
//!
//! **A file's kind** for the rows: what it was recognised as (a film, an episode); a file not
//! recognised goes where its place says (the user's setting, else what the place mostly holds,
//! `places.detected`), and under films when nothing says.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use super::{FileId, Item, Library, Place, PlaceId, Result, read_item, to_i64, to_u64};
use crate::recognise::{self, Date, PlaceKind, Recognised};
use crate::sqlite::Value;

/// Which shelf: films, or TV (episodes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Films,
    Shows,
}

impl Kind {
    fn code(self) -> i64 {
        match self {
            Kind::Films => 1,
            Kind::Shows => 2,
        }
    }
}

/// The order of the full list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    /// By title without regard to case (a show's episodes in order), then year.
    Title,
    /// The newest first; files without a year last.
    Year,
    /// The files added last first (as "recently added").
    Added,
    /// The longest first (TMDB's runtime); those without one last, by title.
    Runtime,
    /// The best rated first by the library's score ([`super::ratings::audience`]: IMDb's
    /// users'), more votes first among equals, then by title; those without a score last, by
    /// title. An episode goes by its show's score.
    Rating,
}

/// The episode a show whose episodes on the box are watched waits for: the next of the same
/// season ([`Library::continue_row`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Awaited {
    pub season: u16,
    pub episode: u16,
    /// Its name; none for one that only counts it ("Episode 3").
    pub name: Option<String>,
    /// Its day where the show is from, as TMDB has it.
    pub date: Date,
    /// When it airs (s since the epoch), as Sonarr has it.
    pub at: Option<i64>,
}

/// How long after its day an episode not on the box is still waited for (s).
pub const AWAITED_LATE: i64 = 7 * DAY;
/// Sonarr's time is taken for an episode only this near TMDB's day (s): further away, the
/// two count the show's episodes differently, or one of them is out of date.
const TIMES_AGREE: i64 = 2 * DAY;
const DAY: i64 = 86_400;

/// Whether an episode's name only counts it, in any language: one word and its number.
fn counts_only(name: &str, number: u16) -> bool {
    let mut words = name.split_whitespace();
    words.next().is_some()
        && words.next().is_some_and(|n| n.parse() == Ok(number))
        && words.next().is_none()
}

/// A place with what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceSummary {
    pub place: Place,
    /// What its files mostly are, as counted after its last whole scan (`Auto`: neither).
    pub detected: PlaceKind,
    /// Its files there now.
    pub files: u64,
}

/// A file's kind for the rows (the module's comment), as SQL over `r` and `p`.
macro_rules! kind_is {
    () => {
        "(CASE WHEN r.kind IN (1, 2) THEN r.kind WHEN p.kind != 0 THEN p.kind \
         WHEN p.detected != 0 THEN p.detected ELSE 1 END) = ?1"
    };
}

/// The rows' and lists' cap: what one answer carries at most.
pub const MAX_ITEMS: usize = 10_000;

impl Library {
    /// Files started and not finished of `kind`, the last played first: the resume row.
    pub fn resume_row(&mut self, kind: Kind, limit: usize) -> Result<Vec<Item>> {
        let items = self.resume_files(kind, limit)?;
        self.with_credits(items)
    }

    /// [`Library::resume_row`]'s files, without their credits.
    pub(crate) fn resume_files(&mut self, kind: Kind, limit: usize) -> Result<Vec<Item>> {
        self.stmt(item_query!(concat!(
            "WHERE f.missing_since IS NULL AND s.position_ms > 0 AND s.watched = 0 AND ",
            kind_is!(),
            " ORDER BY s.last_played DESC, f.id DESC LIMIT ?2"
        )))?
        .query(
            &[Value::Int(kind.code()), Value::Int(to_i64(limit as u64))],
            read_item,
        )
        .map_err(Into::into)
    }

    /// The files of `kind` added last.
    pub fn recent_row(&mut self, kind: Kind, limit: usize) -> Result<Vec<Item>> {
        let items = self.recent_files(kind, limit)?;
        self.with_credits(items)
    }

    /// [`Library::recent_row`]'s files, without their credits.
    pub(crate) fn recent_files(&mut self, kind: Kind, limit: usize) -> Result<Vec<Item>> {
        self.stmt(item_query!(concat!(
            "WHERE f.missing_since IS NULL AND ",
            kind_is!(),
            " ORDER BY f.first_seen DESC, f.mtime DESC, f.id DESC LIMIT ?2"
        )))?
        .query(
            &[Value::Int(kind.code()), Value::Int(to_i64(limit as u64))],
            read_item,
        )
        .map_err(Into::into)
    }

    /// TV's recently added: one item per show (its file added last), the show with the
    /// newest file first. A file in no group (not recognised) stands for itself.
    pub fn recent_shows_row(&mut self, limit: usize) -> Result<Vec<Item>> {
        let all = self
            .stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND ",
                kind_is!(),
                " ORDER BY f.first_seen DESC, f.mtime DESC, f.id DESC LIMIT ?2"
            )))?
            .query(
                &[
                    Value::Int(Kind::Shows.code()),
                    Value::Int(to_i64(MAX_ITEMS as u64)),
                ],
                read_item,
            )?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for item in all {
            let fresh = match item.group {
                Some((g, _)) => seen.insert(g),
                None => true,
            };
            if fresh {
                out.push(item);
                if out.len() == limit {
                    break;
                }
            }
        }
        self.with_credits(out)
    }

    /// TV's continue row: one item per show played, the show played last first. Of each,
    /// the episode played last if it is in progress or was only begun; if it was watched,
    /// the next episode after it not yet watched. With none left on the box, the one played
    /// last if the season's next is to come at `now`, or came out less than
    /// [`AWAITED_LATE`] ago ([`Item::awaited`]); else the show is left out.
    pub fn continue_row(&mut self, limit: usize, now: i64) -> Result<Vec<Item>> {
        let played = self
            .stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND s.last_played IS NOT NULL AND ",
                kind_is!(),
                " ORDER BY s.last_played DESC, f.id DESC LIMIT ?2"
            )))?
            .query(
                &[
                    Value::Int(Kind::Shows.code()),
                    Value::Int(to_i64(MAX_ITEMS as u64)),
                ],
                read_item,
            )?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for mut last in played {
            if out.len() == limit {
                break;
            }
            let Some((group, _)) = last.group else {
                // not part of a show: itself, while it is in progress
                if !last.state.watched {
                    out.push(last);
                }
                continue;
            };
            if !seen.insert(group) {
                continue;
            }
            if !last.state.watched {
                out.push(last);
                continue;
            }
            let episodes = self.episodes_of(group)?;
            let after = episodes
                .iter()
                .position(|e| e.file == last.file)
                .map_or(0, |i| i + 1);
            let next = episodes.iter().skip(after).find(|e| !e.state.watched);
            if let Some(next) = next {
                out.push(next.clone());
            } else if let Some(title) = &last.title
                && let Some(a) = self.awaited(title.id, title.tmdb, &episodes, now)?
            {
                last.awaited = Some(Box::new(a));
                out.push(last);
            }
        }
        self.with_credits(out)
    }

    /// The episode after the last of `episodes` (a show's on the box, in order) in its
    /// season, if it is waited for at `now`; none for a season that is all there, whose next
    /// has no day yet, or for specials.
    fn awaited(
        &mut self,
        title: i64,
        tmdb: i64,
        episodes: &[Item],
        now: i64,
    ) -> Result<Option<Awaited>> {
        let numbered = |i: &Item| match &i.what {
            Recognised::Episode(e) => e.season.zip(e.episodes.iter().max().copied()),
            Recognised::Film(_) | Recognised::Unknown { .. } => None,
        };
        let Some((season, last)) = episodes.iter().filter_map(numbered).max() else {
            return Ok(None);
        };
        if season == 0 {
            return Ok(None);
        }
        let next = self
            .stmt(
                "SELECT e.number, e.name, e.date, a.at FROM episodes e \
                 LEFT JOIN air_times a ON a.tmdb = ?4 AND a.season = e.season \
                 AND a.episode = e.number \
                 WHERE e.title = ?1 AND e.season = ?2 AND e.number > ?3 \
                 ORDER BY e.number LIMIT 1",
            )?
            .query_one(
                &[
                    Value::Int(title),
                    Value::Int(i64::from(season)),
                    Value::Int(i64::from(last)),
                    Value::Int(tmdb),
                ],
                |r| Ok((r.int(0)?, r.opt_text(1)?, r.opt_text(2)?, r.opt_int(3)?)),
            )?;
        let Some((number, name, date, at)) = next else {
            return Ok(None);
        };
        let (Ok(episode), Some(date)) = (
            u16::try_from(number),
            date.as_deref().and_then(Date::from_iso),
        ) else {
            return Ok(None);
        };
        let day = date.days() * DAY;
        let at = at.filter(|at| (at - day).abs() <= TIMES_AGREE);
        // without a time: from the end of its day
        if at.unwrap_or(day + DAY) + AWAITED_LATE <= now {
            return Ok(None);
        }
        Ok(Some(Awaited {
            season,
            episode,
            name: name.filter(|n| !counts_only(n, episode)),
            date,
            at,
        }))
    }

    /// Keeps when the coming episodes air (each a show's TMDB id, a season, an episode and
    /// the time, s since the epoch) in place of what was kept; whether that changed anything.
    pub fn put_air_times(&mut self, times: &[(i64, u16, u16, i64)]) -> Result<bool> {
        let new: std::collections::BTreeMap<(i64, i64, i64), i64> = times
            .iter()
            .map(|&(tmdb, s, e, at)| ((tmdb, i64::from(s), i64::from(e)), at))
            .collect();
        let old: std::collections::BTreeMap<(i64, i64, i64), i64> = self
            .stmt("SELECT tmdb, season, episode, at FROM air_times")?
            .query(&[], |r| Ok(((r.int(0)?, r.int(1)?, r.int(2)?), r.int(3)?)))?
            .into_iter()
            .collect();
        if new == old {
            return Ok(false);
        }
        self.transaction(|lib| {
            lib.stmt("DELETE FROM air_times")?.execute(&[])?;
            for ((tmdb, season, episode), at) in &new {
                lib.stmt(
                    "INSERT INTO air_times (tmdb, season, episode, at) VALUES (?1, ?2, ?3, ?4)",
                )?
                .execute(&[
                    Value::Int(*tmdb),
                    Value::Int(*season),
                    Value::Int(*episode),
                    Value::Int(*at),
                ])?;
            }
            Ok(true)
        })
    }

    /// Every file of `kind` there, in `order`, at most `limit`.
    pub fn list(&mut self, kind: Kind, order: Order, limit: usize) -> Result<Vec<Item>> {
        let items = self.list_files(kind, order, limit)?;
        self.with_credits(items)
    }

    /// [`Library::list`]'s files, without their credits.
    pub(crate) fn list_files(
        &mut self,
        kind: Kind,
        order: Order,
        limit: usize,
    ) -> Result<Vec<Item>> {
        let params = [Value::Int(kind.code()), Value::Int(to_i64(limit as u64))];
        let stmt = match order {
            Order::Title => self.stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND ",
                kind_is!(),
                " ORDER BY r.title COLLATE NOCASE, r.year, r.season, r.episode, r.air_date, \
                 r.edition, r.part, f.path LIMIT ?2"
            )))?,
            Order::Year => self.stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND ",
                kind_is!(),
                " ORDER BY r.year IS NULL, r.year DESC, r.title COLLATE NOCASE, r.season, \
                 r.episode, f.path LIMIT ?2"
            )))?,
            Order::Added => self.stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND ",
                kind_is!(),
                " ORDER BY f.first_seen DESC, f.mtime DESC, f.id DESC LIMIT ?2"
            )))?,
            Order::Runtime => self.stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND ",
                kind_is!(),
                " ORDER BY coalesce(e.runtime, t.runtime) IS NULL, \
                 coalesce(e.runtime, t.runtime) DESC, r.title COLLATE NOCASE, r.season, \
                 r.episode, f.path LIMIT ?2"
            )))?,
            Order::Rating => self.stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND ",
                kind_is!(),
                " ORDER BY ",
                by_audience!(),
                ", coalesce(t.title, r.title) COLLATE NOCASE, r.year, r.season, r.episode, \
                 r.air_date, r.edition, r.part, f.path LIMIT ?2"
            )))?,
        };
        Ok(stmt.query(&params, read_item)?)
    }

    /// The file `id` with what it is and the user's state, and whether it is missing now;
    /// none if the library has no such file.
    pub fn item(&mut self, id: FileId) -> Result<Option<(Item, bool)>> {
        let item = self
            .stmt(item_query!("WHERE f.id = ?1"))?
            .query_one(&[Value::Int(id.0)], read_item)?;
        let Some(item) = item else {
            return Ok(None);
        };
        let item = self.with_credits(vec![item])?;
        let item = self.with_versions(item)?.into_iter().next();
        let Some(item) = item else {
            return Ok(None);
        };
        let missing = self
            .stmt("SELECT missing_since IS NOT NULL FROM files WHERE id = ?1")?
            .query_one(&[Value::Int(id.0)], |r| r.int(0))?
            .unwrap_or(0)
            != 0;
        Ok(Some((item, missing)))
    }

    /// The kind a file goes under in the rows (the module's comment).
    pub fn kind_of(&mut self, id: FileId) -> Result<Option<Kind>> {
        let code = self
            .stmt(
                "SELECT CASE WHEN r.kind IN (1, 2) THEN r.kind WHEN p.kind != 0 THEN p.kind \
                 WHEN p.detected != 0 THEN p.detected ELSE 1 END \
                 FROM files f JOIN places p ON p.id = f.place \
                 LEFT JOIN recognised r ON r.file = f.id WHERE f.id = ?1",
            )?
            .query_one(&[Value::Int(id.0)], |r| r.int(0))?;
        Ok(code.map(|c| if c == 2 { Kind::Shows } else { Kind::Films }))
    }

    /// Drops what the library knows of `file` (its row; with it what it was recognised as and
    /// the user's state for it). The file itself is not touched: a scan that finds it adds
    /// it again, as new.
    pub fn forget_file(&mut self, file: FileId) -> Result<()> {
        self.stmt("DELETE FROM files WHERE id = ?1")?
            .execute(&[Value::Int(file.0)])?;
        Ok(())
    }

    /// Clears `file`'s resume point (its watched mark and the rest stay).
    pub fn clear_resume(&mut self, file: FileId) -> Result<()> {
        self.stmt("UPDATE user_state SET position_ms = 0 WHERE file = ?1")?
            .execute(&[Value::Int(file.0)])?;
        Ok(())
    }

    /// Forgets when `file` was last played (its marks, its resume point and its plays stay):
    /// it no longer keeps its show in [`Library::continue_row`].
    pub fn forget_last_played(&mut self, file: FileId) -> Result<()> {
        self.stmt("UPDATE user_state SET last_played = NULL WHERE file = ?1")?
            .execute(&[Value::Int(file.0)])?;
        Ok(())
    }

    /// The place `path` is in (the longest root it is below), and the path below it.
    pub fn place_of(&mut self, path: &Path) -> Result<Option<(Place, PathBuf)>> {
        let path = super::normal(path);
        let best = self
            .places()?
            .into_iter()
            .filter_map(|p| {
                let rel = path.strip_prefix(&p.root).ok()?.to_path_buf();
                Some((p, rel))
            })
            .filter(|(_, rel)| !rel.as_os_str().is_empty())
            .max_by_key(|(p, _)| p.root.as_os_str().len());
        Ok(best)
    }

    /// A file of `place` the scans haven't found yet (played from the browser between two
    /// scans), added as a scan adds it, at `now`: recognised by the place's kind. Its row is
    /// the one a later scan finds (by its path); one the library has already is that one. A
    /// file moved or renamed in its place since the last scan is its old row, as a scan pairs
    /// it ([`Library::moved_from`]): `there` says whether a file is still at a path (asked
    /// only of a row the scans haven't marked missing, and only before the store is written).
    /// Not for what a scan keeps out (extras), which is refused (`None`).
    pub fn adopt(
        &mut self,
        place: PlaceId,
        rel: &Path,
        size: u64,
        mtime_ns: i64,
        now: i64,
        there: &mut dyn FnMut(&Path) -> bool,
    ) -> Result<Option<FileId>> {
        let text = rel.to_string_lossy();
        if recognise::is_excluded(&text) {
            return Ok(None);
        }
        let kind = self.place_kind(place)?;
        let what = recognise::recognise(&text, kind);
        let bytes = rel.as_os_str().as_bytes().to_vec();
        if let Some(id) = self.file_in(place, &bytes)? {
            return Ok(Some(id));
        }
        let moved = self.moved_from(place, &bytes, size, mtime_ns, there)?;
        self.transaction(|lib| {
            // a scan may have written it meanwhile
            if let Some(id) = lib.file_in(place, &bytes)? {
                return Ok(Some(id));
            }
            let id = match moved {
                Some(old) => {
                    lib.move_file(old, &bytes, size, mtime_ns)?;
                    old
                }
                None => lib.add_file(place, &bytes, size, mtime_ns, now)?,
            };
            lib.put_recognised(id, &what)?;
            Ok(Some(id))
        })
    }

    /// The row of `place` a file found at `rel` was moved or renamed from, as a scan pairs
    /// a move (`scan::plan`): the rows with the same size and modified time whose file is gone
    /// (marked missing, or no longer at its path by `there`); of those, the one with the same
    /// file name if only one has it, else the only one. None: a new file (two that can't be
    /// told apart are left: a guess would give one file another's state).
    pub fn moved_from(
        &mut self,
        place: PlaceId,
        rel: &[u8],
        size: u64,
        mtime_ns: i64,
        there: &mut dyn FnMut(&Path) -> bool,
    ) -> Result<Option<FileId>> {
        let rows = self
            .stmt(
                "SELECT f.id, f.path, f.missing_since IS NOT NULL, p.root FROM files f \
                 JOIN places p ON p.id = f.place \
                 WHERE f.place = ?1 AND f.size = ?2 AND f.mtime = ?3 AND f.path != ?4",
            )?
            .query(
                &[
                    Value::Int(place.0),
                    Value::Int(to_i64(size)),
                    Value::Int(mtime_ns),
                    Value::Blob(rel),
                ],
                |r| Ok((FileId(r.int(0)?), r.blob(1)?, r.int(2)? != 0, r.blob(3)?)),
            )?;
        let gone: Vec<(FileId, Vec<u8>)> = rows
            .into_iter()
            .filter(|(_, path, missing, root)| {
                *missing || {
                    let full = PathBuf::from(OsString::from_vec(root.clone()))
                        .join(OsString::from_vec(path.clone()));
                    !there(&full)
                }
            })
            .map(|(id, path, _, _)| (id, path))
            .collect();
        let name = |p: &[u8]| p.rsplit(|&b| b == b'/').next().unwrap_or(p).to_vec();
        let mine = name(rel);
        let same: Vec<FileId> = gone
            .iter()
            .filter(|(_, p)| name(p) == mine)
            .map(|(id, _)| *id)
            .collect();
        Ok(match (same.as_slice(), gone.as_slice()) {
            ([id], _) => Some(*id),
            ([], [(id, _)]) => Some(*id),
            _ => None,
        })
    }

    /// The row of `place` at `rel`, if there is one.
    pub(crate) fn file_in(&mut self, place: PlaceId, rel: &[u8]) -> Result<Option<FileId>> {
        Ok(self
            .stmt("SELECT id FROM files WHERE place = ?1 AND path = ?2")?
            .query_one(&[Value::Int(place.0), Value::Blob(rel)], |r| r.int(0))?
            .map(FileId))
    }

    /// The path of the row `id` below its place's root.
    pub(crate) fn path_in_place(&mut self, id: FileId) -> Result<Option<Vec<u8>>> {
        Ok(self
            .stmt("SELECT path FROM files WHERE id = ?1")?
            .query_one(&[Value::Int(id.0)], |r| r.blob(0))?)
    }

    /// When the file's row was added (s since the epoch; a first scan's file: its own time).
    pub(crate) fn first_seen(&mut self, id: FileId) -> Result<Option<i64>> {
        Ok(self
            .stmt("SELECT first_seen FROM files WHERE id = ?1")?
            .query_one(&[Value::Int(id.0)], |r| r.int(0))?)
    }

    /// Every place, with what it holds and how many files.
    pub fn place_summaries(&mut self) -> Result<Vec<PlaceSummary>> {
        Ok(self
            .stmt(
                "SELECT p.id, p.root, p.kind, p.detected, \
                 (SELECT count(*) FROM files f WHERE f.place = p.id AND f.missing_since IS NULL) \
                 FROM places p ORDER BY p.id",
            )?
            .query(&[], |r| {
                Ok(PlaceSummary {
                    place: Place {
                        id: PlaceId(r.int(0)?),
                        root: PathBuf::from(OsString::from_vec(r.blob(1)?)),
                        kind: PlaceKind::from_code(r.int(2)?),
                    },
                    detected: PlaceKind::from_code(r.int(3)?),
                    files: to_u64(r.int(4)?),
                })
            })?)
    }
}

/// The year of what an item was recognised as.
pub fn year_of(what: &Recognised) -> Option<u16> {
    match what {
        Recognised::Film(f) => f.year,
        Recognised::Episode(e) => e.year,
        Recognised::Unknown { .. } => None,
    }
}
