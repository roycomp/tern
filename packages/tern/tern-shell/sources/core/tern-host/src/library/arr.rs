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
//! After Sonarr's titles, its calendar (`arr::calendar`): when the coming episodes air, kept
//! in the store by the show's TMDB id for Continue's shows that wait for one (a show Sonarr
//! names by its TVDB id alone looked up at TMDB, one a step, [`MAX_AIR_LOOKUPS`] at most
//! each time); TV's Continue is said changed when they did.
//! What they told goes to the scanner's queue (`super::Shared::tell`), which carries it out
//! ([`super::told`]). The place in each history (the last row's time and id, and which
//! instance: a digest of its URL) is kept in the store's `state` ([`STATE_KEYS`]); the first
//! time it is now: nothing of the history before it is replayed. The store is opened once
//! the worker has it ready.
//!
//! **Their notification entries** (ADR-0016, 3 to 5; [`super::hook`]): previewed,
//! installed, updated and removed by the UI's `ArrHook…` requests only, one at a time
//! (another while one waits or runs: `HookFailure::Busy`), as jobs of this thread
//! (`tern_library::arr::hook`); `ArrStatus` reads each entry's state too (GETs only). The
//! thread owns the listener ([`super::hook::Listener`]): started at the thread's start when
//! an entry is kept, for an install, and stopped once none is kept; a port that can't be had
//! is tried again at most once a minute. What the listener heard comes here
//! ([`ArrShared::heard`], at most [`HEARD`]) and goes to the scanner as the catch-up's
//! events (a show's TMDB id found first when only its TVDB id came).
//!
//! **A title's state and an instance's choices** (`ArrTitleState`, `ArrChoices`): jobs of
//! this thread too, GETs only (`tern_library::arr::state`); one of each waits or runs at a
//! time (another meanwhile: `Busy`, the UI asks again), and a `RequestTitle` goes before
//! them in the queue, so a UI asking states never starves a request. A show's TVDB id is
//! asked of TMDB once per run ([`TVDB_OF_TMDB`] kept).
//!
//! **News of a title's state** for the UIs (`LibraryEvent::ArrTitleGone`,
//! `ArrTitleChanged`, by kind and TMDB id): for each event heard or read from the history
//! that names a title's TMDB id (a show's found by its TVDB id first, as for the scanner): a
//! title deleted is gone, a file imported or deleted changes it; and from each reading of an
//! instance's titles against the one before it in this run (none the first time): a title
//! missing is gone, one new or whose file came or went changed ([`MAX_NEWS`] at most each
//! time).
//!
//! The journal gets a line for each request: what kind and how it ended, and for a failure
//! the instance's host and port; for the catch-up, how many events, and a failure once until
//! it answers again. Never the key, the URL's base path, a title, an id, a path or an
//! instance's message (the tests read every line said: [`SAID`]). Nothing is written to the
//! box's files (but the store's `state`, the hooks' state and the titles asked for:
//! [`super::requested`]) or a share.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tern_api::library::{
    ArrApp, ArrSeason, ArrState, EpisodeCount, HookAction, HookChange, HookEvent, HookFailure,
    HookPreview, HookState, InstanceChoices, Kind, LibraryError, LibraryEvent, LibraryRequest,
    MAX_SEASONS, QualityProfile, QueryId, RequestError, RequestOutcome, RootFolder, Row,
    TitleState,
};
use tern_core::prefs::{ArrInstance, ArrPrefs, ArrUrl};
use tern_library::arr::events::{AirTime, ArrEvent, ArrTitle, Cursor};
use tern_library::arr::hook::{self, HookFail, HookKind, HookSetup, Standing};
use tern_library::arr::http::ArrTransport;
use tern_library::arr::seasons::Pick;
use tern_library::arr::state::{self as arr_state, Episodes, Season, State};
use tern_library::arr::{self, Fail, Outcome, Service, Status, TitleList};
use tern_library::store::{Library, TOLD_KEYS};
use tern_library::tmdb::http::Transport;

use super::fetcher::FetchShared;
use super::hook::{AppHook, BoxSide, Hooks, Listener};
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
/// Events the listener heard waiting for the thread at most (past it: dropped, the
/// catch-up reads them later).
pub(crate) const HEARD: usize = 64;
/// A listener's port not had: tried again after this.
const LISTEN_RETRY: Duration = Duration::from_secs(60);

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
#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    Request {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
    },
    /// Some seasons of a show.
    Seasons {
        id: QueryId,
        tmdb_id: u64,
        pick: Pick,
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
    /// A title's state on its instance.
    State {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
    },
    /// An instance's profiles and folders.
    Choices {
        id: QueryId,
        app: ArrApp,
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
    /// A `RequestTitle` or `RequestSeasons` waits or runs.
    requesting: bool,
    /// A hook request waits or runs.
    hooking: bool,
    /// An `ArrTitleState` waits or runs.
    stating: bool,
    /// An `ArrChoices` waits or runs.
    choosing: bool,
    /// What the listener heard ([`HEARD`] at most).
    heard: VecDeque<(Service, ArrEvent)>,
    /// Heard and dropped (the queue full) since last said.
    dropped: usize,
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

    /// A UI's `RequestTitle`, `RequestSeasons`, `ArrStatus`, `ArrHook…`, `ArrTitleState` or
    /// `ArrChoices` for the thread: `Busy` while another of the same (but `ArrStatus`; a
    /// `RequestTitle` and a `RequestSeasons` are the same) waits or runs, or when
    /// [`ARR_JOBS`] wait. A request goes before the states and choices waiting. Anything
    /// else isn't the thread's: refused `NoLibrary` (never asked so).
    pub(super) fn ask(&self, r: &LibraryRequest) -> Result<(), LibraryError> {
        let job = match *r {
            LibraryRequest::RequestTitle { id, kind, tmdb_id } => {
                Job::Request { id, kind, tmdb_id }
            }
            LibraryRequest::RequestSeasons {
                id,
                tmdb_id,
                ref seasons,
            } => Job::Seasons {
                id,
                tmdb_id,
                pick: match seasons.named() {
                    None => Pick::All,
                    Some(list) => Pick::Only(list),
                },
            },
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
            LibraryRequest::ArrTitleState { id, kind, tmdb_id } => Job::State { id, kind, tmdb_id },
            LibraryRequest::ArrChoices { id, app } => Job::Choices { id, app },
            _ => return Err(LibraryError::NoLibrary),
        };
        let mut w = self.lock();
        if w.stop {
            return Err(LibraryError::NoLibrary);
        }
        let request = matches!(job, Job::Request { .. } | Job::Seasons { .. });
        let hook = matches!(job, Job::Hook { .. });
        let state = matches!(job, Job::State { .. });
        let choice = matches!(job, Job::Choices { .. });
        if (request && w.requesting)
            || (hook && w.hooking)
            || (state && w.stating)
            || (choice && w.choosing)
            || w.jobs.len() >= ARR_JOBS
        {
            return Err(LibraryError::Busy);
        }
        w.requesting |= request;
        w.hooking |= hook;
        w.stating |= state;
        w.choosing |= choice;
        let at = if request {
            w.jobs
                .iter()
                .position(|j| matches!(j, Job::State { .. } | Job::Choices { .. }))
                .unwrap_or(w.jobs.len())
        } else {
            w.jobs.len()
        };
        w.jobs.insert(at, job);
        drop(w);
        self.changed.notify_all();
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.lock().stop = true;
        self.changed.notify_all();
    }

    /// What the listener heard from `service`, for the thread (dropped past [`HEARD`]).
    pub(super) fn heard(&self, service: Service, e: ArrEvent) {
        let mut w = self.lock();
        if w.heard.len() >= HEARD {
            w.dropped += 1;
            return;
        }
        w.heard.push_back((service, e));
        drop(w);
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
            if let Some((service, e)) = w.heard.pop_front() {
                let dropped = std::mem::take(&mut w.dropped);
                return Next::Heard(service, e, dropped);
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

    /// A `RequestTitle` or `RequestSeasons` answered: another may come.
    fn requested(&self) {
        self.lock().requesting = false;
    }

    /// A hook request answered: another may come.
    fn hooked(&self) {
        self.lock().hooking = false;
    }

    /// A state answered: another may come.
    fn stated(&self) {
        self.lock().stating = false;
    }

    /// The choices answered: others may be asked.
    fn chosen(&self) {
        self.lock().choosing = false;
    }
}

/// What the thread is to do next.
enum Next {
    Job(Job, ArrPrefs),
    /// An event the listener heard, and how many were dropped before it.
    Heard(Service, ArrEvent, usize),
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
    /// Its titles as last read in this run (for the news; none before the first reading).
    titles: Option<HashMap<TitleKey, bool>>,
    /// Sonarr's calendar, to read or under way.
    air: Air,
}

/// Where the reading of Sonarr's calendar is, a step at a time.
#[derive(Debug, Default)]
enum Air {
    /// Read already (or Radarr's: never).
    #[default]
    Done,
    /// Due, its shows by their ids there.
    Due(HashMap<i64, TitleKey>),
    /// Read: its episodes by their show, and the TVDB ids left to look up.
    Read {
        times: Vec<(TitleKey, AirTime)>,
        ask: Vec<u32>,
    },
}

/// A title of an instance's list, by its TMDB id, else (a show's) its TVDB id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TitleKey {
    Tmdb(u32),
    Tvdb(u32),
}

/// What a reading of an instance's titles changed against the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TitleNews {
    Gone(TitleKey),
    Changed(TitleKey),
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
    /// The box's side of the notification entries.
    pub(super) hook: super::hook::HookConfig,
    pub(super) hooks: Arc<Hooks>,
    /// Shows' TVDB ids found by their TMDB ids ([`TVDB_OF_TMDB`] at most).
    pub(super) tvdb_of: HashMap<u64, u32>,
    /// Shows' seasons as TMDB lists them, and when they were asked ([`SEASONS_OF_TMDB`] at
    /// most), for a show Sonarr hasn't.
    pub(super) seasons_of: HashMap<u64, (Instant, Vec<Season>)>,
    /// The titles asked for through Tern ([`super::requested`]).
    pub(super) asked: Arc<super::requested::Requested>,
}

/// The listener, and when it was last tried.
#[derive(Default)]
struct Listening {
    listener: Option<Listener>,
    tried: Option<Instant>,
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
/// The TMDB ids whose TVDB ids are kept at most.
const TVDB_OF_TMDB: usize = 1000;
/// The shows whose TMDB seasons are kept at most.
const SEASONS_OF_TMDB: usize = 200;
/// A show's TMDB seasons are asked again after this.
const SEASONS_KEPT_FOR: Duration = Duration::from_secs(3600);
/// The shows of a calendar whose TMDB ids are looked up at most (each kept for the run).
const MAX_AIR_LOOKUPS: usize = 50;
/// The news one reading of an instance's titles sends at most (a UI showing another title
/// asks it again when it shows it anyway).
pub(crate) const MAX_NEWS: usize = 50;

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
        *self.hooks.lock() = super::hook::load(&self.hook.state);
        let mut l = Listening::default();
        loop {
            self.listen(&mut l);
            if self.timing.catch_up.is_some() {
                self.sync(&mut c, &prefs);
                self.woke(&mut c);
            }
            let mut until = self.until(&c);
            if l.listener.is_none() && self.hooks.wanted() {
                let again = Instant::now() + LISTEN_RETRY;
                until = Some(until.map_or(again, |u| u.min(again)));
            }
            let (job, now_prefs) = match self.shared.next(until) {
                Next::Stop => return,
                Next::Job(job, p) => (Some(job), p),
                Next::Idle(p) => (None, p),
                Next::Heard(service, e, dropped) => {
                    if dropped > 0 {
                        say!("hooks: {dropped} event(s) dropped: too many at once");
                    }
                    let e = self.with_tmdb(&mut c, service, e);
                    self.news_of(service, &e);
                    if !self
                        .library
                        .tell(service, Tell::Event(e), self.timing.debounce)
                    {
                        say!("hooks: an event dropped: the library's queue is full");
                    }
                    continue;
                }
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
                Job::Seasons { id, tmdb_id, pick } => {
                    let result = self.request_seasons(&prefs, tmdb_id, &pick);
                    if result.is_ok() {
                        self.asked.add(Kind::Shows, tmdb_id, (self.wall)());
                    }
                    self.shared.requested();
                    LibraryEvent::TitleRequested {
                        id,
                        kind: Kind::Shows,
                        tmdb_id,
                        result,
                    }
                }
                Job::Request { id, kind, tmdb_id } => {
                    let result = self.request(&prefs, kind, tmdb_id);
                    // asked for through Tern: an arrival of it says so
                    if result.is_ok() {
                        self.asked.add(kind, tmdb_id, (self.wall)());
                    }
                    self.shared.requested();
                    LibraryEvent::TitleRequested {
                        id,
                        kind,
                        tmdb_id,
                        result,
                    }
                }
                Job::Status { id } => {
                    let (radarr, radarr_hook) = self.status(&prefs.radarr, Service::Radarr, &l);
                    let (sonarr, sonarr_hook) = self.status(&prefs.sonarr, Service::Sonarr, &l);
                    LibraryEvent::ArrStatus {
                        id,
                        radarr,
                        sonarr,
                        radarr_hook,
                        sonarr_hook,
                    }
                }
                Job::Hook { id, app, action } => {
                    let result = self.hook_job(&prefs, app, action, &mut l);
                    self.listen(&mut l);
                    self.shared.hooked();
                    hook_answer(id, app, action, result)
                }
                Job::State { id, kind, tmdb_id } => {
                    let (state, seasons) = self.title_state(&prefs, kind, tmdb_id);
                    self.shared.stated();
                    LibraryEvent::ArrTitleState {
                        id,
                        kind,
                        tmdb_id,
                        state,
                        seasons,
                    }
                }
                Job::Choices { id, app } => {
                    let choices = self.choices(&prefs, app);
                    self.shared.chosen();
                    LibraryEvent::ArrChoices { id, app, choices }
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
                    titles: None,
                    air: Air::Done,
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
            .map(|i| match i.air {
                Air::Due(_) | Air::Read { .. } if c.store.is_some() => Instant::now(),
                Air::Done | Air::Due(_) | Air::Read { .. } => i.history_at.min(i.titles_at),
            })
            .min()?;
        Some(next.min(Instant::now() + TICK))
    }

    /// One step of the catch-up that is due: an instance's history, else its titles, else
    /// Sonarr's calendar.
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
            return self.air(c, prefs);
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
                    self.titles_news(c, service, &list);
                    if service == Service::Sonarr
                        && let Some(i) = c.instances.get_mut(&service)
                    {
                        i.air = Air::Due(
                            list.titles
                                .iter()
                                .filter(|t| t.id > 0)
                                .filter_map(|t| Some((t.id, title_key(t)?)))
                                .collect(),
                        );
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

    /// The next step of Sonarr's calendar, one call at most: read, then its shows' TMDB ids
    /// looked up one by one, then kept in the store. One that fails waits for the next
    /// reading of the titles; what was kept stays.
    fn air(&mut self, c: &mut CatchUp, prefs: &ArrPrefs) {
        // the history's step opens the store
        if c.store.is_none() {
            return;
        }
        let Some(i) = c.instances.get_mut(&Service::Sonarr) else {
            return;
        };
        match std::mem::take(&mut i.air) {
            Air::Done => {}
            Air::Due(shows) => {
                let Some((url, key)) = prefs.sonarr.endpoint() else {
                    return;
                };
                let mut t = (self.make)(Service::Sonarr, url.clone(), key);
                let read = match arr::calendar(&mut *t, (self.wall)()) {
                    Ok(read) => read,
                    Err(f) => return failed(c, Service::Sonarr, &*t, &f),
                };
                answered(c, Service::Sonarr);
                let times: Vec<(TitleKey, AirTime)> = read
                    .into_iter()
                    .filter_map(|a| Some((*shows.get(&a.series)?, a)))
                    .collect();
                let mut ask: Vec<u32> = times
                    .iter()
                    .filter_map(|(k, _)| match k {
                        TitleKey::Tvdb(id) if !c.tmdb_of.contains_key(id) => Some(*id),
                        TitleKey::Tvdb(_) | TitleKey::Tmdb(_) => None,
                    })
                    .collect();
                ask.sort_unstable();
                ask.dedup();
                ask.truncate(MAX_AIR_LOOKUPS);
                if let Some(i) = c.instances.get_mut(&Service::Sonarr) {
                    i.air = Air::Read { times, ask };
                }
            }
            Air::Read { times, mut ask } => {
                if let Some(tvdb) = ask.pop() {
                    let _ = self.tmdb_of(c, tvdb);
                    if let Some(i) = c.instances.get_mut(&Service::Sonarr) {
                        i.air = Air::Read { times, ask };
                    }
                    return;
                }
                let rows: Vec<(i64, u16, u16, i64)> = times
                    .iter()
                    .filter_map(|(k, a)| {
                        let tmdb = match k {
                            TitleKey::Tmdb(id) => *id,
                            TitleKey::Tvdb(id) => *c.tmdb_of.get(id)?,
                        };
                        Some((i64::from(tmdb), a.season, a.episode, a.at))
                    })
                    .collect();
                match c.store.as_mut().map(|lib| lib.put_air_times(&rows)) {
                    Some(Ok(true)) => {
                        say!("told: Sonarr's calendar read: {} episode(s)", rows.len());
                        (self.notify)(LibraryNote::Event(
                            LibraryEvent::RowChanged {
                                row: Row::Continue,
                                kind: Kind::Shows,
                            },
                            Vec::new(),
                        ));
                    }
                    Some(Ok(false)) | None => {}
                    Some(Err(e)) => say!("told: Sonarr's calendar not kept: {e}"),
                }
            }
        }
    }

    /// A show's TMDB id by its TVDB id, asked of TMDB (`/3/find`) with the library's key and
    /// kept; none when TMDB can't be asked or knows none.
    fn tmdb_of(&mut self, c: &mut CatchUp, tvdb: u32) -> Option<u32> {
        if let Some(id) = c.tmdb_of.get(&tvdb) {
            return Some(*id);
        }
        let t = self.tmdb.as_mut()?;
        let (ctx, _) = self.fetch.search_context().ok()?;
        let id = arr::tmdb_of_tvdb(&mut **t, &ctx, tvdb).ok()?;
        if c.tmdb_of.len() >= TMDB_OF_TVDB {
            c.tmdb_of.clear();
        }
        c.tmdb_of.insert(tvdb, id);
        Some(id)
    }

    /// A Sonarr's event whose show has a TVDB id and no TMDB id given TMDB's
    /// ([`Self::tmdb_of`]): the file is then matched by it, not by its name. As it was when
    /// that finds none.
    fn with_tmdb(&mut self, c: &mut CatchUp, service: Service, mut e: ArrEvent) -> ArrEvent {
        let title = e.title_mut();
        if service != Service::Sonarr || title.tmdb.is_some() {
            return e;
        }
        if let Some(tvdb) = title.tvdb {
            title.tmdb = self.tmdb_of(c, tvdb);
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
                    self.news_of(service, &e);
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

    /// The news of an event for the UIs: its title's state changed or gone (the module's
    /// comment); nothing for a rename or a title without a TMDB id.
    fn news_of(&self, service: Service, e: &ArrEvent) {
        let Some(tmdb) = e.title().tmdb else {
            return;
        };
        let kind = kind_of(service);
        let tmdb_id = u64::from(tmdb);
        let event = match e {
            ArrEvent::TitleDeleted { .. } => LibraryEvent::ArrTitleGone { kind, tmdb_id },
            ArrEvent::Imported { .. } | ArrEvent::FileDeleted { .. } => {
                LibraryEvent::ArrTitleChanged { kind, tmdb_id }
            }
            ArrEvent::Renamed { .. } => return,
        };
        (self.notify)(LibraryNote::Event(event, Vec::new()));
    }

    /// The news of an instance's titles read again (the module's comment): kept for the next
    /// reading, its differences from the last told the UIs (a show known by its TVDB id alone
    /// given its TMDB id first; one TMDB doesn't know is left out).
    fn titles_news(&mut self, c: &mut CatchUp, service: Service, list: &TitleList) {
        let now: HashMap<TitleKey, bool> = list
            .titles
            .iter()
            .filter_map(|t| Some((title_key(t)?, t.has_file)))
            .collect();
        let Some(i) = c.instances.get_mut(&service) else {
            return;
        };
        let before = i.titles.replace(now.clone());
        let Some(before) = before else {
            return;
        };
        let news = title_news(&before, &now);
        let kind = kind_of(service);
        for n in news {
            let (TitleNews::Gone(key) | TitleNews::Changed(key)) = n;
            let tmdb = match key {
                TitleKey::Tmdb(id) => Some(id),
                TitleKey::Tvdb(tvdb) => {
                    let e = ArrEvent::TitleDeleted {
                        title: tern_library::arr::events::TitleRef {
                            folder: None,
                            tmdb: None,
                            tvdb: Some(tvdb),
                        },
                        files_deleted: false,
                    };
                    self.with_tmdb(c, service, e).title().tmdb
                }
            };
            let Some(tmdb) = tmdb else {
                continue;
            };
            let tmdb_id = u64::from(tmdb);
            let event = match n {
                TitleNews::Gone(_) => LibraryEvent::ArrTitleGone { kind, tmdb_id },
                TitleNews::Changed(_) => LibraryEvent::ArrTitleChanged { kind, tmdb_id },
            };
            (self.notify)(LibraryNote::Event(event, Vec::new()));
        }
    }

    /// A title's state on its instance (GETs only), and a show's seasons: Sonarr's, else
    /// TMDB's ([`Self::tmdb_seasons`]); none for a film or a failure.
    fn title_state(
        &mut self,
        prefs: &ArrPrefs,
        kind: Kind,
        tmdb: u64,
    ) -> (Result<TitleState, RequestError>, Vec<ArrSeason>) {
        let (inst, service, what) = match kind {
            Kind::Films => (&prefs.radarr, Service::Radarr, "a film's"),
            Kind::Shows => (&prefs.sonarr, Service::Sonarr, "a show's"),
        };
        let Some((url, key)) = inst.endpoint() else {
            return (Err(RequestError::NotConfigured), Vec::new());
        };
        let mut t = (self.make)(service, url.clone(), key);
        let result = match kind {
            Kind::Films => arr_state::film_state(&mut *t, tmdb).map(|s| (s, Vec::new())),
            Kind::Shows => match self.tvdb(tmdb) {
                Ok(tvdb) => arr_state::show(&mut *t, tvdb),
                // TMDB knows no TVDB id of it: no Sonarr has it
                Err(Fail::NoMatch) => Ok((State::NotThere, Vec::new())),
                Err(f) => Err(f),
            },
        };
        let (state, seasons) = match result {
            Ok(r) => r,
            Err(f) => {
                say!(
                    "requests: {what} state on {} at {}: {f:?}",
                    service.name(),
                    t.authority()
                );
                return (Err(fail(f)), Vec::new());
            }
        };
        let seasons = match (kind, &state) {
            (Kind::Shows, State::NotThere) => self
                .tmdb_seasons(tmdb)
                .iter()
                .map(|s| arr_season(s, false))
                .collect(),
            _ => seasons.iter().map(|s| arr_season(s, true)).collect(),
        };
        (Ok(title_state(state)), seasons)
    }

    /// A show's seasons as TMDB lists them (its details), kept for [`SEASONS_KEPT_FOR`]
    /// ([`SEASONS_OF_TMDB`] shows at most); none when TMDB can't be asked.
    fn tmdb_seasons(&mut self, tmdb: u64) -> Vec<Season> {
        if let Some((at, kept)) = self.seasons_of.get(&tmdb)
            && at.elapsed() < SEASONS_KEPT_FOR
        {
            return kept.clone();
        }
        let Some(t) = self.tmdb.as_mut() else {
            return Vec::new();
        };
        let Ok((ctx, _)) = self.fetch.search_context() else {
            return Vec::new();
        };
        let Ok(id) = i64::try_from(tmdb) else {
            return Vec::new();
        };
        let req = ctx.brief(tern_library::store::meta::TitleKind::Show, id);
        let read = match t.get(&req) {
            Ok(resp) if resp.status == 200 => {
                tern_library::tmdb::api::read_tv_seasons(&resp.body, MAX_SEASONS).ok()
            }
            Ok(_) | Err(_) => None,
        };
        let Some(read) = read else {
            say!("requests: a show's seasons not had from TMDB");
            return Vec::new();
        };
        let seasons: Vec<Season> = read
            .into_iter()
            .map(|(n, episodes)| Season::of_tmdb(n, episodes))
            .collect();
        if self.seasons_of.len() >= SEASONS_OF_TMDB {
            self.seasons_of.clear();
        }
        self.seasons_of
            .insert(tmdb, (Instant::now(), seasons.clone()));
        seasons
    }

    /// Some seasons of a show asked of Sonarr.
    fn request_seasons(
        &mut self,
        prefs: &ArrPrefs,
        tmdb: u64,
        pick: &Pick,
    ) -> Result<RequestOutcome, RequestError> {
        let inst = &prefs.sonarr;
        let Some((url, key)) = inst.endpoint() else {
            say!("requests: a show's seasons not asked: Sonarr isn't set up");
            return Err(RequestError::NotConfigured);
        };
        let mut t = (self.make)(Service::Sonarr, url.clone(), key);
        let result = self
            .tvdb(tmdb)
            .and_then(|tvdb| arr::seasons::request_seasons(&mut *t, inst, tvdb, pick));
        let how = match pick {
            Pick::All => "all".to_string(),
            Pick::Only(list) => format!("{} season(s)", list.len()),
        };
        match &result {
            Ok(o) => say!("requests: a show's seasons ({how}) asked of Sonarr: {o:?}"),
            Err(f) => say!(
                "requests: a show's seasons ({how}) asked of Sonarr at {}: {f:?}",
                t.authority()
            ),
        }
        result.map(outcome).map_err(fail)
    }

    /// An instance's quality profiles and root folders (GETs only).
    fn choices(&self, prefs: &ArrPrefs, app: ArrApp) -> Result<InstanceChoices, RequestError> {
        let (inst, service) = match app {
            ArrApp::Radarr => (&prefs.radarr, Service::Radarr),
            ArrApp::Sonarr => (&prefs.sonarr, Service::Sonarr),
        };
        let Some((url, key)) = inst.endpoint() else {
            return Err(RequestError::NotConfigured);
        };
        let mut t = (self.make)(service, url.clone(), key);
        let result = arr_state::choices(&mut *t);
        if let Err(f) = &result {
            say!(
                "requests: {}'s choices at {}: {f:?}",
                service.name(),
                t.authority()
            );
        }
        result
            .map(|c| InstanceChoices {
                profiles: c
                    .profiles
                    .into_iter()
                    .map(|(id, name)| QualityProfile { id, name })
                    .collect(),
                folders: c
                    .folders
                    .into_iter()
                    .map(|(path, free_bytes)| RootFolder { path, free_bytes })
                    .collect(),
            })
            .map_err(fail)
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

    /// A show's TVDB id, asked of TMDB with the library's key (once per run: kept).
    fn tvdb(&mut self, tmdb: u64) -> Result<u32, Fail> {
        if let Some(id) = self.tvdb_of.get(&tmdb) {
            return Ok(*id);
        }
        let Some(t) = self.tmdb.as_mut() else {
            return Err(Fail::Unreachable);
        };
        let Ok((ctx, _)) = self.fetch.search_context() else {
            return Err(Fail::Unreachable);
        };
        let id = arr::tvdb_id(&mut **t, &ctx, tmdb)?;
        if self.tvdb_of.len() >= TVDB_OF_TMDB {
            self.tvdb_of.clear();
        }
        self.tvdb_of.insert(tmdb, id);
        Ok(id)
    }

    /// Whether one instance answers, and how Tern's entry there stands (read-only).
    fn status(
        &self,
        inst: &ArrInstance,
        service: Service,
        l: &Listening,
    ) -> (ArrState, Option<HookState>) {
        let Some((url, key)) = inst.endpoint() else {
            return (ArrState::Off, None);
        };
        let mut t = (self.make)(service, url.clone(), key);
        let state = self.answers(&mut *t, service);
        let hook = match &state {
            ArrState::Connected { .. } => self.hook_state(&mut *t, service, l),
            _ => None,
        };
        (state, hook)
    }

    /// How Tern's entry on `service` stands (none when it can't be told).
    fn hook_state(
        &self,
        t: &mut dyn ArrTransport,
        service: Service,
        l: &Listening,
    ) -> Option<HookState> {
        let (setup, wrong_sender, unconfirmed) = {
            let d = self.hooks.lock();
            let Some(box_id) = d.box_id.clone() else {
                // no id yet: no entry of the box's anywhere
                return Some(HookState::NotInstalled);
            };
            let app = d.apps.get(&service).cloned().unwrap_or_default();
            (
                self.setup(box_id, &app, l),
                d.wrong_sender.contains(&service),
                app.unconfirmed,
            )
        };
        let standing = hook::state(t, service, &setup)?;
        Some(match standing {
            Standing::NotInstalled => HookState::NotInstalled,
            Standing::Installed if wrong_sender => HookState::NeedsUpdate(HookChange::Sender),
            // the password can't be read back: an update not seen through may have left the
            // instance with another
            Standing::Installed if unconfirmed => HookState::NeedsUpdate(HookChange::EntryAltered),
            Standing::Installed => HookState::Installed,
            Standing::BoxAddressChanged => HookState::NeedsUpdate(HookChange::BoxAddress),
            Standing::Altered => HookState::NeedsUpdate(HookChange::EntryAltered),
            Standing::Missing => HookState::Missing,
            Standing::Unsupported(version) => HookState::Unsupported { version },
        })
    }

    /// The entry's setup for an instance, as the box keeps it.
    fn setup(&self, box_id: String, app: &AppHook, l: &Listening) -> HookSetup {
        HookSetup {
            box_id,
            hostname: (self.hook.hostname)(),
            port: l
                .listener
                .as_ref()
                .map_or_else(|| self.hook.port(), Listener::port),
            secret: app.secret.clone(),
            entry: app.entry,
            private: self.hook.private,
        }
    }

    /// The listener running while it is wanted, and stopped once it isn't.
    fn listen(&self, l: &mut Listening) {
        let wanted = self.hooks.wanted();
        if !wanted {
            l.listener = None;
            l.tried = None;
            return;
        }
        if l.listener.is_some() || l.tried.is_some_and(|t| t.elapsed() < LISTEN_RETRY) {
            return;
        }
        l.tried = Some(Instant::now());
        match Listener::start(&self.hook, self.hooks.clone(), self.shared.clone()) {
            Ok(listener) => {
                say!("hooks: listening");
                l.listener = Some(listener);
            }
            Err(e) => say!("hooks: can't listen: {}", e.kind()),
        }
    }

    /// Tern's entry added to `service`, or its own updated: a new secret for it, the
    /// listener up and awaiting the instance's `Test`, and what was made kept.
    fn install(
        &self,
        t: &mut dyn ArrTransport,
        service: Service,
        box_id: String,
        kept: &AppHook,
        l: &mut Listening,
    ) -> Result<(), HookFailure> {
        let secret = super::hook::random_hex(32).map_err(|_| HookFailure::BoxState)?;
        self.hooks.await_test(service, &secret);
        // the listener for the instance's test (tried now, whenever it was last tried)
        l.tried = None;
        self.listen(l);
        if l.listener.is_none() {
            self.hooks.end_test();
            return Err(HookFailure::PortInUse);
        }
        let mut setup = self.setup(box_id, kept, l);
        setup.secret = secret.clone();
        let done = hook::install(t, service, &setup, &mut BoxSide(&self.hooks));
        let mut d = self.hooks.lock();
        d.pending_end();
        let (made, unconfirmed) = match done {
            Ok(made) => (made, false),
            // the instance took the update (its entry has the new secret): kept, though
            // the read-back failed, and said to need updating
            Err(HookFail::UpdateUnconfirmed(Some(made))) => (made, true),
            // its answer lost: the instance may hold either secret; the old one kept, the
            // entry said to need updating
            Err(HookFail::UpdateUnconfirmed(None)) => {
                if let Some(app) = d.apps.get_mut(&service) {
                    app.unconfirmed = true;
                }
                keep_hooks(&self.hook.state, &d);
                return Err(HookFailure::Unreachable);
            }
            Err(f) => return Err(failure(f)),
        };
        d.apps.insert(
            service,
            AppHook {
                secret,
                entry: Some(made.entry),
                sender: Some(made.sender),
                url: made.url,
                unconfirmed,
            },
        );
        d.wrong_sender.remove(&service);
        keep_hooks(&self.hook.state, &d);
        if unconfirmed {
            return Err(HookFailure::ReadBackDiffers);
        }
        Ok(())
    }

    /// The box's id, made and kept the first time.
    fn box_id(&self) -> Result<String, HookFailure> {
        let mut d = self.hooks.lock();
        if let Some(id) = &d.box_id {
            return Ok(id.clone());
        }
        let id = super::hook::random_hex(16).map_err(|_| HookFailure::BoxState)?;
        d.box_id = Some(id.clone());
        if let Err(e) = super::hook::save(&self.hook.state, &d) {
            say!("hooks: the box's id can't be kept: {}", e.kind());
            d.box_id = None;
            return Err(HookFailure::BoxState);
        }
        Ok(id)
    }

    /// A hook request carried out (the module's comment).
    fn hook_job(
        &self,
        prefs: &ArrPrefs,
        app: ArrApp,
        action: HookJob,
        l: &mut Listening,
    ) -> Result<Option<HookPreview>, HookFailure> {
        let (inst, service) = match app {
            ArrApp::Radarr => (&prefs.radarr, Service::Radarr),
            ArrApp::Sonarr => (&prefs.sonarr, Service::Sonarr),
        };
        let Some((url, key)) = inst.endpoint() else {
            return Err(HookFailure::NotConfigured);
        };
        let mut t = (self.make)(service, url.clone(), key);
        let box_id = self.box_id()?;
        let kept = self
            .hooks
            .lock()
            .apps
            .get(&service)
            .cloned()
            .unwrap_or_default();
        let result = match action {
            HookJob::Preview => {
                let setup = self.setup(box_id, &kept, l);
                hook::preview(&mut *t, service, &setup)
                    .map(|p| Some(preview(app, p)))
                    .map_err(failure)
            }
            HookJob::Install => self
                .install(&mut *t, service, box_id, &kept, l)
                .map(|()| None),
            HookJob::Remove => {
                let setup = self.setup(box_id, &kept, l);
                let done = hook::remove(&mut *t, service, &setup).map_err(failure);
                if done.is_ok() || (done == Err(HookFailure::NotInstalled) && kept.entry.is_some())
                {
                    let mut d = self.hooks.lock();
                    d.apps.remove(&service);
                    d.wrong_sender.remove(&service);
                    if let Err(e) = super::hook::save(&self.hook.state, &d) {
                        say!("hooks: the entries can't be kept: {}", e.kind());
                    }
                }
                done.map(|()| None)
            }
        };
        match &result {
            Ok(_) => say!("hooks: {} {action:?}: done", service.name()),
            Err(f) => say!(
                "hooks: {} at {} {action:?}: {f:?}",
                service.name(),
                t.authority()
            ),
        }
        result
    }

    /// Whether the instance answers as itself.
    fn answers(&self, t: &mut dyn ArrTransport, service: Service) -> ArrState {
        let status = arr::status(t, service);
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

/// How a title of an instance's list is known.
fn title_key(t: &ArrTitle) -> Option<TitleKey> {
    t.tmdb
        .map(TitleKey::Tmdb)
        .or_else(|| t.tvdb.map(TitleKey::Tvdb))
}

fn kind_of(service: Service) -> Kind {
    match service {
        Service::Radarr => Kind::Films,
        Service::Sonarr => Kind::Shows,
    }
}

/// What a reading of the titles `now` changed against `before`: a title missing is gone; one
/// new, or whose file came or went, changed ([`MAX_NEWS`] at most, the gone first).
fn title_news(before: &HashMap<TitleKey, bool>, now: &HashMap<TitleKey, bool>) -> Vec<TitleNews> {
    let mut gone: Vec<TitleNews> = before
        .keys()
        .filter(|k| !now.contains_key(k))
        .map(|k| TitleNews::Gone(*k))
        .collect();
    let changed = now
        .iter()
        .filter(|(k, has)| before.get(k) != Some(has))
        .map(|(k, _)| TitleNews::Changed(*k));
    gone.extend(changed);
    gone.truncate(MAX_NEWS);
    gone
}

/// A season for the API: `sonarr`'s (else TMDB's: nothing there, never complete).
fn arr_season(s: &Season, sonarr: bool) -> ArrSeason {
    ArrSeason {
        number: s.number,
        special: s.number == 0,
        episodes: s.episodes,
        total: s.total,
        files: s.files,
        monitored: s.monitored,
        downloading: s.downloading,
        complete: sonarr && s.complete(),
    }
}

fn title_state(s: State) -> TitleState {
    let count = |e: Option<Episodes>| {
        e.map(|e| EpisodeCount {
            files: e.files,
            episodes: e.episodes,
        })
    };
    match s {
        State::NotThere => TitleState::NotThere,
        State::Unmonitored => TitleState::Unmonitored,
        State::Wanted => TitleState::Wanted,
        State::Downloading {
            percent,
            eta,
            episodes,
        } => TitleState::Downloading {
            percent,
            eta,
            episodes: count(episodes),
        },
        State::Downloaded { episodes } => TitleState::Downloaded {
            episodes: count(episodes),
        },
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

/// The library's word on a hook request, for the UI.
fn failure(f: HookFail) -> HookFailure {
    match f {
        HookFail::Unreachable => HookFailure::Unreachable,
        HookFail::KeyRefused => HookFailure::KeyRefused,
        HookFail::WrongApp => HookFailure::WrongApp,
        HookFail::TooOld(version) => HookFailure::TooOld { version },
        HookFail::NoWebhook => HookFailure::NoWebhook,
        HookFail::NoBoxAddress => HookFailure::NoBoxAddress,
        HookFail::NotPrivate => HookFailure::NotPrivate,
        HookFail::NameTaken => HookFailure::NameTaken,
        HookFail::NotOurs => HookFailure::NotOurs,
        HookFail::NotInstalled => HookFailure::NotInstalled,
        HookFail::TestFailed => HookFailure::TestFailed,
        HookFail::TestNotReceived => HookFailure::TestNotReceived,
        HookFail::ReadBackDiffers | HookFail::UpdateUnconfirmed(Some(_)) => {
            HookFailure::ReadBackDiffers
        }
        HookFail::UpdateUnconfirmed(None) => HookFailure::Unreachable,
        HookFail::Refused(m) => HookFailure::Refused(m),
    }
}

/// The entries kept on the box (a failure said: the entry works until the box restarts;
/// asked again then, it is updated).
fn keep_hooks(path: &std::path::Path, d: &super::hook::HookData) {
    if let Err(e) = super::hook::save(path, d) {
        say!("hooks: the entries can't be kept: {}", e.kind());
    }
}

/// A preview for the UI.
fn preview(app: ArrApp, p: hook::Preview) -> HookPreview {
    HookPreview {
        app,
        instance_name: p.instance_name,
        version: p.version,
        name: p.name,
        url: p.url,
        events: p
            .events
            .into_iter()
            .map(|k| match k {
                HookKind::Import => HookEvent::Import,
                HookKind::Upgrade => HookEvent::Upgrade,
                HookKind::Rename => HookEvent::Rename,
                HookKind::FileDeleted => HookEvent::FileDeleted,
                HookKind::TitleDeleted => HookEvent::TitleDeleted,
            })
            .collect(),
        update: p.update,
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
        | LibraryError::Probe(_)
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

/// An `ArrTitleState` or `ArrChoices` answered at once with a library's refusal (`Busy`,
/// no library): its answer; none for another request.
pub(crate) fn state_refused(r: &LibraryRequest, e: LibraryError) -> Option<LibraryEvent> {
    let error = match e {
        LibraryError::Busy => RequestError::Busy,
        LibraryError::Backlog => RequestError::Backlog,
        LibraryError::NotYet(_)
        | LibraryError::NoLibrary
        | LibraryError::Store { .. }
        | LibraryError::NoSuchItem
        | LibraryError::NoPicture
        | LibraryError::Missing
        | LibraryError::Unreachable
        | LibraryError::Probe(_)
        | LibraryError::Playback(_) => RequestError::Unreachable,
    };
    match *r {
        LibraryRequest::ArrTitleState { id, kind, tmdb_id } => Some(LibraryEvent::ArrTitleState {
            id,
            kind,
            tmdb_id,
            state: Err(error),
            seasons: Vec::new(),
        }),
        LibraryRequest::ArrChoices { id, app } => Some(LibraryEvent::ArrChoices {
            id,
            app,
            choices: Err(error),
        }),
        _ => None,
    }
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
        | LibraryError::Probe(_)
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
