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
//!   nothing is lost meanwhile. Within [`SHARES_AT_START`] of the program's start (a boot:
//!   the network, and the shares with it, come up a minute or so after the program), a share
//!   that can't be listed yet, or whose folder isn't there yet, is looked at again every
//!   [`SHARES_AT_START_RETRY`] and isn't counted or said offline; past it, as above. A
//!   place that can't be listed changes nothing in the store: its files are never marked
//!   missing for it. It steps back while a file plays: a scan waits between folders
//!   and between batches until the file pauses or ends. After each round the files missing
//!   for [`KEEP_MISSING`] go. Its counts and the rows it changed go to the loop as news too.
//!
//! Step 2 (TMDB) adds two more, each on a connection of its own:
//!
//! - `library-tmdb` ([`fetcher`]): matching and fetching from TMDB, paced, stepping back while
//!   a file plays, woken after each scan and when the library's settings change; its news go
//!   to the loop as `ItemChanged`, `PictureReady` and `Matching` (its counts, also in the
//!   journal); TMDB unreachable, tried again after [`FETCH_RETRY`].
//! - `library-pictures` ([`pictures`]): a UI's `Picture` requests from a bounded queue
//!   ([`PICTURE_JOBS`]), read from the box's picture cache ([`PICTURES_PATH`]) and decoded.
//!
//! And one that only reads ([`warm`]): `library-warm`, the kept pictures of the titles there
//! into the kernel's memory, at the start and after each file played, so that
//! `library-pictures` seldom waits on the card.
//!
//! The lengths of a film's versions are read on `library-tmdb` too, after each of its rounds,
//! by the file's probe ([`runtimes`]), never while a file plays; after them, once a week,
//! IntroDB's data is fetched (ADR-0022, [`fetcher`]), which the worker looks an episode up in
//! as it plays ([`marks`]).
//!
//! Step 3 (MDBList's ratings, Explore's lists) runs on `library-tmdb` too: the ratings after
//! TMDB's work in each round, Explore's lists and films when a UI asks (the worker answers at
//! once from the store, the TMDB thread fetches and says so: [`fetcher`]).
//!
//! A repair of the store asked for in the last run (`RepairStore`) is done by the worker before
//! it opens it (`tern_library::store::repair`): the other threads wait for the worker's word to
//! open it, and the front end doesn't wait at all.
//!
//! Search adds two more ([`search`]): `library-search` (the library's titles from an index in
//! memory, on a connection of its own, answered at once; TMDB's merged in when they come)
//! and `library-search-tmdb` (TMDB's search, one request at a time).
//!
//! Requests to the user's Radarr and Sonarr add one more ([`arr`]): `library-arr`, one
//! request at a time over the LAN. It also reads what they tell (ADR-0016: their history
//! every [`told::ArrTiming::catch_up`], their titles hourly), keeping only its place in
//! each history in the store; what they told is carried out by `library-told`
//! ([`scanner::ToldScanner`], [`told`]): a folder scanned alone, at nice 19, also while a
//! file plays (when the whole scans wait), so an import's arrival is said over the video
//! too. It and the scanner alone write the files' rows.
//!
//! The loop keeps the items it has passed to the UI (their files and resume points), so a
//! `Play` of one opens at once, in order with the requests after it; only an item it hasn't
//! seen in this run is looked up by the worker first (`tern_api::library`'s comment).

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

pub(crate) mod arr;
mod arrivals;
mod fetcher;
pub(crate) mod hook;
pub(crate) mod marks;
mod pictures;
pub(crate) mod probe;
pub(crate) mod recorder;
pub(crate) mod region;
pub(crate) mod requested;
mod runtimes;
mod scanner;
mod search;
pub(crate) mod told;
mod warm;
mod worker;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tern_api::library::{Item, ItemId, LibraryError, LibraryEvent, LibraryRequest};
use tern_api::playback::SessionId;
use tern_core::browse::Root;
use tern_core::prefs::{ArrPrefs, LibraryPrefs};
use tern_library::pictures::{Cache, Decoder};
use tern_library::scan::{ReadOnly, Source};
use tern_library::tmdb::http::Transport;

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
/// How long after the program's start a share that can't be listed yet is waited for (not
/// said offline): at a boot the shares come up about a minute after the program.
pub(crate) const SHARES_AT_START: Duration = Duration::from_secs(3 * 60);
/// How often such a share is looked at meanwhile (each look mounts it, if it can).
pub(crate) const SHARES_AT_START_RETRY: Duration = Duration::from_secs(10);
/// The waits before TMDB is tried again after a round found it unreachable; the last
/// repeats. Short first, while the network comes up at boot; a share mounted or a request
/// answered starts them again.
pub(crate) const FETCH_RETRY: [Duration; 11] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(60 * 60),
];
/// Matching's counts go to the journal at most this often while a round runs (and at the
/// end of a round that matched something or failed).
pub(crate) const MATCH_LOG_EVERY: Duration = Duration::from_secs(60);
/// Library requests and records waiting for the worker at most.
pub(crate) const JOBS: usize = 64;
/// Pictures waiting to be decoded at most (past it: `Busy`).
pub(crate) const PICTURE_JOBS: usize = 32;
/// The box's picture cache (on its own card, beside the store).
pub(crate) const PICTURES_PATH: &str = tern_library::pictures::DEFAULT_DIR;
/// IntroDB's data, kept beside it.
pub(crate) const INTRODB_PATH: &str = tern_library::introdb::DEFAULT_PATH;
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
/// The folders of the media sources the effective list names (the sources keeper's,
/// `SourcesConfig::folders`): the only places under the shares' folder the scanner scans.
pub(crate) type SourceFolders = Arc<dyn Fn() -> Result<Vec<PathBuf>, String> + Send + Sync>;
/// Makes the HTTPS to TMDB (FFmpeg's TLS on the box; a fake in tests; none without FFmpeg).
pub(crate) type MakeTransport = Arc<dyn Fn() -> Option<Box<dyn Transport>> + Send + Sync>;
/// Makes the pictures' decoder (FFmpeg's on the box).
pub(crate) type MakeDecoder = Arc<dyn Fn() -> Box<dyn Decoder> + Send + Sync>;

/// How the library is set up.
pub(crate) struct LibraryConfig {
    /// The store's file.
    pub(crate) path: PathBuf,
    /// The core's places: what the scanner finds its places in.
    pub(crate) roots: Vec<Root>,
    /// The media sources' folders: of the shares' folder's folders, only these are places.
    pub(crate) sources: SourceFolders,
    pub(crate) source: MakeSource,
    pub(crate) wall: WallClock,
    pub(crate) daily: Duration,
    pub(crate) retry: Vec<Duration>,
    /// How long after the start a share not up yet is waited for ([`SHARES_AT_START`]), and
    /// how often it is looked at meanwhile ([`SHARES_AT_START_RETRY`]).
    pub(crate) shares_at_start: Duration,
    pub(crate) shares_at_start_retry: Duration,
    /// The TMDB thread's waits after a round found TMDB unreachable ([`FETCH_RETRY`]).
    pub(crate) fetch_retry: Vec<Duration>,
    /// Matching's journal line at most this often while a round runs ([`MATCH_LOG_EVERY`]).
    pub(crate) match_log_every: Duration,
    pub(crate) keep_missing: Duration,
    pub(crate) progress_every: Duration,
    /// The picture cache's folder.
    pub(crate) pictures: PathBuf,
    /// IntroDB's data, once fetched ([`marks`]).
    pub(crate) introdb: PathBuf,
    pub(crate) transport: MakeTransport,
    pub(crate) decoder: MakeDecoder,
    /// A file's probe (`tern_media::probe::probe`), and how long a UI waits for it.
    pub(crate) probe: probe::ProbeFn,
    pub(crate) probe_within: Duration,
    /// How long nothing has played before the pictures are read ahead again
    /// ([`warm::SETTLE`]), and the memory available, which bounds them.
    pub(crate) warm_settle: Duration,
    pub(crate) available: warm::Available,
    /// TMDB is searched this long after the last `Search` (`SEARCH_WAIT`).
    pub(crate) search_wait: Duration,
    /// TMDB unreachable to a search: not asked again for this long ([`search::SEARCH_RETRY`]).
    pub(crate) search_retry: Duration,
    /// Where the box's time zone and the zones' countries are read, for Explore's country
    /// when it is automatic ([`region`]).
    pub(crate) zone: region::ZoneFiles,
    /// Makes the HTTP to the user's Radarr or Sonarr ([`arr`]).
    pub(crate) arr: arr::MakeArr,
    /// When what Radarr and Sonarr tell is read and carried out ([`told`]).
    pub(crate) arr_timing: told::ArrTiming,
    /// The box's side of their notification entries ([`hook`]).
    pub(crate) hook: hook::HookConfig,
}

impl LibraryConfig {
    /// The box's: the store at [`DEFAULT_PATH`], the core's listing, the system's clock,
    /// the media sources the keeper's list names.
    pub(crate) fn on_the_box(roots: Vec<Root>, sources: SourceFolders) -> LibraryConfig {
        LibraryConfig {
            path: PathBuf::from(DEFAULT_PATH),
            roots,
            sources,
            source: Arc::new(|| Box::new(ReadOnly::new()) as Box<dyn Source + Send>),
            wall: Arc::new(wall_now),
            daily: DAILY,
            retry: RETRY.to_vec(),
            shares_at_start: SHARES_AT_START,
            shares_at_start_retry: SHARES_AT_START_RETRY,
            fetch_retry: FETCH_RETRY.to_vec(),
            match_log_every: MATCH_LOG_EVERY,
            keep_missing: KEEP_MISSING,
            progress_every: PROGRESS_EVERY,
            pictures: PathBuf::from(PICTURES_PATH),
            introdb: PathBuf::from(INTRODB_PATH),
            transport: Arc::new(|| {
                tern_library::tmdb::box_transport(Path::new(tern_library::tmdb::CA_FILE))
            }),
            decoder: Arc::new(tern_library::pictures::box_decoder),
            probe: Arc::new(tern_media::probe::probe),
            probe_within: tern_api::library::PROBE_WITHIN,
            warm_settle: warm::SETTLE,
            available: Arc::new(warm::available),
            search_wait: tern_api::library::SEARCH_WAIT,
            search_retry: search::SEARCH_RETRY,
            zone: region::ZoneFiles::on_the_box(),
            arr: arr::box_arr(),
            arr_timing: told::ArrTiming::on_the_box(),
            hook: hook::HookConfig::on_the_box(),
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
    /// A `Play` of an item the loop didn't know, looked up: the file that plays and its item
    /// (a show's: its next episode's), or why it can't be played.
    Resolved {
        session: SessionId,
        item: ItemId,
        found: Result<(PathBuf, Item), LibraryError>,
    },
    /// What was looked up for the marks of the episode opened as `open`
    /// ([`LibraryHost::follow`]).
    Follows { open: u64, facts: marks::Facts },
}

/// What the worker is given.
enum Job {
    Ask(LibraryRequest),
    Save(Save),
    /// An episode opened: what its marks need ([`marks::look_up`]).
    Follow {
        open: u64,
        item: ItemId,
    },
    /// A media source removed (ADR-0014): its place's titles go at once, Tern-side only
    /// ([`LibraryHost::forget_place`]); `keep`: what the user left there waits for it.
    ForgetPlace {
        root: PathBuf,
        keep: bool,
    },
}

/// What the loop and the scanner share: a scan asked for, a file playing, the end.
#[derive(Debug, Default)]
struct Wish {
    /// A scan of every place asked (a UI's `Scan`, a place's new setting).
    requested: bool,
    /// A round of every place runs (a `Scan` meanwhile is that round).
    full_round: bool,
    /// A round runs, of every place or of those due.
    scanning: bool,
    playing: bool,
    stop: bool,
    /// The places the last scan of each couldn't list (a share offline), for the media
    /// sources' states ([`LibraryHost::offline_places`]).
    offline: std::collections::BTreeSet<PathBuf>,
    /// The media sources' folders removed since the scanner's round began
    /// ([`LibraryHost::forget_place`]): a scan of a place at or below one stops at its next
    /// folder or batch and writes nothing more. Emptied as the next round begins, before it
    /// reads the sources' list (which no longer names them).
    forgotten: std::collections::BTreeSet<PathBuf>,
    /// How many media sources were removed so far: the told thread's scan stops when it
    /// moves on (that thread keeps no rounds to empty `forgotten` by).
    forgets: u64,
    /// What Radarr and Sonarr told, for the told thread ([`told`]; at most
    /// [`told::TOLD_QUEUE`]).
    told: std::collections::VecDeque<told::Told>,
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

    /// What `service` told, for the told thread in `wait` (`false`: the queue is full, or the
    /// library ends).
    pub(crate) fn tell(
        &self,
        service: tern_library::arr::Service,
        tell: told::Tell,
        wait: Duration,
    ) -> bool {
        let mut w = self.lock();
        if w.stop {
            return false;
        }
        let pushed = told::push(
            &mut w.told,
            told::Told {
                service,
                tell,
                due: std::time::Instant::now() + wait,
                tries: 0,
            },
        );
        drop(w);
        self.changed.notify_all();
        pushed
    }
}

/// The backups' way to the library (`crate::backup`), on their own thread.
pub(crate) struct Hold {
    path: PathBuf,
    /// Says once that the worker has opened the store (repaired it first, if asked), and
    /// whether it could.
    pub(crate) ready: mpsc::Receiver<bool>,
    /// The titles asked for.
    pub(crate) asked: Arc<requested::Requested>,
    shared: Arc<Shared>,
    fetch: Arc<fetcher::FetchShared>,
    notify: Notify,
}

/// What the library is busy with ([`Hold::busy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    /// A file plays (a scan may wait for its end).
    Playing,
    /// A scan runs, or one that was asked for is about to.
    Scanning,
}

impl Hold {
    /// What no backup is made beside; none: neither a file plays nor a scan runs.
    pub(crate) fn busy(&self) -> Option<Busy> {
        let wish = self.shared.lock();
        if wish.playing {
            return Some(Busy::Playing);
        }
        // (a scan asked for is taken from `requested` a moment before it runs)
        (wish.scanning || wish.requested || wish.full_round).then_some(Busy::Scanning)
    }

    /// The store, once [`Hold::ready`] has said it is open.
    pub(crate) fn open(&self) -> tern_library::store::Result<tern_library::store::Library> {
        tern_library::store::Library::open(&self.path)
    }

    /// The marks or the choices were restored: every row and list said to have changed, and
    /// what is to be fetched fetched.
    pub(crate) fn restored(&self, rescan: bool) {
        for kind in [
            tern_api::library::Kind::Films,
            tern_api::library::Kind::Shows,
        ] {
            let rows = tern_api::library::Row::ALL
                .into_iter()
                .map(|row| LibraryEvent::RowChanged { row, kind });
            for event in rows.chain([LibraryEvent::ListChanged { kind }]) {
                (self.notify)(LibraryNote::Event(event, Vec::new()));
            }
        }
        self.fetch.kick();
        if rescan {
            self.shared.set(|w| w.requested = true);
        }
    }
}

#[cfg(test)]
impl Hold {
    /// One over the store at `path` with no library's threads, the titles asked for beside it:
    /// for the backups' tests.
    pub(crate) fn alone(path: &Path, notify: Notify) -> Hold {
        let shared = Shared {
            wish: Mutex::default(),
            changed: Condvar::new(),
        };
        Hold {
            path: path.to_path_buf(),
            ready: mpsc::channel().1,
            asked: Arc::new(requested::Requested::new(
                path.with_file_name(requested::REQUESTED_NAME),
            )),
            shared: Arc::new(shared),
            fetch: Arc::default(),
            notify,
        }
    }

    pub(crate) fn set_busy(&self, playing: bool, scanning: bool) {
        self.shared.set(|w| {
            w.playing = playing;
            w.scanning = scanning;
        });
    }

    /// Whether a scan was asked for.
    pub(crate) fn scan_asked(&self) -> bool {
        self.shared.lock().requested
    }
}

/// The library's threads, and the loop's way to them. Dropped: the worker carries out
/// what waits (the last records among it) and ends, joined; the scanner stops between two
/// folders, joined; either is left after a while if a share holds it in the kernel.
pub(crate) struct LibraryHost {
    jobs: Option<SyncSender<Job>>,
    pictures: Option<SyncSender<pictures::PictureJob>>,
    worker: Option<JoinHandle<()>>,
    scanner: Option<JoinHandle<()>>,
    /// What Radarr and Sonarr told, carried out also while a file plays ([`scanner`]).
    teller: Option<JoinHandle<()>>,
    fetcher: Option<JoinHandle<()>>,
    decoder: Option<JoinHandle<()>>,
    /// The pictures asked for and not answered yet: the read ahead steps back for them.
    waiting: Arc<AtomicUsize>,
    warmer: Option<JoinHandle<()>>,
    searcher: Option<JoinHandle<()>>,
    arrer: Option<JoinHandle<()>>,
    prober: Option<probe::Prober>,
    shared: Arc<Shared>,
    fetch: Arc<fetcher::FetchShared>,
    search: Arc<search::SearchShared>,
    arr: Arc<arr::ArrShared>,
    /// What the box keeps of its entries on Radarr and Sonarr ([`hook`]).
    hooks: Arc<hook::Hooks>,
    /// Explore's country worked out from these when it is automatic.
    zone: region::ZoneFiles,
    hold: Option<Hold>,
}

impl LibraryHost {
    /// Starts the worker (which opens the store) and the scanner (which scans once the store
    /// is open, at once).
    pub(crate) fn start(cfg: LibraryConfig, notify: Notify) -> io::Result<LibraryHost> {
        let (jobs_tx, jobs_rx) = mpsc::sync_channel::<Job>(JOBS);
        let (pictures_tx, pictures_rx) = mpsc::sync_channel::<pictures::PictureJob>(PICTURE_JOBS);
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();
        let (fetch_ready_tx, fetch_ready_rx) = mpsc::channel::<bool>();
        let (pictures_ready_tx, pictures_ready_rx) = mpsc::channel::<bool>();
        let (warm_ready_tx, warm_ready_rx) = mpsc::channel::<bool>();
        let (search_ready_tx, search_ready_rx) = mpsc::channel::<bool>();
        let (told_ready_tx, told_ready_rx) = mpsc::channel::<bool>();
        let (arr_ready_tx, arr_ready_rx) = mpsc::channel::<bool>();
        let (hold_ready_tx, hold_ready_rx) = mpsc::channel::<bool>();
        let shared = Arc::new(Shared::default());
        let fetch = Arc::new(fetcher::FetchShared::default());
        let introdb = tern_library::introdb::Kept::new(cfg.introdb.clone());
        let prober = probe::Prober::start(cfg.probe.clone(), notify.clone(), cfg.probe_within)?;
        let w = worker::Worker {
            probe: prober.asker(),
            path: cfg.path.clone(),
            pictures: Cache::new(cfg.pictures.clone()),
            damaged: false,
            source: (cfg.source)(),
            wall: cfg.wall.clone(),
            notify: notify.clone(),
            fetch: fetch.clone(),
            introdb: introdb.clone(),
        };
        let worker = threads::spawn("library", move || {
            w.run(
                jobs_rx,
                vec![
                    ready_tx,
                    fetch_ready_tx,
                    pictures_ready_tx,
                    warm_ready_tx,
                    search_ready_tx,
                    arr_ready_tx,
                    told_ready_tx,
                    hold_ready_tx,
                ],
            )
        })?;
        let mut host = LibraryHost {
            jobs: Some(jobs_tx),
            pictures: Some(pictures_tx),
            worker: Some(worker),
            scanner: None,
            teller: None,
            fetcher: None,
            decoder: None,
            waiting: Arc::default(),
            warmer: None,
            searcher: None,
            arrer: None,
            prober: Some(prober),
            shared: shared.clone(),
            fetch: fetch.clone(),
            search: Arc::new(search::SearchShared::default()),
            arr: Arc::new(arr::ArrShared::default()),
            hooks: Arc::new(hook::Hooks::default()),
            zone: cfg.zone.clone(),
            hold: None,
        };
        let cache = Cache::new(cfg.pictures.clone());
        let asked = Arc::new(requested::Requested::new(
            cfg.hook.state.with_file_name(requested::REQUESTED_NAME),
        ));
        host.hold = Some(Hold {
            path: cfg.path.clone(),
            ready: hold_ready_rx,
            asked: asked.clone(),
            shared: shared.clone(),
            fetch: fetch.clone(),
            notify: notify.clone(),
        });
        let arrivals = Arc::new(arrivals::Arrivals::new(
            asked.clone(),
            cfg.wall.clone(),
            notify.clone(),
            &cfg.arr_timing,
        ));
        let f = fetcher::FetchThread {
            path: cfg.path.clone(),
            transport: (cfg.transport)(),
            cache: cache.clone(),
            wall: cfg.wall.clone(),
            notify: notify.clone(),
            shared: fetch.clone(),
            recheck: cfg.daily,
            retry: cfg.fetch_retry.clone(),
            progress_every: cfg.progress_every,
            log_every: cfg.match_log_every,
            arrivals: arrivals.clone(),
            runtimes: runtimes::Runtimes::new(
                host.prober.as_ref().and_then(probe::Prober::asker),
                cfg.probe_within,
            ),
            introdb,
            introdb_off: false,
        };
        // a failed start of a thread stops those started (the host's drop)
        host.fetcher = Some(threads::spawn("library-tmdb", move || {
            f.run(fetch_ready_rx)
        })?);
        let p = pictures::PictureThread {
            path: cfg.path.clone(),
            cache: cache.clone(),
            decoder: (cfg.decoder)(),
            wall: cfg.wall.clone(),
            notify: notify.clone(),
            fetch: fetch.clone(),
            waiting: host.waiting.clone(),
        };
        host.decoder = Some(threads::spawn("library-pictures", move || {
            p.run(pictures_rx, pictures_ready_rx)
        })?);
        let ahead = warm::WarmThread {
            path: cfg.path.clone(),
            cache,
            shared: shared.clone(),
            waiting: host.waiting.clone(),
            available: cfg.available.clone(),
            settle: cfg.warm_settle,
            said: warm::journal(),
        };
        host.warmer = Some(threads::spawn("library-warm", move || {
            ahead.run(warm_ready_rx)
        })?);
        let q = search::SearchThread {
            path: cfg.path.clone(),
            transport: (cfg.transport)(),
            notify: notify.clone(),
            shared: host.search.clone(),
            fetch: fetch.clone(),
            wait: cfg.search_wait,
            retry: cfg.search_retry,
        };
        host.searcher = Some(threads::spawn("library-search", move || {
            q.run(search_ready_rx)
        })?);
        let a = arr::ArrThread {
            shared: host.arr.clone(),
            make: cfg.arr.clone(),
            tmdb: (cfg.transport)(),
            fetch: fetch.clone(),
            notify: notify.clone(),
            path: cfg.path.clone(),
            wall: cfg.wall.clone(),
            timing: cfg.arr_timing.clone(),
            library: shared.clone(),
            hook: cfg.hook.clone(),
            hooks: host.hooks.clone(),
            tvdb_of: std::collections::HashMap::new(),
            seasons_of: std::collections::HashMap::new(),
            asked,
        };
        host.arrer = Some(threads::spawn("library-arr", move || a.run(arr_ready_rx))?);
        let t = scanner::ToldScanner {
            path: cfg.path.clone(),
            roots: cfg.roots.clone(),
            sources: cfg.sources.clone(),
            source: (cfg.source)(),
            wall: cfg.wall.clone(),
            shared: shared.clone(),
            fetch: fetch.clone(),
            notify: notify.clone(),
            teller: told::Teller::default(),
            told_retry: cfg.arr_timing.retry.clone(),
            arrivals,
        };
        host.teller = Some(threads::spawn("library-told", move || {
            t.run(told_ready_rx)
        })?);
        let s = scanner::Scanner {
            path: cfg.path,
            roots: cfg.roots,
            sources: cfg.sources,
            source: (cfg.source)(),
            wall: cfg.wall,
            daily: cfg.daily,
            retry: cfg.retry,
            shares_at_start: cfg.shares_at_start,
            shares_at_start_retry: cfg.shares_at_start_retry,
            keep_missing: cfg.keep_missing,
            progress_every: cfg.progress_every,
            shared,
            fetch,
            notify,
        };
        host.scanner = Some(threads::spawn("library-scan", move || s.run(ready_rx))?);
        Ok(host)
    }

    /// Radarr and Sonarr, those the box has an entry of its own on as it last knew: nothing
    /// is asked of them.
    pub(crate) fn entries_on(&self) -> Vec<tern_library::arr::Service> {
        use tern_library::arr::Service;
        let d = self.hooks.lock();
        [Service::Radarr, Service::Sonarr]
            .into_iter()
            .filter(|s| d.apps.get(s).is_some_and(|a| a.entry.is_some()))
            .collect()
    }

    /// The backups' way to it, given once.
    pub(crate) fn hold(&mut self) -> Option<Hold> {
        self.hold.take()
    }

    /// A UI's library request for the worker (not `Scan`, which is the scanner's:
    /// [`LibraryHost::scan`]; nor `Picture`, `Search` and the requests to Radarr and Sonarr
    /// (`RequestTitle`, `RequestSeasons`, `ArrStatus`, `ArrHook…`, `ArrTitleState`,
    /// `ArrChoices`), which have
    /// threads of their own); `Busy` when [`JOBS`] wait already.
    pub(crate) fn ask(&self, r: LibraryRequest) -> Result<(), LibraryError> {
        if matches!(
            r,
            LibraryRequest::RequestTitle { .. }
                | LibraryRequest::RequestSeasons { .. }
                | LibraryRequest::ArrStatus { .. }
                | LibraryRequest::ArrHookPreview { .. }
                | LibraryRequest::ArrHookInstall { .. }
                | LibraryRequest::ArrHookRemove { .. }
                | LibraryRequest::ArrTitleState { .. }
                | LibraryRequest::ArrChoices { .. }
        ) {
            return self.arr.ask(&r);
        }
        if let LibraryRequest::Picture {
            id,
            picture,
            max_width,
            max_height,
        } = r
        {
            let Some(tx) = &self.pictures else {
                return Err(LibraryError::NoLibrary);
            };
            let job = pictures::PictureJob {
                id,
                picture,
                max_width,
                max_height,
            };
            self.waiting.fetch_add(1, Ordering::Relaxed);
            return tx.try_send(job).map_err(|e| {
                self.waiting.fetch_sub(1, Ordering::Relaxed);
                match e {
                    TrySendError::Full(_) => LibraryError::Busy,
                    TrySendError::Disconnected(_) => LibraryError::NoLibrary,
                }
            });
        }
        if let LibraryRequest::Search { id, query } = r {
            // the search's own thread: a newer search supersedes one not yet taken
            self.search.ask(id, query);
            return Ok(());
        }
        self.send(Job::Ask(r))
    }

    /// The library's settings (the TMDB and MDBList keys, the language, the adult switch,
    /// the picture cache's size, the score "Top rated" is by, Explore's country and English
    /// switch): a change starts a round of matching with them. Explore's country is worked
    /// out here when it is automatic ([`region::ZoneFiles::region`]). The events for the UI
    /// it makes (Explore's lists changed).
    pub(crate) fn set_prefs(&self, prefs: LibraryPrefs) -> Vec<LibraryEvent> {
        let region = self.zone.region(&prefs);
        self.fetch.set_prefs(prefs, region)
    }

    /// The settings of the requests to Radarr and Sonarr, from now on.
    pub(crate) fn set_arr(&self, prefs: ArrPrefs) {
        self.arr.set_prefs(prefs);
    }

    /// A record for the worker. One the queue has no room for is lost (logged): the next
    /// record of the file covers it.
    pub(crate) fn save(&self, s: Save) {
        if let Err(e) = self.send(Job::Save(s)) {
            log!("library: a record of the file playing is lost ({e:?}): the store is busy");
        }
    }

    /// The episode `item` opened as `open`: what its marks need, looked up by the worker and
    /// answered as [`LibraryNote::Follows`]. `Busy` when [`JOBS`] wait already.
    pub(crate) fn follow(&self, open: u64, item: ItemId) -> Result<(), LibraryError> {
        self.send(Job::Follow { open, item })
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

    /// A media source removed: the places at `root` and below taken out of the library at
    /// once (the worker's `Library::forget_place`: their files' rows and the user's state of
    /// them; the files never touched), then every kind's rows and lists said changed. Not a
    /// UI's request: the sources keeper asks it after the list was written. A scan of the
    /// place in progress is told first, so it stops and writes nothing more (its writes check
    /// in their transaction, so none lands after the worker's removal). `Busy` when the
    /// worker's queue is full. `keep`: the user's state and choices of its files wait for them
    /// (`Library::forget_place_keeping`), as a restore of the sources only changes the sources.
    pub(crate) fn forget_place(&self, root: PathBuf, keep: bool) -> Result<(), LibraryError> {
        self.shared.set(|w| {
            w.offline.retain(|p| !p.starts_with(&root));
            w.forgotten.insert(root.clone());
            w.forgets += 1;
        });
        self.send(Job::ForgetPlace { root, keep })
    }

    /// The places whose last scan found them offline.
    pub(crate) fn offline_places(&self) -> Vec<PathBuf> {
        self.shared.lock().offline.iter().cloned().collect()
    }

    /// Every place scanned now (a scan of every place already running is this one).
    pub(crate) fn scan(&self) {
        self.shared.set(|w| {
            if !w.full_round {
                w.requested = true;
            }
        });
    }

    /// The box slept and its shares list again: every place scanned now, and what waits for the
    /// network (TMDB, the ratings) asked at once. The waits of both are on a clock that stood
    /// still. (Radarr's and Sonarr's histories: `arr` sees a sleep by itself.)
    pub(crate) fn woke(&self) {
        self.scan();
        self.fetch.network_up();
    }

    /// Whether a file plays: the scanner steps back while one does.
    pub(crate) fn playing(&self, playing: bool) {
        if self.shared.lock().playing != playing {
            self.shared.set(|w| w.playing = playing);
        }
        self.fetch.playing(playing);
    }
}

impl Drop for LibraryHost {
    fn drop(&mut self) {
        self.shared.set(|w| w.stop = true);
        self.fetch.stop();
        self.search.stop();
        self.arr.stop();
        // the worker carries out what waits, then ends; the pictures' thread too
        drop(self.jobs.take());
        drop(self.pictures.take());
        if let Some(t) = self.worker.take() {
            join_within(t, WORKER_PATIENCE, "worker");
        }
        if let Some(t) = self.scanner.take() {
            join_within(t, SCANNER_PATIENCE, "scanner");
        }
        if let Some(t) = self.teller.take() {
            join_within(t, SCANNER_PATIENCE, "told thread");
        }
        // between two requests, or in one (bounded by its timeout): left after a while
        if let Some(t) = self.fetcher.take() {
            join_within(t, SCANNER_PATIENCE, "TMDB thread");
        }
        if let Some(t) = self.decoder.take() {
            join_within(t, SCANNER_PATIENCE, "pictures' thread");
        }
        // between two searches, or waiting for its TMDB thread's request (bounded)
        if let Some(t) = self.searcher.take() {
            join_within(t, 2 * SCANNER_PATIENCE, "search thread");
        }
        // between two jobs, or in a call to an instance (bounded by its timeout)
        if let Some(t) = self.arrer.take() {
            join_within(t, SCANNER_PATIENCE, "requests' thread");
        }
        // its jobs' end gone with the worker: between two jobs, or in a probe (left)
        if let Some(mut p) = self.prober.take() {
            p.stop(SCANNER_PATIENCE);
        }
        // between two reads, or in one of the card's: left at once
        if let Some(t) = self.warmer.take() {
            warm::leave(t);
        }
    }
}

/// Joins the library's thread `name` if it ends within `patience`; else leaves it (a share
/// holds it in the kernel) to end with the process.
pub(crate) fn join_within(t: JoinHandle<()>, patience: Duration, name: &str) {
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
pub(crate) fn open(path: &Path) -> Option<tern_library::store::Library> {
    open_or_why(path).ok()
}

/// As [`open`]; why it can't be opened.
fn open_or_why(path: &Path) -> tern_library::store::Result<tern_library::store::Library> {
    if let Some(dir) = path.parent()
        && let Err(e) = tern_core::store::make_dir(dir)
    {
        log!("library: can't make {}: {e}", dir.display());
    }
    tern_library::store::Library::open(path)
        .inspect_err(|e| log!("library: can't open {}: {e}", path.display()))
}

#[cfg(test)]
pub(crate) mod tests;
