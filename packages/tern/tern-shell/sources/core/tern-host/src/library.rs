// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library at work in the core (docs/decisions/0013-the-library.md, step 1b): its store
//! opened on the box, its places scanned, its rows and lists answered, the user's state
//! recorded as files play. Two threads, so the main loop never waits on the store or a share:
//!
//! - `library` (the worker, [`worker`]): opens the store at [`DEFAULT_PATH`] (its folder made
//!   if missing, through `tern_core::store::make_dir`), then carries out the UI's library
//!   requests and the loop's records ([`recorder`]) in order, from a bounded queue
//!   ([`JOBS`]: past it a request is answered [`LibraryError::Busy`]); its answers and the
//!   changes they make go to the loop as news ([`LibraryNote`]), which hands them to the UI.
//! - `library-scan` (the scanner, [`scanner`]): a connection of its own (WAL: the worker reads
//!   while it writes), the places found from the core's roots (the SD card's videos; each
//!   share in the shares' folder, listed without mounting it; each USB drive), each scanned at
//!   start, at a UI's `Scan`, and [`DAILY`] after its last scan; a place that can't be listed
//!   (a share offline, its mount failing) is tried again after [`RETRY`], each wait longer, as
//!   nothing is lost meanwhile. It steps back while a file plays: a scan waits between folders
//!   and between batches until the file pauses or ends. After each round the files missing
//!   for [`KEEP_MISSING`] go. Its counts and the rows it changed go to the loop as news too.
//!
//! The loop keeps the items it has passed to the UI (their files and resume points), so a
//! `Play` of one opens at once, in order with the requests after it; only an item it hasn't
//! seen in this run is looked up by the worker first (`tern_api::library`'s comment).

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

pub(crate) mod recorder;
mod scanner;
mod worker;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tern_api::library::{ItemId, LibraryError, LibraryEvent, LibraryRequest};
use tern_api::playback::SessionId;
use tern_core::browse::Root;
use tern_library::scan::{ReadOnly, Source};

use crate::threads;
use recorder::Save;
pub(crate) use worker::Notify;

/// Where the program keeps the library: beside the settings store, on the box's own card.
pub(crate) const DEFAULT_PATH: &str = tern_library::store::DEFAULT_PATH;
/// How long a missing file's row (and the user's state of it) is kept: a share offline for
/// a while loses nothing (the main session's decision, 2026-12-15).
pub(crate) const KEEP_MISSING: Duration = Duration::from_secs(30 * 24 * 3600);
/// A place is scanned again this long after its last scan.
pub(crate) const DAILY: Duration = Duration::from_secs(24 * 3600);
/// The waits before a place that couldn't be listed is tried again; the last repeats.
pub(crate) const RETRY: [Duration; 6] = [
    Duration::from_secs(60),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(60 * 60),
];
/// Library requests and records waiting for the worker at most.
pub(crate) const JOBS: usize = 64;
/// A scan's counts go to the UI at most this often while it runs.
pub(crate) const PROGRESS_EVERY: Duration = Duration::from_secs(1);
/// How long the program's end waits for the scanner to stop (it stops between two folders);
/// one stuck in the kernel on a dead share is left to end with the process.
const SCANNER_PATIENCE: Duration = Duration::from_secs(2);
/// How long the program's end waits for the worker to write what waits (the last records);
/// one held by a share (the `stat` of a file played between two scans, on a dead server) is
/// left to end with the process, and what still waits for it is lost.
const WORKER_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// Makes the read-only file system for a thread (the core's listing and `stat`; a fake in
/// tests).
pub(crate) type MakeSource = Arc<dyn Fn() -> Box<dyn Source + Send> + Send + Sync>;
/// The time of day, in seconds since the epoch: what the store dates by.
pub(crate) type WallClock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// How the library is set up.
pub(crate) struct LibraryConfig {
    /// The store's file.
    pub(crate) path: PathBuf,
    /// The core's places: what the scanner finds its places in.
    pub(crate) roots: Vec<Root>,
    pub(crate) source: MakeSource,
    pub(crate) wall: WallClock,
    pub(crate) daily: Duration,
    pub(crate) retry: Vec<Duration>,
    pub(crate) keep_missing: Duration,
    pub(crate) progress_every: Duration,
}

impl LibraryConfig {
    /// The box's: the store at [`DEFAULT_PATH`], the core's listing, the system's clock.
    pub(crate) fn on_the_box(roots: Vec<Root>) -> LibraryConfig {
        LibraryConfig {
            path: PathBuf::from(DEFAULT_PATH),
            roots,
            source: Arc::new(|| Box::new(ReadOnly::new()) as Box<dyn Source + Send>),
            wall: Arc::new(wall_now),
            daily: DAILY,
            retry: RETRY.to_vec(),
            keep_missing: KEEP_MISSING,
            progress_every: PROGRESS_EVERY,
        }
    }
}

/// The system's time of day, in seconds since the epoch.
pub(crate) fn wall_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// News from the library's threads for the loop.
#[derive(Debug)]
pub(crate) enum LibraryNote {
    /// For the UI, with the files of the items in it (which the UI never sees: the loop keeps
    /// them, so a `Play` of one opens at once).
    Event(LibraryEvent, Vec<(ItemId, PathBuf)>),
    /// A `Play` of an item the loop didn't know, looked up: its file and resume point, or
    /// why it can't be played.
    Resolved {
        session: SessionId,
        item: ItemId,
        found: Result<(PathBuf, Option<Duration>), LibraryError>,
    },
}

/// What the worker is given.
enum Job {
    Ask(LibraryRequest),
    Save(Save),
}

/// What the loop and the scanner share: a scan asked for, a file playing, the end.
#[derive(Debug, Default)]
struct Wish {
    /// A scan of every place asked (a UI's `Scan`, a place's new setting).
    requested: bool,
    /// A round of every place runs (a `Scan` meanwhile is that round).
    full_round: bool,
    playing: bool,
    stop: bool,
}

#[derive(Debug, Default)]
struct Shared {
    wish: Mutex<Wish>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set(&self, f: impl FnOnce(&mut Wish)) {
        f(&mut self.lock());
        self.changed.notify_all();
    }
}

/// The library's two threads, and the loop's way to them. Dropped: the worker carries out
/// what waits (the last records among it) and ends, joined; the scanner stops between two
/// folders, joined; either is left after a while if a share holds it in the kernel.
pub(crate) struct LibraryHost {
    jobs: Option<SyncSender<Job>>,
    worker: Option<JoinHandle<()>>,
    scanner: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl LibraryHost {
    /// Starts the worker (which opens the store) and the scanner (which scans once the store
    /// is open, at once).
    pub(crate) fn start(cfg: LibraryConfig, notify: Notify) -> io::Result<LibraryHost> {
        let (jobs_tx, jobs_rx) = mpsc::sync_channel::<Job>(JOBS);
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();
        let shared = Arc::new(Shared::default());
        let w = worker::Worker {
            path: cfg.path.clone(),
            source: (cfg.source)(),
            wall: cfg.wall.clone(),
            notify: notify.clone(),
        };
        let worker = threads::spawn("library", move || w.run(jobs_rx, ready_tx))?;
        let s = scanner::Scanner {
            path: cfg.path,
            roots: cfg.roots,
            source: (cfg.source)(),
            wall: cfg.wall,
            daily: cfg.daily,
            retry: cfg.retry,
            keep_missing: cfg.keep_missing,
            progress_every: cfg.progress_every,
            shared: shared.clone(),
            notify,
        };
        let mut host = LibraryHost {
            jobs: Some(jobs_tx),
            worker: Some(worker),
            scanner: None,
            shared,
        };
        // a failed start of the scanner stops the worker again (the host's drop)
        host.scanner = Some(threads::spawn("library-scan", move || s.run(ready_rx))?);
        Ok(host)
    }

    /// A UI's library request for the worker (not `Scan`, which is the scanner's:
    /// [`LibraryHost::scan`]); `Busy` when [`JOBS`] wait already.
    pub(crate) fn ask(&self, r: LibraryRequest) -> Result<(), LibraryError> {
        self.send(Job::Ask(r))
    }

    /// A record for the worker. One the queue has no room for is lost (logged): the next
    /// record of the file covers it.
    pub(crate) fn save(&self, s: Save) {
        if let Err(e) = self.send(Job::Save(s)) {
            log!("library: a record of the file playing is lost ({e:?}): the store is busy");
        }
    }

    fn send(&self, job: Job) -> Result<(), LibraryError> {
        let Some(tx) = &self.jobs else {
            return Err(LibraryError::NoLibrary);
        };
        tx.try_send(job).map_err(|e| match e {
            TrySendError::Full(_) => LibraryError::Busy,
            TrySendError::Disconnected(_) => LibraryError::NoLibrary,
        })
    }

    /// Every place scanned now (a scan of every place already running is this one).
    pub(crate) fn scan(&self) {
        self.shared.set(|w| {
            if !w.full_round {
                w.requested = true;
            }
        });
    }

    /// Whether a file plays: the scanner steps back while one does.
    pub(crate) fn playing(&self, playing: bool) {
        if self.shared.lock().playing != playing {
            self.shared.set(|w| w.playing = playing);
        }
    }
}

impl Drop for LibraryHost {
    fn drop(&mut self) {
        self.shared.set(|w| w.stop = true);
        // the worker carries out what waits, then ends
        drop(self.jobs.take());
        if let Some(t) = self.worker.take() {
            join_within(t, WORKER_PATIENCE, "worker");
        }
        if let Some(t) = self.scanner.take() {
            join_within(t, SCANNER_PATIENCE, "scanner");
        }
    }
}

/// Joins the library's thread `name` if it ends within `patience`; else leaves it (a share
/// holds it in the kernel) to end with the process.
fn join_within(t: JoinHandle<()>, patience: Duration, name: &str) {
    let end = std::time::Instant::now() + patience;
    while !t.is_finished() && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    if !t.is_finished() {
        log!("library: the {name} is left: a share holds it in the kernel");
    } else if t.join().is_err() {
        log!("library: the {name} panicked");
    }
}

/// Opens the store at `path`, its folder made if missing; logged either way.
fn open(path: &Path) -> Option<tern_library::store::Library> {
    if let Some(dir) = path.parent()
        && let Err(e) = tern_core::store::make_dir(dir)
    {
        log!("library: can't make {}: {e}", dir.display());
    }
    match tern_library::store::Library::open(path) {
        Ok(lib) => Some(lib),
        Err(e) => {
            log!("library: can't open {}: {e}", path.display());
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
