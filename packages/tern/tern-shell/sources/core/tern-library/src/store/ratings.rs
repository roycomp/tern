// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Ratings (docs/decisions/0013-the-library.md, step 3: MDBList) and Explore's lists, in the
//! store (schema step 9; the tables are in the store's module comment).
//!
//! **Ratings** are kept per title, by its kind and TMDB id (a film's in the library or on an
//! Explore list alike), with when they were fetched: a library title's are due again after
//! [`RATINGS_REFRESH`], and any are dropped after [`RATINGS_KEPT_AT_MOST`] (MDBList's terms:
//! cached 7 days at most). A title MDBList had nothing for is kept too (every score none),
//! so it isn't asked again before it is due. An answer without one source's score keeps
//! the score had (schema step 13: each score's own time) for [`SCORE_KEPT_UNANSWERED`] since
//! an answer last carried it.
//!
//! **Explore's lists** are kept by a key (`popular`, `top/week/imdb`, `shows/popular` …: the
//! list and, for "Top rated", the score it is ordered by), with their kind (films or shows),
//! language and when they were fetched, each title in its order (its ratings those of its
//! kind and TMDB id). Their pictures are rows of `pictures` like any (fetched when a UI
//! asks, dropped by the cache's eviction and its 180 days), never a title's. A list is
//! dropped after [`EXPLORE_KEPT_AT_MOST`].

use std::time::Duration;

use super::meta::{GroupId, MatchCode, PictureId, PictureRef, ShowEntry, TitleKind, TitleMeta};
use super::{FileId, Item, Library, MAX_ITEMS, Order, Result, read_item, to_i64};
use crate::explore::Window;
use crate::sqlite::{Row, Value};
use tern_core::prefs::RatingSource;

/// A library title's ratings are asked again this long after they were fetched (so that
/// with a round each day they are never older than [`RATINGS_KEPT_AT_MOST`]).
pub const RATINGS_REFRESH: Duration = Duration::from_secs(6 * 24 * 3600);
/// Ratings are dropped this long after they were fetched (MDBList's terms: 7 days).
pub const RATINGS_KEPT_AT_MOST: Duration = Duration::from_secs(7 * 24 * 3600);
/// Ratings fetched this recently aren't asked again (ADR-0013: no sooner than 48 hours):
/// an Explore list fetched again reuses them.
pub const RATINGS_REUSED_FOR: Duration = Duration::from_secs(48 * 3600);
/// A source's score an answer leaves out (or gives as null) is kept from the answer before
/// for at most this long since an answer last carried it: MDBList's sources come and go
/// (a title matched to its Rotten Tomatoes page late, or lost for a while), and a score is
/// not cleared by one answer without it; but none is kept past MDBList's terms (cached 7
/// days at most), as [`RATINGS_KEPT_AT_MOST`].
pub const SCORE_KEPT_UNANSWERED: Duration = RATINGS_KEPT_AT_MOST;
/// An Explore list is dropped this long after it was fetched (it holds ratings too).
pub const EXPLORE_KEPT_AT_MOST: Duration = RATINGS_KEPT_AT_MOST;

/// A score on a scale of 100, with its votes when given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScoreRecord {
    pub value: u8,
    pub votes: Option<u32>,
}

/// A title's scores (none of each when MDBList has none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RatingsRecord {
    pub imdb: Option<ScoreRecord>,
    pub rt_critics: Option<ScoreRecord>,
    pub rt_audience: Option<ScoreRecord>,
}

impl RatingsRecord {
    pub fn is_empty(&self) -> bool {
        self.imdb.is_none() && self.rt_critics.is_none() && self.rt_audience.is_none()
    }
}

/// The one score the library's titles are ranked by ("Top of the year", the full list by
/// rating; the API's `Ratings::audience`): IMDb's users' (on a scale of 100, 7.4 is 74), its
/// votes breaking ties. An audience's own mean rating, as IMDb's is, and not a share of
/// positive reviews (Rotten Tomatoes' two scores), kept in tenths, the source MDBList has for
/// the most titles, with the most votes; and the score Explore's "Top rated" is ordered by
/// unless the settings say otherwise. Sources aren't mixed: a mean of whichever scores a title
/// has would rank titles with different sources on different scales. A title without it has
/// no rank (left out of "Top of the year", last in the list by rating). The store's SQL
/// orders by it too (`by_audience!`).
pub fn audience(r: &RatingsRecord) -> Option<ScoreRecord> {
    r.imdb
}

/// A title's score from `by` (`explore.top_rated_by`), the one "Top rated" ranks by.
pub fn score_of(r: &RatingsRecord, by: RatingSource) -> Option<ScoreRecord> {
    match by {
        RatingSource::Imdb => r.imdb,
        RatingSource::RtCritics => r.rt_critics,
        RatingSource::RtAudience => r.rt_audience,
    }
}

/// The days a "Top rated" row of the library (`tern_api::library::Row::TopRated`) takes
/// titles from: its window's, as Explore's ([`crate::explore::dates`]: `days` back from
/// today, UTC, both counted in; all time: no limit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// `YYYY-MM-DD`, the first day; none: all time.
    pub since: Option<String>,
    /// `YYYY-MM-DD`, today.
    pub until: String,
    /// Today's year, and whether a title with a year only counts when it is that year's
    /// (the year's window; a shorter one can't tell).
    pub year: i64,
    pub year_only: bool,
}

impl Span {
    pub fn at(window: Window, now: i64) -> Span {
        let (since, until) = crate::explore::dates(window, now);
        Span {
            since,
            until,
            year: crate::explore::civil(now.div_euclid(86_400)).0,
            year_only: window == Window::Year,
        }
    }

    /// Whether a title came out within it: by its date; one with a year only as said.
    pub fn holds(&self, t: &TitleMeta) -> bool {
        let Some(since) = &self.since else {
            return true;
        };
        match t.date.as_deref().filter(|d| !d.is_empty()) {
            Some(d) => d >= since.as_str() && d <= self.until.as_str(),
            None => self.year_only && t.year.is_some_and(|y| i64::from(y) == self.year),
        }
    }
}

/// Ranks `v` by `score` (of each one's title), the best first, more votes first among
/// equals, the order before kept among the rest; those without a score dropped.
fn by_score<T>(v: &mut Vec<T>, score: impl Fn(&T) -> Option<ScoreRecord>) {
    v.retain(|x| score(x).is_some());
    v.sort_by_key(|x| {
        let s = score(x).unwrap_or_default();
        (
            std::cmp::Reverse(s.value),
            std::cmp::Reverse(s.votes.unwrap_or(0)),
        )
    });
}

/// The days "Top of the year" takes titles from: the 12 months up to today (UTC), from the
/// same day a year before to today, both counted in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PastYear {
    /// `YYYY-MM-DD`, the first day.
    pub since: String,
    /// `YYYY-MM-DD`, today.
    pub until: String,
    /// Today's year.
    pub year: i64,
}

impl PastYear {
    /// The 12 months up to the UTC day `now` (seconds since the epoch) falls in.
    pub fn at(now: i64) -> PastYear {
        let (y, m, d) = crate::explore::civil(now.div_euclid(86_400));
        PastYear {
            since: format!("{:04}-{m:02}-{d:02}", y - 1),
            until: format!("{y:04}-{m:02}-{d:02}"),
            year: y,
        }
    }

    /// Whether a title came out within it: by its date (a film's release, a show's first air
    /// date, `YYYY-MM-DD`, which compares as text); a title with a year only, when that is
    /// this year (a year before it may lie earlier than 12 months).
    pub fn holds(&self, t: &TitleMeta) -> bool {
        match t.date.as_deref().filter(|d| !d.is_empty()) {
            Some(d) => d >= self.since.as_str() && d <= self.until.as_str(),
            None => t.year.is_some_and(|y| i64::from(y) == self.year),
        }
    }
}

/// One source's columns in `put_ratings`' update: the new score with its votes and time when
/// the answer gave it, else the one kept while its time is at or after `?13`, else none.
macro_rules! keep_or_take {
    ($v:ident, $votes:ident, $at:ident) => {
        concat!(
            keep_or_take!(@col $v, $v, $at), ", ",
            keep_or_take!(@col $votes, $v, $at), ", ",
            keep_or_take!(@col $at, $v, $at)
        )
    };
    (@col $c:ident, $v:ident, $at:ident) => {
        concat!(
            stringify!($c), " = CASE WHEN excluded.", stringify!($v), " IS NOT NULL THEN excluded.",
            stringify!($c), " WHEN ratings.", stringify!($at), " >= ?13 THEN ratings.",
            stringify!($c), " END"
        )
    };
}

fn score(value: Option<i64>, votes: Option<i64>) -> Option<ScoreRecord> {
    let value = u8::try_from(value?).ok().filter(|v| *v <= 100)?;
    Some(ScoreRecord {
        value,
        votes: votes.and_then(|v| u32::try_from(v).ok()),
    })
}

/// The ratings from `ratings_cols!` at column `at` (all none when the row is missing).
pub(crate) fn read_ratings(r: &Row<'_>, at: usize) -> crate::sqlite::Result<RatingsRecord> {
    Ok(RatingsRecord {
        imdb: score(r.opt_int(at)?, r.opt_int(at + 1)?),
        rt_critics: score(r.opt_int(at + 2)?, r.opt_int(at + 3)?),
        rt_audience: score(r.opt_int(at + 4)?, r.opt_int(at + 5)?),
    })
}

/// A film or a show of an Explore list to keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExploreRecord {
    pub tmdb: i64,
    pub title: String,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub poster: Option<PictureRef>,
    pub backdrop: Option<PictureRef>,
}

/// The library's title an Explore list's has the TMDB id of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InLibrary {
    /// A film's: its first file there.
    Film(FileId),
    /// A show's: its group (the show as one, its episodes there).
    Show(GroupId),
}

/// A film or a show of an Explore list, read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreRow {
    /// From 1.
    pub rank: u16,
    pub tmdb: i64,
    pub title: String,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub poster: Option<PictureId>,
    pub backdrop: Option<PictureId>,
    pub ratings: RatingsRecord,
    /// The library's title of its kind with this TMDB id, if any.
    pub in_library: Option<InLibrary>,
}

/// An Explore list as kept: its kind, when it was fetched, in which language, its titles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreKept {
    pub kind: TitleKind,
    pub fetched: i64,
    pub language: String,
    /// The score it is in the order of (`RatingSource::text`); none: TMDB's order.
    pub by: Option<String>,
    pub items: Vec<ExploreRow>,
}

fn opt(v: Option<i64>) -> Value<'static> {
    v.map_or(Value::Null, Value::Int)
}

fn votes(s: Option<ScoreRecord>) -> Value<'static> {
    opt(s.and_then(|s| s.votes).map(i64::from))
}

fn value(s: Option<ScoreRecord>) -> Value<'static> {
    opt(s.map(|s| i64::from(s.value)))
}

/// A kept picture's path and size as a [`PictureRef`] (its size one of TMDB's the library
/// asks for; another is none).
fn known_size((path, size): (String, String)) -> Option<PictureRef> {
    let size = crate::tmdb::api::SIZES.iter().find(|s| **s == size)?;
    Some(PictureRef { path, size })
}

impl Library {
    // ---- ratings ----

    /// The matched titles with a file there whose ratings are due at `now` (never fetched,
    /// or fetched before `now` less [`RATINGS_REFRESH`]), at most `limit` of `kind`: those
    /// never fetched first (titles newly matched), then the oldest.
    pub fn ratings_due(&mut self, kind: TitleKind, now: i64, limit: usize) -> Result<Vec<i64>> {
        let stale = now - to_i64(RATINGS_REFRESH.as_secs());
        Ok(self
            .stmt(
                "SELECT t.tmdb FROM titles t LEFT JOIN ratings rt ON rt.kind = t.kind \
                 AND rt.tmdb = t.tmdb WHERE t.kind = ?1 \
                 AND (rt.fetched IS NULL OR rt.fetched < ?2) \
                 AND EXISTS (SELECT 1 FROM groups g JOIN recognised r ON r.grp = g.id \
                 JOIN files f ON f.id = r.file WHERE g.title = t.id AND g.state = 1 \
                 AND f.missing_since IS NULL) \
                 GROUP BY t.tmdb ORDER BY rt.fetched IS NOT NULL, rt.fetched, t.tmdb LIMIT ?3",
            )?
            .query(
                &[
                    Value::Int(kind.code()),
                    Value::Int(stale),
                    Value::Int(to_i64(limit as u64)),
                ],
                |r| r.int(0),
            )?)
    }

    /// How many matched titles with a file there have ratings due at `now`, of each kind
    /// (films, shows), and how many have ratings kept.
    pub fn ratings_tally(&mut self, now: i64) -> Result<(u32, u32, u32)> {
        let count = |v: Option<i64>| u32::try_from(v.unwrap_or(0).max(0)).unwrap_or(u32::MAX);
        let films = self
            .ratings_due(TitleKind::Film, now, usize::MAX >> 1)?
            .len();
        let shows = self
            .ratings_due(TitleKind::Show, now, usize::MAX >> 1)?
            .len();
        let kept = count(
            self.stmt("SELECT count(*) FROM ratings")?
                .query_one(&[], |r| r.int(0))?,
        );
        Ok((
            u32::try_from(films).unwrap_or(u32::MAX),
            u32::try_from(shows).unwrap_or(u32::MAX),
            kept,
        ))
    }

    /// Whether ratings of any library title of `kind` are kept (fetched, possibly with no
    /// score): none before MDBList was first asked (no key), or after they were all dropped.
    pub fn ratings_kept(&mut self, kind: TitleKind) -> Result<bool> {
        let any = self
            .stmt(
                "SELECT EXISTS (SELECT 1 FROM ratings rt JOIN titles t ON t.kind = rt.kind \
                 AND t.tmdb = rt.tmdb WHERE rt.kind = ?1)",
            )?
            .query_one(&[Value::Int(kind.code())], |r| r.int(0))?;
        Ok(any.unwrap_or(0) != 0)
    }

    /// "Top of the year" for films: the matched films with a file there and a score
    /// ([`audience`]) that came out within the 12 months up to `now` ([`PastYear`]), the
    /// best first (more votes first among equals, then by title), one item each (its file
    /// with no edition and its first part first), at most `limit`.
    pub fn top_films(&mut self, now: i64, limit: usize) -> Result<Vec<Item>> {
        let mut top = self.top_film_items(now)?;
        top.truncate(limit);
        self.with_credits(top)
    }

    /// [`Library::top_films`]' films, all of them, without their credits.
    pub(crate) fn top_film_items(&mut self, now: i64) -> Result<Vec<Item>> {
        let past = PastYear::at(now);
        let rated = self
            .stmt(item_query!(concat!(
                "WHERE f.missing_since IS NULL AND r.kind = 1 AND g.state = 1 AND t.kind = 1 \
                 AND rt.imdb IS NOT NULL ORDER BY ",
                by_audience!(),
                ", t.title COLLATE NOCASE, t.id, r.edition IS NOT NULL, coalesce(r.part, 0), \
                 f.id"
            )))?
            .query(&[], read_item)?;
        let mut seen = std::collections::HashSet::new();
        Ok(rated
            .into_iter()
            .filter(|i| {
                i.title
                    .as_ref()
                    .is_some_and(|t| past.holds(t) && seen.insert(t.id))
            })
            .collect())
    }

    /// "Top of the year" for shows: the matched shows with an episode there and a score
    /// ([`audience`]) first aired within the 12 months up to `now` ([`PastYear`]), in the
    /// order of [`Order::Rating`], at most `limit`.
    pub fn top_shows(&mut self, now: i64, limit: usize) -> Result<Vec<ShowEntry>> {
        let past = PastYear::at(now);
        Ok(self
            .show_list(Order::Rating, MAX_ITEMS)?
            .into_iter()
            .filter(|s| {
                s.state == MatchCode::Matched
                    && s.title
                        .as_ref()
                        .is_some_and(|t| audience(&t.ratings).is_some() && past.holds(t))
            })
            .take(limit)
            .collect())
    }

    /// "Top rated" for films (`tern_api::library::Row::TopRated`): the matched films with a
    /// file there that came out in `window` up to `now` ([`Span`]) and have `by`'s score,
    /// the best first (more votes first among equals, then by title), one item each (its
    /// file with no edition and its first part first), at most `limit`.
    pub fn top_rated_films(
        &mut self,
        now: i64,
        window: Window,
        by: RatingSource,
        limit: usize,
    ) -> Result<Vec<Item>> {
        let mut films = self.top_rated_film_items(Span::at(window, now), by)?;
        films.truncate(limit);
        self.with_credits(films)
    }

    /// [`Library::top_rated_films`]' films in `span`, all of them, without their credits.
    pub(crate) fn top_rated_film_items(
        &mut self,
        span: Span,
        by: RatingSource,
    ) -> Result<Vec<Item>> {
        let mut films = self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND r.kind = 1 AND g.state = 1 AND t.kind = 1 \
                 ORDER BY t.title COLLATE NOCASE, t.id, r.edition IS NOT NULL, \
                 coalesce(r.part, 0), f.id"
            ))?
            .query(&[], read_item)?;
        let mut seen = std::collections::HashSet::new();
        films.retain(|i| {
            i.title
                .as_ref()
                .is_some_and(|t| span.holds(t) && seen.insert(t.id))
        });
        by_score(&mut films, |i| {
            i.title.as_ref().and_then(|t| score_of(&t.ratings, by))
        });
        Ok(films)
    }

    /// "Top rated" for shows: the matched shows with an episode there first aired in
    /// `window` up to `now` with `by`'s score, ranked as the films, at most `limit`.
    pub fn top_rated_shows(
        &mut self,
        now: i64,
        window: Window,
        by: RatingSource,
        limit: usize,
    ) -> Result<Vec<ShowEntry>> {
        let span = Span::at(window, now);
        let mut shows = self.show_list(Order::Title, MAX_ITEMS)?;
        shows.retain(|s| {
            s.state == MatchCode::Matched && s.title.as_ref().is_some_and(|t| span.holds(t))
        });
        by_score(&mut shows, |s| {
            s.title.as_ref().and_then(|t| score_of(&t.ratings, by))
        });
        shows.truncate(limit);
        Ok(shows)
    }

    /// A title's ratings as fetched at `now` (all none: MDBList has none). A source the
    /// answer gave no score for (left out, or null) keeps the score had, when that last came
    /// within [`SCORE_KEPT_UNANSWERED`]; one it gave replaces it.
    pub fn put_ratings(
        &mut self,
        kind: TitleKind,
        tmdb: i64,
        r: &RatingsRecord,
        now: i64,
    ) -> Result<()> {
        let at = |s: Option<ScoreRecord>| opt(s.map(|_| now));
        self.stmt(concat!(
            "INSERT INTO ratings (kind, tmdb, imdb, imdb_votes, imdb_at, rt_critics, \
             rt_critics_votes, rt_critics_at, rt_audience, rt_audience_votes, rt_audience_at, \
             fetched) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
             ON CONFLICT (kind, tmdb) DO UPDATE SET ",
            keep_or_take!(imdb, imdb_votes, imdb_at),
            ", ",
            keep_or_take!(rt_critics, rt_critics_votes, rt_critics_at),
            ", ",
            keep_or_take!(rt_audience, rt_audience_votes, rt_audience_at),
            ", fetched = excluded.fetched"
        ))?
        .execute(&[
            Value::Int(kind.code()),
            Value::Int(tmdb),
            value(r.imdb),
            votes(r.imdb),
            at(r.imdb),
            value(r.rt_critics),
            votes(r.rt_critics),
            at(r.rt_critics),
            value(r.rt_audience),
            votes(r.rt_audience),
            at(r.rt_audience),
            Value::Int(now),
            Value::Int(now - to_i64(SCORE_KEPT_UNANSWERED.as_secs())),
        ])?;
        Ok(())
    }

    /// A title's ratings as kept, if any (fetched, possibly all none).
    pub fn ratings_of(&mut self, kind: TitleKind, tmdb: i64) -> Result<Option<RatingsRecord>> {
        Ok(self
            .stmt(concat!(
                "SELECT ",
                ratings_cols!(),
                " FROM ratings rt WHERE rt.kind = ?1 AND rt.tmdb = ?2"
            ))?
            .query_one(&[Value::Int(kind.code()), Value::Int(tmdb)], |r| {
                read_ratings(r, 0)
            })?)
    }

    /// Of `ids` of `kind`, those whose ratings were fetched within [`RATINGS_REUSED_FOR`]
    /// of `now`, with them.
    pub fn recent_ratings(
        &mut self,
        kind: TitleKind,
        ids: &[i64],
        now: i64,
    ) -> Result<std::collections::HashMap<i64, RatingsRecord>> {
        let since = now - to_i64(RATINGS_REUSED_FOR.as_secs());
        let mut out = std::collections::HashMap::new();
        for id in ids {
            let got = self
                .stmt(concat!(
                    "SELECT ",
                    ratings_cols!(),
                    " FROM ratings rt WHERE rt.kind = ?1 AND rt.tmdb = ?2 AND rt.fetched >= ?3"
                ))?
                .query_one(
                    &[Value::Int(kind.code()), Value::Int(*id), Value::Int(since)],
                    |r| read_ratings(r, 0),
                )?;
            if let Some(r) = got {
                out.insert(*id, r);
            }
        }
        Ok(out)
    }

    /// The ratings fetched before `now` less [`RATINGS_KEPT_AT_MOST`] dropped, and the Explore
    /// lists fetched before `now` less [`EXPLORE_KEPT_AT_MOST`]; how many ratings went.
    pub fn drop_old_ratings(&mut self, now: i64) -> Result<usize> {
        let oldest = now - to_i64(RATINGS_KEPT_AT_MOST.as_secs());
        let lists = now - to_i64(EXPLORE_KEPT_AT_MOST.as_secs());
        self.transaction(|lib| {
            let gone = lib
                .stmt("DELETE FROM ratings WHERE fetched < ?1")?
                .execute(&[Value::Int(oldest)])?;
            lib.stmt("DELETE FROM explore_lists WHERE fetched < ?1")?
                .execute(&[Value::Int(lists)])?;
            Ok(gone)
        })
    }

    /// MDBList requests sent on the UTC day `day` (days since the epoch), as counted on the
    /// box (`state`): a restart keeps the count.
    pub fn mdblist_used(&mut self, day: i64) -> Result<u32> {
        let kept = self
            .stmt("SELECT value FROM state WHERE key = 'mdblist_requests'")?
            .query_one(&[], |r| r.text(0))?;
        let count = kept.and_then(|v| {
            let (d, n) = v.split_once(':')?;
            (d.parse::<i64>().ok()? == day).then(|| n.parse::<u32>().ok())?
        });
        Ok(count.unwrap_or(0))
    }

    /// One more MDBList request on the UTC day `day`.
    pub fn mdblist_count(&mut self, day: i64) -> Result<()> {
        let n = self.mdblist_used(day)?.saturating_add(1);
        let v = format!("{day}:{n}");
        self.stmt(
            "INSERT INTO state (key, value) VALUES ('mdblist_requests', ?1) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        )?
        .execute(&[Value::Text(&v)])?;
        Ok(())
    }

    // ---- Explore ----

    /// The library's film with TMDB id `tmdb` matched: its first file there, if any.
    pub fn film_of_tmdb(&mut self, tmdb: i64) -> Result<Option<FileId>> {
        Ok(self
            .stmt(
                "SELECT min(f.id) FROM titles t JOIN groups g ON g.title = t.id \
                 JOIN recognised r ON r.grp = g.id JOIN files f ON f.id = r.file \
                 WHERE t.kind = 1 AND t.tmdb = ?1 AND g.state = 1 AND r.kind = 1 \
                 AND f.missing_since IS NULL",
            )?
            .query_one(&[Value::Int(tmdb)], |r| r.opt_int(0))?
            .flatten()
            .map(FileId))
    }

    /// The library's show with TMDB id `tmdb` matched with an episode there: its group (the
    /// first, if two are matched to it), if any.
    pub fn show_of_tmdb(&mut self, tmdb: i64) -> Result<Option<GroupId>> {
        Ok(self
            .stmt(
                "SELECT min(g.id) FROM titles t JOIN groups g ON g.title = t.id \
                 WHERE t.kind = 2 AND t.tmdb = ?1 AND g.kind = 2 AND g.state = 1 \
                 AND EXISTS (SELECT 1 FROM recognised r JOIN files f ON f.id = r.file \
                 WHERE r.grp = g.id AND f.missing_since IS NULL)",
            )?
            .query_one(&[Value::Int(tmdb)], |r| r.opt_int(0))?
            .flatten()
            .map(GroupId))
    }

    /// The library's title of `kind` with TMDB id `tmdb`, if any.
    pub fn in_library(&mut self, kind: TitleKind, tmdb: i64) -> Result<Option<InLibrary>> {
        Ok(match kind {
            TitleKind::Film => self.film_of_tmdb(tmdb)?.map(InLibrary::Film),
            TitleKind::Show => self.show_of_tmdb(tmdb)?.map(InLibrary::Show),
        })
    }

    /// The list kept under `key`, if any, its titles with their ratings as kept now and the
    /// library's title of each.
    pub fn explore_list(&mut self, key: &str) -> Result<Option<ExploreKept>> {
        let Some((kind, fetched, language, by)) = self
            .stmt("SELECT kind, fetched, language, by FROM explore_lists WHERE list = ?1")?
            .query_one(&[Value::Text(key)], |r| {
                Ok((
                    TitleKind::from_code(r.int(0)?),
                    r.int(1)?,
                    r.text(2)?,
                    r.opt_text(3)?,
                ))
            })?
        else {
            return Ok(None);
        };
        let rows = self
            .stmt(concat!(
                "SELECT e.rank, e.tmdb, e.title, e.year, e.overview, e.poster, e.backdrop, ",
                ratings_cols!(),
                " FROM explore_items e LEFT JOIN ratings rt ON rt.kind = ?2 \
                 AND rt.tmdb = e.tmdb WHERE e.list = ?1 ORDER BY e.rank"
            ))?
            .query(&[Value::Text(key), Value::Int(kind.code())], |r| {
                Ok(ExploreRow {
                    rank: u16::try_from(r.int(0)?).unwrap_or(u16::MAX),
                    tmdb: r.int(1)?,
                    title: r.text(2)?,
                    year: r.opt_int(3)?.and_then(|y| u16::try_from(y).ok()),
                    overview: r.opt_text(4)?,
                    poster: r.opt_int(5)?.map(PictureId),
                    backdrop: r.opt_int(6)?.map(PictureId),
                    ratings: read_ratings(r, 7)?,
                    in_library: None,
                })
            })?;
        let mut items = Vec::with_capacity(rows.len());
        for mut row in rows {
            row.in_library = self.in_library(kind, row.tmdb)?;
            items.push(row);
        }
        Ok(Some(ExploreKept {
            kind,
            fetched,
            language,
            by,
            items,
        }))
    }

    /// A title of `kind` of any list kept in `language`, as it was kept (its pictures' paths
    /// and sizes), so that another list needn't ask TMDB for it again.
    pub fn explore_known(
        &mut self,
        kind: TitleKind,
        tmdb: i64,
        language: &str,
    ) -> Result<Option<ExploreRecord>> {
        let row = self
            .stmt(
                "SELECT e.title, e.year, e.overview, pp.path, pp.size, pb.path, pb.size \
                 FROM explore_items e JOIN explore_lists l ON l.list = e.list \
                 LEFT JOIN pictures pp ON pp.id = e.poster \
                 LEFT JOIN pictures pb ON pb.id = e.backdrop \
                 WHERE e.tmdb = ?1 AND l.language = ?2 AND l.kind = ?3 \
                 ORDER BY l.fetched DESC LIMIT 1",
            )?
            .query_one(
                &[
                    Value::Int(tmdb),
                    Value::Text(language),
                    Value::Int(kind.code()),
                ],
                |r| {
                    Ok((
                        r.text(0)?,
                        r.opt_int(1)?,
                        r.opt_text(2)?,
                        r.opt_text(3)?.zip(r.opt_text(4)?),
                        r.opt_text(5)?.zip(r.opt_text(6)?),
                    ))
                },
            )?;
        Ok(
            row.map(|(title, year, overview, poster, backdrop)| ExploreRecord {
                tmdb,
                title,
                year: year.and_then(|y| u16::try_from(y).ok()),
                overview,
                poster: poster.and_then(known_size),
                backdrop: backdrop.and_then(known_size),
            }),
        )
    }

    /// A list of `kind` fetched at `now` in `language`, in the order of the score `by` (none:
    /// TMDB's), kept under `key` in the order given (what was kept under it before replaced);
    /// its pictures' rows made.
    pub fn put_explore(
        &mut self,
        kind: TitleKind,
        key: &str,
        language: &str,
        by: Option<&str>,
        now: i64,
        items: &[ExploreRecord],
    ) -> Result<()> {
        self.transaction(|lib| {
            lib.stmt("DELETE FROM explore_lists WHERE list = ?1")?
                .execute(&[Value::Text(key)])?;
            lib.stmt(
                "INSERT INTO explore_lists (list, language, by, fetched, kind) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(&[
                Value::Text(key),
                Value::Text(language),
                by.map_or(Value::Null, Value::Text),
                Value::Int(now),
                Value::Int(kind.code()),
            ])?;
            for (i, it) in items.iter().enumerate() {
                let poster = lib.picture_ref(it.poster.as_ref())?;
                let backdrop = lib.picture_ref(it.backdrop.as_ref())?;
                lib.stmt(
                    "INSERT INTO explore_items (list, rank, tmdb, title, year, overview, poster, \
                     backdrop) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?
                .execute(&[
                    Value::Text(key),
                    Value::Int(to_i64(i as u64 + 1)),
                    Value::Int(it.tmdb),
                    Value::Text(&it.title),
                    opt(it.year.map(i64::from)),
                    it.overview.as_deref().map_or(Value::Null, Value::Text),
                    opt(poster.map(|p| p.0)),
                    opt(backdrop.map(|p| p.0)),
                ])?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
