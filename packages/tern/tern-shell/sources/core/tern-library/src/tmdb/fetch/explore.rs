// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A round's Explore part (docs/decisions/0013-the-library.md, "Explore"; what is asked:
//! [`crate::explore`]): a list, or a film's or a show's details, a UI waits for, fetched at
//! the next step's turn and answered ([`super::Control::explore_done`]) whatever happens, the
//! list kept in the store. Films and shows alike: each from its own TMDB and MDBList paths,
//! its ratings kept by its kind.
//!
//! "Top rated" asks MDBList's catalogue first. Answered `202` (being built), it is asked
//! again after its `Retry-After` (at most [`BUILD_WAIT`], [`BUILD_TRIES`] times); refused
//! (`403`, its query limit, or any other refusal), it isn't asked again before the next UTC
//! day; either way the list comes from TMDB's films of the window instead
//! (`crate::explore`'s comment), as it does when too few of the catalogue's titles have the
//! votes the score needs (it has no vote floor of its own: [`too_few`]). A list with no title
//! is never kept: it is the wish's failure.

use std::collections::HashSet;
use std::time::Duration;

use tern_core::prefs::RatingSource;

use crate::explore::{self, List, Window, dates};
use crate::mdblist::{self, Rated};
use crate::store::meta::{Credit, TitleKind, TitleMeta};
use crate::store::ratings::{ExploreRecord, RatingsRecord};

use super::super::api::{self, Context};
use super::ratings::next_day;
use super::{Control, Fetcher, Halt, Outcome, Step};

/// The longest a `202` from the catalogue is waited for at once.
pub const BUILD_WAIT: Duration = Duration::from_secs(30);
/// A `202` without `Retry-After` waits this long.
const BUILD_DEFAULT: Duration = Duration::from_secs(10);
/// `202`s in a row before the list comes from TMDB instead.
pub const BUILD_TRIES: u32 = 3;
/// Fewer of the catalogue's films than this over the vote floor: the list comes from TMDB's
/// films of the window instead (a quarter of a list), unless the catalogue gave few and half
/// of them or more are left (a quiet week: [`too_few`]).
pub const CATALOG_FEWEST: usize = explore::ITEMS / 4;

/// Whether `left` films of the `given` are too few to make a list of: none, or fewer than
/// [`CATALOG_FEWEST`] and fewer than half of `given` (the floor took most: the catalogue's
/// best by the score are the films few have rated).
pub(crate) fn too_few(left: usize, given: usize) -> bool {
    left == 0 || left < CATALOG_FEWEST.min(given.div_ceil(2))
}

/// What a UI waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExploreWish {
    List(List),
    /// A film's or a show's details by its kind and TMDB id.
    Details(TitleKind, i64),
}

/// Why a wish couldn't be had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExploreFail {
    /// TMDB refused its key (`401`).
    KeyRefused,
    /// No answer, or one that can't be read (its text, URLs redacted).
    Unreachable(String),
    /// The round was stopped or interrupted before it was had: asked again.
    Stopped,
}

/// The answer to a wish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExploreDone {
    /// The list was fetched and kept in the store (read it there).
    List {
        list: List,
        result: Result<(), ExploreFail>,
    },
    /// A film's or a show's details as for a library title, with its ratings as kept.
    Details {
        kind: TitleKind,
        tmdb: i64,
        result: Result<Box<ExploreTitle>, ExploreFail>,
    },
}

/// A film's or a show's details for Explore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreTitle {
    /// As for a library title (its `id` 0: no library title).
    pub meta: TitleMeta,
    /// A show's seasons as TMDB counts them.
    pub seasons: Option<u16>,
    /// A show's last year, once it has ended.
    pub last_year: Option<u16>,
}

fn fail_of(h: &Halt) -> ExploreFail {
    match h {
        Halt::Outcome(Outcome::BadKey) => ExploreFail::KeyRefused,
        Halt::Outcome(Outcome::Offline(why)) => ExploreFail::Unreachable(why.clone()),
        Halt::Outcome(Outcome::Store(why)) => ExploreFail::Unreachable(why.clone()),
        Halt::Outcome(Outcome::Stopped | Outcome::Interrupted | Outcome::Done | Outcome::NoKey) => {
            ExploreFail::Stopped
        }
    }
}

/// A list's films, and the score they are in the order of (none: TMDB's order).
type Ordered = (Vec<ExploreRecord>, Option<RatingSource>);

/// The films kept of a list: the first [`explore::ITEMS`], each once.
fn keep(items: Vec<ExploreRecord>) -> Vec<ExploreRecord> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|i| seen.insert(i.tmdb))
        .take(explore::ITEMS)
        .collect()
}

/// `items` sorted by their `by` score, best first, those without it last (each kept in the
/// order it had among its equals).
fn by_score(items: &mut [(ExploreRecord, RatingsRecord)], by: RatingSource) {
    items.sort_by_key(|(_, r)| std::cmp::Reverse(mdblist::score(r, by).map(|s| s.value)));
}

impl Fetcher<'_> {
    /// A wish fetched and answered, whatever happens; a halt goes on to end the round.
    pub(super) fn explore(
        &mut self,
        ctx: &Context,
        wish: ExploreWish,
        ctl: &mut dyn Control,
    ) -> Step<()> {
        match wish {
            ExploreWish::List(list) => {
                let got = self.explore_list(ctx, list, ctl);
                let (result, halt) = match got {
                    Ok(r) => (r, None),
                    Err(h) => (Err(fail_of(&h)), Some(h)),
                };
                ctl.explore_done(super::ExploreDone::List { list, result });
                halt.map_or(Ok(()), Err)
            }
            ExploreWish::Details(kind, tmdb) => {
                let got = self.explore_title(ctx, kind, tmdb, ctl);
                let (result, halt) = match got {
                    Ok(r) => (r, None),
                    Err(h) => (Err(fail_of(&h)), Some(h)),
                };
                ctl.explore_done(super::ExploreDone::Details { kind, tmdb, result });
                halt.map_or(Ok(()), Err)
            }
        }
    }

    /// A list fetched and kept.
    fn explore_list(
        &mut self,
        ctx: &Context,
        list: List,
        ctl: &mut dyn Control,
    ) -> Step<Result<(), ExploreFail>> {
        let kind = list.kind();
        let (items, by) = match list {
            List::Popular(_) => match self.tmdb_list(ctx, kind, |p| ctx.popular(kind, p), ctl)? {
                Ok(items) => {
                    let ids: Vec<i64> = items.iter().map(|i| i.tmdb).collect();
                    self.rate_and_keep(kind, &ids, ctl)?;
                    (items, None)
                }
                Err(e) => return Ok(Err(e)),
            },
            List::TopRated { window, by, .. } => match self.catalog(ctx, kind, window, by, ctl)? {
                Some(items) => (items, Some(by)),
                None => match self.discover(ctx, kind, window, by, ctl)? {
                    Ok(got) => got,
                    Err(e) => return Ok(Err(e)),
                },
            },
        };
        if items.is_empty() {
            return Ok(Err(ExploreFail::Unreachable(format!(
                "nothing in the list {}",
                list.key()
            ))));
        }
        let now = ctl.wall();
        self.lib.put_explore(
            kind,
            &list.key(),
            &ctx.language,
            by.map(RatingSource::text),
            now,
            &items,
        )?;
        Ok(Ok(()))
    }

    /// TMDB's list of `kind`, its pages (`page(n)`) read in its order.
    fn tmdb_list(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        page: impl Fn(u8) -> super::Request,
        ctl: &mut dyn Control,
    ) -> Step<Result<Vec<ExploreRecord>, ExploreFail>> {
        let mut items = Vec::new();
        for n in 1..=explore::PAGES {
            let req = page(n);
            let resp = self.send(&req, ctl)?;
            if resp.status != 200 {
                return Ok(Err(ExploreFail::Unreachable(format!(
                    "TMDB answered {} to {}",
                    resp.status,
                    req.redacted()
                ))));
            }
            match api::read_list(kind, &resp.body, ctx) {
                Ok(page) => {
                    let last = page.is_empty();
                    items.extend(page);
                    if last || items.len() >= explore::ITEMS {
                        break;
                    }
                }
                Err(e) => {
                    return Ok(Err(ExploreFail::Unreachable(format!(
                        "{} ({e})",
                        req.redacted()
                    ))));
                }
            }
        }
        Ok(Ok(keep(items)))
    }

    /// The ratings of `ids` (of `kind`): those fetched lately as kept, the rest asked of
    /// MDBList in one batch and kept. None when none is kept and MDBList can't be asked.
    fn rate_and_keep(
        &mut self,
        kind: TitleKind,
        ids: &[i64],
        ctl: &mut dyn Control,
    ) -> Step<Option<std::collections::HashMap<i64, RatingsRecord>>> {
        let mut kept = self.lib.recent_ratings(kind, ids, ctl.wall())?;
        let ask: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| !kept.contains_key(id))
            .collect();
        if ask.is_empty() {
            return Ok(Some(kept));
        }
        let got = self.rate(kind, &ask, false, ctl)?;
        match got {
            Some(got) => {
                let now = ctl.wall();
                self.store_ratings(kind, &got, now)?;
                kept.extend(got);
                Ok(Some(kept))
            }
            None if kept.is_empty() => Ok(None),
            None => Ok(Some(kept)),
        }
    }

    /// The catalogue's best of `kind` of the window by `by`, filled from TMDB (in the
    /// library's language); none where it can't be had (no key, refused, still being built,
    /// MDBList not asked now).
    fn catalog(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        window: Window,
        by: RatingSource,
        ctl: &mut dyn Control,
    ) -> Step<Option<Vec<ExploreRecord>>> {
        let now = ctl.wall();
        let Some(key) = self.mdb.key().cloned() else {
            return Ok(None);
        };
        if now < self.mdb.catalog_resume_at {
            return Ok(None);
        }
        let (from, to) = dates(window, now);
        let req = mdblist::catalog(&key, kind, from.as_deref(), &to, by);
        let mut tries = 0;
        let resp = loop {
            let Some(resp) = self.mdb_send(&req, ctl)? else {
                return Ok(None);
            };
            if resp.status != 202 {
                break resp;
            }
            tries += 1;
            if tries >= BUILD_TRIES {
                return Ok(None);
            }
            // the wait its answer says (in the body, or the header), else the default
            let d = mdblist::read_retry_after(&resp.body)
                .or(resp.retry_after)
                .unwrap_or(BUILD_DEFAULT)
                .min(BUILD_WAIT);
            if !ctl.sleep(d) {
                return Err(Halt::Outcome(Outcome::Stopped));
            }
        };
        let read = (resp.status == 200)
            .then(|| mdblist::read_catalog(&resp.body).ok())
            .flatten();
        let Some(read) = read else {
            // its query limit (403), or any other refusal: TMDB's titles until tomorrow
            self.mdb.catalog_resume_at = next_day(now);
            self.mdb.note_catalog(resp.status);
            return Ok(None);
        };
        self.mdb.note_sources(read.sources);
        let floor = mdblist::min_votes(by);
        let given = read.titles.len();
        let mut rated: Vec<Rated> = read
            .titles
            .into_iter()
            .filter(|t| {
                mdblist::score(&t.ratings, by).is_none_or(|s| s.votes.is_none_or(|v| v >= floor))
            })
            .collect();
        // the catalogue's order kept, then the scores' (in case it sorts otherwise)
        let mut seen = HashSet::new();
        rated.retain(|t| seen.insert(t.tmdb));
        rated.truncate(explore::ITEMS);
        // too few with the votes the score needs: TMDB's films of the window (with its floor)
        if too_few(rated.len(), given.min(explore::ITEMS)) {
            return Ok(None);
        }
        // the scores the catalogue gave kept; where it gave none, one batch for them
        let missing: Vec<i64> = rated
            .iter()
            .filter(|t| t.ratings.is_empty())
            .map(|t| t.tmdb)
            .collect();
        let given: std::collections::HashMap<i64, RatingsRecord> = rated
            .iter()
            .filter(|t| !t.ratings.is_empty())
            .map(|t| (t.tmdb, t.ratings))
            .collect();
        let now = ctl.wall();
        self.store_ratings(kind, &given, now)?;
        let mut asked = given;
        if !missing.is_empty()
            && let Some(more) = self.rate_and_keep(kind, &missing, ctl)?
        {
            asked.extend(more);
        }
        let mut items = Vec::with_capacity(rated.len());
        for t in &rated {
            if let Some(rec) = self.brief(ctx, kind, t, ctl)? {
                let r = asked.get(&t.tmdb).copied().unwrap_or_default();
                items.push((rec, r));
            }
        }
        // TMDB has too few of them: its own films of the window
        if too_few(items.len(), rated.len()) {
            return Ok(None);
        }
        by_score(&mut items, by);
        Ok(Some(items.into_iter().map(|(i, _)| i).collect()))
    }

    /// A catalogue's film (show) as TMDB has it in the library's language (as kept for
    /// another list when it is); none when TMDB has it not.
    fn brief(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        t: &Rated,
        ctl: &mut dyn Control,
    ) -> Step<Option<ExploreRecord>> {
        if let Some(known) = self.lib.explore_known(kind, t.tmdb, &ctx.language)? {
            return Ok(Some(known));
        }
        if ctl.interrupted() {
            return Err(Halt::Outcome(Outcome::Interrupted));
        }
        let req = ctx.brief(kind, t.tmdb);
        let resp = self.send(&req, ctl)?;
        if resp.status != 200 {
            return Ok(None);
        }
        Ok(api::read_brief(kind, &resp.body, ctx).ok())
    }

    /// TMDB's films (shows) of the window with its vote floor, their ratings from MDBList,
    /// sorted by `by` when MDBList answered (else TMDB's order: the score is none).
    fn discover(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        window: Window,
        by: RatingSource,
        ctl: &mut dyn Control,
    ) -> Step<Result<Ordered, ExploreFail>> {
        let (from, to) = dates(window, ctl.wall());
        let floor = explore::vote_floor(window);
        let items = match self.tmdb_list(
            ctx,
            kind,
            |p| ctx.discover_top(kind, from.as_deref(), &to, floor, p),
            ctl,
        )? {
            Ok(items) => items,
            Err(e) => return Ok(Err(e)),
        };
        let ids: Vec<i64> = items.iter().map(|i| i.tmdb).collect();
        let Some(got) = self.rate_and_keep(kind, &ids, ctl)? else {
            return Ok(Ok((items, None)));
        };
        let mut rated: Vec<(ExploreRecord, RatingsRecord)> = items
            .into_iter()
            .map(|i| {
                let r = got.get(&i.tmdb).copied().unwrap_or_default();
                (i, r)
            })
            .collect();
        by_score(&mut rated, by);
        Ok(Ok((rated.into_iter().map(|(i, _)| i).collect(), Some(by))))
    }

    /// A film's or a show's details from TMDB (one request), with its ratings as kept (or
    /// asked).
    fn explore_title(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        tmdb: i64,
        ctl: &mut dyn Control,
    ) -> Step<Result<Box<ExploreTitle>, ExploreFail>> {
        let req = match kind {
            TitleKind::Film => ctx.movie(tmdb),
            TitleKind::Show => ctx.tv(tmdb),
        };
        let resp = self.send(&req, ctl)?;
        let read = |body: &[u8]| match kind {
            TitleKind::Film => api::read_movie(body, ctx).map(|r| (r, (None, None))),
            TitleKind::Show => {
                api::read_tv(body, ctx).and_then(|r| Ok((r, api::read_tv_span(body)?)))
            }
        };
        let rec = match resp.status {
            200 => read(&resp.body).map_err(|e| format!("{} ({e})", req.redacted())),
            s => Err(format!("TMDB answered {s} to {}", req.redacted())),
        };
        let (rec, (seasons, last_year)) = match rec {
            Ok(r) => r,
            Err(why) => return Ok(Err(ExploreFail::Unreachable(why))),
        };
        let ratings = match self.lib.ratings_of(kind, tmdb)? {
            Some(r) => r,
            None => self
                .rate_and_keep(kind, &[tmdb], ctl)?
                .and_then(|got| got.get(&tmdb).copied())
                .unwrap_or_default(),
        };
        let poster = self.lib.picture_ref(rec.poster.as_ref())?;
        let backdrop = self.lib.picture_ref(rec.backdrop.as_ref())?;
        let logo = self.lib.picture_ref(rec.logo.as_ref())?;
        let meta = TitleMeta {
            id: 0,
            kind,
            tmdb: rec.tmdb,
            imdb: rec.imdb,
            title: rec.title,
            original_title: rec.original_title,
            year: rec.year,
            date: rec.date,
            overview: rec.overview,
            runtime: rec.runtime,
            genres: rec.genres,
            certification: rec.certification,
            poster,
            backdrop,
            logo,
            cast: rec
                .cast
                .into_iter()
                .map(|(_, name, character)| Credit { name, character })
                .collect(),
            directors: rec.directors.into_iter().map(|(_, name)| name).collect(),
            ratings,
        };
        Ok(Ok(Box::new(ExploreTitle {
            meta,
            seasons,
            last_year,
        })))
    }
}
