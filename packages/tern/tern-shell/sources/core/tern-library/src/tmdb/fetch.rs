// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The matcher and fetcher's work: one round ([`Fetcher::round`]) takes, until nothing is
//! left or it must stop:
//! 1. the pictures a UI asked for and the cache hasn't;
//! 2. the groups to match (never tried, unmatched a week, matched long ago or in another
//!    language: `store::meta`): a film by the id in its name, else by its title and year
//!    ([`super::matcher::pick`]); a show by its name; then the title's details in one
//!    request, and for a show the seasons of its episodes on the box. After each title
//!    matched anew while at most [`FEW_NEW`] wait for their first match (new arrivals), its
//!    whole set at once: its poster, backdrop and logo, then its ratings (MDBList's). After
//!    any other (a first scan of a library), one matched title's poster (the shelves fill as
//!    matching goes);
//! 3. the seasons new episodes need and, daily, those still airing, then the collections shown on the box (two or more of
//!    their films there: `store::films`) whose own details aren't fetched (or are old, or
//!    in another language), each in two requests (its details, its pictures);
//! 4. the posters, backdrops, logos and episode stills of the matched titles (never
//!    fetched, or fetched 150 days ago: `store::meta::REFRESH_AFTER`), into the cache,
//!    which is then held under its size by dropping what was used longest ago, the
//!    library's own last (`Library::evict_pictures`).
//!
//! The whole library goes through in one round: nothing waits for a UI to ask.
//!
//! Before all that, with a key, the titles' backdrops are moved to the size the settings say
//! when they are at another (`Library::use_backdrop_size`: once for each new size; fetched
//! again in this round, each old file shown until its new one replaces it); then any picture
//! fetched 180 days ago is dropped (TMDB's 6 months), and the rows of the pictures nothing
//! names any more (`Library::drop_unused_pictures`; also after the cache drops files). A
//! refresh of a title answered with neither its details nor a 404 keeps the match (tried
//! again a day later).
//!
//! **A picture's own failure** (not found, not a picture, too large, an answer that isn't
//! HTTP) is that picture's: it is tried again in a later round, at most
//! `store::meta::PICTURE_TRIES` times, and the round goes on. A backdrop at a size TMDB
//! doesn't document that the image server refuses (`400`) is fetched at its original size
//! instead ([`api::may_refuse`], counted in [`Pace::fallbacks`]).
//!
//! **Pace** ([`Pace`]): a request starts at most [`MIN_GAP`] after the last one started (4
//! a second, far below TMDB's limit; a request that takes longer than that is followed at
//! once, so the time a request takes isn't added to the gap); a `429` waits its `Retry-After` (else [`BACKOFF_429`], doubling) and asks again,
//! up to [`TRIES_429`] times; a failure of the network or a server error ends the round
//! ([`Outcome::Offline`]), and the caller waits before the next. While a file plays, the
//! round waits before each request ([`Control::playing`]).
//!
//! **What leaves the box:** a request carries the title or name and year parsed from a
//! name, an id, the language and the adult switch ([`super::api`]); never a path or a file's
//! name.
//!
//! **MDBList** (step 3, [`ratings`]): after TMDB's work (or alone, without a TMDB key), the
//! ratings of the matched titles that are due, in batches; Explore's lists and an Explore
//! title's details ([`explore`]) are asked when a UI waits for them, as artwork is. Ratings
//! older than 7 days are dropped at each round's start, key or not.

use std::time::{Duration, Instant};

use crate::pictures::{self, Cache, MAX_FILE, sniff};
use crate::store::meta::{GroupId, GroupTask, Need, PictureId, PictureRow, TitleKind};
use crate::store::{self, Library};

use super::api::{self, Context, Found, ReadError};
use super::http::{NetError, Request, Response, Transport};
use super::matcher;

pub mod explore;
pub mod ratings;

pub use explore::{ExploreDone, ExploreFail, ExploreTitle, ExploreWish};
pub use ratings::{Mdb, MdbRound};

/// At most one request this often.
pub const MIN_GAP: Duration = Duration::from_millis(250);
/// A `429` without `Retry-After` waits this long first, then twice as long each time.
pub const BACKOFF_429: Duration = Duration::from_secs(10);
/// The longest a `429` makes the round wait at once.
pub const MAX_WAIT_429: Duration = Duration::from_secs(10 * 60);
/// `429`s in a row for one request before the round gives up.
pub const TRIES_429: u32 = 5;
/// A title matched anew gets its pictures and ratings right after its match, before the next
/// group, while at most this many groups wait for their first match; past it (a first scan),
/// posters come first.
pub const FEW_NEW: usize = 10;
/// How often a round looks again whether the file still plays.
pub const PLAYING_POLL: Duration = Duration::from_secs(5);

/// What a round tells as it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// A group was matched (or fetched again, or a season of it came): its items changed.
    Matched { group: GroupId, kind: TitleKind },
    /// A group was tried and has no clear answer.
    Unmatched { group: GroupId, kind: TitleKind },
    /// The files of another group of the same show are this one's now: a show fewer.
    Joined { into: GroupId },
    /// A picture is in the cache now.
    Picture(PictureId),
    /// A picture can't be had (not found, not a picture).
    PictureFailed(PictureId),
    /// A group's title points at another picture than it did (its backdrop at another
    /// size): its items changed.
    Changed { group: GroupId, kind: TitleKind },
    /// Ratings of titles of this kind were stored (a batch of them).
    Ratings { kind: TitleKind },
    /// A collection's own details came (ADR-0018): the films' rows and lists show it anew.
    Collection { tmdb: i64 },
}

/// A title's posters and its backdrops to choose from: each the picture, and its preview.
pub type Listed = (Vec<(PictureId, PictureId)>, Vec<(PictureId, PictureId)>);

/// The round's world: time, the playing file, the news, being stopped.
pub trait Control {
    /// Monotonic time, for the pace.
    fn now(&self) -> Instant;
    /// The time of day (s since the epoch), for the store.
    fn wall(&self) -> i64;
    /// Waits `d` (the pace, a `429`'s wait, a file playing); false: stop now. A picture
    /// asked meanwhile waits for it: it is taken at the next request's turn.
    fn sleep(&mut self, d: Duration) -> bool;
    /// Whether a file plays: the round waits.
    fn playing(&self) -> bool;
    /// Whether the round should end now to start again (the settings changed).
    fn interrupted(&self) -> bool;
    /// Told as it happens, with the store (to read what changed).
    fn tell(&mut self, lib: &mut Library, news: News);
    /// A title whose posters and backdrops the user asked to choose from, if any (its
    /// kind and TMDB id): listed at the next step's turn, answered by
    /// [`Control::artwork`]. None by default.
    fn artwork_wanted(&mut self) -> Option<(TitleKind, i64)> {
        None
    }
    /// The answer to the last [`Control::artwork_wanted`]: the posters and the backdrops
    /// (their rows made, not yet fetched), or none when TMDB has no answer for the title.
    /// Each is the picture and the one to show of it small (a poster: itself).
    fn artwork(&mut self, found: Option<Listed>) {
        let _ = found;
    }
    /// An Explore list or an Explore film's details a UI waits for, if any: fetched at the
    /// next step's turn, answered by [`Control::explore_done`]. None by default.
    fn explore_wanted(&mut self) -> Option<ExploreWish> {
        None
    }
    /// The answer to the last [`Control::explore_wanted`].
    fn explore_done(&mut self, done: ExploreDone) {
        let _ = done;
    }
    /// The pictures a UI may still ask for that nothing in the store names (a chooser's
    /// listing, a film's details held in memory): their rows are kept when the unused ones
    /// go. None by default.
    fn pictures_in_use(&mut self) -> Vec<PictureId> {
        Vec::new()
    }
    /// Called between two steps of a round (a group, a season, a picture), with the
    /// counts so far: for the journal's and a UI's progress. Nothing by default.
    fn progress(&mut self, lib: &mut Library, pace: &Pace) {
        let _ = (lib, pace);
    }
}

/// How a round ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing left to do.
    Done,
    /// No TMDB key: nothing is asked.
    NoKey,
    /// TMDB refused the key (401): nothing more until it changes.
    BadKey,
    /// The network or TMDB failed: try again later.
    Offline(String),
    /// Told to stop, or to start again.
    Stopped,
    Interrupted,
    /// The store failed.
    Store(String),
}

/// The pace of requests, and their counts since the thread began (for the journal).
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    /// When the last request started.
    last: Option<Instant>,
    /// Requests sent.
    pub requests: u64,
    /// Requests TMDB answered (any status).
    pub answered: u64,
    /// Requests that failed: no answer, a server error, a `429`.
    pub failures: u64,
    /// Backdrops the image server refused at an undocumented size, fetched at their
    /// original size instead.
    pub fallbacks: u64,
}

/// A round's step that stops it.
enum Halt {
    Outcome(Outcome),
}

impl From<store::Error> for Halt {
    fn from(e: store::Error) -> Halt {
        Halt::Outcome(Outcome::Store(e.to_string()))
    }
}

type Step<T> = Result<T, Halt>;

/// A title just matched, whose set is fetched at once ([`Fetcher::new_title`]).
struct NewTitle {
    /// Its id in the store.
    title: i64,
    kind: TitleKind,
    tmdb: i64,
    /// The pictures asked for, each with its size: each once (one refused at its size has
    /// another, one that failed is left to the round's end).
    asked: Vec<(PictureId, String)>,
}

/// One round's tools.
pub struct Fetcher<'a> {
    pub lib: &'a mut Library,
    pub net: &'a mut dyn Transport,
    pub cache: &'a Cache,
    /// None: no key.
    pub ctx: Option<Context>,
    /// The cache's size.
    pub cache_bytes: u64,
    pub pace: &'a mut Pace,
    /// MDBList's key and where it stands (kept across rounds).
    pub mdb: &'a mut Mdb,
}

impl Fetcher<'_> {
    /// One round (the module's comment).
    pub fn round(&mut self, ctl: &mut dyn Control) -> Outcome {
        // the backdrops at the size the settings say, with a key only (without one they
        // couldn't be fetched again)
        if let Some(ctx) = &self.ctx {
            match self.lib.use_backdrop_size(ctx.backdrop_size(), ctl.wall()) {
                Ok(changed) => {
                    for (group, kind) in changed {
                        ctl.tell(self.lib, News::Changed { group, kind });
                    }
                }
                Err(e) => return Outcome::Store(e.to_string()),
            }
        }
        // pictures kept too long go first, key or not (TMDB's 6 months)
        match self.lib.drop_old_pictures(ctl.wall()) {
            Ok(old) => {
                if let Err(e) = self.remove_files(&old) {
                    return Outcome::Store(e.to_string());
                }
            }
            Err(e) => return Outcome::Store(e.to_string()),
        }
        // ratings kept too long go too (MDBList's 7 days), and Explore's lists with them
        if let Err(e) = self.lib.drop_old_ratings(ctl.wall()) {
            return Outcome::Store(e.to_string());
        }
        // the cache under its size (another one set, or what a UI's wishes took past it)
        if let Err(e) = self.make_room(ctl) {
            return Outcome::Store(e.to_string());
        }
        // then the pictures' rows nothing uses any more (they would slow every step)
        if let Err(e) = self.lib.drop_unused_pictures(&ctl.pictures_in_use()) {
            return Outcome::Store(e.to_string());
        }
        let Some(ctx) = self.ctx.clone() else {
            // the matched titles' ratings still come (no TMDB key: nothing is newly matched)
            return match self.ratings(ctl) {
                Ok(()) => Outcome::NoKey,
                Err(Halt::Outcome(o)) => o,
            };
        };
        match self.work(&ctx, ctl) {
            Ok(()) => Outcome::Done,
            Err(Halt::Outcome(o)) => o,
        }
    }

    fn work(&mut self, ctx: &Context, ctl: &mut dyn Control) -> Step<()> {
        // after a group, a poster's turn; or, with few new ones, the title's whole set
        let mut poster = false;
        let mut new = None::<NewTitle>;
        loop {
            if ctl.interrupted() {
                return Err(Halt::Outcome(Outcome::Interrupted));
            }
            ctl.progress(self.lib, self.pace);
            // what the user waits for comes first
            if let Some((kind, tmdb)) = ctl.artwork_wanted() {
                self.artwork(ctx, kind, tmdb, ctl)?;
                continue;
            }
            if let Some(wish) = ctl.explore_wanted() {
                self.explore(ctx, wish, ctl)?;
                continue;
            }
            let pics = self.lib.pictures_to_fetch(ctl.wall(), 1)?;
            if let Some(p) = pics.first().filter(|p| p.wanted) {
                self.picture(p, ctl)?;
                continue;
            }
            if let Some(mut t) = new.take() {
                if self.new_title(&mut t, ctl)? {
                    new = Some(t);
                }
                continue;
            }
            let now = ctl.wall();
            if std::mem::take(&mut poster)
                && let Some(p) = self.lib.poster_to_fetch(now)?
            {
                self.picture(&p, ctl)?;
                continue;
            }
            if let Some(task) = self
                .lib
                .groups_to_match(now, &ctx.language, 1)?
                .into_iter()
                .next()
            {
                let few = task.need == Need::Match
                    && self.lib.groups_never_tried(FEW_NEW + 1)? <= FEW_NEW;
                let matched = self.group(ctx, &task, ctl)?;
                new = matched.filter(|_| few);
                poster = new.is_none();
                continue;
            }
            let since = now - store::meta::REFRESH_AFTER.as_secs() as i64;
            if let Some((group, tmdb)) = self
                .lib
                .shows_needing_seasons(&ctx.language, now, 1)?
                .into_iter()
                .next()
            {
                // none stored: nothing this round can do for it (no spin)
                if self.seasons(ctx, group, tmdb, ctl)? == 0 {
                    return Ok(());
                }
                continue;
            }
            if let Some(c) = self
                .lib
                .collections_to_fetch(&ctx.language, since, 1)?
                .into_iter()
                .next()
            {
                self.collection(ctx, c, ctl)?;
                continue;
            }
            if let Some(p) = pics.first() {
                self.picture(p, ctl)?;
                continue;
            }
            // MDBList's ratings once TMDB's work is done, a batch at a time (what a UI asks
            // for still comes first)
            if self.ratings_step(ctl)? {
                continue;
            }
            return Ok(());
        }
    }

    /// The next of the title just matched: its poster, its backdrop, its logo, those not in
    /// the cache, one a step (what a UI asks for still comes between), then its ratings.
    /// False: that was all.
    fn new_title(&mut self, t: &mut NewTitle, ctl: &mut dyn Control) -> Step<bool> {
        let next = self
            .lib
            .title_pictures_missing(t.title)?
            .into_iter()
            .find(|p| {
                !t.asked
                    .iter()
                    .any(|(id, size)| *id == p.id && *size == p.size)
            });
        if let Some(p) = next {
            t.asked.push((p.id, p.size.clone()));
            self.picture(&p, ctl)?;
            return Ok(true);
        }
        self.ratings_of_new(t.kind, t.tmdb, ctl)?;
        Ok(false)
    }

    /// A title's posters and backdrops listed for the user to choose from: their rows made
    /// (each fetched when a UI asks for it).
    fn artwork(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        tmdb: i64,
        ctl: &mut dyn Control,
    ) -> Step<()> {
        let resp = self.send(&ctx.images(kind, tmdb), ctl)?;
        let found = match resp.status {
            200 => api::read_images(&resp.body, ctx).ok(),
            _ => None,
        };
        let found = match found {
            Some((posters, backdrops)) => {
                let small: Vec<_> = backdrops
                    .iter()
                    .map(|b| crate::store::meta::PictureRef {
                        path: b.path.clone(),
                        size: api::BACKDROP_PREVIEW,
                    })
                    .collect();
                let posters = self.lib.picture_rows(&posters)?;
                let backdrops = self.lib.picture_rows(&backdrops)?;
                let small = self.lib.picture_rows(&small)?;
                Some((
                    posters.into_iter().map(|p| (p, p)).collect(),
                    backdrops.into_iter().zip(small).collect(),
                ))
            }
            None => None,
        };
        ctl.artwork(found);
        Ok(())
    }

    /// Waits for the request's turn: while a file plays, and [`MIN_GAP`] after the last.
    fn turn(&mut self, ctl: &mut dyn Control) -> Step<()> {
        let stop = || Halt::Outcome(Outcome::Stopped);
        while ctl.playing() {
            if !ctl.sleep(PLAYING_POLL) {
                return Err(stop());
            }
            if ctl.interrupted() {
                return Err(Halt::Outcome(Outcome::Interrupted));
            }
        }
        if let Some(last) = self.pace.last {
            let next = last + MIN_GAP;
            let now = ctl.now();
            if now < next && !ctl.sleep(next - now) {
                return Err(stop());
            }
        }
        Ok(())
    }

    /// `req` sent at its turn; a `429` waited out and asked again; the network failing is
    /// the round's end ([`Outcome::Offline`]).
    fn send(&mut self, req: &Request, ctl: &mut dyn Control) -> Step<Response> {
        match self.exchange(req, ctl)? {
            Ok(r) => Ok(r),
            Err(e) => Err(offline(&e, req)),
        }
    }

    /// [`Fetcher::send`]'s exchange, the network's failure given back as it is (for the
    /// caller to say whose it is).
    fn exchange(
        &mut self,
        req: &Request,
        ctl: &mut dyn Control,
    ) -> Step<Result<Response, NetError>> {
        let mut wait = BACKOFF_429;
        for _ in 0..TRIES_429 {
            self.turn(ctl)?;
            // the gap counts from the start: a slow answer (a new TLS connection each
            // time) isn't waited for twice
            self.pace.last = Some(ctl.now());
            self.pace.requests += 1;
            let got = self.net.get(req);
            match &got {
                Ok(r) => {
                    self.pace.answered += 1;
                    if r.status == 429 || r.status >= 500 {
                        self.pace.failures += 1;
                    }
                }
                Err(_) => self.pace.failures += 1,
            }
            match got {
                Ok(r) if r.status == 429 => {
                    let d = r.retry_after.unwrap_or(wait).min(MAX_WAIT_429);
                    wait = (wait * 2).min(MAX_WAIT_429);
                    if !ctl.sleep(d) {
                        return Err(Halt::Outcome(Outcome::Stopped));
                    }
                }
                Ok(r) if r.status == 401 => return Err(Halt::Outcome(Outcome::BadKey)),
                Ok(r) if r.status >= 500 => {
                    return Err(Halt::Outcome(Outcome::Offline(format!(
                        "TMDB answered {} to {}",
                        r.status,
                        req.redacted()
                    ))));
                }
                Ok(r) => return Ok(Ok(r)),
                Err(e) => return Ok(Err(e)),
            }
        }
        Err(Halt::Outcome(Outcome::Offline(format!(
            "TMDB kept answering 429 to {}",
            req.redacted()
        ))))
    }

    /// A group matched (or fetched again) and stored: its title, none when it has no answer.
    fn group(
        &mut self,
        ctx: &Context,
        task: &GroupTask,
        ctl: &mut dyn Control,
    ) -> Step<Option<NewTitle>> {
        let now = ctl.wall();
        let id = match task.need {
            Need::Refresh { tmdb } => Some(tmdb),
            Need::Match => self.find(ctx, task, ctl)?,
        };
        let Some(id) = id else {
            self.lib.set_unmatched(task.id, now)?;
            ctl.tell(
                self.lib,
                News::Unmatched {
                    group: task.id,
                    kind: task.kind,
                },
            );
            return Ok(None);
        };
        let details = |id| match task.kind {
            TitleKind::Film => ctx.movie(id),
            TitleKind::Show => ctx.tv(id),
        };
        let mut resp = self.send(&details(id), ctl)?;
        // the id it goes by names no title any more (taken out of TMDB, while an instance
        // still has it): by its name, as without one
        if resp.status == 404 && task.need == Need::Match && task.tmdb.is_some() {
            let unnamed = GroupTask {
                tmdb: None,
                ..task.clone()
            };
            if let Some(other) = self.find(ctx, &unnamed, ctl)? {
                resp = self.send(&details(other), ctl)?;
            }
        }
        let record = match resp.status {
            200 => match task.kind {
                TitleKind::Film => api::read_movie(&resp.body, ctx),
                TitleKind::Show => api::read_tv(&resp.body, ctx),
            },
            _ => Err(ReadError::Shape("not found")),
        };
        // a refresh keeps its match unless TMDB has no such title any more (404): another
        // answer, or one it can't read, is tried again after `RETRY_REFRESH`
        if matches!(task.need, Need::Refresh { .. }) && record.is_err() && resp.status != 404 {
            self.lib.refresh_failed(task.id, now)?;
            return Ok(None);
        }
        match record {
            Ok(t) => {
                let title = self.lib.put_title(task.kind, &t, &ctx.language, now)?;
                let joined = self.lib.set_matched(task.id, title, now)?;
                let group = joined.unwrap_or(task.id);
                if let Some(into) = joined {
                    ctl.tell(self.lib, News::Joined { into });
                }
                ctl.tell(
                    self.lib,
                    News::Matched {
                        group,
                        kind: task.kind,
                    },
                );
                if task.kind == TitleKind::Show {
                    self.seasons(ctx, group, t.tmdb, ctl)?;
                }
                Ok(Some(NewTitle {
                    title,
                    kind: task.kind,
                    tmdb: t.tmdb,
                    asked: Vec::new(),
                }))
            }
            Err(_) => {
                self.lib.set_unmatched(task.id, now)?;
                ctl.tell(
                    self.lib,
                    News::Unmatched {
                        group: task.id,
                        kind: task.kind,
                    },
                );
                Ok(None)
            }
        }
    }

    /// The TMDB id of what the group is, by its id, else by a search; none when no answer is
    /// clear.
    fn find(
        &mut self,
        ctx: &Context,
        task: &GroupTask,
        ctl: &mut dyn Control,
    ) -> Step<Option<i64>> {
        if let Some(id) = task.tmdb {
            return Ok(Some(i64::from(id)));
        }
        if let Some(imdb) = task.imdb.as_deref() {
            let resp = self.send(&ctx.find_imdb(imdb), ctl)?;
            if resp.status == 200
                && let Ok(Some(f)) = api::read_find(task.kind, &resp.body)
            {
                return Ok(Some(f.id));
            }
        }
        // its own name's spellings first, then those of its folders' that name the same work
        // (a folder's year counts when the name has none; a folder of another year, or of
        // other words, is another title's)
        let mut names: Vec<(String, Option<u16>)> = matcher::candidates(&task.name)
            .into_iter()
            .map(|n| (n, task.year))
            .collect();
        for (alt, alt_year) in &task.alts {
            if !matcher::same_work(&task.name, alt) {
                continue;
            }
            let year = match (task.year, *alt_year) {
                (Some(y), Some(a)) if y.abs_diff(a) > 1 => continue,
                (Some(y), _) => Some(y),
                (None, a) => a,
            };
            for n in matcher::candidates(alt) {
                if !names
                    .iter()
                    .any(|(m, y)| m.eq_ignore_ascii_case(&n) && *y == year)
                {
                    names.push((n, year));
                }
            }
        }
        names.truncate(matcher::MAX_CANDIDATES);
        for (name, year) in &names {
            // the year's search first (when there is a year), then the title's alone
            let tries: &[bool] = if year.is_some() {
                &[true, false]
            } else {
                &[false]
            };
            for &strict in tries {
                let mut found = self.search(ctx, task.kind, name, *year, strict, ctl)?;
                let Some(id) = matcher::pick(&found, name, *year) else {
                    continue;
                };
                // the year's search has that year's titles alone: a little known one is
                // looked at beside those the title's search finds a year off
                if strict && matcher::little_known(&found, id) {
                    for f in self.search(ctx, task.kind, name, *year, false, ctl)? {
                        if !found.iter().any(|o| o.id == f.id) {
                            found.push(f);
                        }
                    }
                    return Ok(Some(matcher::pick(&found, name, *year).unwrap_or(id)));
                }
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// What TMDB finds under `name`: of `year` alone (`strict`), or of any.
    fn search(
        &mut self,
        ctx: &Context,
        kind: TitleKind,
        name: &str,
        year: Option<u16>,
        strict: bool,
        ctl: &mut dyn Control,
    ) -> Step<Vec<Found>> {
        let req = match kind {
            TitleKind::Film => ctx.search_movie(name, year, strict),
            TitleKind::Show => ctx.search_tv(name, year, strict),
        };
        let resp = self.send(&req, ctl)?;
        Ok(if resp.status == 200 {
            api::read_search(kind, &resp.body).unwrap_or_default()
        } else {
            Vec::new()
        })
    }

    /// The seasons of a matched show's episodes that aren't fetched (in the language).
    fn seasons(
        &mut self,
        ctx: &Context,
        group: GroupId,
        tmdb: i64,
        ctl: &mut dyn Control,
    ) -> Step<usize> {
        let now = ctl.wall();
        let Some(title) = self.lib.title_of_group(group)? else {
            return Ok(0);
        };
        let mut stored = 0;
        for n in self.lib.seasons_needed(group, &ctx.language, now)? {
            let resp = self.send(&ctx.season(tmdb, n), ctl)?;
            let read = match resp.status {
                200 => api::read_season(&resp.body, ctx).ok(),
                _ => None,
            };
            // fetched before, and no answer this time: what it had stays
            if read.is_none() && self.lib.keep_season(title, n, &ctx.language, now)? {
                stored += 1;
                continue;
            }
            // a season TMDB hasn't (or can't read): kept empty, so it isn't asked again
            let season = read.unwrap_or(store::meta::SeasonRecord {
                number: n,
                ..store::meta::SeasonRecord::default()
            });
            let season = store::meta::SeasonRecord {
                number: n,
                ..season
            };
            self.lib.put_season(title, &season, &ctx.language, now)?;
            stored += 1;
            ctl.tell(
                self.lib,
                News::Matched {
                    group,
                    kind: TitleKind::Show,
                },
            );
        }
        Ok(stored)
    }

    /// A shown collection's own details and pictures fetched and kept (two requests: its
    /// details, then its images, whose failure keeps the details' own pictures). An answer
    /// that isn't its details keeps what was had, not asked again until it is due.
    fn collection(&mut self, ctx: &Context, tmdb: i64, ctl: &mut dyn Control) -> Step<()> {
        let now = ctl.wall();
        let resp = self.send(&ctx.collection(tmdb), ctl)?;
        if resp.status != 200 {
            self.lib.collection_failed(tmdb, &ctx.language, now)?;
            return Ok(());
        }
        let images = self.send(&ctx.collection_images(tmdb), ctl)?;
        let images = (images.status == 200).then_some(images.body);
        match api::read_collection(&resp.body, images.as_deref(), ctx) {
            Ok(c) if c.tmdb == tmdb => {
                self.lib.put_collection(&c, &ctx.language, now)?;
                ctl.tell(self.lib, News::Collection { tmdb });
            }
            Ok(_) | Err(_) => self.lib.collection_failed(tmdb, &ctx.language, now)?,
        }
        Ok(())
    }

    /// A picture fetched into the cache, the cache held under its size.
    fn picture(&mut self, p: &PictureRow, ctl: &mut dyn Control) -> Step<()> {
        let Some(req) = api::picture(&p.size, &p.path) else {
            self.lib.picture_failed(p.id)?;
            ctl.tell(self.lib, News::PictureFailed(p.id));
            return Ok(());
        };
        let resp = match self.exchange(&req, ctl)? {
            Ok(r) => r,
            // this picture's answer, not the network's: larger than any picture kept, or
            // not HTTP as it should be
            Err(NetError::TooLarge | NetError::BadResponse(_)) => {
                self.lib.picture_failed(p.id)?;
                ctl.tell(self.lib, News::PictureFailed(p.id));
                return Ok(());
            }
            Err(e) => return Err(offline(&e, &req)),
        };
        // a size the image server doesn't take for this picture: its original instead
        if resp.status == 400 && api::may_refuse(&p.size) {
            let (moved, old) = self.lib.resize_picture(p.id, api::ORIGINAL)?;
            if let Some(old) = old {
                let _ = self.cache.remove(&old);
            }
            self.pace.fallbacks += 1;
            if let Some(to) = moved {
                for (group, kind) in self.lib.groups_and_kinds_of_picture(to)? {
                    ctl.tell(self.lib, News::Changed { group, kind });
                }
            }
            return Ok(());
        }
        let ok = resp.status == 200 && resp.body.len() <= MAX_FILE && sniff(&resp.body).is_some();
        let name = pictures::file_name(&p.size, &p.path);
        // a file it had under another name (another size's, kept until now) goes, unless
        // another row has it
        if ok
            && let Some(old) = p.file.as_deref().filter(|f| *f != name)
            && !self.lib.file_shared(old, p.id)?
        {
            let _ = self.cache.remove(old);
        }
        if !ok || self.cache.save(&name, &resp.body).is_err() {
            self.lib.picture_failed(p.id)?;
            ctl.tell(self.lib, News::PictureFailed(p.id));
            return Ok(());
        }
        let bytes = resp.body.len() as u64;
        self.lib.picture_fetched(p.id, &name, bytes, ctl.wall())?;
        ctl.tell(self.lib, News::Picture(p.id));
        if self.make_room(ctl)? {
            // the rows of those nothing names go with their files
            self.lib.drop_unused_pictures(&ctl.pictures_in_use())?;
        }
        Ok(())
    }

    /// The cache brought under its size, if it is past it; whether files went.
    fn make_room(&mut self, ctl: &mut dyn Control) -> store::Result<bool> {
        let dropped = self.lib.evict_pictures(self.cache_bytes, ctl.wall())?;
        self.remove_files(&dropped)?;
        Ok(!dropped.is_empty())
    }

    /// The cache's files of rows that dropped them removed, each unless another row has it
    /// (a backdrop moved to another size keeps its file until the new one comes).
    fn remove_files(&mut self, dropped: &[(PictureId, String)]) -> store::Result<()> {
        for (id, file) in dropped {
            if !self.lib.file_shared(file, *id)? {
                let _ = self.cache.remove(file);
            }
        }
        Ok(())
    }
}

fn offline(e: &NetError, req: &Request) -> Halt {
    Halt::Outcome(Outcome::Offline(format!("{} ({e})", req.redacted())))
}

#[cfg(test)]
mod tests;
