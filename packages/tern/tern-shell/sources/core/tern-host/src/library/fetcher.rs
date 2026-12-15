// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's TMDB thread (`library-tmdb`): rounds of matching and fetching
//! (`tern_library::tmdb::fetch`) on a connection of its own to the store, each round's news
//! told to the loop as the items they change (`ItemChanged`) and the pictures come
//! (`PictureReady`).
//!
//! A round runs once the store is open, then whenever it is woken ([`FetchShared::kick`]:
//! after a scan, a picture asked for that isn't there, the key, the language or the adult
//! switch changed) and at the latest [`super::DAILY`] after the last (the weekly retries and
//! the 150-day refresh come due without anything else happening). A round that found TMDB
//! unreachable (or rate-limiting past its tries) is tried again after the scanner's waits
//! ([`super::RETRY`]), each longer, which only a change of the settings cuts short: a
//! picture asked or a scan meanwhile waits for it; a key TMDB refuses waits for another. A change of the settings ends the round under way
//! (between two requests) and starts the next with them. While a file plays, it waits
//! before each request. With no TMDB key, or a build without FFmpeg (no transport), nothing
//! is asked of anyone.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tern_api::library::LibraryEvent;
use tern_core::prefs::LibraryPrefs;
use tern_library::pictures::Cache;
use tern_library::store::Library;
use tern_library::store::meta::TitleKind;
use tern_library::tmdb::api::{Context, Key};
use tern_library::tmdb::fetch::{Control, Fetcher, News, Outcome, Pace};
use tern_library::tmdb::http::Transport;

use super::{LibraryNote, Notify, WallClock};
use crate::api::library as conv;

/// What the loop (and the scanner, and the pictures' thread) and the TMDB thread share.
#[derive(Default)]
pub(super) struct FetchShared {
    wish: Mutex<FetchWish>,
    changed: Condvar,
}

#[derive(Default)]
struct FetchWish {
    prefs: Option<LibraryPrefs>,
    /// Counts the settings' changes: a round under older ones ends.
    generation: u64,
    kick: bool,
    playing: bool,
    stop: bool,
}

impl FetchShared {
    fn lock(&self) -> std::sync::MutexGuard<'_, FetchWish> {
        self.wish.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set(&self, f: impl FnOnce(&mut FetchWish)) {
        f(&mut self.lock());
        self.changed.notify_all();
    }

    /// A round now (or after the one under way).
    pub(super) fn kick(&self) {
        self.set(|w| w.kick = true);
    }

    pub(super) fn stop(&self) {
        self.set(|w| w.stop = true);
    }

    pub(super) fn playing(&self, playing: bool) {
        if self.lock().playing != playing {
            self.set(|w| w.playing = playing);
        }
    }

    /// The library's settings: a change of what TMDB is asked with ends the round under way
    /// and starts another.
    pub(super) fn set_prefs(&self, prefs: LibraryPrefs) {
        let mut w = self.lock();
        let same = w.prefs.as_ref().is_some_and(|p| {
            p.tmdb_key == prefs.tmdb_key
                && p.language == prefs.language
                && p.adult == prefs.adult
                && p.picture_cache_bytes == prefs.picture_cache_bytes
        });
        if same {
            return;
        }
        w.prefs = Some(prefs);
        w.generation += 1;
        w.kick = true;
        drop(w);
        self.changed.notify_all();
    }
}

pub(super) struct FetchThread {
    pub(super) path: PathBuf,
    pub(super) transport: Option<Box<dyn Transport>>,
    pub(super) cache: Cache,
    pub(super) wall: WallClock,
    pub(super) notify: Notify,
    pub(super) shared: Arc<FetchShared>,
    pub(super) recheck: Duration,
    pub(super) retry: Vec<Duration>,
}

/// The round's world, on the thread.
struct Ctl<'a> {
    shared: &'a FetchShared,
    generation: u64,
    wall: &'a WallClock,
    notify: &'a Notify,
}

impl Control for Ctl<'_> {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> i64 {
        (self.wall)()
    }

    fn sleep(&mut self, d: Duration) -> bool {
        let end = Instant::now() + d;
        let mut w = self.shared.lock();
        while !w.stop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            w = self
                .shared
                .changed
                .wait_timeout(w, left)
                .map(|(g, _)| g)
                .unwrap_or_else(|p| p.into_inner().0);
        }
        !w.stop
    }

    fn playing(&self) -> bool {
        self.shared.lock().playing
    }

    fn interrupted(&self) -> bool {
        let w = self.shared.lock();
        w.stop || w.generation != self.generation
    }

    fn tell(&mut self, lib: &mut Library, news: News) {
        tell(self.notify, lib, news);
    }
}

/// The context TMDB is asked in; none without a key.
fn context(p: &LibraryPrefs) -> Option<Context> {
    Some(Context {
        key: Key::parse(p.tmdb_key.as_deref()?)?,
        language: p.language.clone(),
        adult: p.adult,
    })
}

impl FetchThread {
    pub(super) fn run(mut self, ready: std::sync::mpsc::Receiver<bool>) {
        if !ready.recv().unwrap_or(false) {
            return;
        }
        let Some(mut net) = self.transport.take() else {
            log!("library: this build has no HTTPS: nothing is asked of TMDB");
            return;
        };
        let Some(mut lib) = super::open(&self.path) else {
            return;
        };
        let mut pace = Pace::default();
        let mut offline = 0usize;
        let mut told_key = None::<bool>;
        // the settings the last round ran with
        let mut last = None::<u64>;
        loop {
            // until kicked, the next round due, or the end; after a failure, only new
            // settings end the wait early (a kick waits for the round due)
            let (prefs, generation) = {
                let mut w = self.shared.lock();
                let due = Instant::now() + self.wait(offline);
                while !wakes(&w, offline, last) {
                    let left = due.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    w = self
                        .shared
                        .changed
                        .wait_timeout(w, left)
                        .map(|(g, _)| g)
                        .unwrap_or_else(|p| p.into_inner().0);
                }
                if w.stop {
                    return;
                }
                w.kick = false;
                (w.prefs.clone(), w.generation)
            };
            last = Some(generation);
            let Some(prefs) = prefs else {
                continue;
            };
            let ctx = context(&prefs);
            if told_key != Some(ctx.is_some()) {
                told_key = Some(ctx.is_some());
                if ctx.is_none() {
                    log!("library: no TMDB key: nothing is matched");
                }
            }
            let mut ctl = Ctl {
                shared: &self.shared,
                generation,
                wall: &self.wall,
                notify: &self.notify,
            };
            let outcome = Fetcher {
                lib: &mut lib,
                net: net.as_mut(),
                cache: &self.cache,
                ctx,
                cache_bytes: prefs.picture_cache_bytes,
                pace: &mut pace,
            }
            .round(&mut ctl);
            match outcome {
                Outcome::Done | Outcome::NoKey | Outcome::Interrupted => offline = 0,
                Outcome::Stopped => return,
                Outcome::BadKey => {
                    log!("library: TMDB refused the key: nothing more until it changes");
                    offline = 0;
                    // waits for a kick with a new key: no recheck of a refused one
                    self.wait_for_change(generation);
                }
                Outcome::Offline(why) => {
                    offline += 1;
                    log!(
                        "library: TMDB can't be reached ({why}): tried again in {} s",
                        self.wait(offline).as_secs()
                    );
                }
                Outcome::Store(why) => {
                    offline += 1;
                    log!("library: the store failed while matching: {why}");
                }
            }
        }
    }

    /// How long until the next round with nothing asked: the scanner's waits after
    /// failures, else the daily recheck.
    fn wait(&self, failures: usize) -> Duration {
        match failures.checked_sub(1) {
            None => self.recheck,
            Some(i) => self
                .retry
                .get(i)
                .or(self.retry.last())
                .copied()
                .unwrap_or(self.recheck),
        }
    }

    /// Waits until the settings change (or the end).
    fn wait_for_change(&self, generation: u64) {
        let mut w = self.shared.lock();
        while !w.stop && w.generation == generation {
            w = self
                .shared
                .changed
                .wait(w)
                .unwrap_or_else(|p| p.into_inner());
        }
        w.kick = true;
    }
}

/// Whether the wait before the next round ends now: at the end; when kicked, unless the
/// last round failed (TMDB down, answering `429`, or the store) and the settings are the
/// same: then a kick (a picture asked, a scan) waits for the round due after the failure's
/// wait, and only new settings (another key, the language) start one at once.
fn wakes(w: &FetchWish, offline: usize, last: Option<u64>) -> bool {
    w.stop || (w.kick && (offline == 0 || last != Some(w.generation)))
}

/// A round's news, as it comes: the items of a group matched (or not), the picture there.
fn tell(notify: &Notify, lib: &mut Library, news: News) {
    let (group, kind) = match news {
        News::Matched { group, kind } | News::Unmatched { group, kind } => (group, kind),
        News::Picture(p) => {
            return notify(LibraryNote::Event(
                LibraryEvent::PictureReady {
                    picture: conv::picture_id(p),
                },
                Vec::new(),
            ));
        }
        News::PictureFailed(_) => return,
    };
    for f in lib.files_of_group(group).unwrap_or_default() {
        if let Ok(Some((item, _))) = lib.item(f) {
            let path = item.path.clone();
            notify(LibraryNote::Event(
                LibraryEvent::ItemChanged {
                    item: conv::item(&item),
                },
                vec![(conv::item_id(item.file), path)],
            ));
        }
    }
    if kind == TitleKind::Show
        && let Ok(Some(s)) = lib.show(group)
    {
        notify(LibraryNote::Event(
            LibraryEvent::ItemChanged {
                item: conv::show_item(&s),
            },
            Vec::new(),
        ));
    }
}
