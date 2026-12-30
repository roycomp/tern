// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What an episode's marks take from the store (docs/decisions/0022-up-next-and-skip-intro.md):
//! the episode that follows it, whether any show could have times given for it, and where
//! IntroDB's data kept beside the store stands.

use super::{Item, Library, Result};
use crate::introdb::Standing;
use crate::recognise::Recognised;
use crate::sqlite::Value;

/// `state`'s key of [`Library::introdb`].
const INTRODB: &str = "introdb";

/// An episode file's season and the numbers it holds; none for one without (a show known by
/// its dates).
fn numbered(i: &Item) -> Option<(u16, &[u16])> {
    match &i.what {
        Recognised::Episode(e) if !e.episodes.is_empty() => Some((e.season?, &e.episodes)),
        Recognised::Episode(_) | Recognised::Film(_) | Recognised::Unknown { .. } => None,
    }
}

impl Library {
    /// The episode after `item` in its show's order, on the box: the next number of its
    /// season (after a file's last, when it holds several), or the first of the next season
    /// after the season's last. None over a gap (the next number isn't there but the season
    /// goes on, by TMDB's list of it or by the box's own files), and none for specials, nor
    /// for a show known by its dates.
    pub fn following(&mut self, item: &Item) -> Result<Option<Item>> {
        let (Some((season, numbers)), Some((group, _))) = (numbered(item), item.group) else {
            return Ok(None);
        };
        let Some(last) = numbers.iter().max().copied().filter(|_| season != 0) else {
            return Ok(None);
        };
        let episodes = self.episodes_of(group)?;
        // the file whose first episode it is, else one that holds it; of two, the first in
        // the show's order
        let find = |season: u16, number: u16| {
            let holds = |starts: bool| {
                episodes.iter().find(|e| {
                    numbered(e).is_some_and(|(s, n)| {
                        s == season
                            && n.contains(&number)
                            && (!starts || n.iter().min() == Some(&number))
                    })
                })
            };
            holds(true).or_else(|| holds(false)).cloned()
        };
        if let Some(next) = last.checked_add(1).and_then(|n| find(season, n)) {
            return Ok(Some(next));
        }
        let title = item.title.as_ref().map(|t| t.id);
        let there = episodes
            .iter()
            .filter_map(numbered)
            .filter(|(s, _)| *s == season)
            .filter_map(|(_, n)| n.iter().max().copied())
            .max();
        let listed = self.season_ends(title, season)?.map(|(_, last)| last);
        if there.max(listed) > Some(last) {
            return Ok(None);
        }
        let Some(season) = season.checked_add(1) else {
            return Ok(None);
        };
        let first = self
            .season_ends(title, season)?
            .map_or(1, |(first, _)| first);
        Ok(find(season, first))
    }

    /// The first and the last number of a season, by TMDB's list of it; none when that isn't
    /// there. (A number 0 is something apart, before the first.)
    fn season_ends(&mut self, title: Option<i64>, season: u16) -> Result<Option<(u16, u16)>> {
        let Some(title) = title else {
            return Ok(None);
        };
        let ends = self
            .stmt(
                "SELECT min(number), max(number) FROM episodes \
                 WHERE title = ?1 AND season = ?2 AND number > 0",
            )?
            .query_one(&[Value::Int(title), Value::Int(i64::from(season))], |r| {
                Ok((r.opt_int(0)?, r.opt_int(1)?))
            })?;
        let number = |n: Option<i64>| n.and_then(|n| u16::try_from(n).ok());
        Ok(ends.and_then(|(first, last)| number(first).zip(number(last))))
    }

    /// Whether a show on the box is known by an IMDb id: without one, nothing could be
    /// looked up in IntroDB's data.
    pub fn has_show_ids(&mut self) -> Result<bool> {
        Ok(self
            .stmt(
                "SELECT 1 FROM recognised r LEFT JOIN groups g ON g.id = r.grp \
                 LEFT JOIN titles t ON t.id = g.title \
                 WHERE r.kind = 2 AND coalesce(t.imdb, r.imdb) IS NOT NULL LIMIT 1",
            )?
            .query_one(&[], |r| r.int(0))?
            .is_some())
    }

    /// Where IntroDB's data stands.
    pub fn introdb(&mut self) -> Result<Standing> {
        let text = self
            .stmt("SELECT value FROM state WHERE key = ?1")?
            .query_one(&[Value::Text(INTRODB)], |r| r.text(0))?;
        Ok(text.map_or_else(Standing::default, |t| Standing::parse(&t)))
    }

    /// Keeps where IntroDB's data stands.
    pub fn set_introdb(&mut self, standing: &Standing) -> Result<()> {
        self.stmt(
            "INSERT INTO state (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )?
        .execute(&[Value::Text(INTRODB), Value::Text(&standing.text())])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
