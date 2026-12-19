// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's search (`tern_api::library`'s comment, "Search") on two threads of its own,
//! so a query typed a letter at a time never waits behind the worker's requests, a scan or a
//! round of matching:
//!
//! - `library-search`: a connection of its own to the store and the library's titles in an
//!   index in memory (`tern_library::search`), made at the first search and again, after an
//!   answer, once the store has changed (another connection wrote) and the index is
//!   [`INDEX_FRESH`] old. Each `Search` is answered at once with the library's titles and
//!   where TMDB's half stands; TMDB's answer, when it comes, is merged in (a title of
//!   TMDB's the library has becomes the library's entry, never both; its posters' rows made
//!   in the store, kept while a UI may ask for them) and the whole list answered again.
//! - `library-search-tmdb`: TMDB's `/3/search/multi`, one request at a time, at most one a
//!   [`MIN_GAP`] (as the matcher's pace), a `429` waited out before the next (at least
//!   [`MIN_WAIT_429`], at most [`MAX_WAIT_429`]; a query given up as unreachable after
//!   [`TRIES_429`] of them).
//!
//! When TMDB is asked, and what is kept of its answers, is [`Machine`]'s, a state machine
//! given the time (tested with made-up instants): asked
//! [`SEARCH_WAIT`](tern_api::library::SEARCH_WAIT) after the last
//! `Search`, for a query of [`SEARCH_TMDB_FROM`] characters or more, one request in flight
//! (a newer query waits for it, its answer kept but not told), the answers to the last
//! [`SEARCH_KEPT`] queries kept for the run; the key refused, nothing asked until the
//! settings change; TMDB unreachable, nothing asked for [`SEARCH_RETRY`] (each search
//! answered "unreachable" at once meanwhile); a query TMDB refuses (a `4xx` but `401` and
//! `429`: too long, odd) answered with none of TMDB's titles, that query alone.
//!
//! **What the user types is theirs.** It goes to TMDB, by design (that is the search: in the
//! request's query, over HTTPS), and nowhere else: never written to the store or the
//! journal (a log names a query by its length only; a request is logged redacted,
//! `tern_library::tmdb::http::Request::redacted`), kept in memory only while it is the
//! latest query and among the last [`SEARCH_KEPT`] answered. The library's half reads the
//! store only; nothing is written to a share.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tern_api::library::{
    Item, ItemId, LibraryError, LibraryEvent, QueryId, SEARCH_KEPT, SEARCH_LOCAL, SEARCH_REMOTE,
    SEARCH_TMDB_FROM, Score, SearchEntry, SearchQuery, SearchResults, SearchTitle, TmdbSearch,
    TmdbUnavailable,
};
use tern_library::search::{Index, Query};
use tern_library::store::meta::PictureRef;
use tern_library::store::ratings::InLibrary;
use tern_library::store::{Library, SearchTarget};
use tern_library::tmdb::api::{Context, SearchRecord, read_search_multi};
use tern_library::tmdb::fetch::{BACKOFF_429, MIN_GAP};
use tern_library::tmdb::http::{NetError, Transport};

use super::fetcher::FetchShared;
use super::{LibraryNote, Notify};
use crate::api::library as conv;

/// A journal line of the search's: a query only by its length, never its text (the tests
/// read every line said: [`SAID`]).
macro_rules! say {
    ($($arg:tt)*) => {{
        let line = format!($($arg)*);
        #[cfg(test)]
        if let Ok(mut said) = SAID.lock() {
            said.push(line.clone());
        }
        log!("{line}");
    }};
}

/// Every line the search said, in tests.
#[cfg(test)]
pub(super) static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The index is made again, once the store changed, when it is this old (and after an
/// answer, never before one).
pub(super) const INDEX_FRESH: Duration = Duration::from_secs(5);
/// TMDB found unreachable: searches are answered so at once, nothing asked, this long.
pub(crate) const SEARCH_RETRY: Duration = Duration::from_secs(10);
/// The longest a `429` keeps the search from asking TMDB (a longer `Retry-After` is held
/// to it).
const MAX_WAIT_429: Duration = Duration::from_secs(30);
/// The shortest: a `Retry-After: 0` never makes the search ask again at once.
const MIN_WAIT_429: Duration = Duration::from_secs(1);
/// A query TMDB answers `429` this many times is given up (told unreachable).
const TRIES_429: u8 = 3;

/// Why TMDB's answer didn't come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NetFail {
    /// `401`: the key refused.
    KeyRefused,
    /// No answer, a server's error, or one that can't be read.
    Unreachable,
    /// `429`: asked again after this.
    RateLimited(Duration),
    /// Another `4xx`: TMDB won't answer this query (none of its titles for it); the next
    /// query is asked as usual.
    Rejected,
}

/// A query waiting for TMDB: its id, its folded text (its key) and the text as typed (what
/// is sent), when it is due, and how many `429`s TMDB answered it.
struct Latest {
    id: QueryId,
    key: String,
    text: String,
    due: Instant,
    limited: u8,
}

/// An answer the machine gives: to the query `id`, TMDB's half as `tmdb` says, with its
/// titles when it has them.
#[derive(Debug, PartialEq)]
pub(super) struct Told<R> {
    pub(super) id: QueryId,
    pub(super) tmdb: TmdbSearch,
    pub(super) remote: Option<Arc<Vec<R>>>,
}

/// When TMDB is asked and what is kept of its answers (the module's comment). `R` is a
/// title TMDB found.
pub(super) struct Machine<R> {
    wait: Duration,
    retry: Duration,
    latest: Option<Latest>,
    /// The key of the query TMDB is being asked.
    in_flight: Option<String>,
    /// The answers kept, the latest used first.
    kept: VecDeque<(String, Arc<Vec<R>>)>,
    refused: bool,
    unreachable_until: Option<Instant>,
    not_before: Option<Instant>,
}

impl<R> Machine<R> {
    pub(super) fn new(wait: Duration, retry: Duration) -> Machine<R> {
        Machine {
            wait,
            retry,
            latest: None,
            in_flight: None,
            kept: VecDeque::new(),
            refused: false,
            unreachable_until: None,
            not_before: None,
        }
    }

    /// The settings changed: what was kept and learnt goes (the query waiting stays, asked
    /// with the new ones).
    pub(super) fn reset(&mut self) {
        self.kept.clear();
        self.refused = false;
        self.unreachable_until = None;
        self.not_before = None;
    }

    /// A search, at `now`, of `text` (none: no word in it), TMDB askable or why not: where
    /// TMDB's half stands for the first answer, with TMDB's titles when kept. Any query
    /// waiting before is superseded.
    pub(super) fn query(
        &mut self,
        id: QueryId,
        query: Option<&Query>,
        text: &str,
        tmdb: Result<(), TmdbUnavailable>,
        now: Instant,
    ) -> Told<R> {
        self.latest = None;
        let told = |tmdb, remote| Told { id, tmdb, remote };
        let Some(q) = query else {
            return told(TmdbSearch::TooShort, None);
        };
        if text.trim().chars().count() < SEARCH_TMDB_FROM {
            return told(TmdbSearch::TooShort, None);
        }
        if let Err(why) = tmdb {
            return told(TmdbSearch::Unavailable(why), None);
        }
        if self.refused {
            return told(TmdbSearch::Unavailable(TmdbUnavailable::KeyRefused), None);
        }
        if self.unreachable_until.is_some_and(|u| now < u) {
            return told(TmdbSearch::Unavailable(TmdbUnavailable::Unreachable), None);
        }
        if let Some(at) = self.kept.iter().position(|(k, _)| k == q.key())
            && let Some(hit) = self.kept.remove(at)
        {
            let remote = hit.1.clone();
            self.kept.push_front(hit);
            return told(TmdbSearch::Done, Some(remote));
        }
        self.latest = Some(Latest {
            id,
            key: q.key().to_string(),
            text: text.trim().to_string(),
            due: now + self.wait,
            limited: 0,
        });
        told(TmdbSearch::Pending, None)
    }

    /// The query to ask TMDB now, if one is due and none is in flight: its key and its text.
    pub(super) fn poll(&mut self, now: Instant) -> Option<(String, String)> {
        if self.in_flight.is_some() || self.not_before.is_some_and(|n| now < n) {
            return None;
        }
        let l = self.latest.as_ref().filter(|l| l.due <= now)?;
        self.in_flight = Some(l.key.clone());
        Some((l.key.clone(), l.text.clone()))
    }

    /// When [`Machine::poll`] has something to ask, if it waits for a time.
    pub(super) fn deadline(&self) -> Option<Instant> {
        if self.in_flight.is_some() {
            return None;
        }
        let l = self.latest.as_ref()?;
        Some(self.not_before.map_or(l.due, |n| n.max(l.due)))
    }

    /// TMDB's answer to the query `key` (the one in flight), at `now`: kept, and told when
    /// it answers the latest query (an answer to an older one is only kept). A failure is
    /// the latest query's too, but a query refused, which is that query's only, and a `429`,
    /// which waits (the latest asked again after it, given up after [`TRIES_429`] of its
    /// own).
    pub(super) fn answered(
        &mut self,
        key: &str,
        got: Result<Vec<R>, NetFail>,
        now: Instant,
    ) -> Option<Told<R>> {
        self.in_flight = None;
        let latest = |m: &mut Machine<R>, tmdb, remote| {
            m.latest.take().map(|l| Told {
                id: l.id,
                tmdb,
                remote,
            })
        };
        match got {
            Ok(found) => {
                let found = Arc::new(found);
                self.kept.retain(|(k, _)| k != key);
                self.kept.push_front((key.to_string(), found.clone()));
                self.kept.truncate(SEARCH_KEPT);
                if self.latest.as_ref().is_some_and(|l| l.key == key) {
                    return latest(self, TmdbSearch::Done, Some(found));
                }
                None
            }
            Err(NetFail::KeyRefused) => {
                self.refused = true;
                let why = TmdbSearch::Unavailable(TmdbUnavailable::KeyRefused);
                latest(self, why, None)
            }
            Err(NetFail::Unreachable) => {
                self.unreachable_until = Some(now + self.retry);
                let why = TmdbSearch::Unavailable(TmdbUnavailable::Unreachable);
                latest(self, why, None)
            }
            Err(NetFail::Rejected) => {
                if self.latest.as_ref().is_some_and(|l| l.key == key) {
                    return latest(self, TmdbSearch::Done, Some(Arc::new(Vec::new())));
                }
                None
            }
            Err(NetFail::RateLimited(d)) => {
                self.not_before = Some(now + d.clamp(MIN_WAIT_429, MAX_WAIT_429));
                let l = self.latest.as_mut().filter(|l| l.key == key)?;
                l.limited += 1;
                if l.limited < TRIES_429 {
                    return None;
                }
                say!("library: search: TMDB asked to wait {TRIES_429} times: given up");
                let why = TmdbSearch::Unavailable(TmdbUnavailable::Unreachable);
                latest(self, why, None)
            }
        }
    }
}

/// What the loop and the TMDB request's thread hand the search thread.
#[derive(Default)]
struct SearchWish {
    /// The latest search not yet taken (a newer one replaces it: it is never answered).
    query: Option<(QueryId, SearchQuery)>,
    /// TMDB's answer to the query in flight (its key).
    net: Option<(String, Result<Vec<SearchRecord>, NetFail>)>,
    stop: bool,
}

/// The search thread's way in.
#[derive(Default)]
pub(super) struct SearchShared {
    wish: Mutex<SearchWish>,
    changed: Condvar,
}

impl SearchShared {
    fn lock(&self) -> std::sync::MutexGuard<'_, SearchWish> {
        self.wish.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set(&self, f: impl FnOnce(&mut SearchWish)) {
        f(&mut self.lock());
        self.changed.notify_all();
    }

    /// A UI's search: it supersedes any not yet taken. Never waits, never full.
    pub(super) fn ask(&self, id: QueryId, query: SearchQuery) {
        self.set(|w| w.query = Some((id, query)));
    }

    pub(super) fn stop(&self) {
        self.set(|w| w.stop = true);
    }

    fn net_done(&self, key: String, got: Result<Vec<SearchRecord>, NetFail>) {
        self.set(|w| w.net = Some((key, got)));
    }
}

/// A request for the TMDB thread: the query's key, its text, what TMDB is asked with.
struct NetJob {
    key: String,
    text: String,
    ctx: Context,
}

/// The TMDB request's thread: one search at a time, paced, its answer handed back.
pub(super) struct NetThread {
    pub(super) transport: Box<dyn Transport>,
    pub(super) shared: Arc<SearchShared>,
}

impl NetThread {
    fn run(mut self, jobs: Receiver<NetJob>) {
        let mut last: Option<Instant> = None;
        for job in jobs {
            if let Some(l) = last {
                let wait = (l + MIN_GAP).saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            last = Some(Instant::now());
            let got = self.ask(&job);
            self.shared.net_done(job.key, got);
        }
    }

    fn ask(&mut self, job: &NetJob) -> Result<Vec<SearchRecord>, NetFail> {
        let req = job.ctx.search_multi(&job.text);
        let chars = job.text.chars().count();
        match self.transport.get(&req) {
            Ok(r) if r.status == 200 => read_search_multi(&r.body, &job.ctx).map_err(|e| {
                say!("library: search ({chars} characters): TMDB's answer unread: {e}");
                NetFail::Unreachable
            }),
            Ok(r) if r.status == 401 => {
                say!("library: search: TMDB refused the key");
                Err(NetFail::KeyRefused)
            }
            // said once, if the query is given up ([`Machine::answered`])
            Ok(r) if r.status == 429 => {
                Err(NetFail::RateLimited(r.retry_after.unwrap_or(BACKOFF_429)))
            }
            Ok(r) if (400..500).contains(&r.status) => {
                say!(
                    "library: search ({chars} characters): TMDB refused the query ({})",
                    r.status
                );
                Err(NetFail::Rejected)
            }
            Ok(r) => {
                say!(
                    "library: search ({chars} characters): TMDB answered {}",
                    r.status
                );
                Err(NetFail::Unreachable)
            }
            Err(e) => {
                say!("library: search: TMDB unreachable ({})", net_kind(&e));
                Err(NetFail::Unreachable)
            }
        }
    }
}

/// A network failure in a few words, nothing of the request in them.
fn net_kind(e: &NetError) -> &'static str {
    match e {
        NetError::Connect(_) => "no connection",
        NetError::Timeout => "timed out",
        NetError::TooLarge => "too large an answer",
        NetError::BadResponse(_) => "not HTTP",
        NetError::Redirect => "redirected elsewhere",
        NetError::Refused => "a host not TMDB's",
        NetError::Io(_) => "the connection failed",
    }
}

/// The library's titles found, as the loop and a UI need them: the items, and the films'
/// files (for the loop).
struct Found {
    items: Vec<Item>,
    files: Vec<(ItemId, PathBuf)>,
}

impl Found {
    fn has(&self, id: ItemId) -> bool {
        self.items.iter().any(|i| i.id == id)
    }
}

/// The index and when it was made, with the store's version then.
struct Made {
    index: Index<SearchTarget>,
    at: Instant,
    version: i64,
}

/// The search thread (the module's comment).
pub(super) struct SearchThread {
    pub(super) path: PathBuf,
    pub(super) transport: Option<Box<dyn Transport>>,
    pub(super) notify: Notify,
    pub(super) shared: Arc<SearchShared>,
    pub(super) fetch: Arc<FetchShared>,
    pub(super) wait: Duration,
    pub(super) retry: Duration,
}

/// The search thread's state between two wake-ups.
struct Run {
    lib: Option<Library>,
    made: Option<Made>,
    machine: Machine<SearchRecord>,
    net: Option<SyncSender<NetJob>>,
    /// The latest query's own titles, for its answer once TMDB's come.
    local: Option<(QueryId, Found)>,
    /// The settings' generation the machine's kept answers are of.
    generation: Option<u64>,
}

impl SearchThread {
    /// Waits for the worker's store (as the other threads do), then answers searches until
    /// stopped. Its TMDB thread is started here and ends with it.
    pub(super) fn run(self, ready: Receiver<bool>) {
        let lib = if ready.recv().unwrap_or(false) {
            super::open(&self.path)
        } else {
            None
        };
        let (net, worker) = match self.transport {
            Some(transport) => {
                let (tx, rx) = mpsc::sync_channel::<NetJob>(1);
                let t = NetThread {
                    transport,
                    shared: self.shared.clone(),
                };
                match crate::threads::spawn("library-search-tmdb", move || t.run(rx)) {
                    Ok(h) => (Some(tx), Some(h)),
                    Err(e) => {
                        say!("library: search: no thread for TMDB: {e}");
                        (None, None)
                    }
                }
            }
            None => (None, None),
        };
        let mut run = Run {
            lib,
            made: None,
            machine: Machine::new(self.wait, self.retry),
            net,
            local: None,
            generation: None,
        };
        let me = Searcher {
            notify: self.notify,
            shared: self.shared,
            fetch: self.fetch,
        };
        me.serve(&mut run);
        // the TMDB thread ends with its queue (a request in flight is bounded by its
        // timeout: left to end on its own)
        drop(run.net.take());
        if let Some(h) = worker {
            super::join_within(h, super::SCANNER_PATIENCE, "search's TMDB thread");
        }
    }
}

/// The search thread's ways out.
struct Searcher {
    notify: Notify,
    shared: Arc<SearchShared>,
    fetch: Arc<FetchShared>,
}

impl Searcher {
    fn serve(&self, run: &mut Run) {
        loop {
            let (query, net) = {
                let mut w = self.shared.lock();
                loop {
                    if w.stop {
                        return;
                    }
                    if w.query.is_some() || w.net.is_some() {
                        break;
                    }
                    let now = Instant::now();
                    match run.machine.deadline() {
                        Some(d) if d <= now => break,
                        Some(d) => {
                            w = self
                                .shared
                                .changed
                                .wait_timeout(w, d - now)
                                .map(|(g, _)| g)
                                .unwrap_or_else(|p| p.into_inner().0);
                        }
                        None => {
                            w = self
                                .shared
                                .changed
                                .wait(w)
                                .unwrap_or_else(|p| p.into_inner());
                        }
                    }
                }
                (w.query.take(), w.net.take())
            };
            // the newer query first: an answer it supersedes isn't told
            if let Some((id, query)) = query {
                self.search(run, id, &query);
            }
            if let Some((key, got)) = net {
                self.answered(run, &key, got);
            }
            self.ask_tmdb(run);
            // after the answers: the index made again if the store changed meanwhile
            self.refresh(run, false);
        }
    }

    /// Whether TMDB can be asked now (the settings, the thread), the machine reset when the
    /// settings changed.
    fn tmdb(&self, run: &mut Run) -> Result<Context, TmdbUnavailable> {
        let (ctx, generation) = self.fetch.search_context()?;
        if run.generation != Some(generation) {
            if run.generation.is_some() {
                run.machine.reset();
            }
            run.generation = Some(generation);
        }
        if run.net.is_none() {
            return Err(TmdbUnavailable::Unreachable);
        }
        Ok(ctx)
    }

    fn search(&self, run: &mut Run, id: QueryId, query: &SearchQuery) {
        let started = Instant::now();
        if run.lib.is_none() {
            run.machine.query(id, None, "", Ok(()), started);
            run.local = None;
            return self.tell(id, Err(LibraryError::NoLibrary), Vec::new());
        }
        let q = Query::new(query.as_str());
        let tmdb = self.tmdb(run).map(|_| ());
        let told = run
            .machine
            .query(id, q.as_ref(), query.as_str(), tmdb, started);
        if q.is_some() && run.made.is_none() {
            self.refresh(run, true);
        }
        let found = match q.as_ref() {
            Some(q) => self.local(run, q),
            None => Ok(Found {
                items: Vec::new(),
                files: Vec::new(),
            }),
        };
        let found = match found {
            Ok(f) => f,
            Err(e) => {
                run.local = None;
                return self.tell(id, Err(e), Vec::new());
            }
        };
        let pending = told.tmdb == TmdbSearch::Pending;
        let (results, files) = self.merge(run, &found, told.tmdb, told.remote.as_deref());
        run.local = pending.then_some((id, found));
        let took = started.elapsed();
        if took > Duration::from_millis(50) {
            say!(
                "library: search ({} characters) answered in {} ms",
                query.chars(),
                took.as_millis()
            );
        }
        self.tell(id, Ok(results), files);
    }

    /// The library's titles `q` finds, at most [`SEARCH_LOCAL`], as items.
    fn local(&self, run: &mut Run, q: &Query) -> Result<Found, LibraryError> {
        let (Some(lib), Some(made)) = (run.lib.as_mut(), run.made.as_ref()) else {
            return Err(LibraryError::NoLibrary);
        };
        let mut found = Found {
            items: Vec::new(),
            files: Vec::new(),
        };
        // a title gone since the index was made is left out
        let shown = lib.shown_collections().map_err(|e| conv::error(&e))?;
        for target in made.index.find(q, SEARCH_LOCAL) {
            add_title(lib, &shown, &mut found, &[], target)?;
        }
        Ok(found)
    }

    /// The whole list: the library's titles, then TMDB's (those the library has as its
    /// entries, after its own, never twice), and the films' files of it.
    fn merge(
        &self,
        run: &mut Run,
        local: &Found,
        tmdb: TmdbSearch,
        remote: Option<&Vec<SearchRecord>>,
    ) -> (SearchResults, Vec<(ItemId, PathBuf)>) {
        let mut entries: Vec<SearchEntry> = local
            .items
            .iter()
            .cloned()
            .map(SearchEntry::Local)
            .collect();
        let mut files = local.files.clone();
        let (Some(remote), Some(lib)) = (remote, run.lib.as_mut()) else {
            return (SearchResults { entries, tmdb }, files);
        };
        let mut extra = Found {
            items: Vec::new(),
            files: Vec::new(),
        };
        let mut titles = Vec::new();
        let mut pictures = Vec::new();
        let mut shown = None;
        for r in remote {
            let in_library = match lib.in_library(r.kind, r.title.tmdb) {
                Ok(found) => found,
                Err(e) => {
                    say!("library: search: the store failed: {e}");
                    None
                }
            };
            if let Some(own) = in_library {
                let (target, id) = match own {
                    InLibrary::Film(f) => (SearchTarget::Film(f), conv::item_id(f)),
                    InLibrary::Show(g) => (SearchTarget::Show(g), conv::show_item_id(g)),
                };
                if !local.has(id) && !extra.has(id) {
                    // the collections shown read once for the answer
                    if shown.is_none() {
                        shown = lib.shown_collections().ok();
                    }
                    if let Some(shown) = shown.as_ref() {
                        let _ = add_title(lib, shown, &mut extra, &[local], target);
                    }
                }
                continue;
            }
            if titles.len() < SEARCH_REMOTE
                && let Some(t) = remote_title(lib, r, &mut pictures)
            {
                titles.push(t);
            }
        }
        if !pictures.is_empty() {
            self.fetch.searched(pictures);
        }
        entries.extend(extra.items.into_iter().map(SearchEntry::Local));
        files.extend(extra.files);
        entries.extend(titles.into_iter().map(SearchEntry::Remote));
        (SearchResults { entries, tmdb }, files)
    }

    /// TMDB asked the query that is due, if any.
    fn ask_tmdb(&self, run: &mut Run) {
        let now = Instant::now();
        let Some((key, text)) = run.machine.poll(now) else {
            return;
        };
        let job = match (self.tmdb(run), run.net.as_ref()) {
            (Ok(ctx), Some(net)) => net.try_send(NetJob {
                key: key.clone(),
                text,
                ctx,
            }),
            (Err(why), _) => {
                let fail = match why {
                    TmdbUnavailable::KeyRefused => NetFail::KeyRefused,
                    TmdbUnavailable::NoKey | TmdbUnavailable::Unreachable => NetFail::Unreachable,
                };
                return self.answered(run, &key, Err(fail));
            }
            (Ok(_), None) => return self.answered(run, &key, Err(NetFail::Unreachable)),
        };
        match job {
            Ok(()) => {}
            // one at a time: the queue of one is never full while none is in flight
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.answered(run, &key, Err(NetFail::Unreachable));
            }
        }
    }

    /// TMDB's answer to `key`: told with the latest query's own titles when it is its.
    fn answered(&self, run: &mut Run, key: &str, got: Result<Vec<SearchRecord>, NetFail>) {
        let Some(told) = run.machine.answered(key, got, Instant::now()) else {
            return;
        };
        let local = match run.local.take() {
            Some((id, found)) if id == told.id => found,
            _ => Found {
                items: Vec::new(),
                files: Vec::new(),
            },
        };
        let (results, files) = self.merge(run, &local, told.tmdb, told.remote.as_deref());
        self.tell(told.id, Ok(results), files);
    }

    /// The index made (again): at once when `now`, else when the store changed and it is
    /// [`INDEX_FRESH`] old.
    fn refresh(&self, run: &mut Run, now: bool) {
        let Some(lib) = run.lib.as_mut() else {
            return;
        };
        let version = match lib.data_version() {
            Ok(v) => v,
            Err(e) => {
                say!("library: search: the store failed: {e}");
                return;
            }
        };
        let due = match &run.made {
            None => now,
            Some(m) => now || (m.version != version && m.at.elapsed() >= INDEX_FRESH),
        };
        if !due {
            return;
        }
        match lib.search_keys() {
            Ok(keys) => {
                let index = Index::new(keys.into_iter().map(|k| (k.target, k.names, k.year)));
                run.made = Some(Made {
                    index,
                    at: Instant::now(),
                    version,
                });
            }
            Err(e) => say!("library: search: the store failed: {e}"),
        }
    }

    fn tell(
        &self,
        id: QueryId,
        results: Result<SearchResults, LibraryError>,
        files: Vec<(ItemId, PathBuf)>,
    ) {
        (self.notify)(LibraryNote::Event(
            LibraryEvent::Search { id, results },
            files,
        ));
    }
}

/// The library's title `target` added to `found` as its item (a film's file with it), unless
/// `found` or `before` has it already; one gone (or missing) is left out. A film comes as the
/// rows show it (the API's comment, "Versions and collections"): its version that stands for
/// it, or its shown collection's entry (of `shown`, read once per answer) in its place.
fn add_title(
    lib: &mut Library,
    shown: &tern_library::store::films::Shown,
    found: &mut Found,
    before: &[&Found],
    target: SearchTarget,
) -> Result<(), LibraryError> {
    match target {
        SearchTarget::Film(f) => {
            for e in lib.film_entries(shown, &[f]).map_err(|e| conv::error(&e))? {
                let api = conv::entry(&e);
                if found.has(api.id) || before.iter().any(|b| b.has(api.id)) {
                    continue;
                }
                if let tern_library::store::films::Entry::Film(i) = &e {
                    found.files.push((conv::item_id(i.file), i.path.clone()));
                }
                found.items.push(api);
            }
        }
        SearchTarget::Show(g) => {
            if let Some(show) = lib.show(g).map_err(|e| conv::error(&e))? {
                found.items.push(conv::show_item(&show));
            }
        }
    }
    Ok(())
}

/// One of TMDB's titles for a UI: its pictures' rows made (fetched when a UI asks for them,
/// and added to `pictures`), its ratings as kept on the box.
fn remote_title(
    lib: &mut Library,
    r: &SearchRecord,
    pictures: &mut Vec<tern_library::store::meta::PictureId>,
) -> Option<SearchTitle> {
    let tmdb_id = u64::try_from(r.title.tmdb).ok()?;
    let mut picture = |p: &Option<PictureRef>| -> Option<tern_api::library::PictureId> {
        let p = p.as_ref()?;
        match lib.picture_rows(std::slice::from_ref(p)) {
            Ok(ids) => {
                let id = *ids.first()?;
                pictures.push(id);
                Some(conv::picture_id(id))
            }
            Err(e) => {
                say!("library: search: the store failed: {e}");
                None
            }
        }
    };
    let poster = picture(&r.title.poster);
    let backdrop = picture(&r.title.backdrop);
    let ratings = match lib.ratings_of(r.kind, r.title.tmdb) {
        Ok(Some(kept)) => conv::ratings(&kept),
        Ok(None) | Err(_) => tern_api::library::Ratings::default(),
    };
    Some(SearchTitle {
        kind: conv::api_title_kind(r.kind),
        tmdb_id,
        title: r.title.title.clone(),
        original_title: r.original_title.clone(),
        year: r.title.year,
        overview: r.title.overview.clone(),
        poster,
        backdrop,
        ratings,
        tmdb_vote: r.vote.map(|(value, votes)| Score {
            value,
            votes: Some(votes),
        }),
    })
}

#[cfg(test)]
mod tests;
