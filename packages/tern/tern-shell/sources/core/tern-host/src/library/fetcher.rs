// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's TMDB thread (`library-tmdb`): rounds of matching and fetching
//! (`tern_library::tmdb::fetch`) on a connection of its own to the store, each round's news
//! told to the loop as the items they change (`ItemChanged`) and the pictures come
//! (`PictureReady`).
//!
//! A round runs once the store is open, then whenever it is woken ([`FetchShared::kick`]:
//! after a scan, a picture asked for that isn't there, the key, the language or the adult
//! switch changed) and at the latest [`super::DAILY`] after the last (the weekly retries and
//! the 150-day refresh come due without anything else happening). A round goes through the
//! whole library (`tern_library::tmdb::fetch`). A round that found TMDB unreachable (or
//! rate-limiting past its tries) is tried again after [`super::FETCH_RETRY`]'s waits, short
//! first (2, 4, 8, 15, 30 s: the network comes up after the program at boot), each longer;
//! a share mounted ([`FetchShared::network_up`]) or a change of the settings cuts the wait
//! short and starts the waits again, as does a round that had an answer before it failed; a
//! picture asked or a scan of the SD card meanwhile waits for it. A key TMDB refuses waits
//! for another. A change of the settings ends the round under way (between two requests)
//! and starts the next with them (a new backdrop size moves every title's backdrop to it,
//! fetched again in the background). While a file plays, it waits before each request. With
//! no TMDB key, or a build without FFmpeg (no transport), nothing is asked of anyone.
//!
//! **Artwork asked is always answered:** listed, or `LibraryError::Unreachable` when it
//! can't be (no HTTPS, no store, the key refused, TMDB down, the round ended on it); a wish
//! is never queued where nothing would take it (the queue is drained in the same locked step
//! that makes the thread stop taking wishes).
//!
//! **MDBList and Explore** (step 3): each round, after TMDB's work, the matched titles'
//! ratings from MDBList when its key is set (`tern_library::tmdb::fetch`'s `ratings`), told as
//! `RatingsChanged` with the kind's rows and list changed; at its end a journal line of what
//! MDBList was asked and which rating sources its answers carried (never the key). Explore's
//! lists and films a UI waits for ([`FetchShared::want_explore`]) are taken first, as artwork
//! is, and always answered: a list's end as `ExploreChanged` (with the error if it failed: a
//! list that failed isn't asked again for [`EXPLORE_RETRY`], nor one a failed round left
//! unasked), a film's or a show's details as `ExploreDetails` (kept in memory, the last
//! [`FILMS_KEPT`], for [`FILM_KEPT_FOR`]). Films' lists and shows' alike. A round that ended on an Explore wish (TMDB unreachable) doesn't
//! move the library's retry further out. The pictures of a film kept and of the last
//! artwork listed are kept in the store while nothing else names them. A change of
//! `explore.top_rated_by` is said as `ExploreChanged` and `RowChanged` (`Row::TopRated`) for
//! every window, one of Explore's
//! country or English switch as `ExploreChanged` for every list, fetched again when asked
//! (a list kept is shown only for the scope it was fetched for: the language, the country,
//! the switch) ([`FetchShared::set_prefs`]).
//!
//! **Resetting the artwork** (`LibraryRequest::ResetArtwork`, [`FetchShared::want_reset`]):
//! done on this thread, the one that writes the picture cache, between two steps (a round
//! under way ends at the next, and the next starts after): the store's part in one
//! transaction (`Library::reset_artwork`: the choices undone, the pictures' rows and
//! Explore's lists gone, every matched title due again), then every file of the cache's
//! folder nothing names removed (`Cache::sweep`); a stop in between is finished at the next
//! start. Answered `ArtworkReset`, then every row, list and Explore list said changed; the
//! titles come again at the round's pace. One at a time: another asked meanwhile is refused
//! `Busy`.
//!
//! **IntroDB's data** (docs/decisions/0022-up-next-and-skip-intro.md): last after a round, the
//! whole export fetched when it is due (`tern_library::introdb`: a week after it last was, a
//! day after a failure; both kept in the store), while `player.up_next` or
//! `player.skip_intro` is on, a show on the box has an IMDb id to look up, and the network is
//! there (TMDB answered last, or a share was mounted). Never while a file plays: it steps back
//! before each of its two requests, and is done once the file stops. A line in the journal
//! for each.
//!
//! **Progress:** counts only, never a title: a journal line at most every
//! [`super::MATCH_LOG_EVERY`] while a round runs and at the end of a round that matched or
//! failed (films and shows matched, unmatched and to do; pictures cached and to fetch;
//! requests and failures; the wait before the next round), and `LibraryEvent::Matching` for
//! a UI at most every `progress_every` while a round runs and at each round's end.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use std::collections::VecDeque;

use tern_api::library::{
    ArtworkChoices, Details, ExploreError, ExploreList, ItemId, Kind, LibraryError, LibraryEvent,
    MatchActivity, QueryId, Row, Window,
};
use tern_core::prefs::{BackdropSize, LibraryPrefs};
use tern_library::introdb::{self, Kept, Standing};
use tern_library::mdblist;
use tern_library::pictures::Cache;
use tern_library::store::Library;
use tern_library::store::meta::{GroupId, MatchTally, PictureId, TitleKind};
use tern_library::tmdb::api::{Context, Key};
use tern_library::tmdb::fetch::{
    Control, ExploreDone, ExploreFail, ExploreWish, Fetcher, Mdb, MdbRound, News, Outcome, Pace,
};
use tern_library::tmdb::http::Transport;

use super::{LibraryNote, Notify, WallClock};
use crate::api::library as conv;

/// What the loop (and the scanner, and the pictures' thread) and the TMDB thread share.
#[derive(Default)]
pub(super) struct FetchShared {
    wish: Mutex<FetchWish>,
    changed: Condvar,
}

/// Where a reset of the artwork stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Reset {
    #[default]
    None,
    /// Asked: done before the next step.
    Asked,
    /// Under way.
    Running,
}

#[derive(Default)]
struct FetchWish {
    /// A reset of the artwork asked or under way.
    reset: Reset,
    prefs: Option<LibraryPrefs>,
    /// Explore's country, as the settings say or worked out (`super::region`).
    region: String,
    /// Counts the settings' changes: a round under older ones ends.
    generation: u64,
    kick: bool,
    /// A share mounted: the network is up, the waits after failures start again.
    network_up: bool,
    playing: bool,
    stop: bool,
    /// Titles whose posters and backdrops the user asked to choose from: the item asked
    /// with, the title's kind and TMDB id.
    artwork: std::collections::VecDeque<(ItemId, TitleKind, i64)>,
    /// The thread asks nothing of TMDB (no HTTPS in this build, no store): nothing is
    /// queued for it.
    idle: bool,
    /// TMDB refused the key: nothing is queued for the thread until the settings change.
    refused: bool,
    /// Explore's lists and films a UI waits for, each with the queries that asked (a
    /// film's; a list's answer is `ExploreChanged`).
    explore: VecDeque<(ExploreWish, Vec<QueryId>)>,
    /// The list being fetched (asked again meanwhile: not queued twice).
    exploring: Option<ExploreWish>,
    /// Lists that failed lately, with when and why: not asked again before
    /// [`EXPLORE_RETRY`].
    explore_failed: Vec<(ExploreWish, Instant, ExploreError)>,
    /// Films' and shows' details fetched lately, the last [`FILMS_KEPT`].
    films: VecDeque<KeptTitle>,
    /// The pictures of the last artwork listed (a UI may still ask for them).
    listed: Vec<PictureId>,
    /// The pictures of TMDB's titles in the last search answered (`super::search`).
    searched: Vec<PictureId>,
}

/// A film's or a show's details fetched lately.
struct KeptTitle {
    /// Its kind and TMDB id (a film's and a show's may be the same number).
    kind: TitleKind,
    tmdb: u64,
    /// When they came.
    at: Instant,
    details: Box<Details>,
    /// Its pictures in the store.
    pictures: Vec<PictureId>,
}

impl FetchWish {
    /// Explore's lists left unasked by a round that failed, recorded as failed with it
    /// (`why`, at `at`): asked again at once, each would start another round whatever the
    /// waits after failures; now each gets the failure for [`EXPLORE_RETRY`].
    fn lists_failed(
        &mut self,
        drained: &[(ExploreWish, Vec<QueryId>)],
        why: ExploreError,
        at: Instant,
    ) {
        for (wish, _) in drained {
            if matches!(wish, ExploreWish::List(_))
                && !self.explore_failed.iter().any(|(f, ..)| f == wish)
            {
                self.explore_failed.push((*wish, at, why));
            }
        }
    }
}

impl KeptTitle {
    fn fresh(&self) -> bool {
        self.at.elapsed() < FILM_KEPT_FOR
    }
}

/// The most artwork lists asked and waiting (a UI asks one at a time).
const ARTWORK_WAITING: usize = 8;
/// The most Explore lists and films asked and waiting.
const EXPLORE_WAITING: usize = 8;
/// A list that failed isn't asked again before this (a UI asking again at once gets the
/// failure, or what was kept).
pub(super) const EXPLORE_RETRY: Duration = Duration::from_secs(120);
/// Films' and shows' details kept in memory.
pub(super) const FILMS_KEPT: usize = 32;
/// A title's details kept in memory this long at most (its ratings and pictures change).
pub(super) const FILM_KEPT_FOR: Duration = Duration::from_secs(24 * 3600);
/// The most pictures of an artwork listing kept in the store for a UI.
const LISTED_KEPT: usize = 512;

/// What the worker needs to answer an Explore request.
pub(super) struct ExploreState {
    /// Why nothing can be asked now (no key, the key refused, no HTTPS or no store).
    pub(super) refusal: Option<ExploreError>,
    pub(super) by: tern_core::prefs::RatingSource,
    /// What a list kept must have been fetched for to be shown
    /// (`tern_library::explore::scope`).
    pub(super) scope: String,
}

impl FetchShared {
    fn lock(&self) -> std::sync::MutexGuard<'_, FetchWish> {
        self.wish.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set(&self, f: impl FnOnce(&mut FetchWish)) {
        f(&mut self.lock());
        self.changed.notify_all();
    }

    /// A round now (or after the one under way).
    pub(super) fn kick(&self) {
        self.set(|w| w.kick = true);
    }

    /// A share was listed (its mount worked): the network is up. A round now, even while
    /// waiting after TMDB was unreachable, and the waits start again from the first.
    pub(super) fn network_up(&self) {
        self.set(|w| {
            w.kick = true;
            w.network_up = true;
        });
    }

    /// The posters and backdrops of a title, for the user to choose from: asked now, even
    /// while waiting after a failure (the user waits for the answer).
    /// False: it can't be asked (the thread asks nothing, or too many wait).
    pub(super) fn want_artwork(&self, item: ItemId, kind: TitleKind, tmdb: i64) -> bool {
        let mut w = self.lock();
        if w.idle || w.refused || w.prefs.is_none() || w.artwork.len() >= ARTWORK_WAITING {
            return false;
        }
        w.artwork.push_back((item, kind, tmdb));
        w.kick = true;
        drop(w);
        self.changed.notify_all();
        true
    }

    /// The artwork waiting, taken off the queue (to answer it can't be had), and Explore's
    /// wishes.
    fn drain(w: &mut FetchWish) -> Waiting {
        Waiting {
            artwork: w.artwork.drain(..).map(|(item, ..)| item).collect(),
            explore: w.explore.drain(..).collect(),
            reset: false,
        }
    }

    /// The thread asks nothing of TMDB from now on: no wish is taken, and those queued are
    /// given back in the same step (none is left unanswered).
    fn go_idle(&self) -> Waiting {
        let mut w = self.lock();
        w.idle = true;
        let reset = std::mem::take(&mut w.reset) == Reset::Asked;
        Waiting {
            reset,
            ..Self::drain(&mut w)
        }
    }

    /// A reset of the artwork (`LibraryRequest::ResetArtwork`), done by the thread between
    /// two steps. Err: `Busy` while one is asked or under way; `Unreachable` when the thread
    /// asks nothing (no HTTPS, no store: nothing could be fetched again).
    pub(super) fn want_reset(&self) -> Result<(), LibraryError> {
        let mut w = self.lock();
        if w.idle {
            return Err(LibraryError::Unreachable);
        }
        if w.reset != Reset::None {
            return Err(LibraryError::Busy);
        }
        w.reset = Reset::Asked;
        w.kick = true;
        drop(w);
        self.changed.notify_all();
        Ok(())
    }

    /// Where Explore stands, for the worker.
    pub(super) fn explore_state(&self) -> ExploreState {
        let w = self.lock();
        let prefs = w.prefs.clone().unwrap_or_default();
        let refusal = if w.idle {
            Some(ExploreError::Unreachable)
        } else if w.refused {
            Some(ExploreError::KeyRefused)
        } else if prefs.tmdb_key.as_deref().and_then(Key::parse).is_none() {
            Some(ExploreError::NoKey)
        } else {
            None
        };
        let scope = tern_library::explore::scope(&prefs.language, &w.region, prefs.english_only);
        ExploreState {
            refusal,
            by: prefs.top_rated_by,
            scope,
        }
    }

    /// An Explore list or film for the thread to fetch, `query` the request a film's answer
    /// goes to. A list already waiting or being fetched isn't queued twice; one that failed
    /// lately gives its failure. Err: it can't be asked (nothing would take it, the queue is
    /// full).
    pub(super) fn want_explore(
        &self,
        wish: ExploreWish,
        query: Option<QueryId>,
    ) -> Result<(), ExploreError> {
        let mut w = self.lock();
        if w.idle {
            return Err(ExploreError::Unreachable);
        }
        if w.refused {
            return Err(ExploreError::KeyRefused);
        }
        if w.prefs
            .as_ref()
            .and_then(|p| p.tmdb_key.as_deref())
            .and_then(Key::parse)
            .is_none()
        {
            return Err(ExploreError::NoKey);
        }
        w.explore_failed
            .retain(|(_, at, _)| at.elapsed() < EXPLORE_RETRY);
        if let Some((_, _, e)) = w.explore_failed.iter().find(|(f, ..)| *f == wish) {
            return Err(*e);
        }
        if let Some((_, queries)) = w.explore.iter_mut().find(|(q, _)| *q == wish) {
            queries.extend(query);
            return Ok(());
        }
        if query.is_none() && w.exploring == Some(wish) {
            return Ok(());
        }
        if w.explore.len() >= EXPLORE_WAITING {
            return Err(ExploreError::Library(LibraryError::Busy));
        }
        w.explore.push_back((wish, query.into_iter().collect()));
        w.kick = true;
        drop(w);
        self.changed.notify_all();
        Ok(())
    }

    /// A film's or a show's details fetched lately, by its kind and TMDB id (none once
    /// [`FILM_KEPT_FOR`] old).
    pub(super) fn kept_title(&self, kind: TitleKind, tmdb: u64) -> Option<Box<Details>> {
        let mut w = self.lock();
        w.films.retain(KeptTitle::fresh);
        w.films
            .iter()
            .find(|f| f.kind == kind && f.tmdb == tmdb)
            .map(|f| f.details.clone())
    }

    /// The pictures of TMDB's titles a search answered last: kept in the store while a UI
    /// may ask for them (until the next search's).
    pub(super) fn searched(&self, pictures: Vec<PictureId>) {
        self.lock().searched = pictures;
    }

    /// What TMDB is searched with (the settings' key, language and adult switch) and the
    /// settings' generation (a change: what was kept of earlier searches goes), or why it
    /// can't be: no HTTPS or no store (the thread is idle), the key refused, no key.
    pub(super) fn search_context(
        &self,
    ) -> Result<(Context, u64), tern_api::library::TmdbUnavailable> {
        use tern_api::library::TmdbUnavailable;
        let w = self.lock();
        if w.idle {
            return Err(TmdbUnavailable::Unreachable);
        }
        if w.refused {
            return Err(TmdbUnavailable::KeyRefused);
        }
        let ctx = w.prefs.as_ref().and_then(|p| context(p, &w.region));
        ctx.map(|c| (c, w.generation)).ok_or(TmdbUnavailable::NoKey)
    }

    /// The pictures a UI may still ask for that the store may name nowhere else: the last
    /// artwork listed, the last search's, the films' kept.
    fn pictures_in_use(&self) -> Vec<PictureId> {
        let mut w = self.lock();
        w.films.retain(KeptTitle::fresh);
        let mut out = w.listed.clone();
        out.extend_from_slice(&w.searched);
        for f in &w.films {
            out.extend_from_slice(&f.pictures);
        }
        out
    }

    /// The size backdrops are at (the settings', 1080p before any): a chosen backdrop must
    /// be of it.
    pub(super) fn backdrop_size(&self) -> &'static str {
        let size = self
            .lock()
            .prefs
            .as_ref()
            .map_or(BackdropSize::default(), |p| p.backdrop);
        tern_library::tmdb::api::backdrop(size)
    }

    pub(super) fn stop(&self) {
        self.set(|w| w.stop = true);
    }

    pub(super) fn playing(&self, playing: bool) {
        if self.lock().playing != playing {
            self.set(|w| w.playing = playing);
        }
    }

    /// The library's settings, with Explore's country (`region`, worked out by the caller
    /// when automatic): a change of what TMDB or MDBList is asked with ends the round under
    /// way and starts another. A change of the score "Top rated" is ordered by alone is no new
    /// round: its lists are said changed; a change of Explore's country or English switch
    /// says every list changed (the events returned, for the UI).
    pub(super) fn set_prefs(&self, prefs: LibraryPrefs, region: String) -> Vec<LibraryEvent> {
        let mut w = self.lock();
        let by_changed = w
            .prefs
            .as_ref()
            .is_some_and(|p| p.top_rated_by != prefs.top_rated_by);
        let scope_changed = w
            .prefs
            .as_ref()
            .is_some_and(|p| p.english_only != prefs.english_only || w.region != region);
        let same = !scope_changed
            && w.prefs.as_ref().is_some_and(|p| {
                p.tmdb_key == prefs.tmdb_key
                    && p.mdblist_key == prefs.mdblist_key
                    && p.language == prefs.language
                    && p.adult == prefs.adult
                    && p.backdrop == prefs.backdrop
                    && p.picture_cache_bytes == prefs.picture_cache_bytes
            });
        let changed: Vec<LibraryEvent> = if scope_changed {
            ExploreList::ALL
                .into_iter()
                .map(|list| LibraryEvent::ExploreChanged { list, error: None })
                .collect()
        } else if by_changed {
            // Explore's "Top rated" lists, and the library's rows by window
            let rows = [Kind::Films, Kind::Shows].into_iter().flat_map(|kind| {
                Window::ALL.map(|w| LibraryEvent::RowChanged {
                    row: Row::TopRated(w),
                    kind,
                })
            });
            [Kind::Films, Kind::Shows]
                .into_iter()
                .flat_map(|k| Window::ALL.map(|w| ExploreList::top_rated(k, w)))
                .map(|list| LibraryEvent::ExploreChanged { list, error: None })
                .chain(rows)
                .collect()
        } else {
            Vec::new()
        };
        w.region = region;
        // Up next or Skip intro switched on: what they take is fetched if it is due
        let marks = |p: &LibraryPrefs| p.up_next || p.skip_intro;
        let marks_on = marks(&prefs) && w.prefs.as_ref().is_some_and(|p| !marks(p));
        if same {
            w.prefs = Some(prefs);
            if marks_on {
                w.kick = true;
                drop(w);
                self.changed.notify_all();
            }
            return changed;
        }
        w.prefs = Some(prefs);
        w.generation += 1;
        w.refused = false;
        w.explore_failed.clear();
        w.films.clear();
        w.kick = true;
        drop(w);
        self.changed.notify_all();
        changed
    }
}

pub(super) struct FetchThread {
    pub(super) path: PathBuf,
    pub(super) transport: Option<Box<dyn Transport>>,
    pub(super) cache: Cache,
    pub(super) wall: WallClock,
    pub(super) notify: Notify,
    pub(super) shared: Arc<FetchShared>,
    pub(super) recheck: Duration,
    pub(super) retry: Vec<Duration>,
    /// A UI's `Matching` at most this often while a round runs.
    pub(super) progress_every: Duration,
    /// The journal's line at most this often while a round runs.
    pub(super) log_every: Duration,
    /// The rows imports added: looked at after each match (`super::arrivals`).
    pub(super) arrivals: super::arrivals::SharedArrivals,
    /// The versions' lengths, read after each round (`super::runtimes`).
    pub(super) runtimes: super::runtimes::Runtimes,
    /// IntroDB's data, fetched after them.
    pub(super) introdb: Kept,
    /// When it was fetched can't be kept: not fetched again in this run.
    pub(super) introdb_off: bool,
}

/// The round's world, on the thread.
struct Ctl<'a> {
    shared: &'a FetchShared,
    arrivals: &'a super::arrivals::Arrivals,
    generation: u64,
    wall: &'a WallClock,
    notify: &'a Notify,
    language: &'a str,
    report: &'a mut Report,
    /// The item whose artwork is being listed, until answered.
    asked: Option<ItemId>,
    /// The Explore wish being fetched, with its queries, until answered.
    exploring: Option<(ExploreWish, Vec<QueryId>)>,
    /// The last step was an Explore wish that failed with TMDB unreachable: a round that
    /// ends now ended on it.
    explore_failed: bool,
}

/// What the progress has said, across rounds.
struct Report {
    progress_every: Duration,
    log_every: Duration,
    /// The last `Matching` told, and the last journal line.
    told: Option<Instant>,
    logged: Option<Instant>,
    /// This round's: when it began, groups tried (matched or not), and the counts when it
    /// began.
    began: Instant,
    tried: u64,
    start: Pace,
}

impl Report {
    /// The counts now, for a UI and the journal; none if the store fails.
    fn tally(lib: &mut Library, wall: i64, language: &str) -> Option<MatchTally> {
        lib.match_tally(wall, language).ok()
    }

    /// Told while the round runs: `Matching` (and a journal line) when due.
    fn running(
        &mut self,
        lib: &mut Library,
        pace: &Pace,
        wall: i64,
        language: &str,
        notify: &Notify,
    ) {
        let now = Instant::now();
        let tell = self
            .told
            .is_none_or(|t| now.saturating_duration_since(t) >= self.progress_every);
        // a line a while into the round, and each while after
        let since = self.logged.map_or(self.began, |l| l.max(self.began));
        let log = now.saturating_duration_since(since) >= self.log_every;
        if !tell && !log {
            return;
        }
        let Some(t) = Self::tally(lib, wall, language) else {
            return;
        };
        if tell {
            self.told = Some(now);
            notify(LibraryNote::Event(
                LibraryEvent::Matching {
                    progress: conv::match_progress(&t, MatchActivity::Running),
                },
                Vec::new(),
            ));
        }
        if log {
            self.logged = Some(now);
            log!(
                "library: TMDB: {}; next round: this one runs",
                line(&t, pace, &self.start)
            );
        }
    }
}

/// The journal's counts: never a title.
fn line(t: &MatchTally, pace: &Pace, start: &Pace) -> String {
    format!(
        "films {} matched, {} unmatched, {} to do of {}; shows {} matched, {} unmatched, {} to do \
         of {}; pictures {} cached, {} to fetch; {} requests, {} failed this round",
        t.films.matched,
        t.films.unmatched,
        t.films.to_do,
        t.films.total,
        t.shows.matched,
        t.shows.unmatched,
        t.shows.to_do,
        t.shows.total,
        t.pictures,
        t.pictures_to_fetch,
        pace.requests - start.requests,
        pace.failures - start.failures,
    )
}

impl Control for Ctl<'_> {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> i64 {
        (self.wall)()
    }

    fn sleep(&mut self, d: Duration) -> bool {
        let end = Instant::now() + d;
        let mut w = self.shared.lock();
        while !w.stop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            w = self
                .shared
                .changed
                .wait_timeout(w, left)
                .map(|(g, _)| g)
                .unwrap_or_else(|p| p.into_inner().0);
        }
        !w.stop
    }

    /// A file plays and no import waits for its title: an arrival's match goes on while
    /// one plays (said over the video), the rest of the round with it until it is said.
    fn playing(&self) -> bool {
        self.shared.lock().playing && !self.arrivals.waiting()
    }

    fn interrupted(&self) -> bool {
        let w = self.shared.lock();
        w.stop || w.generation != self.generation || w.reset == Reset::Asked
    }

    fn tell(&mut self, lib: &mut Library, news: News) {
        if matches!(news, News::Matched { .. } | News::Unmatched { .. }) {
            self.report.tried += 1;
        }
        let matched = matches!(news, News::Matched { .. });
        tell(self.notify, lib, news);
        // an import's row of the group may be said now
        if matched {
            self.arrivals.check(lib, Instant::now());
        }
    }

    fn artwork_wanted(&mut self) -> Option<(TitleKind, i64)> {
        let (item, kind, tmdb) = self.shared.lock().artwork.pop_front()?;
        self.asked = Some(item);
        Some((kind, tmdb))
    }

    fn artwork(&mut self, found: Option<tern_library::tmdb::fetch::Listed>) {
        let Some(item) = self.asked.take() else {
            return;
        };
        if let Some((posters, backdrops)) = &found {
            let mut listed: Vec<PictureId> = posters
                .iter()
                .chain(backdrops)
                .flat_map(|(p, small)| [*p, *small])
                .collect();
            listed.dedup();
            listed.truncate(LISTED_KEPT);
            self.shared.lock().listed = listed;
        }
        let choices = match found {
            Some((posters, backdrops)) => {
                let choice = |(p, small)| tern_api::library::ArtworkChoice {
                    picture: conv::picture_id(p),
                    preview: conv::picture_id(small),
                };
                Ok(ArtworkChoices {
                    posters: posters.into_iter().map(choice).collect(),
                    backdrops: backdrops.into_iter().map(choice).collect(),
                })
            }
            // TMDB answered, and not with pictures (the title gone there)
            None => Err(LibraryError::NoPicture),
        };
        (self.notify)(LibraryNote::Event(
            LibraryEvent::Artwork { item, choices },
            Vec::new(),
        ));
    }

    fn explore_wanted(&mut self) -> Option<ExploreWish> {
        let mut w = self.shared.lock();
        // the settings changed since the round began (its context is of the old ones: an
        // Explore list fetched with it would be of the old country): left for the next round
        if w.generation != self.generation {
            return None;
        }
        let (wish, queries) = w.explore.pop_front()?;
        w.exploring = Some(wish);
        self.exploring = Some((wish, queries));
        Some(wish)
    }

    fn explore_done(&mut self, done: ExploreDone) {
        self.explore_failed = matches!(
            &done,
            ExploreDone::List {
                result: Err(ExploreFail::Unreachable(_)),
                ..
            } | ExploreDone::Details {
                result: Err(ExploreFail::Unreachable(_)),
                ..
            }
        );
        let queries = self.exploring.take().map(|(_, q)| q).unwrap_or_default();
        let mut w = self.shared.lock();
        w.exploring = None;
        match done {
            ExploreDone::List { list, result } => {
                let wish = ExploreWish::List(list);
                let error = match result {
                    Ok(()) => None,
                    // asked again in the next round (the settings changed, or the end)
                    Err(ExploreFail::Stopped) => {
                        if !w.idle {
                            w.explore.push_front((wish, queries));
                        }
                        return;
                    }
                    Err(f) => {
                        let e = explore_error(&f);
                        w.explore_failed.push((wish, Instant::now(), e));
                        Some(e)
                    }
                };
                drop(w);
                (self.notify)(LibraryNote::Event(
                    LibraryEvent::ExploreChanged {
                        list: conv::api_explore_list(list),
                        error,
                    },
                    Vec::new(),
                ));
            }
            ExploreDone::Details { kind, tmdb, result } => {
                let tmdb_id = u64::try_from(tmdb).unwrap_or(0);
                let details = match result {
                    Ok(got) => {
                        let meta = &got.meta;
                        let d = Box::new(Details {
                            seasons: got.seasons,
                            last_year: got.last_year,
                            logo: meta.logo.map(conv::picture_id),
                            ..conv::details(meta)
                        });
                        w.films
                            .retain(|f| !(f.kind == kind && f.tmdb == tmdb_id) && f.fresh());
                        if w.films.len() >= FILMS_KEPT {
                            w.films.pop_front();
                        }
                        w.films.push_back(KeptTitle {
                            kind,
                            tmdb: tmdb_id,
                            at: Instant::now(),
                            details: d.clone(),
                            pictures: [meta.poster, meta.backdrop, meta.logo]
                                .into_iter()
                                .chain(meta.cast.iter().map(|c| c.profile))
                                .flatten()
                                .collect(),
                        });
                        Ok(d)
                    }
                    Err(ExploreFail::Stopped) if !w.idle => {
                        w.explore
                            .push_front((ExploreWish::Details(kind, tmdb), queries));
                        return;
                    }
                    Err(f) => Err(explore_error(&f)),
                };
                drop(w);
                for id in queries {
                    (self.notify)(LibraryNote::Event(
                        LibraryEvent::ExploreDetails {
                            id,
                            kind: conv::api_title_kind(kind),
                            tmdb_id,
                            details: details.clone(),
                        },
                        Vec::new(),
                    ));
                }
            }
        }
    }

    fn pictures_in_use(&mut self) -> Vec<PictureId> {
        self.shared.pictures_in_use()
    }

    fn progress(&mut self, lib: &mut Library, pace: &Pace) {
        // a step after the Explore wish: the round went on past it
        self.explore_failed = false;
        let wall = (self.wall)();
        self.report
            .running(lib, pace, wall, self.language, self.notify);
    }
}

/// The context TMDB is asked in, Explore's lists of `region`; none without a key.
fn context(p: &LibraryPrefs, region: &str) -> Option<Context> {
    Some(Context {
        key: Key::parse(p.tmdb_key.as_deref()?)?,
        language: p.language.clone(),
        adult: p.adult,
        backdrop: p.backdrop,
        region: region.to_string(),
        english_only: p.english_only,
    })
}

/// What waited for the thread, taken off its queues to be answered.
#[derive(Default)]
struct Waiting {
    artwork: Vec<ItemId>,
    explore: Vec<(ExploreWish, Vec<QueryId>)>,
    /// A reset of the artwork asked (only as the thread goes idle: without a key, it is
    /// done all the same).
    reset: bool,
}

/// An Explore wish's failure as a UI's.
fn explore_error(f: &ExploreFail) -> ExploreError {
    match f {
        ExploreFail::KeyRefused => ExploreError::KeyRefused,
        ExploreFail::Unreachable(why) => {
            log!("library: Explore: {why}");
            ExploreError::Unreachable
        }
        ExploreFail::Stopped => ExploreError::Unreachable,
    }
}

/// What waited and can't be had now: answered so (artwork `Unreachable`, Explore's wishes
/// `explore`).
fn unreachable(notify: &Notify, waiting: Waiting, explore: ExploreError) {
    if waiting.reset {
        notify(LibraryNote::Event(
            LibraryEvent::Refused {
                request: tern_api::library::LibraryRequest::ResetArtwork,
                refusal: LibraryError::Unreachable,
            },
            Vec::new(),
        ));
    }
    for item in waiting.artwork {
        notify(LibraryNote::Event(
            LibraryEvent::Artwork {
                item,
                choices: Err(LibraryError::Unreachable),
            },
            Vec::new(),
        ));
    }
    for (wish, queries) in waiting.explore {
        match wish {
            ExploreWish::List(list) => notify(LibraryNote::Event(
                LibraryEvent::ExploreChanged {
                    list: conv::api_explore_list(list),
                    error: Some(explore),
                },
                Vec::new(),
            )),
            ExploreWish::Details(kind, tmdb) => {
                for id in queries {
                    notify(LibraryNote::Event(
                        LibraryEvent::ExploreDetails {
                            id,
                            kind: conv::api_title_kind(kind),
                            tmdb_id: u64::try_from(tmdb).unwrap_or(0),
                            details: Err(explore),
                        },
                        Vec::new(),
                    ));
                }
            }
        }
    }
}

/// MDBList's part of a round, in the journal: what was asked and stored, the rating sources'
/// names its answers carried (to settle the names not documented), why it stopped. Never the
/// key, nor a title.
fn mdb_line(r: &MdbRound) -> Option<String> {
    if r.requests == 0 && r.stopped.is_none() {
        return None;
    }
    let sources: Vec<&str> = r.sources.iter().map(String::as_str).collect();
    let mut line = format!(
        "library: MDBList: {} requests, ratings of {} titles stored; sources answered: {}",
        r.requests,
        r.stored,
        if sources.is_empty() {
            "none".to_string()
        } else {
            sources.join(", ")
        }
    );
    if let Some(why) = &r.stopped {
        line.push_str(&format!("; stopped: {why}"));
    }
    Some(line)
}

impl FetchThread {
    pub(super) fn run(mut self, ready: std::sync::mpsc::Receiver<bool>) {
        let idle = ExploreError::Unreachable;
        if !ready.recv().unwrap_or(false) {
            return unreachable(&self.notify, self.shared.go_idle(), idle);
        }
        let Some(mut net) = self.transport.take() else {
            log!("library: this build has no HTTPS: nothing is asked of TMDB");
            return unreachable(&self.notify, self.shared.go_idle(), idle);
        };
        let Some(mut lib) = super::open(&self.path) else {
            return unreachable(&self.notify, self.shared.go_idle(), idle);
        };
        // a reset of the artwork the last run didn't finish: its files removed now
        if lib.artwork_reset_pending().unwrap_or(false) {
            let gone = self.sweep(&mut lib);
            log!("library: the artwork reset cut short: {gone} picture file(s) removed now");
        }
        let mut pace = Pace::default();
        let mut mdb = Mdb::default();
        let mut report = Report {
            progress_every: self.progress_every,
            log_every: self.log_every,
            told: None,
            logged: None,
            began: Instant::now(),
            tried: 0,
            start: pace,
        };
        let mut offline = 0usize;
        let mut told_key = None::<bool>;
        // the settings the last round ran with
        let mut last = None::<u64>;
        // the versions' lengths stepped back for a file playing: read once it stops; and
        // IntroDB's data the same
        let mut lengths_left = false;
        let mut introdb_left = false;
        // the network was there when last seen: TMDB answered, or a share was mounted
        let mut online = false;
        loop {
            // until kicked, the next round due, or the end; after a failure, only new
            // settings end the wait early (a kick waits for the round due). Meanwhile, the
            // versions' lengths and IntroDB's data left once no file plays
            let (prefs, region, generation) = {
                let mut w = self.shared.lock();
                let due = Instant::now() + self.wait(offline);
                loop {
                    let left_over = lengths_left || introdb_left;
                    while !wakes(&w, offline, last) && !(left_over && !w.playing) {
                        let left = due.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            break;
                        }
                        w = self
                            .shared
                            .changed
                            .wait_timeout(w, left)
                            .map(|(g, _)| g)
                            .unwrap_or_else(|p| p.into_inner().0);
                    }
                    if left_over && !w.playing && !wakes(&w, offline, last) && Instant::now() < due
                    {
                        drop(w);
                        if lengths_left {
                            lengths_left = self.read_lengths(&mut lib, offline, last);
                        }
                        if introdb_left {
                            introdb_left =
                                self.fetch_introdb(&mut lib, net.as_mut(), offline, last);
                        }
                        w = self.shared.lock();
                        continue;
                    }
                    break;
                }
                if w.stop {
                    return;
                }
                if std::mem::take(&mut w.network_up) {
                    offline = 0;
                    online = true;
                }
                w.kick = false;
                (w.prefs.clone(), w.region.clone(), w.generation)
            };
            last = Some(generation);
            if self.reset_artwork(&mut lib) {
                // the next round with the settings' new generation
                continue;
            }
            let Some(prefs) = prefs else {
                continue;
            };
            let ctx = context(&prefs, &region);
            if told_key != Some(ctx.is_some()) {
                told_key = Some(ctx.is_some());
                if ctx.is_none() {
                    log!("library: no TMDB key: nothing is matched");
                }
            }
            report.began = Instant::now();
            report.tried = 0;
            report.start = pace;
            report.told = None;
            let mut ctl = Ctl {
                shared: &self.shared,
                arrivals: &self.arrivals,
                generation,
                wall: &self.wall,
                notify: &self.notify,
                language: &prefs.language,
                report: &mut report,
                asked: None,
                exploring: None,
                explore_failed: false,
            };
            let mdb_key = prefs.mdblist_key.as_deref().and_then(mdblist::Key::parse);
            mdb.set_key(mdb_key);
            let outcome = Fetcher {
                lib: &mut lib,
                net: net.as_mut(),
                cache: &self.cache,
                ctx,
                cache_bytes: prefs.picture_cache_bytes,
                pace: &mut pace,
                mdb: &mut mdb,
            }
            .round(&mut ctl);
            // artwork asked and not answered: the round ended on it, or can't ask at all;
            // Explore's the same
            let ended_on_explore = ctl.explore_failed;
            let mut unanswered = Waiting {
                artwork: ctl.asked.take().into_iter().collect(),
                explore: ctl.exploring.take().into_iter().collect(),
                reset: false,
            };
            let why = match outcome {
                Outcome::BadKey => ExploreError::KeyRefused,
                Outcome::NoKey => ExploreError::NoKey,
                Outcome::Done
                | Outcome::Interrupted
                | Outcome::Offline(_)
                | Outcome::Stopped
                | Outcome::Store(_) => ExploreError::Unreachable,
            };
            if !matches!(outcome, Outcome::Done | Outcome::Interrupted) {
                let mut w = self.shared.lock();
                let more = FetchShared::drain(&mut w);
                w.lists_failed(&more.explore, why, Instant::now());
                drop(w);
                unanswered.artwork.extend(more.artwork);
                unanswered.explore.extend(more.explore);
            }
            self.shared.lock().exploring = None;
            unreachable(&self.notify, unanswered, why);
            if let Some(line) = mdb_line(&mdb.take_round()) {
                log!("{line}");
            }
            // backdrops TMDB's image server has no such size of: said once a round
            let fallbacks = pace.fallbacks - report.start.fallbacks;
            if fallbacks > 0 {
                log!(
                    "library: TMDB has {fallbacks} backdrop(s) not at the size set: fetched at \
                     their original size"
                );
            }
            // an answer this round: the network works, the waits start again
            let answered = pace.answered > report.start.answered;
            online = (online || answered) && !matches!(outcome, Outcome::Offline(_));
            let activity = match &outcome {
                Outcome::Done | Outcome::NoKey | Outcome::Interrupted => {
                    offline = 0;
                    None
                }
                Outcome::Stopped => return,
                Outcome::BadKey => {
                    log!("library: TMDB refused the key: nothing more until it changes");
                    offline = 0;
                    Some(MatchActivity::KeyRefused)
                }
                Outcome::Offline(why) => {
                    offline = offline_after(offline, answered, ended_on_explore);
                    log!(
                        "library: TMDB can't be reached ({why}): tried again in {} s",
                        self.wait(offline).as_secs()
                    );
                    Some(MatchActivity::Offline {
                        retry_in: self.wait(offline),
                    })
                }
                Outcome::Store(why) => {
                    offline += 1;
                    log!("library: the store failed while matching: {why}");
                    Some(MatchActivity::Offline {
                        retry_in: self.wait(offline),
                    })
                }
            };
            let activity = activity.unwrap_or(match outcome {
                Outcome::NoKey => MatchActivity::NoKey,
                Outcome::Interrupted => MatchActivity::Running,
                _ => MatchActivity::Done,
            });
            self.round_end(&mut lib, &prefs, &pace, &mut report, activity);
            // the versions' lengths the round's scan and matches left to read
            lengths_left = self.read_lengths(&mut lib, offline, last);
            introdb_left = online && self.fetch_introdb(&mut lib, net.as_mut(), offline, last);
            if outcome == Outcome::BadKey {
                // waits for a kick with a new key: no recheck of a refused one
                self.wait_for_change(generation);
            }
        }
    }

    /// The versions' lengths not read yet (`super::runtimes`), until a file plays or a round
    /// would start (`wakes` with `offline` and `last`); their films said changed when some
    /// were kept. True when it stepped back with some left.
    fn read_lengths(&mut self, lib: &mut Library, offline: usize, last: Option<u64>) -> bool {
        let back = StepBack::new(self.shared.clone(), offline, last);
        let step = self.runtimes.step(lib, &back);
        if step.kept > 0 {
            films_changed(&self.notify);
        }
        if step.kept + step.failed > 0 {
            log!(
                "library: versions' lengths: {} read, {} not readable now{}",
                step.kept,
                step.failed,
                if step.stepped_back {
                    "; the rest later"
                } else {
                    ""
                }
            );
        }
        step.stepped_back
    }

    /// IntroDB's data, when it is due (the module's comment), stepping back as
    /// [`FetchThread::read_lengths`] does. True when it did with the data still to fetch.
    fn fetch_introdb(
        &mut self,
        lib: &mut Library,
        net: &mut dyn Transport,
        offline: usize,
        last: Option<u64>,
    ) -> bool {
        let on = |p: &LibraryPrefs| p.up_next || p.skip_intro;
        if self.introdb_off || !self.shared.lock().prefs.as_ref().is_some_and(on) {
            return false;
        }
        let now = (self.wall)();
        let standing = match lib.introdb() {
            Ok(s) if s.due(now, self.introdb.len()) => s,
            Ok(_) | Err(_) => return false,
        };
        if !lib.has_show_ids().unwrap_or(false) {
            return false;
        }
        let back = StepBack::new(self.shared.clone(), offline, last);
        let standing = match introdb::fetch(net, &self.introdb, &mut || !back.now()) {
            Ok(None) => return true,
            Ok(Some((checked, bytes))) => {
                log!(
                    "library: IntroDB's data fetched: {} times for episodes, {bytes} bytes",
                    checked.used
                );
                Standing {
                    fetched: Some(now),
                    bytes,
                    sorted: checked.sorted,
                    failed: None,
                }
            }
            Err(e) => {
                log!("library: IntroDB's data not fetched ({e}): tried again in a day");
                Standing {
                    failed: Some(now),
                    ..standing
                }
            }
        };
        if let Err(e) = lib.set_introdb(&standing) {
            log!("library: when IntroDB's data was fetched can't be kept: {e}");
            self.introdb_off = true;
        }
        false
    }

    /// A round's end: `Matching` for a UI, and the journal's line when the round matched
    /// something, failed, or a line is due.
    fn round_end(
        &self,
        lib: &mut Library,
        prefs: &LibraryPrefs,
        pace: &Pace,
        report: &mut Report,
        activity: MatchActivity,
    ) {
        let Some(t) = Report::tally(lib, (self.wall)(), &prefs.language) else {
            return;
        };
        (self.notify)(LibraryNote::Event(
            LibraryEvent::Matching {
                progress: conv::match_progress(&t, activity),
            },
            Vec::new(),
        ));
        let now = Instant::now();
        let asked = pace.requests > report.start.requests;
        let due = report
            .logged
            .is_none_or(|l| now.saturating_duration_since(l) >= report.log_every);
        let failed = !matches!(activity, MatchActivity::Done | MatchActivity::Running);
        if asked && (report.tried > 0 || failed || due) {
            report.logged = Some(now);
            let next = match activity {
                MatchActivity::Offline { retry_in } => format!("in {} s", retry_in.as_secs()),
                MatchActivity::KeyRefused => "when the key changes".to_string(),
                MatchActivity::Running => "at once, with the new settings".to_string(),
                MatchActivity::Done | MatchActivity::NoKey => format!(
                    "when something new comes, else in {} h",
                    self.recheck.as_secs() / 3600
                ),
            };
            log!(
                "library: TMDB: {}; next round {next}",
                line(&t, pace, &report.start)
            );
        }
    }

    /// A reset of the artwork, when one is asked (the module's comment): the store's part,
    /// the cache's files removed, the answer and the changes told. True when one was done
    /// (or failed): the settings' generation moved on, the next round starts at once.
    fn reset_artwork(&self, lib: &mut Library) -> bool {
        {
            let mut w = self.shared.lock();
            if w.reset != Reset::Asked {
                return false;
            }
            w.reset = Reset::Running;
        }
        let answer = match lib.reset_artwork() {
            Ok(done) => {
                let gone = self.sweep(lib);
                log!(
                    "library: artwork reset by the user: {} choice(s) undone, {} picture(s) \
                     forgotten, {gone} file(s) removed; {} title(s) fetched again",
                    done.picked,
                    done.pictures,
                    done.titles
                );
                LibraryEvent::ArtworkReset {
                    titles: done.titles,
                    pictures: gone,
                }
            }
            Err(e) => {
                log!("library: the artwork reset failed: {e}; nothing changed");
                LibraryEvent::Refused {
                    request: tern_api::library::LibraryRequest::ResetArtwork,
                    refusal: conv::error(&e),
                }
            }
        };
        let done = matches!(answer, LibraryEvent::ArtworkReset { .. });
        {
            // what was kept in memory names pictures gone: dropped (the searches kept with
            // the settings' generation, which moves on)
            let mut w = self.shared.lock();
            w.reset = Reset::None;
            if done {
                w.films.clear();
                w.listed.clear();
                w.searched.clear();
                w.explore_failed.clear();
                w.generation += 1;
            }
            w.kick = true;
        }
        (self.notify)(LibraryNote::Event(answer, Vec::new()));
        if done {
            for kind in [Kind::Films, Kind::Shows] {
                for row in Row::ALL {
                    (self.notify)(LibraryNote::Event(
                        LibraryEvent::RowChanged { row, kind },
                        Vec::new(),
                    ));
                }
                (self.notify)(LibraryNote::Event(
                    LibraryEvent::ListChanged { kind },
                    Vec::new(),
                ));
            }
            for list in ExploreList::ALL {
                (self.notify)(LibraryNote::Event(
                    LibraryEvent::ExploreChanged { list, error: None },
                    Vec::new(),
                ));
            }
        }
        true
    }

    /// Every file of the picture cache's folder no picture's row names removed (after a
    /// reset of the artwork, when none does), then the reset said finished; how many went.
    /// A folder that can't be listed leaves the reset unfinished (tried again at the next
    /// start).
    fn sweep(&self, lib: &mut Library) -> u32 {
        match self
            .cache
            .sweep(|name| lib.file_named(name).unwrap_or(true))
        {
            Ok(gone) => {
                if let Err(e) = lib.artwork_reset_swept() {
                    log!("library: the artwork reset's end not kept: {e}");
                }
                u32::try_from(gone).unwrap_or(u32::MAX)
            }
            Err(e) => {
                log!(
                    "library: the picture cache can't be listed ({e}): its files are removed at the next start"
                );
                0
            }
        }
    }

    /// How long until the next round with nothing asked: the scanner's waits after
    /// failures, else the daily recheck.
    fn wait(&self, failures: usize) -> Duration {
        match failures.checked_sub(1) {
            None => self.recheck,
            Some(i) => self
                .retry
                .get(i)
                .or(self.retry.last())
                .copied()
                .unwrap_or(self.recheck),
        }
    }

    /// Waits until the settings change (or the end). Meanwhile no artwork is taken (it is
    /// answered at once that it can't be had), and what waits is answered so now: both in
    /// one locked step, so that no wish is left in the queue.
    fn wait_for_change(&self, generation: u64) {
        let waiting = {
            let mut w = self.shared.lock();
            if w.generation == generation {
                w.refused = true;
                FetchShared::drain(&mut w)
            } else {
                Waiting::default()
            }
        };
        unreachable(&self.notify, waiting, ExploreError::KeyRefused);
        let mut w = self.shared.lock();
        while !w.stop && w.generation == generation && w.reset != Reset::Asked {
            w = self
                .shared
                .changed
                .wait(w)
                .unwrap_or_else(|p| p.into_inner());
        }
        w.refused = false;
        w.kick = true;
    }
}

/// The count of rounds TMDB couldn't be reached in, after one more (`offline` before): one
/// when it answered something this round (the waits start again); the same, at least one,
/// when the round ended on an Explore wish (a UI's, asked at any time: it doesn't move the
/// library's retry further out, and the library's work cut short is retried soon); else one
/// more.
fn offline_after(offline: usize, answered: bool, ended_on_explore: bool) -> usize {
    if answered {
        1
    } else if ended_on_explore {
        offline.max(1)
    } else {
        offline + 1
    }
}

/// Whether the wait before the next round ends now: at the end; when kicked, unless the
/// last round failed (TMDB down, answering `429`, or the store) and the settings are the
/// same: then a kick (a picture asked, a scan) waits for the round due after the failure's
/// wait, and only new settings (another key, the language) or a share mounted (the network
/// is up) start one at once.
fn wakes(w: &FetchWish, offline: usize, last: Option<u64>) -> bool {
    w.stop
        || w.network_up
        || w.reset == Reset::Asked
        || !w.artwork.is_empty()
        || !w.explore.is_empty()
        || (w.kick && (offline == 0 || last != Some(w.generation)))
}

/// What the versions' reader (`super::runtimes`) steps back for: a file plays, or the next
/// round would start ([`wakes`], with the failures and the settings of the last).
pub(super) struct StepBack {
    shared: Arc<FetchShared>,
    offline: usize,
    last: Option<u64>,
}

/// How a wait for an answer ended ([`StepBack::wait`]).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Waited<T> {
    Answer(T),
    StepBack,
    /// No answer in time, or none will come.
    Over,
}

impl StepBack {
    pub(super) fn new(shared: Arc<FetchShared>, offline: usize, last: Option<u64>) -> StepBack {
        StepBack {
            shared,
            offline,
            last,
        }
    }

    fn due(&self, w: &FetchWish) -> bool {
        w.playing || wakes(w, self.offline, self.last)
    }

    /// Whether to step back now.
    pub(super) fn now(&self) -> bool {
        self.due(&self.shared.lock())
    }

    /// What the answer's sender calls once it has sent (or closed its channel): wakes
    /// [`StepBack::wait`]. Through the lock, so never between its look and its sleep.
    pub(super) fn bell(&self) -> impl Fn() + Send + 'static {
        let shared = self.shared.clone();
        move || shared.set(|_| {})
    }

    /// Sleeps until `answer` has one, it is time to step back, or `end`.
    pub(super) fn wait<T>(&self, answer: &Receiver<T>, end: Instant) -> Waited<T> {
        let mut w = self.shared.lock();
        loop {
            match answer.try_recv() {
                Ok(a) => return Waited::Answer(a),
                Err(TryRecvError::Disconnected) => return Waited::Over,
                Err(TryRecvError::Empty) => {}
            }
            if self.due(&w) {
                return Waited::StepBack;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Waited::Over;
            }
            w = self
                .shared
                .changed
                .wait_timeout(w, left)
                .map(|(g, _)| g)
                .unwrap_or_else(|p| p.into_inner().0);
        }
    }
}

/// A round's news, as it comes: the items of a group matched (or not), the picture there.
fn tell(notify: &Notify, lib: &mut Library, news: News) {
    let (group, kind) = match news {
        News::Matched { group, kind } | News::Unmatched { group, kind } => (group, kind),
        News::Picture(p) => {
            return notify(LibraryNote::Event(
                LibraryEvent::PictureReady {
                    picture: conv::picture_id(p),
                },
                Vec::new(),
            ));
        }
        News::PictureFailed(_) => return,
        News::Changed { group, kind } => (group, kind),
        // a show that was two is one: the rows and the list of shows, and its episodes
        News::Joined { into } => {
            log!("library: a show's files found under two names are one show now");
            for row in Row::ALL {
                notify(LibraryNote::Event(
                    LibraryEvent::RowChanged {
                        row,
                        kind: Kind::Shows,
                    },
                    Vec::new(),
                ));
            }
            for event in [
                LibraryEvent::ListChanged { kind: Kind::Shows },
                LibraryEvent::EpisodesChanged {
                    show: conv::show_id(into),
                },
            ] {
                notify(LibraryNote::Event(event, Vec::new()));
            }
            return;
        }
        // a batch of ratings: the kind's rows and lists asked again by a UI that shows them
        // (a few notices, merged in the UI's queue, never one per title; not `ListChanged`,
        // which says files came or went)
        News::Ratings { kind } => {
            let kind = match kind {
                TitleKind::Film => Kind::Films,
                TitleKind::Show => Kind::Shows,
            };
            notify(LibraryNote::Event(
                LibraryEvent::RatingsChanged { kind },
                Vec::new(),
            ));
            for row in Row::ALL {
                notify(LibraryNote::Event(
                    LibraryEvent::RowChanged { row, kind },
                    Vec::new(),
                ));
            }
            return;
        }
        // a collection's own details (its name, overview, pictures): the films' rows and
        // list show it anew
        News::Collection { .. } => return films_changed(notify),
    };
    // a film matched to a title with another version on the box, or to a collection shown:
    // every row of films (it joins them, or makes the collection shown)
    if tell_group(notify, lib, group, kind) {
        films_changed(notify);
    }
}

/// Every row and the full list of films said to have changed (a collection's entry, or a
/// film's versions, are other than they were).
pub(super) fn films_changed(notify: &Notify) {
    for row in Row::ALL {
        notify(LibraryNote::Event(
            LibraryEvent::RowChanged {
                row,
                kind: Kind::Films,
            },
            Vec::new(),
        ));
    }
    notify(LibraryNote::Event(
        LibraryEvent::ListChanged { kind: Kind::Films },
        Vec::new(),
    ));
}

/// The items of `group` as they are now, each said changed (a show's own item too); whether
/// one of them is a film with versions or in a collection shown (the rows of films show it
/// folded).
pub(super) fn tell_group(
    notify: &Notify,
    lib: &mut Library,
    group: GroupId,
    kind: TitleKind,
) -> bool {
    let mut folded = false;
    for f in lib.files_of_group(group).unwrap_or_default() {
        if let Ok(Some((item, _))) = lib.item(f) {
            folded |= !item.versions.is_empty() || item.collection.is_some();
            let path = item.path.clone();
            notify(LibraryNote::Event(
                LibraryEvent::ItemChanged {
                    item: conv::item(&item),
                },
                vec![(conv::item_id(item.file), path)],
            ));
        }
    }
    if kind == TitleKind::Show
        && let Ok(Some(s)) = lib.show(group)
    {
        notify(LibraryNote::Event(
            LibraryEvent::ItemChanged {
                item: conv::show_item(&s),
            },
            Vec::new(),
        ));
    }
    folded
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wait for a version's length sleeps (it looked every 100 ms before): nothing wakes
    /// it but the answer, its sender gone, a file that starts, or the time up.
    #[test]
    fn a_wait_for_an_answer_sleeps_until_it_or_a_step_back() {
        use crate::threads::probe;
        use std::sync::mpsc::{Sender, channel};
        /// What happens while it waits, given the answer's sender and the bell.
        type Then<'a> = dyn Fn(&FetchShared, Sender<u32>, &dyn Fn()) + 'a;
        let within = Duration::from_secs(10);
        // a wait on a thread of its own, its first half second counted; then `then`, and how
        // long after it the wait ended
        let waited = |then: &Then| {
            let shared = Arc::new(FetchShared::default());
            let back = StepBack::new(shared.clone(), 0, None);
            let bell = back.bell();
            let (tx, rx) = channel::<u32>();
            let (ended, end) = channel();
            let t = crate::threads::spawn("library-tmdb", move || {
                let how = back.wait(&rx, Instant::now() + within);
                let _ = ended.send((how, Instant::now()));
            })
            .expect("started");
            let id = probe::id_of("library-tmdb");
            std::thread::sleep(Duration::from_millis(50));
            let before = probe::sleeps(id);
            std::thread::sleep(Duration::from_millis(500));
            let idle = probe::sleeps(id) - before;
            assert!(idle <= 1, "{idle} wake-ups in 0.5 s");
            let t0 = Instant::now();
            then(&shared, tx, &bell);
            let (how, at) = end.recv().expect("it ended");
            t.join().expect("the thread");
            let took = at.saturating_duration_since(t0);
            assert!(took < Duration::from_millis(500), "{how:?} after {took:?}");
            how
        };
        assert_eq!(
            waited(&|_, tx, bell| {
                tx.send(7).expect("sent");
                bell();
            }),
            Waited::Answer(7)
        );
        assert_eq!(
            waited(&|_, tx, bell| {
                drop(tx);
                bell();
            }),
            Waited::Over
        );
        // (the sender kept until the wait has ended)
        let kept = Mutex::new(Vec::new());
        assert_eq!(
            waited(&|shared, tx, _| {
                kept.lock().expect("kept").push(tx);
                shared.playing(true);
            }),
            Waited::StepBack
        );
        assert_eq!(
            waited(&|shared, tx, _| {
                kept.lock().expect("kept").push(tx);
                shared.stop();
            }),
            Waited::StepBack
        );
        // the time up
        let back = StepBack::new(Arc::default(), 0, None);
        let (_tx, rx) = channel::<u32>();
        let end = Instant::now() + Duration::from_millis(30);
        assert_eq!(back.wait(&rx, end), Waited::Over);
        assert!(Instant::now() >= end);
    }

    /// After a failure only new settings or a share mounted wake the thread early; a kick
    /// (a picture asked, a scan of the SD card) waits for the retry.
    #[test]
    fn what_ends_the_wait_after_a_failure() {
        let w = |kick, network_up, generation| FetchWish {
            kick,
            network_up,
            generation,
            ..FetchWish::default()
        };
        assert!(wakes(&w(true, false, 1), 0, Some(1)), "no failure: a kick");
        assert!(
            !wakes(&w(true, false, 1), 1, Some(1)),
            "failed: a kick waits"
        );
        assert!(wakes(&w(true, false, 2), 1, Some(1)), "new settings");
        assert!(wakes(&w(true, true, 1), 3, Some(1)), "a share mounted");
        assert!(!wakes(&w(false, false, 1), 0, Some(1)), "nothing");
        // artwork the user waits for: at once, after a failure too
        let mut wish = w(false, false, 1);
        wish.artwork.push_back((ItemId(5), TitleKind::Film, 501));
        assert!(wakes(&wish, 3, Some(1)), "artwork asked");
        assert!(wakes(&wish, 0, Some(1)), "artwork asked");
    }

    fn prefs(key: &str) -> LibraryPrefs {
        LibraryPrefs {
            tmdb_key: Some(key.into()),
            ..LibraryPrefs::default()
        }
    }

    type Heard = Arc<Mutex<Vec<LibraryNote>>>;

    /// A TMDB thread with no HTTPS (unless a test runs a part of it alone), its news kept.
    fn thread(shared: &Arc<FetchShared>) -> (FetchThread, Heard) {
        let heard: Heard = Arc::default();
        let h = heard.clone();
        let notify: Notify = Arc::new(move |n| {
            if let Ok(mut h) = h.lock() {
                h.push(n);
            }
        });
        let t = FetchThread {
            path: PathBuf::from("/nonexistent/library.sqlite"),
            transport: None,
            cache: Cache::new(std::env::temp_dir().join("tern-fetcher-unused")),
            wall: Arc::new(|| 1_800_000_000),
            notify,
            shared: shared.clone(),
            recheck: Duration::from_secs(3600),
            retry: Vec::new(),
            progress_every: Duration::ZERO,
            log_every: Duration::ZERO,
            arrivals: Arc::new(super::super::arrivals::Arrivals::new(
                Arc::new(super::super::requested::Requested::new(PathBuf::from(
                    "/nonexistent/arr-requested.conf",
                ))),
                Arc::new(|| 1_800_000_000),
                Arc::new(|_| {}),
                &super::super::told::ArrTiming::on_the_box(),
            )),
            runtimes: super::super::runtimes::Runtimes::new(None, Duration::from_secs(1)),
            introdb: Kept::new("/nonexistent/introdb.csv.gz"),
            introdb_off: false,
        };
        (t, heard)
    }

    /// The items answered "can't be had now".
    fn unreachable_of(heard: &Heard) -> Vec<ItemId> {
        heard
            .lock()
            .map(|h| {
                h.iter()
                    .filter_map(|n| match n {
                        LibraryNote::Event(
                            LibraryEvent::Artwork {
                                item,
                                choices: Err(LibraryError::Unreachable),
                            },
                            _,
                        ) => Some(*item),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A wish is taken only while something will answer it: not before the settings come,
    /// nor past the queue's room; one queued while the thread finds it can ask nothing (no
    /// HTTPS here) is answered as it stops taking them, and none is taken after.
    /// A reset of the artwork is taken once at a time (`Busy` while one waits) and wakes
    /// the thread; one asked as the thread goes idle is refused
    /// `Unreachable`, and none is taken after.
    #[test]
    fn a_reset_of_the_artwork_is_one_at_a_time() {
        let shared = Arc::new(FetchShared::default());
        assert_eq!(shared.want_reset(), Ok(()), "even before the settings");
        assert_eq!(shared.want_reset(), Err(LibraryError::Busy));
        {
            let w = shared.lock();
            assert!(wakes(&w, 3, Some(w.generation)), "wakes the thread");
        }
        let (t, heard) = thread(&shared);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(true).expect("ready");
        t.run(rx);
        let refused: Vec<LibraryEvent> = heard
            .lock()
            .expect("heard")
            .iter()
            .filter_map(|n| match n {
                LibraryNote::Event(e @ LibraryEvent::Refused { .. }, _) => Some(e.clone()),
                LibraryNote::Event(..)
                | LibraryNote::Resolved { .. }
                | LibraryNote::Follows { .. } => None,
            })
            .collect();
        assert_eq!(
            refused,
            [LibraryEvent::Refused {
                request: tern_api::library::LibraryRequest::ResetArtwork,
                refusal: LibraryError::Unreachable
            }]
        );
        assert_eq!(shared.want_reset(), Err(LibraryError::Unreachable));
    }

    #[test]
    fn a_wish_queued_as_the_thread_goes_idle_is_answered() {
        let shared = Arc::new(FetchShared::default());
        assert!(
            !shared.want_artwork(ItemId(1), TitleKind::Film, 1),
            "no settings yet"
        );
        shared.set_prefs(prefs("k"), "US".into());
        for i in 0..ARTWORK_WAITING as u64 {
            assert!(shared.want_artwork(ItemId(i), TitleKind::Film, 1));
        }
        assert!(
            !shared.want_artwork(ItemId(99), TitleKind::Film, 1),
            "the queue full"
        );
        let (t, heard) = thread(&shared);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(true).expect("ready");
        t.run(rx);
        let answered = unreachable_of(&heard);
        assert_eq!(answered.len(), ARTWORK_WAITING, "{answered:?}");
        assert!(shared.lock().artwork.is_empty());
        assert!(!shared.want_artwork(ItemId(50), TitleKind::Show, 2), "idle");
        // the store never opened: the same
        let shared = Arc::new(FetchShared::default());
        shared.set_prefs(prefs("k"), "US".into());
        assert!(shared.want_artwork(ItemId(7), TitleKind::Film, 1));
        let (t, heard) = thread(&shared);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(false).expect("no store");
        t.run(rx);
        assert_eq!(unreachable_of(&heard), [ItemId(7)]);
        assert!(!shared.want_artwork(ItemId(8), TitleKind::Film, 1));
    }

    /// While TMDB refuses the key, what waits is answered at once and nothing is queued
    /// (the worker answers it can't be had); a new key takes wishes again.
    #[test]
    fn a_refused_key_answers_every_wish() {
        let shared = Arc::new(FetchShared::default());
        shared.set_prefs(prefs("refused"), "US".into());
        assert!(shared.want_artwork(ItemId(3), TitleKind::Film, 1));
        let generation = shared.lock().generation;
        let (t, heard) = thread(&shared);
        std::thread::scope(|s| {
            let waiting = s.spawn(move || t.wait_for_change(generation));
            let end = Instant::now() + Duration::from_secs(10);
            while unreachable_of(&heard).is_empty() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(unreachable_of(&heard), [ItemId(3)]);
            assert!(
                !shared.want_artwork(ItemId(4), TitleKind::Film, 1),
                "refused"
            );
            assert!(shared.lock().artwork.is_empty());
            assert!(!waiting.is_finished(), "waits for another key");
            shared.set_prefs(prefs("another"), "US".into());
            waiting.join().expect("the wait ends");
        });
        assert!(
            shared.want_artwork(ItemId(5), TitleKind::Film, 1),
            "a new key"
        );
        let w = shared.lock();
        assert!(w.kick && !w.refused);
    }

    /// The backdrop size a chosen backdrop must be of: the settings', 1080p before any.
    #[test]
    fn the_backdrop_size_in_use_is_the_settings() {
        let shared = FetchShared::default();
        assert_eq!(shared.backdrop_size(), "w1920");
        shared.set_prefs(
            LibraryPrefs {
                backdrop: BackdropSize::Uhd,
                ..prefs("k")
            },
            "US".into(),
        );
        assert_eq!(shared.backdrop_size(), "w3840_and_h2160_bestv2");
        // a new size is new settings: the round under way ends, another starts
        let generation = shared.lock().generation;
        shared.set_prefs(
            LibraryPrefs {
                backdrop: BackdropSize::Original,
                ..prefs("k")
            },
            "US".into(),
        );
        assert_eq!(shared.lock().generation, generation + 1);
        assert_eq!(shared.backdrop_size(), "original");
    }

    /// Explore's country or English switch changed: every list said changed, a new round
    /// (its context's country is the new one); the score alone: the top rated lists only, no
    /// new round.
    #[test]
    fn explore_s_scope_changed_says_every_list_changed() {
        let shared = FetchShared::default();
        assert!(
            shared.set_prefs(prefs("k"), "US".into()).is_empty(),
            "the first"
        );
        assert_eq!(shared.explore_state().scope, "en-US/US/en");
        let generation = shared.lock().generation;
        let lists = |events: Vec<LibraryEvent>| -> Vec<ExploreList> {
            events
                .into_iter()
                .map(|e| match e {
                    LibraryEvent::ExploreChanged { list, error: None } => list,
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        assert_eq!(
            lists(shared.set_prefs(prefs("k"), "JP".into())),
            ExploreList::ALL
        );
        assert_eq!(shared.lock().generation, generation + 1);
        assert_eq!(shared.explore_state().scope, "en-US/JP/en");
        let (ctx, _) = shared.search_context().expect("a context");
        assert_eq!((ctx.region.as_str(), ctx.english_only), ("JP", true));
        let every = LibraryPrefs {
            english_only: false,
            ..prefs("k")
        };
        assert_eq!(
            lists(shared.set_prefs(every.clone(), "JP".into())).len(),
            10
        );
        assert_eq!(shared.explore_state().scope, "en-US/JP/any");
        assert!(
            shared.set_prefs(every.clone(), "JP".into()).is_empty(),
            "the same"
        );
        let generation = shared.lock().generation;
        let by = LibraryPrefs {
            top_rated_by: tern_core::prefs::RatingSource::RtCritics,
            ..every
        };
        let changed = shared.set_prefs(by, "JP".into());
        // the library's "Top rated" rows too, each window of each kind
        let (rows, others): (Vec<_>, Vec<_>) = changed.into_iter().partition(|e| {
            matches!(
                e,
                LibraryEvent::RowChanged {
                    row: Row::TopRated(_),
                    ..
                }
            )
        });
        assert_eq!(rows.len(), 8);
        let top = lists(others);
        assert_eq!(top.len(), 8);
        assert!(top.iter().all(|l| l.window().is_some()));
        assert_eq!(shared.lock().generation, generation, "no new round");
    }

    /// The waits after TMDB was unreachable: short while the network comes up, then longer.
    #[test]
    fn the_retries_start_short() {
        let secs: Vec<u64> = crate::library::FETCH_RETRY
            .iter()
            .map(Duration::as_secs)
            .collect();
        assert_eq!(&secs[..5], [2, 4, 8, 15, 30]);
        assert!(secs.windows(2).all(|p| p[0] < p[1]), "{secs:?}");
    }

    /// A round that ended on an Explore wish doesn't move the library's retry further out
    /// (but is retried soon); one that answered something starts the waits again.
    #[test]
    fn an_explore_failure_doesn_t_lengthen_the_waits() {
        assert_eq!(offline_after(0, false, false), 1);
        assert_eq!(offline_after(3, false, false), 4);
        assert_eq!(offline_after(3, true, false), 1);
        assert_eq!(offline_after(0, false, true), 1, "retried soon");
        assert_eq!(offline_after(3, false, true), 3, "not further out");
        assert_eq!(offline_after(3, true, true), 1);
    }

    /// While a file plays the round waits, unless an import waits for its title: its match
    /// goes on (said over the video).
    #[test]
    fn an_import_waiting_lets_the_round_go_on_while_a_file_plays() {
        let shared = Arc::new(FetchShared::default());
        let (t, _heard) = thread(&shared);
        let mut r = report();
        let c = ctl(&t, &mut r);
        assert!(!c.playing());
        shared.playing(true);
        assert!(c.playing(), "the round waits");
        t.arrivals
            .came(&[tern_library::store::FileId(7)], std::time::Instant::now());
        assert!(!c.playing(), "an arrival's match goes on");
    }

    /// The round's world as the thread makes it, for a test of its parts.
    fn ctl<'a>(t: &'a FetchThread, report: &'a mut Report) -> Ctl<'a> {
        Ctl {
            shared: &t.shared,
            arrivals: &t.arrivals,
            generation: t.shared.lock().generation,
            wall: &t.wall,
            notify: &t.notify,
            language: "en-US",
            report,
            asked: None,
            exploring: None,
            explore_failed: false,
        }
    }

    fn report() -> Report {
        Report {
            progress_every: Duration::ZERO,
            log_every: Duration::ZERO,
            told: None,
            logged: None,
            began: Instant::now(),
            tried: 0,
            start: Pace::default(),
        }
    }

    /// The lists a failed round left unasked are failed with it: asked again at once, they
    /// get the failure (no round starts) until `EXPLORE_RETRY`; a film's details are asked
    /// again. A list that failed on TMDB unreachable marks the round as ended on it.
    #[test]
    fn lists_a_failed_round_left_are_failed_with_it() {
        use tern_library::explore::{List, Window as LibWindow};
        let shared = Arc::new(FetchShared::default());
        shared.set_prefs(prefs("0123456789abcdef0123456789abcdef"), "US".into());
        let popular = ExploreWish::List(List::Popular(TitleKind::Film));
        let shows = ExploreWish::List(List::Popular(TitleKind::Show));
        let top = ExploreWish::List(List::TopRated {
            kind: TitleKind::Film,
            window: LibWindow::Week,
            by: tern_core::prefs::RatingSource::Imdb,
        });
        assert_eq!(shared.want_explore(popular, None), Ok(()));
        assert_eq!(shared.want_explore(top, None), Ok(()));
        assert_eq!(shared.want_explore(shows, None), Ok(()));
        assert_eq!(
            shared.want_explore(ExploreWish::Details(TitleKind::Film, 5), Some(QueryId(1))),
            Ok(())
        );
        let drained = {
            let mut w = shared.lock();
            let more = FetchShared::drain(&mut w);
            w.lists_failed(&more.explore, ExploreError::Unreachable, Instant::now());
            w.kick = false;
            more
        };
        assert_eq!(drained.explore.len(), 4);
        for wish in [popular, top, shows] {
            assert_eq!(
                shared.want_explore(wish, None),
                Err(ExploreError::Unreachable)
            );
        }
        assert_eq!(
            shared.want_explore(ExploreWish::Details(TitleKind::Film, 5), Some(QueryId(2))),
            Ok(())
        );
        let w = shared.lock();
        assert_eq!(w.explore.len(), 1, "only the film's queued");
        assert_eq!(w.explore_failed.len(), 3);
        drop(w);
        // a list that failed with TMDB unreachable: the round ends on it
        let (t, _heard) = thread(&shared);
        let mut r = report();
        let mut c = ctl(&t, &mut r);
        c.explore_done(ExploreDone::List {
            list: List::Popular(TitleKind::Film),
            result: Err(ExploreFail::Unreachable("no answer".into())),
        });
        assert!(c.explore_failed);
        c.explore_done(ExploreDone::List {
            list: List::Popular(TitleKind::Film),
            result: Ok(()),
        });
        assert!(!c.explore_failed);
    }

    /// A film's details are kept a day at most (a show's of the same TMDB id apart); their
    /// pictures, and those of the last artwork listed, are the ones kept in the store for a
    /// UI.
    #[test]
    fn films_kept_a_day_and_the_pictures_in_use() {
        let shared = Arc::new(FetchShared::default());
        shared.set_prefs(prefs("k"), "US".into());
        let (t, _heard) = thread(&shared);
        let mut r = report();
        let mut c = ctl(&t, &mut r);
        c.asked = Some(ItemId(1));
        c.artwork(Some((
            vec![(PictureId(1), PictureId(1))],
            vec![(PictureId(2), PictureId(3))],
        )));
        assert_eq!(
            shared.pictures_in_use(),
            [PictureId(1), PictureId(2), PictureId(3)]
        );
        let details = || {
            Box::new(conv::details(&tern_library::store::meta::TitleMeta {
                id: 0,
                kind: TitleKind::Film,
                tmdb: 9,
                imdb: None,
                title: "Made Up".into(),
                original_title: None,
                year: None,
                date: None,
                overview: None,
                runtime: None,
                genres: Vec::new(),
                certification: None,
                poster: None,
                backdrop: None,
                logo: None,
                cast: Vec::new(),
                directors: Vec::new(),
                writers: Vec::new(),
                ratings: Default::default(),
            }))
        };
        let now = Instant::now();
        shared.lock().films.push_back(KeptTitle {
            kind: TitleKind::Film,
            tmdb: 9,
            at: now,
            details: details(),
            pictures: vec![PictureId(7)],
        });
        assert!(shared.kept_title(TitleKind::Film, 9).is_some());
        assert!(shared.kept_title(TitleKind::Show, 9).is_none());
        assert_eq!(
            shared.pictures_in_use(),
            [PictureId(1), PictureId(2), PictureId(3), PictureId(7)]
        );
        // a day on: forgotten, its pictures with it
        let Some(old) = now.checked_sub(FILM_KEPT_FOR + Duration::from_secs(1)) else {
            return;
        };
        shared.lock().films[0].at = old;
        assert!(shared.kept_title(TitleKind::Film, 9).is_none());
        assert_eq!(
            shared.pictures_in_use(),
            [PictureId(1), PictureId(2), PictureId(3)]
        );
        assert!(shared.lock().films.is_empty());
    }

    /// The journal's line: counts only.
    #[test]
    fn the_journal_line_is_counts() {
        let k = |total, matched, unmatched, to_do| tern_library::store::meta::KindTally {
            total,
            matched,
            unmatched,
            to_do,
        };
        let t = MatchTally {
            films: k(120, 25, 5, 90),
            shows: k(30, 2, 0, 28),
            pictures: 14,
            picture_bytes: 0,
            pictures_to_fetch: 380,
        };
        let start = Pace::default();
        let mut pace = start;
        pace.requests = 300;
        pace.failures = 2;
        assert_eq!(
            line(&t, &pace, &start),
            "films 25 matched, 5 unmatched, 90 to do of 120; shows 2 matched, 0 unmatched, 28 \
             to do of 30; pictures 14 cached, 380 to fetch; 300 requests, 2 failed this round"
        );
    }
}
