// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles found online, the core's side of `tern_api::subtitles`
//! (docs/decisions/0021-subtitles-found-online.md).
//!
//! - **The thread** `subtitles-online` runs one search at a time (`tern_library::subtitles`):
//!   what the film is from the library's store, 128 KiB of the film for its fingerprint, the
//!   provider asked, the subtitle checked against the film's own track (`tern_core::cuetimes`)
//!   and kept on the box. It runs at the lowest priority with a handle of its own on the film,
//!   so the player's threads wait for nothing of it. It takes the newest search asked for, never
//!   a queue of them.
//! - **The loop's side** ([`Online`]) has the search running and its end told once: a new search,
//!   a cancel and the session's end each end it at once for the UI, whatever the thread is still
//!   waiting for (a request to the provider takes at most `find::LIMITS`); what the thread says
//!   of a search that is over goes nowhere.
//! - **A subtitle got** is given to the player (`PlayerControl::add_subtitle`), and the search
//!   ends once the player has answered: the track's events come before.
//!
//! The provider's key, the account and a login's token are in this program's memory only and in
//! no log line; the journal has counts and outcomes, not the film's name.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_api::playback::SessionId;
use tern_api::subtitles::{
    AccountState, Content, FindError, FindId, KeyState, Language, Match, Offer, Shown, Step,
    SubtitlesEvent, Timing, languages,
};
use tern_core::prefs::OnlineSubtitles;
use tern_core::status::TrackRefusal;
use tern_core::{cuetimes, kept};
use tern_library::recognise::{PlaceKind, recognise};
use tern_library::subtitles::api::Title;
use tern_library::subtitles::find::{self, Client, Fail, Film, Got, Matched, Wanted, World};
use tern_library::subtitles::keep::{self, Keeper};

use crate::library::{MakeTransport, WallClock};
use crate::{api, threads};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// How long the program's end waits for a search to stop; one waiting for the provider or a
/// share is left to end with the process.
const PATIENCE: Duration = Duration::from_secs(2);
/// How often a wait looks whether its search is over.
const LOOK: Duration = Duration::from_millis(100);

/// The starts of a film's own full subtitle track, in milliseconds, for a subtitle in the
/// language given (ISO 639-2/T); empty when there are none to be had cheaply.
pub(crate) type Reference = Arc<dyn Fn(&Path, &str) -> Vec<i64> + Send + Sync>;

/// How online search is set up.
pub(crate) struct OnlineConfig {
    /// Where the subtitles are kept.
    pub(crate) dir: PathBuf,
    /// Makes the HTTPS to the provider (FFmpeg's TLS on the box; a fake in tests).
    pub(crate) transport: MakeTransport,
    /// The library's store, which knows what a file is; none: its name alone says.
    pub(crate) store: Option<PathBuf>,
    pub(crate) reference: Reference,
    pub(crate) wall: WallClock,
}

impl OnlineConfig {
    pub(crate) fn on_the_box() -> OnlineConfig {
        OnlineConfig {
            dir: PathBuf::from(kept::DIR),
            transport: Arc::new(|| {
                tern_library::tmdb::box_transport_within(
                    Path::new(tern_library::tmdb::CA_FILE),
                    find::LIMITS,
                )
            }),
            store: Some(PathBuf::from(crate::library::DEFAULT_PATH)),
            reference: Arc::new(own_track),
            wall: Arc::new(crate::library::wall_now),
        }
    }
}

/// [`Reference`] on the box: from the film's index.
fn own_track(film: &Path, language: &str) -> Vec<i64> {
    match cuetimes::read(film, cuetimes::Limits::default()) {
        Ok(tracks) => cuetimes::reference(&tracks, language)
            .map(|t| t.starts_us.iter().map(|us| us / 1000).collect())
            .unwrap_or_default(),
        Err(e) => {
            log!("subtitles: the film's own cue times: {e}");
            Vec::new()
        }
    }
}

/// One search for the thread.
struct Job {
    serial: u64,
    prefs: OnlineSubtitles,
    film: PathBuf,
    duration: Option<i64>,
    fps: Option<f64>,
    wanted: Wanted,
    over: Arc<AtomicBool>,
}

/// What the thread says of a search.
#[derive(Debug)]
pub(crate) enum OnlineNote {
    Step {
        serial: u64,
        step: Step,
    },
    Done {
        serial: u64,
        result: Result<Got, Fail>,
        /// What the provider refused at this search.
        key_refused: bool,
        account_refused: bool,
    },
}

/// The next search, and whether the thread is to end.
#[derive(Default)]
struct Next {
    job: Option<Job>,
    stop: bool,
}

#[derive(Default)]
struct Slot {
    next: Mutex<Next>,
    changed: Condvar,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Next> {
        self.next.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The next search, once there is one; none at the end.
    fn take(&self) -> Option<Job> {
        let mut next = self.lock();
        loop {
            if next.stop {
                return None;
            }
            if let Some(job) = next.job.take() {
                return Some(job);
            }
            next = self.changed.wait(next).unwrap_or_else(|p| p.into_inner());
        }
    }
}

/// How far the search running is.
#[derive(Debug)]
enum Stage {
    /// The thread is at it.
    Looking,
    /// Got: the player is to be given it.
    ToAdd(Got),
    /// The player has it, and answers.
    Adding(Got),
}

/// The search running, as the UI knows it.
struct Running {
    serial: u64,
    id: FindId,
    session: SessionId,
    /// Its session's open (`Sessions::current_open`): a session's id may be used again.
    open: u64,
    over: Arc<AtomicBool>,
    stage: Stage,
}

/// The loop's side.
pub(crate) struct Online {
    slot: Arc<Slot>,
    thread: Option<JoinHandle<()>>,
    /// The last search's number.
    serial: u64,
    running: Option<Running>,
    /// The searches whose subtitle the player has and hasn't answered, oldest first.
    adds: VecDeque<u64>,
    /// The settings of the last search, for what the provider refused of them.
    asked: OnlineSubtitles,
    key_refused: bool,
    account_refused: bool,
}

/// What a `Find` looks for, as the loop knows it.
pub(crate) struct Ask {
    pub(crate) id: FindId,
    pub(crate) session: SessionId,
    pub(crate) open: u64,
    pub(crate) film: PathBuf,
    /// Zero when not known (yet).
    pub(crate) duration: Duration,
    pub(crate) frame_rate: Option<(u32, u32)>,
    pub(crate) language: Language,
    pub(crate) content: Content,
}

impl Online {
    /// Starts the thread; `tell` gives the loop its news.
    pub(crate) fn start(
        cfg: OnlineConfig,
        tell: Arc<dyn Fn(OnlineNote) + Send + Sync>,
    ) -> std::io::Result<Online> {
        let slot = Arc::new(Slot::default());
        let theirs = slot.clone();
        let thread = threads::spawn("subtitles-online", move || searches(&theirs, &cfg, &tell))?;
        Ok(Online {
            slot,
            thread: Some(thread),
            serial: 0,
            running: None,
            adds: VecDeque::new(),
            asked: OnlineSubtitles::default(),
            key_refused: false,
            account_refused: false,
        })
    }

    /// What a UI is offered with these settings.
    pub(crate) fn offer(&self, p: &OnlineSubtitles) -> Offer {
        let mut offer = offer(p);
        if self.key_refused && offer.key == KeyState::Set && p.key == self.asked.key {
            offer.key = KeyState::Refused;
        }
        if self.account_refused
            && offer.account == AccountState::Set
            && p.account == self.asked.account
        {
            offer.account = AccountState::Refused;
        }
        offer
    }

    /// A search begins, with the settings as they are now; the one before it ends.
    pub(crate) fn find(&mut self, ask: Ask, prefs: OnlineSubtitles) -> Vec<SubtitlesEvent> {
        let mut out: Vec<_> = self.end(FindError::Cancelled).into_iter().collect();
        if prefs.key.is_none() {
            out.push(SubtitlesEvent::Found {
                id: ask.id,
                session: ask.session,
                result: Err(FindError::NoKey),
            });
            return out;
        }
        self.serial += 1;
        let over = Arc::new(AtomicBool::new(false));
        self.asked = prefs.clone();
        self.running = Some(Running {
            serial: self.serial,
            id: ask.id,
            session: ask.session,
            open: ask.open,
            over: over.clone(),
            stage: Stage::Looking,
        });
        self.slot.lock().job = Some(Job {
            serial: self.serial,
            prefs,
            film: ask.film,
            duration: i64::try_from(ask.duration.as_millis())
                .ok()
                .filter(|d| *d > 0),
            fps: ask
                .frame_rate
                .filter(|(n, d)| *n > 0 && *d > 0)
                .map(|(n, d)| f64::from(n) / f64::from(d)),
            wanted: Wanted {
                code: ask.language.code,
                region: ask.language.region,
                forced: ask.content == Content::ForcedOnly,
            },
            over,
        });
        self.slot.changed.notify_all();
        out
    }

    /// Ends the search `id`, if it runs.
    pub(crate) fn cancel(&mut self, id: FindId) -> Option<SubtitlesEvent> {
        self.running
            .as_ref()
            .is_some_and(|r| r.id == id)
            .then(|| self.end(FindError::Cancelled))?
    }

    /// The session current now is `open`'s (none: no session): a search for another one ends.
    pub(crate) fn session(&mut self, open: Option<u64>) -> Option<SubtitlesEvent> {
        self.running
            .as_ref()
            .is_some_and(|r| Some(r.open) != open)
            .then(|| self.end(FindError::SessionOver))?
    }

    /// The thread's news.
    pub(crate) fn note(&mut self, n: OnlineNote) -> Option<SubtitlesEvent> {
        match n {
            OnlineNote::Step { serial, step } => {
                let r = self.running.as_ref().filter(|r| r.serial == serial)?;
                Some(SubtitlesEvent::Step { id: r.id, step })
            }
            OnlineNote::Done {
                serial,
                result,
                key_refused,
                account_refused,
            } => {
                // what was refused is so whoever still waits for the search, but of its settings:
                // a later one tells its own
                if serial == self.serial {
                    (self.key_refused, self.account_refused) = (key_refused, account_refused);
                }
                let r = self.running.as_mut().filter(|r| r.serial == serial)?;
                match result {
                    Ok(got) => {
                        r.stage = Stage::ToAdd(got);
                        None
                    }
                    Err(e) => self.end(failure(&e)),
                }
            }
        }
    }

    /// The subtitle the player is to be given now.
    pub(crate) fn to_add(&self) -> Option<PathBuf> {
        match &self.running.as_ref()?.stage {
            Stage::ToAdd(got) => Some(got.path.clone()),
            Stage::Looking | Stage::Adding(_) => None,
        }
    }

    /// The player took it.
    pub(crate) fn taken(&mut self) {
        let Some(mut r) = self.running.take() else {
            return;
        };
        r.stage = match r.stage {
            Stage::ToAdd(got) => {
                self.adds.push_back(r.serial);
                Stage::Adding(got)
            }
            other => other,
        };
        self.running = Some(r);
    }

    /// The player answered the oldest subtitle it was given: its track, or a refusal.
    pub(crate) fn answered(&mut self, done: Result<usize, TrackRefusal>) -> Option<SubtitlesEvent> {
        let serial = self.adds.pop_front()?;
        let r = self.running.take_if(|r| r.serial == serial)?;
        let Stage::Adding(got) = r.stage else {
            return None;
        };
        let result = match done {
            Ok(index) => Ok(shown(&got, index)),
            Err(e) => {
                log!("subtitles: got one the player doesn't show: {e:?}");
                Err(FindError::Failed)
            }
        };
        Some(SubtitlesEvent::Found {
            id: r.id,
            session: r.session,
            result,
        })
    }

    /// The player is gone: it answers no more.
    pub(crate) fn player_gone(&mut self) {
        self.adds.clear();
    }

    /// The search running ends so for the UI, and the thread is told.
    fn end(&mut self, error: FindError) -> Option<SubtitlesEvent> {
        let r = self.running.take()?;
        r.over.store(true, Ordering::Relaxed);
        self.slot.changed.notify_all();
        log!("subtitles: the search ended: {error:?}");
        Some(SubtitlesEvent::Found {
            id: r.id,
            session: r.session,
            result: Err(error),
        })
    }
}

impl Drop for Online {
    fn drop(&mut self) {
        if let Some(r) = self.running.take() {
            r.over.store(true, Ordering::Relaxed);
        }
        self.slot.lock().stop = true;
        self.slot.changed.notify_all();
        if let Some(t) = self.thread.take() {
            crate::library::join_within(t, PATIENCE, "search for subtitles");
        }
    }
}

/// What a UI is offered with these settings, whatever was refused.
pub(crate) fn offer(p: &OnlineSubtitles) -> Offer {
    let (languages, preferred) = languages(&p.languages);
    Offer {
        key: if p.key.is_some() {
            KeyState::Set
        } else {
            KeyState::Missing
        },
        account: if p.account.is_some() {
            AccountState::Set
        } else {
            AccountState::None
        },
        languages,
        preferred,
    }
}

fn shown(got: &Got, index: usize) -> Shown {
    Shown {
        track: api::track_id(index),
        matched: match got.matched {
            Matched::Likely => Match::Likely,
            Matched::SameRelease => Match::SameRelease,
            Matched::ThisFile => Match::ThisFile,
        },
        timing: match got.timing {
            find::Timing::NotCompared => Timing::NotCompared,
            find::Timing::InTime => Timing::InTime,
            find::Timing::Corrected { shift_millis, rate } => {
                Timing::Corrected { shift_millis, rate }
            }
        },
        left_today: got.left,
    }
}

fn failure(e: &Fail) -> FindError {
    match *e {
        Fail::NoKey => FindError::NoKey,
        Fail::KeyRefused => FindError::KeyRefused,
        Fail::AccountNeeded => FindError::AccountNeeded,
        Fail::NoNetwork => FindError::NoNetwork,
        Fail::NothingFound => FindError::NothingFound,
        Fail::AllTried => FindError::AllTried,
        Fail::DailyLimit { resets_in } => FindError::DailyLimit { resets_in },
        Fail::Service => FindError::Service,
        Fail::NoneFits => FindError::NoneFits,
        Fail::Unreadable => FindError::Unreadable,
        Fail::NotKept => FindError::Failed,
        Fail::Over => FindError::Cancelled,
    }
}

/// The thread: each search in its turn.
fn searches(slot: &Slot, cfg: &OnlineConfig, tell: &Arc<dyn Fn(OnlineNote) + Send + Sync>) {
    let mut client: Option<Client> = None;
    while let Some(job) = slot.take() {
        // over before it began
        if job.over.load(Ordering::Relaxed) {
            continue;
        }
        if client.is_none() {
            let keeper = Keeper::new(&cfg.dir, keep::LIMIT);
            client = (cfg.transport)().map(|net| Client::new(net, keeper));
        }
        let (result, key_refused, account_refused) = match client.as_mut() {
            Some(c) => {
                let result = search(c, &job, slot, cfg, tell);
                (result, c.key_refused(), c.account_refused())
            }
            None => {
                log!("subtitles: no HTTPS in this build: nothing can be asked");
                (Err(Fail::NoNetwork), false, false)
            }
        };
        tell(OnlineNote::Done {
            serial: job.serial,
            result,
            key_refused,
            account_refused,
        });
    }
}

fn search(
    client: &mut Client,
    job: &Job,
    slot: &Slot,
    cfg: &OnlineConfig,
    tell: &Arc<dyn Fn(OnlineNote) + Send + Sync>,
) -> Result<Got, Fail> {
    client.set(
        job.prefs.key.as_deref().unwrap_or_default(),
        job.prefs.account.clone(),
    );
    let film = Film {
        file: job.film.clone(),
        title: title_of(cfg.store.as_deref(), &job.film),
        duration: job.duration,
        fps: job.fps,
    };
    let mut stage = Stand {
        job,
        slot,
        cfg,
        tell,
    };
    client.find(&film, &job.wanted, &mut stage)
}

/// What the film is: as the library's store has it and TMDB matched it, else from its name and
/// its two folders'.
pub(crate) fn title_of(store: Option<&Path>, film: &Path) -> Title {
    // not while it is repaired (a file opened in the program's first moments)
    let there = |p: &&Path| p.exists() && !tern_library::store::repair::pending(p);
    let item = store.filter(there).and_then(|p| {
        let mut lib = crate::library::open(p)?;
        let file = lib.file_at(film).ok()??;
        lib.item(file).ok()?
    });
    if let Some((item, _)) = item {
        return Title::of(&item.what, item.title.as_ref().map(|t| (t.kind, t.tmdb)));
    }
    let names: Vec<_> = film
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(n) => Some(n.to_string_lossy()),
            _ => None,
        })
        .collect();
    let from = names.len().saturating_sub(3);
    Title::of(&recognise(&names[from..].join("/"), PlaceKind::Auto), None)
}

/// The program around one search.
struct Stand<'a> {
    job: &'a Job,
    slot: &'a Slot,
    cfg: &'a OnlineConfig,
    tell: &'a Arc<dyn Fn(OnlineNote) + Send + Sync>,
}

impl World for Stand<'_> {
    fn step(&mut self, step: find::Step) {
        (self.tell)(OnlineNote::Step {
            serial: self.job.serial,
            step: match step {
                find::Step::Searching => Step::Searching,
                find::Step::Downloading => Step::Downloading,
                find::Step::Checking => Step::Checking,
            },
        });
    }

    fn over(&self) -> bool {
        self.job.over.load(Ordering::Relaxed) || self.slot.lock().stop
    }

    fn reference(&mut self) -> Vec<i64> {
        (self.cfg.reference)(&self.job.film, &self.job.wanted.code)
    }

    fn now(&self) -> i64 {
        (self.cfg.wall)()
    }

    fn wait(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while !self.over() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(LOOK));
        }
    }

    fn note(&mut self, line: &str) {
        log!("{line}");
    }
}

#[cfg(test)]
pub(crate) mod tests;
