// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The weekly backup, one made on asking, and the restore in parts
//! (docs/decisions/0023-weekly-backup.md;
//! `tern_api::backup` is what a UI sees of it), on a thread of their own, `backups`: the box's
//! card can hold a read or a write for many seconds, and nothing on the screen waits for this
//! one. The loop gives it the UI's requests ([`Backups::ask`]) and hands on its answers
//! ([`BackupNote`]).
//!
//! **What is in one** comes from where each part is kept: the marks and the choices from the
//! library's store (`tern_library::store::backup`), over a connection of the thread's own; the
//! titles asked for from `library::requested`; the settings from the loop, which holds them
//! ([`Call::Settings`]); the sources from their two files ([`SourcesConfig::own`]); WireGuard's
//! config from the file its helper keeps ([`WIREGUARD_CONF`]), since the helper shows it to
//! nobody, and whether it is on from the helper. The file's form is [`format`]'s.
//!
//! **The files**, [`DIR`]: `tern-backup-<when made>.txt`, when in seconds since 1970, which is
//! also the name a UI knows it by. Each has a number, one more than any there. **The order** is
//! by when they were made; one made later than the clock says now was made while the clock was
//! wrong, and comes after those with a lower number instead. So files copied from another box
//! find their place, and a clock put right moves nothing.
//!
//! **When** ([`Keeper::look`], [`FIRST_LOOK`] after the start and every [`LOOK_EVERY`]): the
//! newest is [`EVERY`] old (or as far in the future: a clock that was wrong holds nothing
//! back for ever), or there is none; no file plays, no scan runs, and the clock is set
//! ([`Keeper::clock_is_set`]). One that couldn't be made is tried again after [`TRY_AGAIN`].
//! Before the box sleeps with the TV the loop has it look at once ([`Backups::look_now`]).
//! It is written, read back from the card and only then given its name
//! (`tern_core::store::save_checked`), and only after that the oldest go, down to [`KEEP`]:
//! those of which nothing reads first. What a power cut left half written goes at the next
//! look.
//!
//! **On asking** ([`Keeper::make_asked`]): the same one by the same rules, but for the newest's
//! age. One asked for while another is being made is refused, not made after it: two in a row
//! would leave nothing of the weeks before.
//!
//! **A restore** goes part by part in [`Part::ALL`]'s order, each whole or not at all by the
//! means of who keeps it: a transaction for the marks and one for the choices, the settings'
//! and the sources' keepers on the loop ([`Call`]), WireGuard's helper. All the parts asked for
//! are read and checked before the first is touched.
//!
//! **Secrets.** A backup has the keys, the passwords and WireGuard's private key: the folder is
//! `0700` and the files `0600`, and the journal gets counts and outcomes only.

pub(crate) mod format;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_api::backup::{
    Backup, BackupAt, BackupError, BackupEvent, BackupRequest, Backups as Listed, EVERY, Held,
    KEEP, Marks, Part, PartDone, PartState, Restored,
};
use tern_api::setup::WireGuardConfig;
use tern_core::store::{self, Store};
use tern_library::store::Library;
use tern_library::store::backup::{Counts, titles_marked};
use tern_library::store::repair::Health;

use crate::library::{Busy, Hold, WallClock};
use crate::sources::{OwnSources, SourcesConfig};
use crate::ssh::Wiped;
use crate::threads;
use crate::wireguard::WireGuardGate;
use format::{Contents, Vpn};

macro_rules! log {
    ($($arg:tt)*) => { say(format!($($arg)*)) };
}

/// A line for the journal (and, in tests, for the test's sink: no secret may reach it).
fn say(line: String) {
    eprintln!("tern-shell: {line}");
    #[cfg(test)]
    tests::SAID
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(line);
}

/// Where the backups are, on the box's own card.
pub(crate) const DIR: &str = "/storage/.config/tern-shell/backups";
/// The config `tern-wireguard` keeps, root's alone as this program is.
pub(crate) const WIREGUARD_CONF: &str = "/storage/.config/tern-wireguard.conf";
/// There once the box's clock was set from the network in this run (`systemd-timesyncd`).
const CLOCK_SYNCED: &str = "/run/systemd/timesync/synchronized";
/// The first look for one that is due, after the start: the shares are mounted and the first
/// scan is over by then.
const FIRST_LOOK: Duration = Duration::from_secs(5 * 60);
const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);
/// The next look at one that is due and couldn't be made.
const TRY_AGAIN: Duration = Duration::from_secs(3600);
/// How long after the start a clock behind what the box already knows is taken for one not set
/// yet: the network gives the time within a minute, where there is one. A backup made by a
/// wrong clock costs its place in the order only.
const CLOCK_WITHIN: Duration = Duration::from_secs(3600);
/// No box had this program before (2026-01-01): a clock behind it isn't set.
const NOT_BEFORE: i64 = 1_767_225_600;
/// A clock may be corrected by this much without having been wrong.
const SKEW: i64 = 24 * 3600;
/// How long the store is waited for at the start (a repair of it first, if one was asked).
const STORE_WITHIN: Duration = Duration::from_secs(60);
/// The largest WireGuard config read.
const WIREGUARD_MAX: usize = tern_api::setup::WIREGUARD_CONFIG_MAX;
/// Requests waiting for the thread at most.
const JOBS: usize = 8;
/// How long the program's end waits for the thread: what it does is whole or not done, so it may
/// be left where the card holds it.
const PATIENCE: Duration = Duration::from_secs(3);

const PREFIX: &str = "tern-backup-";
const SUFFIX: &str = ".txt";
/// A file's mode: it holds the keys and the passwords.
const MODE: u32 = 0o600;

/// How the backups are set up.
pub(crate) struct BackupsConfig {
    pub(crate) dir: PathBuf,
    pub(crate) sources: Option<SourcesConfig>,
    pub(crate) wireguard_conf: PathBuf,
    pub(crate) clock_synced: PathBuf,
    pub(crate) wall: WallClock,
    pub(crate) first_look: Duration,
    pub(crate) look_every: Duration,
    pub(crate) try_again: Duration,
    pub(crate) clock_within: Duration,
}

impl BackupsConfig {
    pub(crate) fn on_the_box(sources: SourcesConfig) -> BackupsConfig {
        BackupsConfig {
            dir: PathBuf::from(DIR),
            sources: Some(sources),
            wireguard_conf: PathBuf::from(WIREGUARD_CONF),
            clock_synced: PathBuf::from(CLOCK_SYNCED),
            wall: Arc::new(crate::library::wall_now),
            first_look: FIRST_LOOK,
            look_every: LOOK_EVERY,
            try_again: TRY_AGAIN,
            clock_within: CLOCK_WITHIN,
        }
    }
}

/// What the thread needs of the loop, which keeps the settings and the sources.
pub(crate) enum Call {
    /// The settings a backup keeps.
    Settings,
    RestoreSettings(Store),
    RestoreSources(OwnSources),
}

/// The loop's answer to a [`Call`].
pub(crate) enum Reply {
    Settings(Store),
    Done(PartDone),
}

/// What the thread does next.
enum Job {
    /// And when it was asked.
    Ask(BackupRequest, Instant),
    /// [`Backups::look_now`].
    Look,
}

/// News of the thread for the loop.
pub(crate) enum BackupNote {
    /// For the UI.
    Event(BackupEvent),
    /// The look [`Backups::look_now`] asked for is over: one that was due is made, if it could
    /// be.
    Looked,
    /// Answered on `reply`.
    Call {
        call: Call,
        reply: SyncSender<Reply>,
    },
}

type Post = Arc<dyn Fn(BackupNote) + Send + Sync>;

/// The thread, and the loop's way to it.
pub(crate) struct Backups {
    jobs: Option<SyncSender<Job>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Backups {
    pub(crate) fn start(
        cfg: BackupsConfig,
        library: Option<Hold>,
        wireguard: Option<Arc<WireGuardGate>>,
        post: Post,
    ) -> std::io::Result<Backups> {
        let (tx, rx) = mpsc::sync_channel(JOBS);
        let stop = Arc::new(AtomicBool::new(false));
        let now = Instant::now();
        let keeper = Keeper {
            began: now,
            next: now + cfg.first_look,
            cfg,
            library,
            store_open: false,
            wireguard,
            post,
            stop: stop.clone(),
            held: None,
            reads: None,
            made: None,
        };
        let thread = threads::spawn("backups", move || keeper.run(&rx))?;
        Ok(Backups {
            jobs: Some(tx),
            stop,
            thread: Some(thread),
        })
    }

    /// A UI's request for the thread, or why there is no other answer.
    pub(crate) fn ask(&self, request: BackupRequest) -> Result<(), BackupEvent> {
        let Some(jobs) = &self.jobs else {
            return Err(request.refused(BackupError::Unavailable));
        };
        let (job, error) = match jobs.try_send(Job::Ask(request, Instant::now())) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Full(job)) => (job, BackupError::Backlog),
            Err(TrySendError::Disconnected(job)) => (job, BackupError::Unavailable),
        };
        match job {
            Job::Ask(r, _) => Err(r.refused(error)),
            Job::Look => Ok(()),
        }
    }

    /// Makes one now if one is due, before the box sleeps: answered [`BackupNote::Looked`].
    /// False when the thread can't be asked.
    pub(crate) fn look_now(&self) -> bool {
        (self.jobs.as_ref()).is_some_and(|jobs| jobs.try_send(Job::Look).is_ok())
    }
}

impl Drop for Backups {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        drop(self.jobs.take());
        let Some(t) = self.thread.take() else {
            return;
        };
        let end = Instant::now() + PATIENCE;
        while !t.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        if !t.is_finished() {
            log!("backup: its thread is left: the card or a helper holds it");
        } else if t.join().is_err() {
            log!("backup: its thread panicked");
        }
    }
}

/// A file in the folder.
struct Kept {
    at: u64,
    path: PathBuf,
}

/// A file read.
struct Opened {
    at: u64,
    number: u64,
    path: PathBuf,
    parts: Vec<(Part, PartState)>,
    /// Nothing of it reads, and no newer Tern's either.
    lost: bool,
}

struct Keeper {
    cfg: BackupsConfig,
    library: Option<Hold>,
    /// The worker has opened the store ([`Hold::ready`]).
    store_open: bool,
    wireguard: Option<Arc<WireGuardGate>>,
    post: Post,
    stop: Arc<AtomicBool>,
    began: Instant,
    /// When to look next whether one is due.
    next: Instant,
    held: Option<Held>,
    /// The backup of this week, once it was seen to read.
    reads: Option<u64>,
    /// When the last one of this run was done.
    made: Option<Instant>,
}

fn open(file: &Kept) -> Opened {
    let bytes = store::read_whole(&file.path, format::MAX_BYTES).map(Wiped);
    let read = bytes.as_ref().ok().map(|b| format::read(&b.0));
    let part = |p| read.as_ref().map_or(PartState::Damaged, |r| r.part(p));
    Opened {
        at: file.at,
        number: read.as_ref().and_then(|r| r.number).unwrap_or(0),
        path: file.path.clone(),
        parts: Part::ALL.map(|p| (p, part(p))).to_vec(),
        lost: read.as_ref().is_none_or(|r| r.nothing() && !r.newer),
    }
}

/// The backup's name for `at`.
fn file_name(at: u64) -> String {
    format!("{PREFIX}{at}{SUFFIX}")
}

/// When the file `name` was made, if it is a backup's name.
fn named(name: &str) -> Option<u64> {
    let at = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let n = at.parse().ok()?;
    // one name each: not `+5`, not `005`
    (at == u64::to_string(&n)).then_some(n)
}

impl Keeper {
    fn run(mut self, jobs: &Receiver<Job>) {
        loop {
            match jobs.recv_timeout(self.next.saturating_duration_since(Instant::now())) {
                Ok(_) if self.stopping() => return,
                Ok(Job::Ask(request, asked)) => self.answer(&request, asked),
                Ok(Job::Look) => {
                    self.look_and_plan();
                    (self.post)(BackupNote::Looked);
                }
                Err(RecvTimeoutError::Timeout) => self.look_and_plan(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn look_and_plan(&mut self) {
        let after = self.look();
        self.next = Instant::now() + after;
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn tell(&self, event: BackupEvent) {
        (self.post)(BackupNote::Event(event));
    }

    /// The loop's answer to `call`; none when the program ends instead. Waited for however long
    /// the loop takes: a change it makes late is made, and said to be.
    fn call(&self, call: Call) -> Option<Reply> {
        let (reply, answer) = mpsc::sync_channel(1);
        (self.post)(BackupNote::Call { call, reply });
        loop {
            match answer.recv_timeout(Duration::from_millis(100)) {
                Ok(r) => return Some(r),
                Err(RecvTimeoutError::Timeout) if !self.stopping() => {}
                Err(_) => return None,
            }
        }
    }

    // --- the files ---

    /// The backups' files, by their names.
    fn files(&self) -> std::io::Result<Vec<Kept>> {
        let entries = match std::fs::read_dir(&self.cfg.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(at) = named(&name) {
                out.push(Kept {
                    at,
                    path: entry.path(),
                });
            } else if name.strip_suffix(".tmp").and_then(named).is_some() {
                log!("backup: what was left of one cut short goes");
                if let Err(e) = store::remove(&entry.path()) {
                    log!("backup: it couldn't be removed: {}", e.kind());
                }
            }
        }
        Ok(out)
    }

    /// Every backup read and checked now, the newest first (the module's order).
    fn opened(&self) -> std::io::Result<Vec<Opened>> {
        let mut out = Vec::new();
        for file in self.files()? {
            out.push(open(&file));
        }
        let latest = u64::try_from((self.cfg.wall)() + SKEW).unwrap_or(0);
        // those made while the clock was wrong: by their number among the others
        let after = |number: u64| {
            (out.iter().filter(|o| o.at <= latest && o.number < number))
                .map(|o| o.at)
                .max()
                .unwrap_or(0)
        };
        let mut keys: Vec<(u64, u64, u64)> = out
            .iter()
            .map(|o| match o.at <= latest {
                true => (o.at, o.number, o.at),
                false => (after(o.number), o.number, o.at),
            })
            .collect();
        keys.sort_by(|a, b| b.cmp(a));
        out.sort_by_key(|o| keys.iter().position(|k| k.2 == o.at));
        Ok(out)
    }

    fn list(&self) -> Result<Listed, BackupError> {
        let opened = self.opened().map_err(|e| {
            log!("backup: the folder can't be read: {}", e.kind());
            BackupError::Unavailable
        })?;
        Ok(Listed {
            kept: (opened.into_iter())
                .map(|o| Backup {
                    at: BackupAt(o.at),
                    parts: o.parts,
                })
                .collect(),
            held: self.held,
        })
    }

    /// The backup `at`, read now; none if it isn't kept or doesn't read at all.
    fn bytes(&self, at: BackupAt) -> Option<Wiped> {
        let path = self.cfg.dir.join(file_name(at.0));
        store::read_whole(&path, format::MAX_BYTES).ok().map(Wiped)
    }

    // --- making one ---

    /// Makes one if one is due and this is the time; when to look again.
    fn look(&mut self) -> Duration {
        let every = self.cfg.look_every;
        let due = match self.due() {
            Ok(due) => due,
            Err(e) => {
                log!("backup: the folder can't be read: {}", e.kind());
                self.hold_due(Held::Failed);
                return self.cfg.try_again;
            }
        };
        if !due {
            // (one asked for was held back, and the weekly one isn't)
            self.hold(None);
            return every;
        }
        let busy = |k: &Keeper| k.library.as_ref().is_none_or(|l| l.busy().is_some());
        if busy(self) {
            return every;
        }
        let mut lib = match self.store() {
            Ok(lib) => lib,
            Err(_) if self.stopping() => return every,
            Err(held) => {
                self.hold_due(held);
                return self.cfg.try_again;
            }
        };
        // (again: a file may have begun while the store was waited for)
        if !self.clock_is_set(&mut lib) || busy(self) {
            return every;
        }
        let began = Instant::now();
        let made = self.make(&mut lib);
        if self.stopping() {
            return every;
        }
        match made {
            Ok((_, said)) => {
                log!("backup: made in {} ms: {said}", began.elapsed().as_millis());
                self.is_made();
                every
            }
            Err(held) => {
                self.hold_due(held);
                self.cfg.try_again
            }
        }
    }

    /// One asked for ([`BackupRequest::Make`]) at `asked`, however old the newest is; said once
    /// in the journal, made or not.
    fn make_asked(&mut self, asked: Instant) -> Result<BackupAt, BackupError> {
        let began = Instant::now();
        let made = self.make_now(asked);
        match &made {
            Ok((_, said)) => log!(
                "backup: asked for, made in {} ms: {said}",
                began.elapsed().as_millis()
            ),
            Err(why) => log!("backup: asked for, none made ({why:?}); those kept stay"),
        }
        made.map(|(at, _)| at)
    }

    fn make_now(&mut self, asked: Instant) -> Result<(BackupAt, String), BackupError> {
        if self.made.is_some_and(|made| asked < made) {
            // the weekly one was being made as it was asked for
            return Err(BackupError::Busy);
        }
        if self.library.is_none() {
            return Err(BackupError::Store);
        }
        // (first: a scan asked for of a store that can't be opened never runs)
        let mut lib = self.store().map_err(|held| self.not_made(held))?;
        match self.library.as_ref().and_then(Hold::busy) {
            Some(Busy::Playing) => return Err(BackupError::Busy),
            Some(Busy::Scanning) => return Err(BackupError::Scanning),
            None => {}
        }
        if !self.clock_is_set(&mut lib) {
            return Err(BackupError::NoClock);
        }
        let made = self.make(&mut lib).map_err(|held| self.not_made(held))?;
        self.is_made();
        Ok(made)
    }

    /// Why one asked for isn't made: held back as one that is due is, or the program ends.
    fn not_made(&mut self, held: Held) -> BackupError {
        if self.stopping() {
            return BackupError::Busy;
        }
        self.hold(Some(held));
        BackupError::Held(held)
    }

    /// One is on the card and reads.
    fn is_made(&mut self) {
        self.made = Some(Instant::now());
        self.held = None;
        self.tell(BackupEvent::Changed);
    }

    /// One is due and held back.
    fn hold_due(&mut self, why: Held) {
        if self.hold(Some(why)) {
            log!("backup: one is due but held back ({why:?}); those kept stay");
        }
    }

    /// Whether that is news.
    fn hold(&mut self, held: Option<Held>) -> bool {
        let news = self.held != held;
        if news {
            self.held = held;
            self.tell(BackupEvent::Changed);
        }
        news
    }

    /// Whether the newest is a week old, or as far ahead of the clock, or there is none. One of
    /// which nothing reads any more is none; each is read for that once in a run.
    fn due(&mut self) -> std::io::Result<bool> {
        let now = (self.cfg.wall)();
        let mut fresh = self.files()?;
        fresh.retain(|f| i64::try_from(f.at).is_ok_and(|at| at.abs_diff(now) < EVERY.as_secs()));
        if fresh.iter().any(|f| Some(f.at) == self.reads) {
            return Ok(false);
        }
        self.reads = fresh.into_iter().find(|f| !open(f).lost).map(|f| f.at);
        Ok(self.reads.is_none())
    }

    /// The library's store, once its worker has opened it; why not, as a backup is held back
    /// for it.
    fn store(&mut self) -> Result<Library, Held> {
        let hold = self.library.as_ref().ok_or(Held::Failed)?;
        let until = Instant::now() + STORE_WITHIN;
        while !self.store_open {
            match hold.ready.recv_timeout(Duration::from_millis(100)) {
                Err(RecvTimeoutError::Timeout) if Instant::now() < until && !self.stopping() => {}
                Err(RecvTimeoutError::Timeout) => return Err(Held::Failed),
                // it couldn't, or said so before: seen below
                Ok(_) | Err(RecvTimeoutError::Disconnected) => self.store_open = true,
            }
        }
        hold.open().map_err(|e| {
            log!("backup: the library's store can't be opened: {e}");
            match e.damage() {
                true => Held::StoreDamaged,
                false => Held::Failed,
            }
        })
    }

    /// Whether the box's clock can be believed. A Pi without a battery starts at the time its
    /// system was built, or at the last one it kept, until the network gives it the time: so not
    /// before this program's days, nor before the last thing the library did or the newest
    /// backup, unless that has lasted [`CLOCK_WITHIN`] (then those were made while the clock was
    /// wrong). Set for certain once `systemd-timesyncd` says so.
    fn clock_is_set(&self, lib: &mut Library) -> bool {
        let now = (self.cfg.wall)();
        if now < NOT_BEFORE {
            return false;
        }
        if self.cfg.clock_synced.exists() || self.began.elapsed() >= self.cfg.clock_within {
            return true;
        }
        let newest = self.files().ok().into_iter().flatten().map(|f| f.at).max();
        let known = lib
            .latest_time()
            .unwrap_or(None)
            .max(newest.and_then(|at| i64::try_from(at).ok()));
        // two clocks a little apart are no clock that isn't set
        known.is_none_or(|k| now >= k - 60)
    }

    /// The backup made now, and what it has in it, said in numbers; or why there is none.
    fn make(&mut self, lib: &mut Library) -> Result<(BackupAt, String), Held> {
        let damaged = |e: &tern_library::store::Error| match e.damage() {
            true => Held::StoreDamaged,
            false => {
                log!("backup: the library's store failed: {e}");
                Held::Failed
            }
        };
        if lib.check().map_err(|e| damaged(&e))? != Health::Sound {
            return Err(Held::StoreDamaged);
        }
        let failed = |what: &'static str| {
            move |e: std::io::Error| {
                log!("backup: {what} failed: {}", e.kind());
                Held::Failed
            }
        };
        let kept = self.opened().map_err(failed("reading the folder"))?;
        let marks = lib.marks().map_err(|e| damaged(&e))?;
        let marked = titles_marked(&marks);
        let had = kept
            .iter()
            .flat_map(|k| &k.parts)
            .any(|(part, state)| matches!((part, state), (Part::Watched, PartState::Ready { .. })));
        if marked == 0 && had {
            return Err(Held::NoMarks);
        }
        let library = format::Library {
            choices: lib.choices().map_err(|e| damaged(&e))?,
            asked: (self.library.as_ref())
                .map(|h| h.asked.kept((self.cfg.wall)()))
                .unwrap_or_default(),
        };
        let settings = match self.call(Call::Settings) {
            Some(Reply::Settings(s)) => s,
            Some(Reply::Done(_)) | None => return Err(Held::Failed),
        };
        let set = settings.entries().next().is_some();
        let sources = match self.cfg.sources.as_ref().map(SourcesConfig::own) {
            None => None,
            Some(Ok(s)) => s,
            Some(Err(why)) => {
                log!("backup: the sources can't be read: {why}");
                return Err(Held::Failed);
            }
        };
        let contents = Contents {
            watched: (marked > 0).then_some(marks),
            settings: set.then_some(settings),
            // an empty list is the user's too: none of the image's
            sources,
            wireguard: self.vpn()?,
            library: Some(library),
        };
        let mut at = u64::try_from((self.cfg.wall)()).unwrap_or(0);
        while kept.iter().any(|k| k.at == at) {
            at += 1;
        }
        let newest = kept.iter().map(|k| k.number).max().unwrap_or(0);
        let number = newest.saturating_add(1);
        let bytes = format::write(number, at, &contents);
        if bytes.0.len() > format::MAX_BYTES {
            log!("backup: larger than one may be");
            return Err(Held::Failed);
        }
        // what was written reads as what it is, whatever the card does next
        let read = format::read(&bytes.0);
        let parts = Part::ALL.map(|p| read.part(p));
        if parts.contains(&PartState::Damaged) {
            log!("backup: what it would be doesn't read");
            return Err(Held::Failed);
        }
        if self.stopping() {
            return Err(Held::Failed);
        }
        store::make_private_dir(&self.cfg.dir).map_err(failed("making the folder"))?;
        store::save_checked(&self.cfg.dir.join(file_name(at)), &bytes.0, MODE)
            .map_err(failed("writing it"))?;
        self.drop_oldest(at);
        let said = Part::ALL.iter().zip(parts).map(|(p, s)| match s {
            PartState::Ready { entries } => format!("{p:?} {entries}"),
            PartState::Empty | PartState::Damaged => format!("{p:?} none"),
        });
        let said = format!(
            "{} ({} bytes)",
            said.collect::<Vec<_>>().join(", "),
            bytes.0.len()
        );
        Ok((BackupAt(at), said))
    }

    /// The backup `new` is on the card and reads: of the others, the newest [`KEEP`] less one
    /// that read stay.
    fn drop_oldest(&self, new: u64) {
        let Ok(kept) = self.opened() else {
            return;
        };
        let (lost, others): (Vec<Opened>, Vec<Opened>) = kept
            .into_iter()
            .filter(|k| k.at != new)
            .partition(|k| k.lost);
        let stay = KEEP.saturating_sub(1);
        // one of which nothing reads stays only while there is room for it
        for old in others.into_iter().chain(lost).skip(stay) {
            match store::remove(&old.path) {
                Ok(()) => log!("backup: the one of {} goes", old.at),
                Err(e) => log!("backup: an old one couldn't be removed: {}", e.kind()),
            }
        }
    }

    /// WireGuard's config and whether it is on; none without a config, or with one the helper
    /// can't use either.
    fn vpn(&self) -> Result<Option<Vpn>, Held> {
        let Some(gate) = &self.wireguard else {
            return Ok(None);
        };
        let config = match self.vpn_config() {
            Ok(config) => config,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                log!("backup: without WireGuard's config: it isn't one ({e})");
                return Ok(None);
            }
            Err(e) => {
                log!("backup: WireGuard's config can't be read: {}", e.kind());
                return Err(Held::Failed);
            }
        };
        // a restore never switches it off: a state that can't be had is said to be off
        let on = match gate.status() {
            Ok(status) => status.enabled,
            Err(e) => {
                log!("backup: whether WireGuard is on can't be had ({e:?})");
                false
            }
        };
        Ok(Some(Vpn { on, config }))
    }

    fn vpn_config(&self) -> std::io::Result<Wiped> {
        store::read_whole(&self.cfg.wireguard_conf, WIREGUARD_MAX).map(Wiped)
    }

    // --- a UI's requests ---

    fn answer(&mut self, request: &BackupRequest, asked: Instant) {
        let event = match request {
            BackupRequest::List { id } => BackupEvent::Listed {
                id: *id,
                backups: self.list(),
            },
            BackupRequest::Look { id, backup } => BackupEvent::Looked {
                id: *id,
                marks: self.look_marks(*backup),
            },
            BackupRequest::Restore { id, backup, parts } => BackupEvent::Restored {
                id: *id,
                done: self.restore(*backup, parts),
            },
            BackupRequest::Make { id } => BackupEvent::Made {
                id: *id,
                made: self.make_asked(asked),
            },
        };
        self.tell(event);
    }

    fn look_marks(&mut self, backup: BackupAt) -> Result<Marks, BackupError> {
        let bytes = self.bytes(backup).ok_or(BackupError::NotThere)?;
        let marks = match format::read(&bytes.0).watched() {
            Ok(Some(marks)) => marks,
            Ok(None) | Err(format::Damaged) => return Err(BackupError::NotThere),
        };
        let mut lib = self.store().map_err(|_| BackupError::Store)?;
        lib.look_marks(&marks).map(said).map_err(|e| {
            log!("backup: the library's store failed: {e}");
            BackupError::Store
        })
    }

    fn restore(&mut self, backup: BackupAt, parts: &[Part]) -> Result<Restored, BackupError> {
        let bytes = self.bytes(backup).ok_or(BackupError::NotThere)?;
        let read = format::read(&bytes.0);
        let whole = |p: &Part| matches!(read.part(*p), PartState::Ready { .. });
        if parts.is_empty() || !parts.iter().all(whole) {
            return Err(BackupError::NotThere);
        }
        log!("backup: restoring {parts:?} of the one of {}", backup.0);
        let mut marks = None;
        let mut done = Vec::with_capacity(parts.len());
        for part in Part::ALL.into_iter().filter(|p| parts.contains(p)) {
            // each has been read whole above; one asked for as the program ends stays as it is
            let how = if self.stopping() {
                None
            } else {
                match part {
                    Part::Watched => read.watched().ok().flatten().and_then(|old| {
                        marks = self.restore_marks(&old);
                        marks.map(|_| PartDone::Restored)
                    }),
                    Part::Settings => (read.settings().ok().flatten())
                        .and_then(|s| self.on_the_loop(Call::RestoreSettings(s))),
                    Part::Sources => (read.sources().ok().flatten())
                        .and_then(|s| self.on_the_loop(Call::RestoreSources(s))),
                    Part::WireGuard => {
                        (read.wireguard().ok().flatten()).and_then(|v| self.restore_vpn(&v))
                    }
                    Part::Library => {
                        (read.library().ok().flatten()).and_then(|l| self.restore_library(&l))
                    }
                }
            };
            let how = how.unwrap_or(PartDone::Failed);
            log!("backup: {part:?}: {how:?}");
            done.push((part, how));
        }
        if marks.is_some() && self.held == Some(Held::NoMarks) {
            // there are marks again: the one due may be made
            self.next = Instant::now();
        }
        Ok(Restored { parts: done, marks })
    }

    fn on_the_loop(&self, call: Call) -> Option<PartDone> {
        match self.call(call)? {
            Reply::Done(how) => Some(how),
            Reply::Settings(_) => None,
        }
    }

    fn restore_marks(&mut self, old: &[tern_library::store::backup::Mark]) -> Option<Marks> {
        let counts = self
            .store()
            .ok()?
            .restore_marks(old)
            .inspect_err(|e| log!("backup: the library's store failed: {e}"))
            .ok()?;
        self.library.as_ref()?.restored(false);
        Some(said(counts))
    }

    fn restore_library(&mut self, old: &format::Library) -> Option<PartDone> {
        let mut lib = self.store().ok()?;
        let hold = self.library.as_ref()?;
        let now = (self.cfg.wall)();
        let rescan = lib
            .restore_choices(&old.choices, || {
                hold.asked.restore(&old.asked, now).map_err(NotKept::Asked)
            })
            .inspect_err(|e| log!("backup: the library's choices: {e}"))
            .ok()?;
        hold.restored(rescan);
        Some(PartDone::Restored)
    }

    /// The config as it was, on when it was on; one switched on since stays on.
    fn restore_vpn(&self, old: &Vpn) -> Option<PartDone> {
        let gate = self.wireguard.as_ref()?;
        let failed = |e| {
            log!("backup: WireGuard's config: {e:?}");
        };
        let now = gate.status().map_err(failed).ok()?;
        let on = old.on || now.enabled;
        let same = now.config == WireGuardConfig::Ok
            && self.vpn_config().is_ok_and(|c| c.0 == old.config.0);
        if !same {
            // the helper switches a config it takes on
            let after = gate.import(&old.config).map_err(failed).ok()?;
            if after.enabled != on {
                // the config is back all the same; its page says that it is on
                let _ = gate.switch(on).map_err(failed);
            }
        } else if now.enabled != on {
            gate.switch(on).map_err(failed).ok()?;
        }
        Some(PartDone::Restored)
    }
}

/// Why the library's choices weren't restored.
enum NotKept {
    Store(tern_library::store::Error),
    Asked(std::io::Error),
}

impl From<tern_library::store::Error> for NotKept {
    fn from(e: tern_library::store::Error) -> NotKept {
        NotKept::Store(e)
    }
}

impl std::fmt::Display for NotKept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotKept::Store(e) => write!(f, "the library's store failed: {e}"),
            NotKept::Asked(e) => write!(f, "the titles asked for can't be kept: {}", e.kind()),
        }
    }
}

fn said(c: Counts) -> Marks {
    Marks {
        changed: c.changed,
        gone: c.gone,
        since: c.since,
    }
}

#[cfg(test)]
pub(crate) mod tests;
