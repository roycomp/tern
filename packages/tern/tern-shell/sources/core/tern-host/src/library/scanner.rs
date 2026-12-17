// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's scanner thread: the places found from the core's roots, each scanned when
//! due (at start, at a `Scan`, a day after its last scan, a while after it was offline),
//! stepping back while a file plays; the counts and the rows changed sent to the loop.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use tern_api::library::{LibraryEvent, Row, ScanCounts};
use tern_core::browse::{Root, RootKind};
use tern_library::scan::{self, Control, Report, ScanError, Source};
use tern_library::store::Library;

use super::worker::{KINDS, Notify};
use super::{LibraryNote, Shared, WallClock};

pub(super) struct Scanner {
    pub(super) path: PathBuf,
    pub(super) roots: Vec<Root>,
    pub(super) source: Box<dyn Source + Send>,
    pub(super) wall: WallClock,
    pub(super) daily: Duration,
    pub(super) retry: Vec<Duration>,
    pub(super) keep_missing: Duration,
    pub(super) progress_every: Duration,
    pub(super) shared: Arc<Shared>,
    /// Woken after each round: what it found is matched.
    pub(super) fetch: Arc<super::fetcher::FetchShared>,
    pub(super) notify: Notify,
}

/// When a place is scanned next, and how often in a row it was offline.
#[derive(Clone, Copy, Debug)]
struct Due {
    at: Instant,
    offline: usize,
}

/// The scan's answers to the loop's wishes: stop at the program's end, wait while a file
/// plays, say the counts now and then.
struct Pace<'a> {
    shared: &'a Shared,
    notify: &'a Notify,
    every: Duration,
    last: Cell<Instant>,
    /// The round's counts before this place, and this place's walk so far.
    base: ScanCounts,
    walked: Cell<(usize, usize)>,
}

impl Pace<'_> {
    fn counts(&self) -> ScanCounts {
        let (folders, files) = self.walked.get();
        ScanCounts {
            folders: self.base.folders + folders as u64,
            files: self.base.files + files as u64,
            ..self.base
        }
    }
}

impl Control for Pace<'_> {
    fn cancelled(&self) -> bool {
        self.shared.lock().stop
    }

    fn step(&self) {
        let mut wish = self.shared.lock();
        let mut said = false;
        while wish.playing && !wish.stop {
            if !said {
                log!("library: a file plays: the scan waits");
                said = true;
            }
            wish = self
                .shared
                .changed
                .wait_timeout(wish, Duration::from_secs(1))
                .map(|(g, _)| g)
                .unwrap_or_else(|p| p.into_inner().0);
        }
        if said && !wish.stop {
            log!("library: the scan goes on");
        }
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

/// The places in the core's roots: the SD card's videos itself; each folder of the shares'
/// folder (listed without mounting a share) and of the USB drives' folder. A root that can't
/// be listed has none this time.
pub(super) fn places(src: &mut dyn Source, roots: &[Root]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        match root.kind {
            RootKind::Videos => out.push(root.path.clone()),
            RootKind::Shares | RootKind::Usb => {
                if let Ok(listed) = src.list(&root.path) {
                    out.extend(
                        listed
                            .entries
                            .iter()
                            .filter(|e| e.is_dir)
                            .map(|e| root.path.join(&e.file_name)),
                    );
                }
            }
        }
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
        loop {
            let now = Instant::now();
            let found = places(self.source.as_mut(), &self.roots);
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
            if !todo.is_empty() || requested {
                // a share listed: the network is up, TMDB may be tried at once
                if self.round(&mut lib, &todo, &mut due) {
                    self.fetch.network_up();
                } else {
                    self.fetch.kick();
                }
            }
            self.shared.set(|w| w.full_round = false);
            // until the next place is due, a scan is asked, or the end
            let next = found
                .iter()
                .filter_map(|p| due.get(p).map(|d| d.at))
                .min()
                .unwrap_or(now + self.daily);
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
                notify: &notify,
                every: self.progress_every,
                last: Cell::new(Instant::now()),
                base: counts,
                walked: Cell::new((0, 0)),
            };
            let result = scan::scan(lib, self.source.as_mut(), place, (self.wall)(), &pace);
            if pace.cancelled() {
                return share_listed;
            }
            let entry = due.entry(place.clone()).or_insert(Due {
                at: Instant::now(),
                offline: 0,
            });
            match result {
                Ok(r) => {
                    log!("library: scanned {}: {}", place.display(), report(&r));
                    share_listed |= self
                        .roots
                        .iter()
                        .any(|root| root.kind == RootKind::Shares && place.starts_with(&root.path));
                    add(&mut counts, &r);
                    self.shared.lock().offline.remove(place);
                    changed |=
                        r.new + r.changed + r.moved + r.back + r.missing + r.rerecognised > 0;
                    *entry = Due {
                        at: Instant::now() + self.daily,
                        offline: 0,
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
