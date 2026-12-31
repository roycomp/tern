// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A round's MDBList part (docs/decisions/0013-the-library.md, step 3): the matched titles'
//! ratings, and the exchange every MDBList request goes through.
//!
//! - **Which titles:** the matched ones with a file there whose ratings were never fetched
//!   (newly matched first) or are due again (`store::ratings::RATINGS_REFRESH`), by kind, in
//!   batches of at most [`crate::mdblist::BATCH`]. A title MDBList has nothing for is kept with
//!   no score, so it isn't asked again before it is due. At the round's end, and right after
//!   a new arrival's match and pictures ([`Fetcher::ratings_of_new`]).
//! - **A batch refused** (a `4xx` other than `401` and `429`, or an answer that can't be
//!   read): the titles asked one by one instead, at most [`SINGLES`] in a step, for the rest of
//!   the thread's life (or until the key changes). Asked alone, a title is kept with no score
//!   only when MDBList says so (a `200` read without it, a `404`); a `403` is the key refused
//!   (as a `401`), another `4xx` or an answer that can't be read stops MDBList until the next
//!   UTC day: a refusal is never stored as "nothing for it".
//! - **Pace and limits:** each request at its turn as TMDB's are (while a file plays it
//!   waits; [`super::MIN_GAP`] apart). At most [`DAILY_BUDGET`] requests a UTC day, counted
//!   in the store so a restart doesn't reset it (MDBList's free tier: 1,000). A `429` waits its
//!   `Retry-After` (or until `X-RateLimit-Reset`) when that is short, else MDBList isn't
//!   asked until then; `X-RateLimit-Remaining` at [`RESERVE`] or under stops it until the
//!   reset too (a reset or a wait is never taken past the next UTC day and [`RESET_MARGIN`]:
//!   the limit is a day's). A `401` is the key refused: nothing more is asked until it
//!   changes.
//! - **MDBList failing** (no answer, a server error) ends its part of the round, never the
//!   round: TMDB's work doesn't wait on it.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::time::Duration;

use crate::explore::utc_day;
use crate::mdblist::{self, BATCH, Key, Rated};
use crate::store::meta::TitleKind;
use crate::store::ratings::RatingsRecord;

use super::super::http::{Request, Response};
use super::{BACKOFF_429, Control, Fetcher, Halt, MAX_WAIT_429, News, Outcome, Step, TRIES_429};

/// The most MDBList requests in a UTC day: a quarter of the free tier's 1,000.
pub const DAILY_BUDGET: u32 = 250;
/// `X-RateLimit-Remaining` at this or under: nothing more until the reset.
pub const RESERVE: u64 = 20;
/// Titles asked one by one in a step, where batches are refused.
pub const SINGLES: usize = 20;
/// `X-RateLimit-Reset` under this is seconds from now; at or over it, seconds since the epoch
/// (which of the two MDBList sends isn't documented).
const RESET_IS_A_TIME: i64 = 1_000_000_000;
/// A reset or a wait is taken at most this far past the next UTC midnight.
pub const RESET_MARGIN: i64 = 600;
/// The most rating sources' names kept in a round's account.
pub const SOURCES_KEPT: usize = 64;

/// What a round's MDBList part did, for the journal (once a round, never with the key).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MdbRound {
    /// Requests sent.
    pub requests: u32,
    /// Titles whose ratings were stored.
    pub stored: u32,
    /// The rating sources' names MDBList's answers carried.
    pub sources: BTreeSet<String>,
    /// Why MDBList stopped being asked, if it did (its URLs redacted).
    pub stopped: Option<String>,
}

/// MDBList's key and where it stands, kept across rounds by the fetching thread.
#[derive(Debug, Default)]
pub struct Mdb {
    key: Option<Key>,
    /// MDBList answered `401`: nothing more until the key changes.
    refused: bool,
    /// Batches refused: titles asked one by one.
    batch_refused: bool,
    /// Nothing asked before this (seconds since the epoch): a limit reached.
    resume_at: i64,
    /// Requests sent since the thread began.
    pub requests: u64,
    round: MdbRound,
}

impl Mdb {
    pub fn new(key: Option<Key>) -> Mdb {
        Mdb {
            key,
            ..Mdb::default()
        }
    }

    /// The key from the settings: another one starts afresh (refusals forgotten).
    pub fn set_key(&mut self, key: Option<Key>) {
        if key != self.key {
            let requests = self.requests;
            *self = Mdb::new(key);
            self.requests = requests;
        }
    }

    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    /// MDBList refused the key (`401`).
    pub fn refused(&self) -> bool {
        self.refused
    }

    /// The round's account, started afresh.
    pub fn take_round(&mut self) -> MdbRound {
        std::mem::take(&mut self.round)
    }

    /// MDBList may be asked at `now`.
    pub(super) fn usable(&self, now: i64) -> bool {
        self.key.is_some() && !self.refused && now >= self.resume_at
    }

    pub(super) fn key(&self) -> Option<&Key> {
        self.key.as_ref()
    }

    fn stop(&mut self, why: String, until: Option<i64>) {
        if let Some(t) = until {
            self.resume_at = self.resume_at.max(t);
        }
        self.round.stopped = Some(why);
    }

    /// The sources' names an answer carried, at most [`SOURCES_KEPT`] in the round's account.
    pub(super) fn note_sources(&mut self, sources: BTreeSet<String>) {
        for s in sources {
            if self.round.sources.len() >= SOURCES_KEPT {
                break;
            }
            self.round.sources.insert(s);
        }
    }
}

/// The next UTC midnight after `now`.
pub(super) fn next_day(now: i64) -> i64 {
    (utc_day(now) + 1) * 86_400
}

/// The latest MDBList is left unasked from `now` on: its limit is a day's, so a reset or a
/// wait past the next UTC midnight (a value in another unit, a misbehaving answer) is not
/// taken as it is.
fn latest(now: i64) -> i64 {
    next_day(now) + RESET_MARGIN
}

/// When MDBList's count starts again, from its `X-RateLimit-Reset` (else the next UTC day),
/// at the latest [`latest`].
fn reset_at(r: &Response, now: i64) -> i64 {
    let t = match r.rate.reset {
        Some(t) if t >= RESET_IS_A_TIME => t,
        Some(s) if s >= 0 => now.saturating_add(s),
        _ => next_day(now),
    };
    t.min(latest(now))
}

impl Fetcher<'_> {
    /// `req` sent to MDBList at its turn, within the day's budget; `None` when MDBList
    /// can't be asked now (the reason kept in the round's account, the state in
    /// [`Mdb`]). A `429` waited out when short. Only stopping ends the round.
    pub(super) fn mdb_send(
        &mut self,
        req: &Request,
        ctl: &mut dyn Control,
    ) -> Step<Option<Response>> {
        let mut wait = BACKOFF_429;
        for _ in 0..TRIES_429 {
            let now = ctl.wall();
            if !self.mdb.usable(now) {
                return Ok(None);
            }
            let day = utc_day(now);
            if self.lib.mdblist_used(day)? >= DAILY_BUDGET {
                self.mdb.stop(
                    "the day's budget of requests is spent".into(),
                    Some(next_day(now)),
                );
                return Ok(None);
            }
            self.turn(ctl)?;
            self.pace.last = Some(ctl.now());
            self.lib.mdblist_count(day)?;
            self.mdb.requests += 1;
            self.mdb.round.requests += 1;
            let r = match self.net.get(req) {
                Ok(r) => r,
                Err(e) => {
                    self.mdb.stop(format!("{} ({e})", req.redacted()), None);
                    return Ok(None);
                }
            };
            let now = ctl.wall();
            match r.status {
                401 => {
                    self.mdb.refused = true;
                    self.mdb.stop("the key was refused (401)".into(), None);
                    return Ok(None);
                }
                429 => {
                    let d = r
                        .retry_after
                        .or_else(|| {
                            r.rate.reset.map(|_| {
                                Duration::from_secs(
                                    u64::try_from(reset_at(&r, now) - now).unwrap_or(0),
                                )
                            })
                        })
                        .unwrap_or(wait);
                    if d > MAX_WAIT_429 {
                        let until = now
                            .saturating_add(i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
                            .min(latest(now));
                        let d = Duration::from_secs(u64::try_from(until - now).unwrap_or(0));
                        self.mdb.stop(
                            format!("429 to {}, for {}s", req.redacted(), d.as_secs()),
                            Some(until),
                        );
                        return Ok(None);
                    }
                    wait = (wait * 2).min(MAX_WAIT_429);
                    if !ctl.sleep(d) {
                        return Err(Halt::Outcome(Outcome::Stopped));
                    }
                }
                s if s >= 500 => {
                    self.mdb
                        .stop(format!("MDBList answered {s} to {}", req.redacted()), None);
                    return Ok(None);
                }
                _ => {
                    if r.rate.remaining.is_some_and(|left| left <= RESERVE) {
                        let until = reset_at(&r, now);
                        self.mdb
                            .stop("its rate limit is nearly reached".into(), Some(until));
                    }
                    return Ok(Some(r));
                }
            }
        }
        let now = ctl.wall();
        self.mdb.stop(
            format!("MDBList kept answering 429 to {}", req.redacted()),
            Some(now + MAX_WAIT_429.as_secs() as i64),
        );
        Ok(None)
    }

    /// The ratings of `ids` of `kind`: in one batch, or (where batches are refused and
    /// `singles`) one by one, at most [`SINGLES`]. Those answered (a title MDBList has
    /// nothing for with no score); `None` when MDBList couldn't be asked at all.
    pub(super) fn rate(
        &mut self,
        kind: TitleKind,
        ids: &[i64],
        singles: bool,
        ctl: &mut dyn Control,
    ) -> Step<Option<HashMap<i64, RatingsRecord>>> {
        let Some(key) = self.mdb.key().cloned() else {
            return Ok(None);
        };
        if ids.is_empty() {
            return Ok(Some(HashMap::new()));
        }
        if !self.mdb.batch_refused {
            let ids = &ids[..ids.len().min(BATCH)];
            let req = mdblist::batch(&key, kind, ids);
            let Some(resp) = self.mdb_send(&req, ctl)? else {
                return Ok(None);
            };
            let read = (resp.status == 200)
                .then(|| mdblist::read_rated(&resp.body).ok())
                .flatten();
            match read {
                Some(read) => {
                    self.mdb.note_sources(read.sources);
                    let mut got: HashMap<i64, RatingsRecord> = ids
                        .iter()
                        .map(|id| (*id, RatingsRecord::default()))
                        .collect();
                    for Rated { tmdb, ratings, .. } in read.titles {
                        if let Some(slot) = got.get_mut(&tmdb) {
                            *slot = ratings;
                        }
                    }
                    return Ok(Some(got));
                }
                None => {
                    self.mdb.batch_refused = true;
                    self.mdb.round.stopped = Some(format!(
                        "a batch was refused ({}): titles asked one by one",
                        resp.status
                    ));
                }
            }
        }
        if !singles {
            return Ok(None);
        }
        let mut got = HashMap::new();
        for id in ids.iter().take(SINGLES) {
            if ctl.interrupted() {
                return Err(Halt::Outcome(Outcome::Interrupted));
            }
            let req = mdblist::single(&key, kind, *id);
            let Some(resp) = self.mdb_send(&req, ctl)? else {
                break;
            };
            let read = (resp.status == 200)
                .then(|| mdblist::read_rated(&resp.body).ok())
                .flatten();
            let rec = match (resp.status, read) {
                (200, Some(read)) => {
                    self.mdb.note_sources(read.sources);
                    read.titles
                        .into_iter()
                        .find(|t| t.tmdb == *id)
                        .map(|t| t.ratings)
                        .unwrap_or_default()
                }
                // MDBList has nothing for it
                (404, _) => RatingsRecord::default(),
                // the key refused, as a `401` is
                (403, _) => {
                    self.mdb.refused = true;
                    self.mdb.stop(
                        format!("the key was refused (403 to {})", req.redacted()),
                        None,
                    );
                    break;
                }
                // another refusal, or an answer that can't be read: nothing stored for it,
                // and MDBList left until the next day
                (s, _) => {
                    let now = ctl.wall();
                    self.mdb.stop(
                        format!("MDBList answered {s} to {}", req.redacted()),
                        Some(next_day(now)),
                    );
                    break;
                }
            };
            got.insert(*id, rec);
        }
        Ok((!got.is_empty()).then_some(got))
    }

    /// One step of the matched titles' ratings (films first, then shows): whether one was
    /// taken (false: none due, or MDBList can't be asked now).
    pub(super) fn ratings_step(&mut self, ctl: &mut dyn Control) -> Step<bool> {
        let now = ctl.wall();
        if !self.mdb.usable(now) {
            return Ok(false);
        }
        for kind in [TitleKind::Film, TitleKind::Show] {
            let ids = self.lib.ratings_due(kind, now, BATCH)?;
            if ids.is_empty() {
                continue;
            }
            return self.rate_and_store(kind, &ids, ctl);
        }
        Ok(false)
    }

    /// The ratings of `ids` asked, stored and told; false: MDBList can't be asked now.
    fn rate_and_store(
        &mut self,
        kind: TitleKind,
        ids: &[i64],
        ctl: &mut dyn Control,
    ) -> Step<bool> {
        let Some(got) = self.rate(kind, ids, true, ctl)? else {
            return Ok(false);
        };
        let now = ctl.wall();
        self.store_ratings(kind, &got, now)?;
        ctl.tell(self.lib, News::Ratings { kind });
        Ok(true)
    }

    /// The ratings of `tmdb`, a title just matched, if they are due, not left for the
    /// round's end: with the others of its kind due, in the one request (alone where batches
    /// are refused).
    pub(super) fn ratings_of_new(
        &mut self,
        kind: TitleKind,
        tmdb: i64,
        ctl: &mut dyn Control,
    ) -> Step<()> {
        let now = ctl.wall();
        if !self.mdb.usable(now) {
            return Ok(());
        }
        let mut ids = self.lib.ratings_due(kind, now, BATCH)?;
        if !ids.contains(&tmdb) {
            return Ok(());
        }
        if self.mdb.batch_refused {
            ids = vec![tmdb];
        }
        self.rate_and_store(kind, &ids, ctl)?;
        Ok(())
    }

    pub(super) fn store_ratings(
        &mut self,
        kind: TitleKind,
        got: &HashMap<i64, RatingsRecord>,
        now: i64,
    ) -> Step<()> {
        let mut ids: Vec<_> = got.iter().collect();
        ids.sort_by_key(|(id, _)| **id);
        self.lib.transaction(|lib| {
            for (id, r) in ids {
                lib.put_ratings(kind, *id, r, now)?;
            }
            Ok(())
        })?;
        self.mdb.round.stored = self
            .mdb
            .round
            .stored
            .saturating_add(u32::try_from(got.len()).unwrap_or(u32::MAX));
        Ok(())
    }

    /// The matched titles' ratings, every step until none is due or MDBList stops (a round
    /// without a TMDB key).
    pub(super) fn ratings(&mut self, ctl: &mut dyn Control) -> Step<()> {
        loop {
            if ctl.interrupted() {
                return Err(Halt::Outcome(Outcome::Interrupted));
            }
            if !self.ratings_step(ctl)? {
                return Ok(());
            }
        }
    }
}
