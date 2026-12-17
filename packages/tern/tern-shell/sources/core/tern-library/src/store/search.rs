// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the library's search indexes (`crate::search`), read from the store in two queries:
//! each film once (its first file there standing for it, as Explore's), each show once (its
//! group), with the names it is known by and its year.

use super::meta::GroupId;
use super::{FileId, Library, Result};

/// A film or a show a search can find.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SearchTarget {
    /// A film: its first file there.
    Film(FileId),
    /// A show: its group.
    Show(GroupId),
}

/// A title as the search indexes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchKey {
    pub target: SearchTarget,
    /// The name its files give it first, then once matched TMDB's title and its original
    /// title (the same name may come twice: the index keeps it once).
    pub names: Vec<String>,
    /// TMDB's year once matched, else its files'.
    pub year: Option<u16>,
}

fn year(v: Option<i64>) -> Option<u16> {
    v.and_then(|v| u16::try_from(v).ok())
}

impl Library {
    /// Every film there (a group's files as one, its first file standing for it; a film not
    /// grouped on its own) and every show with an episode there, with their names and years.
    pub fn search_keys(&mut self) -> Result<Vec<SearchKey>> {
        let row = |target: SearchTarget, r: &crate::sqlite::Row<'_>| {
            let mut names = vec![r.text(1)?];
            names.extend(r.opt_text(3)?);
            names.extend(r.opt_text(4)?);
            Ok(SearchKey {
                target,
                names,
                year: year(r.opt_int(5)?).or(year(r.opt_int(2)?)),
            })
        };
        let mut keys = self
            .stmt(
                "SELECT min(f.id), r.title, r.year, t.title, t.original_title, t.year \
                 FROM files f JOIN recognised r ON r.file = f.id \
                 LEFT JOIN groups g ON g.id = r.grp \
                 LEFT JOIN titles t ON t.id = g.title AND g.state = 1 \
                 WHERE f.missing_since IS NULL AND r.kind = 1 \
                 GROUP BY coalesce(r.grp, -f.id) ORDER BY min(f.id)",
            )?
            .query(&[], |r| row(SearchTarget::Film(FileId(r.int(0)?)), r))?;
        let shows = self
            .stmt(
                "SELECT g.id, g.name, g.year, t.title, t.original_title, t.year \
                 FROM groups g LEFT JOIN titles t ON t.id = g.title AND g.state = 1 \
                 WHERE g.kind = 2 AND EXISTS (SELECT 1 FROM recognised r \
                 JOIN files f ON f.id = r.file WHERE r.grp = g.id \
                 AND f.missing_since IS NULL) ORDER BY g.id",
            )?
            .query(&[], |r| row(SearchTarget::Show(GroupId(r.int(0)?)), r))?;
        keys.extend(shows);
        Ok(keys)
    }

    /// A number that changes whenever another connection has changed the store since this
    /// one last asked (SQLite's `data_version`): what was read from it may be stale.
    pub fn data_version(&mut self) -> Result<i64> {
        Ok(self
            .stmt("PRAGMA data_version")?
            .query_one(&[], |r| r.int(0))?
            .unwrap_or(0))
    }
}
