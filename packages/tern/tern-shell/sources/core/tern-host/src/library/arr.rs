// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The requests to the user's Radarr and Sonarr on a thread of their own, `library-arr`
//! (`tern_api::library`'s comment, "Requests to Radarr and Sonarr";
//! docs/decisions/0015-requests-to-radarr-and-sonarr.md), so the loop never waits on the
//! LAN: one job at a time from a short queue ([`ARR_JOBS`]), each a chain of calls to one
//! instance (`tern_library::arr`), each call within 10 s. A `RequestTitle` while another
//! waits or runs is answered `Busy` at once; an `ArrStatus` waits its turn.
//!
//! The settings (`tern_core::prefs::ArrPrefs`) come from the loop at start and at each
//! change ([`ArrShared::set_prefs`]); a job takes them as they are when it starts. A show
//! needs its TVDB id, asked of TMDB with the library's key and transport (the store keeps
//! none for a title not in the library).
//!
//! **What they tell** (docs/decisions/0016-radarr-and-sonarr-tell-tern.md, the catch-up,
//! read-only): while an instance is set up, its history since the last row handled at start,
//! at wake (the wall clock gone ahead of the monotonic one: the box slept) and every
//! [`ArrTiming::catch_up`]; its titles at start and every [`ArrTiming::titles`]. Each a step
//! of its own between the jobs, which go first: a `RequestTitle` waits one call at most.
//! What they told goes to the scanner's queue (`super::Shared::tell`), which carries it out
//! ([`super::told`]). The place in each history (the last row's time and id, and which
//! instance: a digest of its URL) is kept in the store's `state` ([`STATE_KEYS`]); the first
//! time it is now: nothing of the history before it is replayed. The store is opened once
//! the worker has it ready.
//!
//! The journal gets a line for each request: what kind and how it ended, and for a failure
//! the instance's host and port; for the catch-up, how many events, and a failure once until
//! it answers again. Never the key, the URL's base path, a title, an id, a path or an
//! instance's message (the tests read every line said: [`SAID`]). Nothing is written to the
//! box's files (but the store's `state`) or a share.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tern_api::library::{
    ArrApp, ArrState, HookAction, HookFailure, Kind, LibraryError, LibraryEvent, LibraryRequest,
    QueryId, RequestError, RequestOutcome,
};
use tern_core::prefs::{ArrInstance, ArrPrefs, ArrUrl};
use tern_library::arr::events::{ArrEvent, Cursor};
use tern_library::arr::http::ArrTransport;
use tern_library::arr::{self, Fail, Outcome, Service, Status};
use tern_library::store::{Library, TOLD_KEYS};
use tern_library::tmdb::http::Transport;

use super::fetcher::FetchShared;
use super::told::{ArrTiming, Tell};
use super::{LibraryNote, Notify, WallClock};

/// The store's `state` keys of the instances' places in their histories.
const STATE_KEYS: [(Service, &str); 2] = [
    (Service::Radarr, TOLD_KEYS[0]),
    (Service::Sonarr, TOLD_KEYS[1]),
];
/// The wall clock gone ahead of the monotonic one by more than this: the box slept.
const SLEPT: i64 = 90;
/// The longest the thread waits without looking at the clocks (while an instance is set up).
const TICK: Duration = Duration::from_secs(60);
/// The store not ready yet: the catch-up tried again after this.
const NOT_READY: Duration = Duration::from_secs(2);

/// A journal line of the requests' (the tests read every line said: [`SAID`]).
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

/// Every line the requests' thread said, in tests.
#[cfg(test)]
pub(super) static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Jobs waiting for the thread at most (past it: `Busy`).
pub(crate) const ARR_JOBS: usize = 4;

/// Makes the HTTP to one instance (the LAN's on the box; a test's stand-in).
pub(crate) type MakeArr = Arc<dyn Fn(Service, ArrUrl, &str) -> Box<dyn ArrTransport> + Send + Sync>;

/// The box's: TCP, and TLS checked against the image's CA bundle.
pub(crate) fn box_arr() -> MakeArr {
    Arc::new(|_, url, key| {
        tern_library::arr::http::box_transport(
            url,
            key,
            std::path::Path::new(tern_library::tmdb::CA_FILE),
        )
    })
}

/// A job for the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Request {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
    },
    Status {
        id: QueryId,
    },
    /// A notification entry's preview, install or removal (ADR-0016).
    Hook {
        id: QueryId,
        app: ArrApp,
        action: HookJob,
    },
}

/// What a hook job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HookJob {
    Preview,
    Install,
    Remove,
}

#[derive(Debug, Default)]
struct Wish {
    prefs: ArrPrefs,
    jobs: VecDeque<Job>,
    /// A `RequestTitle` waits or runs.
    requesting: bool,
    /// A hook request waits or runs.
    hooking: bool,
    stop: bool,
}

/// What the loop and the thread share.
#[derive(Debug, Default)]
pub(crate) struct ArrShared {
    wish: Mutex<Wish>,
    changed: Condvar,
}

impl ArrShared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The settings from now on.
    pub(super) fn set_prefs(&self, prefs: ArrPrefs) {
        self.lock().prefs = prefs;
        self.changed.notify_all();
    }

    /// A UI's `RequestTitle` or `ArrStatus` for the thread: `Busy` while a `RequestTitle`
    /// waits or runs (for another one), or when [`ARR_JOBS`] wait. Anything else isn't the
    /// thread's: refused `NoLibrary` (never asked so).
    pub(super) fn ask(&self, r: &LibraryRequest) -> Result<(), LibraryError> {
        let job = match *r {
            LibraryRequest::RequestTitle { id, kind, tmdb_id } => {
                Job::Request { id, kind, tmdb_id }
            }
            LibraryRequest::ArrStatus { id } => Job::Status { id },
            LibraryRequest::ArrHookPreview { id, app } => Job::Hook {
                id,
                app,
                action: HookJob::Preview,
            },
            LibraryRequest::ArrHookInstall { id, app } => Job::Hook {
                id,
                app,
                action: HookJob::Install,
            },
            LibraryRequest::ArrHookRemove { id, app } => Job::Hook {
                id,
                app,
                action: HookJob::Remove,
            },
            _ => return Err(LibraryError::NoLibrary),
        };
        let mut w = self.lock();
        if w.stop {
            return Err(LibraryError::NoLibrary);
        }
        let request = matches!(job, Job::Request { .. });
        let hook = matches!(job, Job::Hook { .. });
        if (request && w.requesting) || (hook && w.hooking) || w.jobs.len() >= ARR_JOBS {
            return Err(LibraryError::Busy);
        }
        w.requesting |= request;
        w.hooking |= hook;
        w.jobs.push_back(job);
        drop(w);
        self.changed.notify_all();
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.lock().stop = true;
        self.changed.notify_all();
    }

    /// The next job and the settings to do it with, waiting for one until `until` (none:
    /// for ever); the settings alone at `until` or when they change; none once stopped.
    fn next(&self, until: Option<Instant>) -> Next {
        let mut w = self.lock();
        let mut woken = false;
        loop {
            if w.stop {
                return Next::Stop;
            }
            if let Some(job) = w.jobs.pop_front() {
                return Next::Job(job, w.prefs.clone());
            }
            if woken {
                return Next::Idle(w.prefs.clone());
            }
            match until {
                None => {
                    w = self.changed.wait(w).unwrap_or_else(|p| p.into_inner());
                }
                Some(t) => {
                    let left = t.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Next::Idle(w.prefs.clone());
                    }
                    w = self
                        .changed
                        .wait_timeout(w, left)
                        .map(|(g, _)| g)
                        .unwrap_or_else(|p| p.into_inner().0);
                }
            }
            woken = true;
        }
    }

    /// A `RequestTitle` answered: another may come.
    fn requested(&self) {
        self.lock().requesting = false;
    }

    /// A hook request answered: another may come.
    fn hooked(&self) {
        self.lock().hooking = false;
    }
}

/// What the thread is to do next.
enum Next {
    Job(Job, ArrPrefs),
    /// No job: the catch-up's turn, with the settings as they are.
    Idle(ArrPrefs),
    Stop,
}

/// An instance's catch-up.
#[derive(Debug)]
struct Catching {
    /// A digest of its URL: another instance starts afresh.
    digest: String,
    history_at: Instant,
    titles_at: Instant,
    /// Where its history is read to (read from the store the first time).
    cursor: Option<Cursor>,
    /// Its last call failed (said once until it answers again).
    failing: bool,
    /// The history's and the titles' reads failed in a row.
    history_fails: usize,
    titles_fails: usize,
}

/// The requests' thread.
pub(super) struct ArrThread {
    pub(super) shared: Arc<ArrShared>,
    pub(super) make: MakeArr,
    /// TMDB, for a show's TVDB id (none without HTTPS).
    pub(super) tmdb: Option<Box<dyn Transport>>,
    pub(super) fetch: Arc<FetchShared>,
    pub(super) notify: Notify,
    /// The store, for the places in the histories.
    pub(super) path: PathBuf,
    pub(super) wall: WallClock,
    pub(super) timing: ArrTiming,
    /// The scanner's queue, for what the instances told.
    pub(super) library: Arc<super::Shared>,
}

/// The catch-up's own state, beside the thread's parts.
struct CatchUp {
    instances: HashMap<Service, Catching>,
    store: Option<Library>,
    /// Whether the worker has the store ready (none: not said yet).
    ready: Option<bool>,
    /// The clocks when last looked at.
    clocks: (Instant, i64),
    /// Shows' TMDB ids found by their TVDB ids ([`TMDB_OF_TVDB`] at most).
    tmdb_of: HashMap<u32, u32>,
}

/// The TVDB ids whose TMDB ids are kept at most.
const TMDB_OF_TVDB: usize = 1000;

impl ArrThread {
    pub(super) fn run(mut self, ready: Receiver<bool>) {
        let mut c = CatchUp {
            instances: HashMap::new(),
            store: None,
            ready: None,
            clocks: (Instant::now(), (self.wall)()),
            tmdb_of: HashMap::new(),
        };
        let mut prefs = self.shared.lock().prefs.clone();
        loop {
            if self.timing.catch_up.is_some() {
                self.sync(&mut c, &prefs);
                self.woke(&mut c);
            }
            let until = self.until(&c);
            let (job, now_prefs) = match self.shared.next(until) {
                Next::Stop => return,
                Next::Job(job, p) => (Some(job), p),
                Next::Idle(p) => (None, p),
            };
            prefs = now_prefs;
            let Some(job) = job else {
                if self.timing.catch_up.is_some() {
                    self.sync(&mut c, &prefs);
                    self.catch_up(&mut c, &prefs, &ready);
                }
                continue;
            };
            let event = match job {
                Job::Request { id, kind, tmdb_id } => {
                    let result = self.request(&prefs, kind, tmdb_id);
                    self.shared.requested();
                    LibraryEvent::TitleRequested {
                        id,
                        kind,
                        tmdb_id,
                        result,
                    }
                }
                Job::Status { id } => LibraryEvent::ArrStatus {
                    id,
                    radarr: self.status(&prefs.radarr, Service::Radarr),
                    sonarr: self.status(&prefs.sonarr, Service::Sonarr),
                    radarr_hook: None,
                    sonarr_hook: None,
                },
                Job::Hook { id, app, action } => {
                    let event = hook_answer(id, app, action, Err(HookFailure::NotConfigured));
                    self.shared.hooked();
                    event
                }
            };
            (self.notify)(LibraryNote::Event(event, Vec::new()));
        }
    }

    /// The instances set up now: one new (or at another URL) starts its catch-up at once.
    fn sync(&self, c: &mut CatchUp, prefs: &ArrPrefs) {
        for (service, inst) in [
            (Service::Radarr, &prefs.radarr),
            (Service::Sonarr, &prefs.sonarr),
        ] {
            let Some((url, _)) = inst.endpoint() else {
                c.instances.remove(&service);
                continue;
            };
            let d = digest(url);
            if c.instances.get(&service).is_some_and(|i| i.digest == d) {
                continue;
            }
            let now = Instant::now();
            c.instances.insert(
                service,
                Catching {
                    digest: d,
                    history_at: now,
                    titles_at: now,
                    cursor: None,
                    failing: false,
                    history_fails: 0,
                    titles_fails: 0,
                },
            );
        }
    }

    /// The box slept since the clocks were last looked at: each history read at once.
    fn woke(&self, c: &mut CatchUp) {
        let (then, wall_then) = c.clocks;
        let now = Instant::now();
        let wall = (self.wall)();
        let mono = i64::try_from(now.duration_since(then).as_secs()).unwrap_or(i64::MAX);
        if wall.saturating_sub(wall_then).saturating_sub(mono) > SLEPT {
            say!("told: the box woke: the histories are read again");
            for i in c.instances.values_mut() {
                i.history_at = now;
            }
        }
        c.clocks = (now, wall);
    }

    /// When the catch-up has something due next (at most [`TICK`] away, for the clocks);
    /// none without an instance.
    fn until(&self, c: &CatchUp) -> Option<Instant> {
        self.timing.catch_up?;
        let next = c
            .instances
            .values()
            .map(|i| i.history_at.min(i.titles_at))
            .min()?;
        Some(next.min(Instant::now() + TICK))
    }

    /// One step of the catch-up that is due: an instance's history, else its titles.
    fn catch_up(&mut self, c: &mut CatchUp, prefs: &ArrPrefs, ready: &Receiver<bool>) {
        let Some(every) = self.timing.catch_up else {
            return;
        };
        let now = Instant::now();
        let due = c.instances.iter().find_map(|(s, i)| {
            if i.history_at <= now {
                Some((*s, true))
            } else if i.titles_at <= now {
                Some((*s, false))
            } else {
                None
            }
        });
        let Some((service, history)) = due else {
            return;
        };
        let inst = match service {
            Service::Radarr => &prefs.radarr,
            Service::Sonarr => &prefs.sonarr,
        };
        let Some((url, key)) = inst.endpoint() else {
            return;
        };
        if history {
            if !self.store_ready(c, ready) {
                if let Some(i) = c.instances.get_mut(&service) {
                    i.history_at = now + NOT_READY;
                }
                return;
            }
            if let Some(i) = c.instances.get_mut(&service) {
                i.history_at = now + every;
            }
            self.history(c, service, url, key);
        } else {
            if let Some(i) = c.instances.get_mut(&service) {
                i.titles_at = now + self.timing.titles;
            }
            let mut t = (self.make)(service, url.clone(), key);
            match arr::title_list(&mut *t, service) {
                Ok(list) => {
                    answered(c, service);
                    if let Some(i) = c.instances.get_mut(&service) {
                        i.titles_fails = 0;
                    }
                    let n = list.titles.len();
                    if self
                        .library
                        .tell(service, Tell::Titles(list), self.timing.debounce)
                    {
                        say!("told: {}'s titles read: {n}", service.name());
                    }
                }
                Err(f) => {
                    failed(c, service, &*t, &f);
                    if let Some(i) = c.instances.get_mut(&service) {
                        if let Some(wait) = self.timing.failed.get(i.titles_fails) {
                            i.titles_at = now + *wait;
                        }
                        i.titles_fails += 1;
                    }
                }
            }
        }
    }

    /// A Sonarr's event whose show has a TVDB id and no TMDB id given TMDB's, asked of TMDB
    /// (`/3/find`) with the library's key and kept: the file is then matched by it, not by
    /// its name. As it was when TMDB can't be asked or knows none.
    fn with_tmdb(&mut self, c: &mut CatchUp, service: Service, mut e: ArrEvent) -> ArrEvent {
        let title = e.title_mut();
        if service != Service::Sonarr || title.tmdb.is_some() {
            return e;
        }
        let Some(tvdb) = title.tvdb else {
            return e;
        };
        if let Some(id) = c.tmdb_of.get(&tvdb) {
            title.tmdb = Some(*id);
            return e;
        }
        let Some(t) = self.tmdb.as_mut() else {
            return e;
        };
        let Ok((ctx, _)) = self.fetch.search_context() else {
            return e;
        };
        if let Ok(id) = arr::tmdb_of_tvdb(&mut **t, &ctx, tvdb) {
            if c.tmdb_of.len() >= TMDB_OF_TVDB {
                c.tmdb_of.clear();
            }
            c.tmdb_of.insert(tvdb, id);
            title.tmdb = Some(id);
        }
        e
    }

    /// The store opened once the worker has it ready; whether it is.
    fn store_ready(&self, c: &mut CatchUp, ready: &Receiver<bool>) -> bool {
        if c.ready.is_none() {
            match ready.try_recv() {
                Ok(r) => c.ready = Some(r),
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => c.ready = Some(false),
            }
        }
        if c.ready != Some(true) {
            return false;
        }
        if c.store.is_none() {
            c.store = super::open(&self.path);
        }
        c.store.is_some()
    }

    /// An instance's history since its place in it: its events for the scanner, then its
    /// new place kept (not if the scanner's queue was full: read again next time).
    fn history(&mut self, c: &mut CatchUp, service: Service, url: &ArrUrl, key: &str) {
        let key_name = STATE_KEYS
            .iter()
            .find(|(s, _)| *s == service)
            .map(|(_, k)| *k)
            .unwrap_or(TOLD_KEYS[0]);
        let Some(inst) = c.instances.get(&service) else {
            return;
        };
        let d = inst.digest.clone();
        let cursor = match inst.cursor.clone() {
            Some(cur) => cur,
            None => {
                let kept = c
                    .store
                    .as_mut()
                    .and_then(|lib| lib.told_state(key_name).ok().flatten())
                    .and_then(|v| {
                        let (dg, rest) = v.split_once(' ')?;
                        (dg == d).then(|| Cursor::from_text(rest)).flatten()
                    });
                match kept {
                    Some(cur) => cur,
                    None => {
                        // the first time: from now, nothing before replayed
                        let cur = Cursor {
                            date: iso((self.wall)()),
                            id: 0,
                        };
                        keep(c, service, key_name, &d, &cur);
                        return;
                    }
                }
            }
        };
        let mut t = (self.make)(service, url.clone(), key);
        match arr::history(&mut *t, service, &cursor) {
            Ok((events, next)) => {
                answered(c, service);
                if let Some(i) = c.instances.get_mut(&service) {
                    i.history_fails = 0;
                }
                let n = events.len();
                let mut all = true;
                for e in events {
                    let e = self.with_tmdb(c, service, e);
                    if !self
                        .library
                        .tell(service, Tell::Event(e), self.timing.debounce)
                    {
                        all = false;
                        break;
                    }
                }
                if n > 0 {
                    say!("told: {}'s history: {n} event(s)", service.name());
                }
                if !all {
                    say!(
                        "told: {}'s events wait: the library's queue is full",
                        service.name()
                    );
                    return;
                }
                if let Some(next) = next {
                    keep(c, service, key_name, &d, &next);
                }
            }
            Err(f) => {
                failed(c, service, &*t, &f);
                if let Some(i) = c.instances.get_mut(&service) {
                    if let Some(wait) = self.timing.failed.get(i.history_fails) {
                        i.history_at = Instant::now() + *wait;
                    }
                    i.history_fails += 1;
                }
            }
        }
    }

    /// A title asked of its instance.
    fn request(
        &mut self,
        prefs: &ArrPrefs,
        kind: Kind,
        tmdb: u64,
    ) -> Result<RequestOutcome, RequestError> {
        let (inst, service, what) = match kind {
            Kind::Films => (&prefs.radarr, Service::Radarr, "a film"),
            Kind::Shows => (&prefs.sonarr, Service::Sonarr, "a show"),
        };
        let Some((url, key)) = inst.endpoint() else {
            say!(
                "requests: {what} not asked: {} isn't set up",
                service.name()
            );
            return Err(RequestError::NotConfigured);
        };
        let mut t = (self.make)(service, url.clone(), key);
        let result = match kind {
            Kind::Films => arr::add_film(&mut *t, inst, tmdb),
            Kind::Shows => self
                .tvdb(tmdb)
                .and_then(|tvdb| arr::add_show(&mut *t, inst, tvdb)),
        };
        match &result {
            Ok(o) => say!("requests: {what} asked of {}: {o:?}", service.name()),
            Err(f) => say!(
                "requests: {what} asked of {} at {}: {f:?}",
                service.name(),
                t.authority()
            ),
        }
        result.map(outcome).map_err(fail)
    }

    /// A show's TVDB id, asked of TMDB with the library's key.
    fn tvdb(&mut self, tmdb: u64) -> Result<u32, Fail> {
        let Some(t) = self.tmdb.as_mut() else {
            return Err(Fail::Unreachable);
        };
        let Ok((ctx, _)) = self.fetch.search_context() else {
            return Err(Fail::Unreachable);
        };
        arr::tvdb_id(&mut **t, &ctx, tmdb)
    }

    /// Whether one instance answers.
    fn status(&self, inst: &ArrInstance, service: Service) -> ArrState {
        let Some((url, key)) = inst.endpoint() else {
            return ArrState::Off;
        };
        let mut t = (self.make)(service, url.clone(), key);
        let status = arr::status(&mut *t, service);
        match &status {
            Status::Connected(_) | Status::Off => {}
            other => say!(
                "requests: {} at {}: {other:?}",
                service.name(),
                t.authority()
            ),
        }
        match status {
            Status::Off => ArrState::Off,
            Status::Connected(version) => ArrState::Connected { version },
            Status::Unreachable => ArrState::Unreachable,
            Status::KeyRefused => ArrState::KeyRefused,
            Status::Invalid => ArrState::Invalid,
        }
    }
}

fn outcome(o: Outcome) -> RequestOutcome {
    match o {
        Outcome::Added => RequestOutcome::Added,
        Outcome::AlreadyThere => RequestOutcome::AlreadyThere,
    }
}

fn fail(f: Fail) -> RequestError {
    match f {
        Fail::NotConfigured => RequestError::NotConfigured,
        Fail::Unreachable => RequestError::Unreachable,
        Fail::KeyRefused => RequestError::KeyRefused,
        Fail::NoMatch => RequestError::NoMatch,
        Fail::Refused(m) => RequestError::Refused(m),
    }
}

/// A hook job's answer.
fn hook_answer(
    id: QueryId,
    app: ArrApp,
    action: HookJob,
    result: Result<Option<tern_api::library::HookPreview>, HookFailure>,
) -> LibraryEvent {
    match action {
        HookJob::Preview => LibraryEvent::ArrHookPreview {
            id,
            app,
            result: result.and_then(|p| p.ok_or(HookFailure::Unreachable)),
        },
        HookJob::Install | HookJob::Remove => LibraryEvent::ArrHookDone {
            id,
            app,
            action: if action == HookJob::Install {
                HookAction::Install
            } else {
                HookAction::Remove
            },
            result: result.map(|_| ()),
        },
    }
}

/// A hook request answered at once with a library's refusal (`Busy`, no library): its
/// answer; none for another request.
pub(crate) fn hook_refused(r: &LibraryRequest, e: LibraryError) -> Option<LibraryEvent> {
    let failure = match e {
        LibraryError::Busy => HookFailure::Busy,
        LibraryError::Backlog => HookFailure::Backlog,
        LibraryError::NotYet(_)
        | LibraryError::NoLibrary
        | LibraryError::Store { .. }
        | LibraryError::NoSuchItem
        | LibraryError::NoPicture
        | LibraryError::Missing
        | LibraryError::Unreachable
        | LibraryError::Playback(_) => HookFailure::Unreachable,
    };
    let (id, app, action) = match *r {
        LibraryRequest::ArrHookPreview { id, app } => (id, app, HookJob::Preview),
        LibraryRequest::ArrHookInstall { id, app } => (id, app, HookJob::Install),
        LibraryRequest::ArrHookRemove { id, app } => (id, app, HookJob::Remove),
        _ => return None,
    };
    Some(hook_answer(id, app, action, Err(failure)))
}

/// A `RequestTitle` answered at once with a library's refusal (`Busy`, no library): its
/// answer.
pub(crate) fn refused(id: QueryId, kind: Kind, tmdb_id: u64, e: LibraryError) -> LibraryEvent {
    let result = Err(match e {
        LibraryError::Busy => RequestError::Busy,
        LibraryError::Backlog => RequestError::Backlog,
        LibraryError::NotYet(_)
        | LibraryError::NoLibrary
        | LibraryError::Store { .. }
        | LibraryError::NoSuchItem
        | LibraryError::NoPicture
        | LibraryError::Missing
        | LibraryError::Unreachable
        | LibraryError::Playback(_) => RequestError::Unreachable,
    });
    LibraryEvent::TitleRequested {
        id,
        kind,
        tmdb_id,
        result,
    }
}

/// `cursor` kept for `service` in memory and in the store.
fn keep(c: &mut CatchUp, service: Service, key: &str, digest: &str, cursor: &Cursor) {
    if let Some(i) = c.instances.get_mut(&service) {
        i.cursor = Some(cursor.clone());
    }
    if let Some(lib) = c.store.as_mut()
        && let Err(e) = lib.set_told_state(key, &format!("{digest} {}", cursor.to_text()))
    {
        say!(
            "told: {}'s place in its history not kept: {e}",
            service.name()
        );
    }
}

fn answered(c: &mut CatchUp, service: Service) {
    if let Some(i) = c.instances.get_mut(&service)
        && i.failing
    {
        i.failing = false;
        say!("told: {} answers again", service.name());
    }
}

fn failed(c: &mut CatchUp, service: Service, t: &dyn ArrTransport, f: &Fail) {
    if let Some(i) = c.instances.get_mut(&service)
        && !i.failing
    {
        i.failing = true;
        say!(
            "told: {} at {}: {f:?}: tried again later",
            service.name(),
            t.authority()
        );
    }
}

/// A digest of the instance's URL (FNV-1a, 64 bits, in hex): which instance a kept place
/// belongs to, without keeping its address.
fn digest(url: &ArrUrl) -> String {
    let text = format!("{}|{}|{}", url.tls, url.authority(), url.base);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// `secs` since the epoch as ISO 8601 in UTC (`2026-12-18T09:30:00Z`).
fn iso(secs: i64) -> String {
    let (y, m, d) = tern_library::explore::civil(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}
