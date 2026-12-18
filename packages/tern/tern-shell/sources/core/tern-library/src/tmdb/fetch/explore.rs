// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A round's Explore part (docs/decisions/0013-the-library.md, "Explore"; what is asked:
//! [`crate::explore`]): a list, or a film's or a show's details, a UI waits for, fetched at
//! the next step's turn and answered ([`super::Control::explore_done`]) whatever happens, the
//! list kept in the store with its scope (`Context::explore_scope`). Films and shows alike:
//! each from its own TMDB and MDBList paths, its ratings kept by its kind.
//!
//! A list is TMDB's `discover` answers for each of its sources ([`crate::explore::Source`]:
//! what is available in the context's country, by TMDB's data, which TMDB has from
//! JustWatch), [`explore::PAGES`] pages each (fewer when a page isn't full), merged
//! ([`explore::merge`]); then the ratings of its titles from MDBList in one batch, a "Top
//! rated" list sorted by the score chosen. Any answer but a `200` TMDB can be read fails
//! the list (what was kept stays). A list with no title is never kept: it is the wish's
//! failure.

use std::collections::HashMap;

use tern_core::prefs::RatingSource;

use crate::explore::{self, Found, List, dates};
use crate::mdblist;
use crate::store::meta::{Credit, TitleKind, TitleMeta};
use crate::store::ratings::{ExploreRecord, RatingsRecord};

use super::super::api::{self, Context, Discover};
use super::{Control, Fetcher, Halt, Outcome, Step};

/// A full page of TMDB's `discover` (fewer: its last).
pub const PAGE_SIZE: usize = 20;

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
        let now = ctl.wall();
        let window = match list {
            List::Popular(_) => None,
            List::TopRated { window, .. } => Some((window, dates(window, now))),
        };
        let what = match &window {
            None => Discover::Popular,
            Some((w, (from, to))) => Discover::Top {
                from: from.as_deref(),
                to,
                votes: explore::vote_floor(*w),
            },
        };
        let mut sources = Vec::with_capacity(list.sources().len());
        for &source in list.sources() {
            let page = |n| ctx.discover(kind, source, what, now, n);
            match self.tmdb_pages(ctx, kind, page, ctl)? {
                Ok(found) => sources.push(found),
                Err(e) => return Ok(Err(e)),
            }
        }
        let items = explore::merge(sources, list.by_vote());
        if items.is_empty() {
            return Ok(Err(ExploreFail::Unreachable(format!(
                "nothing in the list {}",
                list.key()
            ))));
        }
        let ids: Vec<i64> = items.iter().map(|i| i.tmdb).collect();
        let ratings = self.rate_and_keep(kind, &ids, ctl)?;
        let (items, by) = match (list, ratings) {
            (List::TopRated { by, .. }, Some(got)) => {
                let mut rated: Vec<(ExploreRecord, RatingsRecord)> = items
                    .into_iter()
                    .map(|i| {
                        let r = got.get(&i.tmdb).copied().unwrap_or_default();
                        (i, r)
                    })
                    .collect();
                by_score(&mut rated, by);
                (rated.into_iter().map(|(i, _)| i).collect(), Some(by))
            }
            // Popular: TMDB's order; without MDBList: TMDB's vote's
            (List::Popular(_) | List::TopRated { .. }, _) => (items, None),
        };
        let now = ctl.wall();
        self.lib.put_explore(
            kind,
            &list.key(),
            &ctx.explore_scope(),
            by.map(RatingSource::text),
            now,
            &items,
        )?;
        Ok(Ok(()))
    }

    /// A source's titles of `kind`, its pages (`page(n)`) read in its order until one isn't
    /// full, [`explore::PAGES`] at most.
    fn tmdb_pages(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        page: impl Fn(u8) -> super::Request,
        ctl: &mut dyn Control,
    ) -> Step<Result<Vec<Found>, ExploreFail>> {
        let mut found = Vec::new();
        for n in 1..=explore::PAGES {
            if n > 1 && ctl.interrupted() {
                return Err(Halt::Outcome(Outcome::Interrupted));
            }
            let req = page(n);
            let resp = self.send(&req, ctl)?;
            if resp.status != 200 {
                return Ok(Err(ExploreFail::Unreachable(format!(
                    "TMDB answered {} to {}",
                    resp.status,
                    req.redacted()
                ))));
            }
            match api::read_discover(kind, &resp.body, ctx) {
                Ok(got) => {
                    let last = got.len() < PAGE_SIZE;
                    found.extend(got);
                    if last {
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
        Ok(Ok(found))
    }

    /// The ratings of `ids` (of `kind`): those fetched lately as kept, the rest asked of
    /// MDBList in one batch and kept. None when none is kept and MDBList can't be asked.
    fn rate_and_keep(
        &mut self,
        kind: TitleKind,
        ids: &[i64],
        ctl: &mut dyn Control,
    ) -> Step<Option<HashMap<i64, RatingsRecord>>> {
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
        let mut cast = Vec::with_capacity(rec.cast.len());
        for (_, name, character, portrait) in rec.cast {
            cast.push(Credit {
                name,
                character,
                profile: self.lib.picture_ref(portrait.as_ref())?,
            });
        }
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
            cast,
            directors: rec.directors.into_iter().map(|(_, name)| name).collect(),
            writers: rec.writers.into_iter().map(|(_, name)| name).collect(),
            ratings,
        };
        Ok(Ok(Box::new(ExploreTitle {
            meta,
            seasons,
            last_year,
        })))
    }
}
