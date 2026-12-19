// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's scanner thread: the places found from the core's roots, each scanned when
//! due (at start, at a `Scan`, a day after its last scan, a while after it was offline),
//! stepping back while a file plays; the counts and the rows changed sent to the loop.
//!
//! **Shares at the start** ([`super::SHARES_AT_START`]): at a boot the program starts before
//! the network, and the shares come up about a minute later. Until that time is over, a
//! share that can't be listed yet is looked at again every
//! [`super::SHARES_AT_START_RETRY`] (each look mounts it if it can) and is neither counted
//! nor said offline (`LibraryHost::offline_places`), and a media source whose folder isn't
//! there yet is looked for as often; a share that comes up is scanned at once. Past that
//! time a share that can't be listed is offline as before (tried again after
//! [`super::RETRY`]). A place that can't be listed changes nothing in the store either way:
//! its files are never marked missing for it (`tern_library::scan`).
//!
//! Under the shares' folder the places are the media sources the effective list names
//! (`SourcesConfig::folders`), never merely the folders there: a source removed whose mount
//! lingers (busy, or not yet stopped by the helper) is not scanned back in. A source removed
//! while its place is scanned stops that scan at its next folder or batch
//! (`LibraryHost::forget_place`), and nothing of it is written after.
//!
//! What Radarr and Sonarr told is carried out on a thread of its own, `library-told`
//! ([`ToldScanner`], [`super::told`]), once due: a folder scanned alone, a state carried, a
//! row dropped; the rows changed told the same way as a round's, and the TMDB thread woken
//! for what is new. It runs at the lowest priority (nice 19) and goes on while a file plays
//! (an import's arrival is said over the video too; one folder, not a round), and says the
//! arrivals once due ([`super::arrivals`]). A whole scan's walk that passed the folder
//! before keeps the row (`tern_library::scan`: a row added since a scan began isn't
//! missing by it).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use tern_api::library::{LibraryEvent, Row, ScanCounts};
use tern_core::browse::{Root, RootKind};
use tern_library::scan::{self, Control, Report, ScanError, Source};
use tern_library::store::Library;

use super::worker::{KINDS, Notify};
use super::{LibraryNote, Shared, SourceFolders, WallClock};

pub(super) struct Scanner {
    pub(super) path: PathBuf,
    pub(super) roots: Vec<Root>,
    /// The media sources' folders, read at each round.
    pub(super) sources: SourceFolders,
    pub(super) source: Box<dyn Source + Send>,
    pub(super) wall: WallClock,
    pub(super) daily: Duration,
    pub(super) retry: Vec<Duration>,
    /// How long after the start a share not up yet is waited for, and how often it is
    /// looked at meanwhile (the module's comment).
    pub(super) shares_at_start: Duration,
    pub(super) shares_at_start_retry: Duration,
    pub(super) keep_missing: Duration,
    pub(super) progress_every: Duration,
    pub(super) shared: Arc<Shared>,
    /// Woken after each round: what it found is matched.
    pub(super) fetch: Arc<super::fetcher::FetchShared>,
    pub(super) notify: Notify,
}

/// The thread that carries out what the instances told (the module's comment).
pub(super) struct ToldScanner {
    pub(super) path: PathBuf,
    pub(super) roots: Vec<Root>,
    pub(super) sources: SourceFolders,
    pub(super) source: Box<dyn Source + Send>,
    pub(super) wall: WallClock,
    pub(super) shared: Arc<Shared>,
    pub(super) fetch: Arc<super::fetcher::FetchShared>,
    pub(super) notify: Notify,
    /// What the instances told, and their mappings.
    pub(super) teller: super::told::Teller,
    /// The waits before a file an instance named is looked for again.
    pub(super) told_retry: Vec<Duration>,
    /// The rows imports added, said once their titles are known.
    pub(super) arrivals: super::arrivals::SharedArrivals,
}

/// When a place is scanned next, and how often in a row it was offline.
#[derive(Clone, Copy, Debug)]
struct Due {
    at: Instant,
    offline: usize,
}

/// The shares waited for at the start (the module's comment).
struct Start {
    began: Instant,
    /// Until when a share not up yet is waited for.
    until: Instant,
    /// How often it is looked at meanwhile.
    every: Duration,
    /// The shares, and the sources' folders, waited for and said so in the journal.
    waiting: HashSet<PathBuf>,
}

impl Start {
    fn waits(&self) -> bool {
        Instant::now() < self.until
    }

    /// `place` (a share, or a source's folder) waited for: said once.
    fn wait_for(&mut self, place: &Path, why: &str) {
        if self.waiting.insert(place.to_path_buf()) {
            let left = self.until.saturating_duration_since(Instant::now());
            log!(
                "library: {} {why}: the network may still be coming up; looked at every {} s \
                 for {} s more",
                place.display(),
                self.every.as_secs_f32(),
                left.as_secs()
            );
        }
    }

    /// `place` is up: said, if it was waited for.
    fn up(&mut self, place: &Path) {
        if self.waiting.remove(place) {
            log!(
                "library: {} is up, {} s after the start",
                place.display(),
                self.began.elapsed().as_secs()
            );
        }
    }
}

/// The scan's answers to the loop's wishes: stop at the program's end or when the place's
/// source is removed, wait while a file plays, say the counts now and then.
struct Pace<'a> {
    shared: &'a Shared,
    /// The place scanned.
    place: &'a Path,
    notify: &'a Notify,
    every: Duration,
    last: Cell<Instant>,
    /// The round's counts before this place, and this place's walk so far.
    base: ScanCounts,
    walked: Cell<(usize, usize)>,
}

impl Pace<'_> {
    /// Whether the place's media source was removed since the round began.
    fn forgotten(&self) -> bool {
        forgotten(&self.shared.lock(), self.place)
    }

    fn counts(&self) -> ScanCounts {
        let (folders, files) = self.walked.get();
        ScanCounts {
            folders: self.base.folders + folders as u64,
            files: self.base.files + files as u64,
            ..self.base
        }
    }
}

/// Whether `place` is at or below a media source removed since the round began.
fn forgotten(wish: &super::Wish, place: &Path) -> bool {
    wish.forgotten.iter().any(|root| place.starts_with(root))
}

impl Control for Pace<'_> {
    /// The program's end, or the place's source removed: asked before each folder, before
    /// each batch and inside each batch's write transaction.
    fn cancelled(&self) -> bool {
        let wish = self.shared.lock();
        wish.stop || forgotten(&wish, self.place)
    }

    fn step(&self) {
        wait_while_playing(self.shared);
    }

    fn walked(&self, folders: usize, files: usize) {
        self.walked.set((folders, files));
        if self.last.get().elapsed() >= self.every {
            self.last.set(Instant::now());
            (self.notify)(LibraryNote::Event(
                LibraryEvent::Scanning {
                    counts: self.counts(),
                },
                Vec::new(),
            ));
        }
    }
}

/// Waits while a file plays (until the program's end).
fn wait_while_playing(shared: &Shared) {
    let mut wish = shared.lock();
    let mut said = false;
    while wish.playing && !wish.stop {
        if !said {
            log!("library: a file plays: the scan waits");
            said = true;
        }
        wish = shared
            .changed
            .wait_timeout(wish, Duration::from_secs(1))
            .map(|(g, _)| g)
            .unwrap_or_else(|p| p.into_inner().0);
    }
    if said && !wish.stop {
        log!("library: the scan goes on");
    }
}

/// A scan for what an instance told: stops at the program's end, or when a media source is
/// removed meanwhile (its place may be the one scanned: tried again later, among the
/// places then); goes on while a file plays (one folder, at the lowest priority).
struct ToldPace<'a> {
    shared: &'a Shared,
    /// [`super::Wish::forgets`] as the places were read.
    forgets: u64,
}

impl Control for ToldPace<'_> {
    fn cancelled(&self) -> bool {
        let wish = self.shared.lock();
        wish.stop || wish.forgets != self.forgets
    }

    fn step(&self) {}
}

/// The places in the core's roots: the SD card's videos itself; each folder of the shares'
/// folder (listed without mounting a share) that is a media source's of `sources` (the
/// effective list's); each folder of the USB drives' folder. A root that can't be listed has
/// none this time.
pub(super) fn places(src: &mut dyn Source, roots: &[Root], sources: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        if root.kind == RootKind::Videos {
            out.push(root.path.clone());
            continue;
        }
        let Ok(listed) = src.list(&root.path) else {
            continue;
        };
        out.extend(
            listed
                .entries
                .iter()
                .filter(|e| e.is_dir)
                .map(|e| root.path.join(&e.file_name))
                .filter(|p| root.kind == RootKind::Usb || sources.contains(p)),
        );
    }
    out
}

impl Scanner {
    pub(super) fn run(mut self, ready: Receiver<bool>) {
        // the worker opens the store first (and brings its schema up to date)
        if !ready.recv().unwrap_or(false) {
            return;
        }
        let Some(mut lib) = super::open(&self.path) else {
            return;
        };
        let mut due: HashMap<PathBuf, Due> = HashMap::new();
        let began = Instant::now();
        let mut start = Start {
            began,
            until: began + self.shares_at_start,
            every: self.shares_at_start_retry,
            waiting: HashSet::new(),
        };
        loop {
            let now = Instant::now();
            // the sources removed before now are out of the list read next: forgotten first,
            // then read, so a removal in between still stops its place's scan
            self.shared.lock().forgotten.clear();
            let sources = match (self.sources)() {
                Ok(s) => s,
                Err(e) => {
                    log!("library: the media sources' list can't be read ({e}): no share scanned");
                    Vec::new()
                }
            };
            let found = places(self.source.as_mut(), &self.roots, &sources);
            for p in &found {
                due.entry(p.clone()).or_insert(Due {
                    at: now,
                    offline: 0,
                });
            }
            let requested = {
                let mut wish = self.shared.lock();
                if wish.stop {
                    return;
                }
                let r = wish.requested;
                wish.requested = false;
                wish.full_round = r;
                r
            };
            let mut todo: Vec<PathBuf> = found
                .iter()
                .filter(|p| requested || due.get(*p).is_some_and(|d| d.at <= now))
                .cloned()
                .collect();
            todo.sort();
            if start.waits() && !requested {
                // a share waited for at the start: looked at quietly (no round, no news),
                // scanned once it lists
                let mut quiet = Vec::with_capacity(todo.len());
                for place in todo {
                    if !start.waiting.contains(&place) || self.source.list(&place).is_ok() {
                        quiet.push(place);
                        continue;
                    }
                    if let Some(d) = due.get_mut(&place) {
                        d.at = Instant::now() + start.every;
                    }
                }
                todo = quiet;
            }
            if !todo.is_empty() || requested {
                // a share listed: the network is up, TMDB may be tried at once
                if self.round(&mut lib, &todo, &mut due, &mut start) {
                    self.fetch.network_up();
                } else {
                    self.fetch.kick();
                }
            }
            self.shared.set(|w| w.full_round = false);
            // until the next place is due, a scan is asked, or the end; at the start, a
            // source's folder not there yet is looked for again soon
            let mut next = found
                .iter()
                .filter_map(|p| due.get(p).map(|d| d.at))
                .min()
                .unwrap_or(now + self.daily);
            if start.waits() {
                for s in sources.iter().filter(|s| !found.contains(s)) {
                    start.wait_for(s, "isn't there yet");
                    next = next.min(Instant::now() + start.every);
                }
            }
            let mut wish = self.shared.lock();
            while !wish.stop && !wish.requested {
                let left = next.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                wish = self
                    .shared
                    .changed
                    .wait_timeout(wish, left)
                    .map(|(g, _)| g)
                    .unwrap_or_else(|p| p.into_inner().0);
            }
            if wish.stop {
                return;
            }
        }
    }

    /// One round over `todo`: each place scanned, its next time set; the counts told as it
    /// goes and at its end; the missing files kept too long dropped; the rows changed told.
    /// Returns whether a share was listed (its mount worked).
    fn round(
        &mut self,
        lib: &mut Library,
        todo: &[PathBuf],
        due: &mut HashMap<PathBuf, Due>,
        start: &mut Start,
    ) -> bool {
        let mut share_listed = false;
        let mut counts = ScanCounts {
            places: u32::try_from(todo.len()).unwrap_or(u32::MAX),
            ..ScanCounts::default()
        };
        let notify = self.notify.clone();
        notify(LibraryNote::Event(
            LibraryEvent::Scanning { counts },
            Vec::new(),
        ));
        let mut changed = false;
        for place in todo {
            let pace = Pace {
                shared: &self.shared,
                place,
                notify: &notify,
                every: self.progress_every,
                last: Cell::new(Instant::now()),
                base: counts,
                walked: Cell::new((0, 0)),
            };
            let result = scan::scan(lib, self.source.as_mut(), place, (self.wall)(), &pace);
            if self.shared.lock().stop {
                return share_listed;
            }
            if pace.forgotten() {
                // removed as a source meanwhile: what it wrote goes with the place's rows
                log!(
                    "library: {} removed as a source: its scan stopped",
                    place.display()
                );
                due.remove(place);
                counts.places_done += 1;
                continue;
            }
            let entry = due.entry(place.clone()).or_insert(Due {
                at: Instant::now(),
                offline: 0,
            });
            match result {
                Ok(r) => {
                    start.up(place);
                    log!("library: scanned {}: {}", place.display(), report(&r));
                    share_listed |= self.is_share(place);
                    add(&mut counts, &r);
                    self.shared.lock().offline.remove(place);
                    changed |=
                        r.new + r.changed + r.moved + r.back + r.missing + r.rerecognised > 0;
                    *entry = Due {
                        at: Instant::now() + self.daily,
                        offline: 0,
                    };
                }
                Err(ScanError::Offline(e)) if start.waits() && self.is_share(place) => {
                    // the start: not offline yet, looked at again soon
                    start.wait_for(place, &format!("can't be listed yet ({:?})", e.kind));
                    *entry = Due {
                        at: Instant::now() + start.every,
                        offline: entry.offline,
                    };
                }
                Err(ScanError::Offline(e)) => {
                    let wait = self
                        .retry
                        .get(entry.offline)
                        .or(self.retry.last())
                        .copied()
                        .unwrap_or(self.daily);
                    log!(
                        "library: {} can't be listed ({:?}): tried again in {} s",
                        place.display(),
                        e.kind,
                        wait.as_secs()
                    );
                    counts.offline += 1;
                    self.shared.lock().offline.insert(place.clone());
                    *entry = Due {
                        at: Instant::now() + wait,
                        offline: entry.offline + 1,
                    };
                }
                Err(ScanError::Store(e)) => {
                    log!("library: scanning {} failed: {e}", place.display());
                    *entry = Due {
                        at: Instant::now() + self.retry.first().copied().unwrap_or(self.daily),
                        offline: entry.offline,
                    };
                }
            }
            counts.places_done += 1;
            notify(LibraryNote::Event(
                LibraryEvent::Scanning { counts },
                Vec::new(),
            ));
        }
        let before = (self.wall)() - i64::try_from(self.keep_missing.as_secs()).unwrap_or(0);
        match lib.drop_missing(before) {
            Ok(0) => {}
            Ok(n) => {
                log!("library: {n} file(s) missing for too long dropped");
                changed = true;
            }
            Err(e) => log!("library: dropping the files missing too long failed: {e}"),
        }
        // the round is over before it is said to be: a `Scan` asked once a UI heard the end
        // starts another round (taken as this one, it would be lost)
        self.shared.set(|w| w.full_round = false);
        notify(LibraryNote::Event(
            LibraryEvent::Scanned { counts },
            Vec::new(),
        ));
        if changed {
            for kind in KINDS {
                for row in [Row::RecentlyAdded, Row::Resume] {
                    notify(LibraryNote::Event(
                        LibraryEvent::RowChanged { row, kind },
                        Vec::new(),
                    ));
                }
                notify(LibraryNote::Event(
                    LibraryEvent::ListChanged { kind },
                    Vec::new(),
                ));
            }
        }
        share_listed
    }
}

impl Scanner {
    /// Whether `place` is in the shares' folder.
    fn is_share(&self, place: &Path) -> bool {
        self.roots
            .iter()
            .any(|root| root.kind == RootKind::Shares && place.starts_with(&root.path))
    }
}

impl ToldScanner {
    pub(super) fn run(mut self, ready: Receiver<bool>) {
        // the worker opens the store first (and brings its schema up to date)
        if !ready.recv().unwrap_or(false) {
            return;
        }
        if let Err(e) = crate::nice::set_this_thread(crate::nice::LOWEST) {
            log!("library: the told thread keeps its priority: {e}");
        }
        let Some(mut lib) = super::open(&self.path) else {
            return;
        };
        loop {
            // until what an instance told is due, an arrival is, or the end
            let arriving = self.arrivals.next_due(Instant::now());
            {
                let mut wish = self.shared.lock();
                loop {
                    if wish.stop {
                        return;
                    }
                    let now = Instant::now();
                    let told = wish.told.iter().map(|t| t.due).min();
                    let next = [told, arriving]
                        .into_iter()
                        .flatten()
                        .min()
                        .unwrap_or(now + IDLE);
                    let left = next.saturating_duration_since(now);
                    if left.is_zero() {
                        break;
                    }
                    wish = self
                        .shared
                        .changed
                        .wait_timeout(wish, left)
                        .map(|(g, _)| g)
                        .unwrap_or_else(|p| p.into_inner().0);
                    if wish.told.iter().any(|t| t.due <= Instant::now()) {
                        break;
                    }
                }
            }
            self.told(&mut lib);
            self.arrivals.check(&mut lib, Instant::now());
        }
    }

    /// What the instances told, due now, carried out among the places (each once; a file
    /// not there yet looked for again later); the rows changed told.
    fn told(&mut self, lib: &mut Library) {
        let now = Instant::now();
        let due: Vec<super::told::Told> = {
            let mut wish = self.shared.lock();
            let (ready, later): (Vec<_>, Vec<_>) = wish.told.drain(..).partition(|t| t.due <= now);
            wish.told.extend(later);
            ready
        };
        if due.is_empty() {
            return;
        }
        // a source removed from here on stops the scans; the list read after names it not
        let forgets = self.shared.lock().forgets;
        let sources = match (self.sources)() {
            Ok(s) => s,
            Err(e) => {
                log!("library: the media sources' list can't be read ({e}): no share scanned");
                Vec::new()
            }
        };
        let found = places(self.source.as_mut(), &self.roots, &sources);
        let pace = ToldPace {
            shared: &self.shared,
            forgets,
        };
        let mut batch = super::told::Batch::default();
        let mut changed = false;
        for t in due {
            if self.shared.lock().stop {
                return;
            }
            let done = self.teller.carry_out(
                &t,
                lib,
                self.source.as_mut(),
                &found,
                (self.wall)(),
                &pace,
                &mut batch,
            );
            match done {
                Ok(d) => changed |= d.changed(),
                Err(()) => match self.told_retry.get(t.tries) {
                    Some(wait) => {
                        let again = super::told::Told {
                            due: Instant::now() + *wait,
                            tries: t.tries + 1,
                            ..t
                        };
                        let mut wish = self.shared.lock();
                        if !super::told::push(&mut wish.told, again) {
                            log!("library: an instance's event is lost: too many wait");
                        }
                    }
                    None => log!(
                        "library: a file {} named isn't found on the box: left to the scans",
                        t.service.name()
                    ),
                },
            }
        }
        self.arrivals.came(&batch.arrived, Instant::now());
        if changed {
            self.fetch.kick();
            for kind in KINDS {
                for row in [Row::RecentlyAdded, Row::Resume] {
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
        }
    }
}

/// How long the told thread sleeps with nothing due (woken when something is told).
const IDLE: Duration = Duration::from_secs(3600);

fn add(c: &mut ScanCounts, r: &Report) {
    let n = |v: usize| v as u64;
    c.folders += n(r.folders);
    c.files += n(r.files);
    c.new += n(r.new);
    c.changed += n(r.changed + r.rerecognised);
    c.moved += n(r.moved);
    c.missing += n(r.missing);
}

/// A scan's report for the journal.
fn report(r: &Report) -> String {
    format!(
        "{} folders, {} files: {} new, {} changed, {} moved, {} back, {} missing, {} recognised again, {} unchanged{}{}",
        r.folders,
        r.files,
        r.new,
        r.changed,
        r.moved,
        r.back,
        r.missing,
        r.rerecognised,
        r.unchanged,
        if r.incomplete > 0 {
            format!("; {} folders not read whole", r.incomplete)
        } else {
            String::new()
        },
        if r.complete {
            ""
        } else {
            "; stopped at the files' cap"
        }
    )
}
