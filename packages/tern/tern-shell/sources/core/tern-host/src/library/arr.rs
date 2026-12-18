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
//! The journal gets a line for each request: what kind and how it ended, and for a failure
//! the instance's host and port. Never the key, the URL's base path, a title, an id or an
//! instance's message (the tests read every line said: [`SAID`]). Nothing is written to the
//! store, the box's files or a share.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

use tern_api::library::{
    ArrState, Kind, LibraryError, LibraryEvent, LibraryRequest, QueryId, RequestError,
    RequestOutcome,
};
use tern_core::prefs::{ArrInstance, ArrPrefs, ArrUrl};
use tern_library::arr::http::ArrTransport;
use tern_library::arr::{self, Fail, Outcome, Service, Status};
use tern_library::tmdb::http::Transport;

use super::fetcher::FetchShared;
use super::{LibraryNote, Notify};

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
}

#[derive(Debug, Default)]
struct Wish {
    prefs: ArrPrefs,
    jobs: VecDeque<Job>,
    /// A `RequestTitle` waits or runs.
    requesting: bool,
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
            _ => return Err(LibraryError::NoLibrary),
        };
        let mut w = self.lock();
        if w.stop {
            return Err(LibraryError::NoLibrary);
        }
        let request = matches!(job, Job::Request { .. });
        if (request && w.requesting) || w.jobs.len() >= ARR_JOBS {
            return Err(LibraryError::Busy);
        }
        w.requesting |= request;
        w.jobs.push_back(job);
        drop(w);
        self.changed.notify_all();
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.lock().stop = true;
        self.changed.notify_all();
    }

    /// The next job and the settings to do it with, waiting for one; none once stopped.
    fn next(&self) -> Option<(Job, ArrPrefs)> {
        let mut w = self.lock();
        loop {
            if w.stop {
                return None;
            }
            if let Some(job) = w.jobs.pop_front() {
                return Some((job, w.prefs.clone()));
            }
            w = self.changed.wait(w).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// A `RequestTitle` answered: another may come.
    fn requested(&self) {
        self.lock().requesting = false;
    }
}

/// The requests' thread.
pub(super) struct ArrThread {
    pub(super) shared: Arc<ArrShared>,
    pub(super) make: MakeArr,
    /// TMDB, for a show's TVDB id (none without HTTPS).
    pub(super) tmdb: Option<Box<dyn Transport>>,
    pub(super) fetch: Arc<FetchShared>,
    pub(super) notify: Notify,
}

impl ArrThread {
    pub(super) fn run(mut self) {
        while let Some((job, prefs)) = self.shared.next() {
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
                },
            };
            (self.notify)(LibraryNote::Event(event, Vec::new()));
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
