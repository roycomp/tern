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
//! the 150-day refresh come due without anything else happening). A round goes through the
//! whole library (`tern_library::tmdb::fetch`). A round that found TMDB unreachable (or
//! rate-limiting past its tries) is tried again after [`super::FETCH_RETRY`]'s waits, short
//! first (2, 4, 8, 15, 30 s: the network comes up after the program at boot), each longer;
//! a share mounted ([`FetchShared::network_up`]) or a change of the settings cuts the wait
//! short and starts the waits again, as does a round that had an answer before it failed; a
//! picture asked or a scan of the SD card meanwhile waits for it. A key TMDB refuses waits
//! for another. A change of the settings ends the round under way (between two requests)
//! and starts the next with them (a new backdrop size moves every title's backdrop to it,
//! fetched again in the background). While a file plays, it waits before each request. With
//! no TMDB key, or a build without FFmpeg (no transport), nothing is asked of anyone.
//!
//! **Artwork asked is always answered:** listed, or `LibraryError::Unreachable` when it
//! can't be (no HTTPS, no store, the key refused, TMDB down, the round ended on it); a wish
//! is never queued where nothing would take it (the queue is drained in the same locked step
//! that makes the thread stop taking wishes).
//!
//! **Progress:** counts only, never a title: a journal line at most every
//! [`super::MATCH_LOG_EVERY`] while a round runs and at the end of a round that matched or
//! failed (films and shows matched, unmatched and to do; pictures cached and to fetch;
//! requests and failures; the wait before the next round), and `LibraryEvent::Matching` for
//! a UI at most every `progress_every` while a round runs and at each round's end.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use tern_api::library::{ArtworkChoices, ItemId, LibraryError, LibraryEvent, MatchActivity};
use tern_core::prefs::{BackdropSize, LibraryPrefs};
use tern_library::pictures::Cache;
use tern_library::store::Library;
use tern_library::store::meta::{GroupId, MatchTally, TitleKind};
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
    /// A share mounted: the network is up, the waits after failures start again.
    network_up: bool,
    playing: bool,
    stop: bool,
    /// Titles whose posters and backdrops the user asked to choose from: the item asked
    /// with, the title's kind and TMDB id.
    artwork: std::collections::VecDeque<(ItemId, TitleKind, i64)>,
    /// The thread asks nothing of TMDB (no HTTPS in this build, no store): nothing is
    /// queued for it.
    idle: bool,
    /// TMDB refused the key: nothing is queued for the thread until the settings change.
    refused: bool,
}

/// The most artwork lists asked and waiting (a UI asks one at a time).
const ARTWORK_WAITING: usize = 8;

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

    /// A share was listed (its mount worked): the network is up. A round now, even while
    /// waiting after TMDB was unreachable, and the waits start again from the first.
    pub(super) fn network_up(&self) {
        self.set(|w| {
            w.kick = true;
            w.network_up = true;
        });
    }

    /// The posters and backdrops of a title, for the user to choose from: asked now, even
    /// while waiting after a failure (the user waits for the answer).
    /// False: it can't be asked (the thread asks nothing, or too many wait).
    pub(super) fn want_artwork(&self, item: ItemId, kind: TitleKind, tmdb: i64) -> bool {
        let mut w = self.lock();
        if w.idle || w.refused || w.prefs.is_none() || w.artwork.len() >= ARTWORK_WAITING {
            return false;
        }
        w.artwork.push_back((item, kind, tmdb));
        w.kick = true;
        drop(w);
        self.changed.notify_all();
        true
    }

    /// The artwork waiting, taken off the queue (to answer it can't be had).
    fn drain(w: &mut FetchWish) -> Vec<ItemId> {
        w.artwork.drain(..).map(|(item, ..)| item).collect()
    }

    /// The thread asks nothing of TMDB from now on: no wish is taken, and those queued are
    /// given back in the same step (none is left unanswered).
    fn go_idle(&self) -> Vec<ItemId> {
        let mut w = self.lock();
        w.idle = true;
        Self::drain(&mut w)
    }

    /// The size backdrops are at (the settings', 1080p before any): a chosen backdrop must
    /// be of it.
    pub(super) fn backdrop_size(&self) -> &'static str {
        let size = self
            .lock()
            .prefs
            .as_ref()
            .map_or(BackdropSize::default(), |p| p.backdrop);
        tern_library::tmdb::api::backdrop(size)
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
                && p.backdrop == prefs.backdrop
                && p.picture_cache_bytes == prefs.picture_cache_bytes
        });
        if same {
            return;
        }
        w.prefs = Some(prefs);
        w.generation += 1;
        w.refused = false;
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
    /// A UI's `Matching` at most this often while a round runs.
    pub(super) progress_every: Duration,
    /// The journal's line at most this often while a round runs.
    pub(super) log_every: Duration,
}

/// The round's world, on the thread.
struct Ctl<'a> {
    shared: &'a FetchShared,
    generation: u64,
    wall: &'a WallClock,
    notify: &'a Notify,
    language: &'a str,
    report: &'a mut Report,
    /// The item whose artwork is being listed, until answered.
    asked: Option<ItemId>,
}

/// What the progress has said, across rounds.
struct Report {
    progress_every: Duration,
    log_every: Duration,
    /// The last `Matching` told, and the last journal line.
    told: Option<Instant>,
    logged: Option<Instant>,
    /// This round's: when it began, groups tried (matched or not), and the counts when it
    /// began.
    began: Instant,
    tried: u64,
    start: Pace,
}

impl Report {
    /// The counts now, for a UI and the journal; none if the store fails.
    fn tally(lib: &mut Library, wall: i64, language: &str) -> Option<MatchTally> {
        lib.match_tally(wall, language).ok()
    }

    /// Told while the round runs: `Matching` (and a journal line) when due.
    fn running(
        &mut self,
        lib: &mut Library,
        pace: &Pace,
        wall: i64,
        language: &str,
        notify: &Notify,
    ) {
        let now = Instant::now();
        let tell = self
            .told
            .is_none_or(|t| now.saturating_duration_since(t) >= self.progress_every);
        // a line a while into the round, and each while after
        let since = self.logged.map_or(self.began, |l| l.max(self.began));
        let log = now.saturating_duration_since(since) >= self.log_every;
        if !tell && !log {
            return;
        }
        let Some(t) = Self::tally(lib, wall, language) else {
            return;
        };
        if tell {
            self.told = Some(now);
            notify(LibraryNote::Event(
                LibraryEvent::Matching {
                    progress: conv::match_progress(&t, MatchActivity::Running),
                },
                Vec::new(),
            ));
        }
        if log {
            self.logged = Some(now);
            log!(
                "library: TMDB: {}; next round: this one runs",
                line(&t, pace, &self.start)
            );
        }
    }
}

/// The journal's counts: never a title.
fn line(t: &MatchTally, pace: &Pace, start: &Pace) -> String {
    format!(
        "films {} matched, {} unmatched, {} to do of {}; shows {} matched, {} unmatched, {} to do \
         of {}; pictures {} cached, {} to fetch; {} requests, {} failed this round",
        t.films.matched,
        t.films.unmatched,
        t.films.to_do,
        t.films.total,
        t.shows.matched,
        t.shows.unmatched,
        t.shows.to_do,
        t.shows.total,
        t.pictures,
        t.pictures_to_fetch,
        pace.requests - start.requests,
        pace.failures - start.failures,
    )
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
        if matches!(news, News::Matched { .. } | News::Unmatched { .. }) {
            self.report.tried += 1;
        }
        tell(self.notify, lib, news);
    }

    fn artwork_wanted(&mut self) -> Option<(TitleKind, i64)> {
        let (item, kind, tmdb) = self.shared.lock().artwork.pop_front()?;
        self.asked = Some(item);
        Some((kind, tmdb))
    }

    fn artwork(&mut self, found: Option<tern_library::tmdb::fetch::Listed>) {
        let Some(item) = self.asked.take() else {
            return;
        };
        let choices = match found {
            Some((posters, backdrops)) => {
                let choice = |(p, small)| tern_api::library::ArtworkChoice {
                    picture: conv::picture_id(p),
                    preview: conv::picture_id(small),
                };
                Ok(ArtworkChoices {
                    posters: posters.into_iter().map(choice).collect(),
                    backdrops: backdrops.into_iter().map(choice).collect(),
                })
            }
            // TMDB answered, and not with pictures (the title gone there)
            None => Err(LibraryError::NoPicture),
        };
        (self.notify)(LibraryNote::Event(
            LibraryEvent::Artwork { item, choices },
            Vec::new(),
        ));
    }

    fn progress(&mut self, lib: &mut Library, pace: &Pace) {
        let wall = (self.wall)();
        self.report
            .running(lib, pace, wall, self.language, self.notify);
    }
}

/// The context TMDB is asked in; none without a key.
fn context(p: &LibraryPrefs) -> Option<Context> {
    Some(Context {
        key: Key::parse(p.tmdb_key.as_deref()?)?,
        language: p.language.clone(),
        adult: p.adult,
        backdrop: p.backdrop,
    })
}

/// Artwork that can't be had now: answered so.
fn unreachable(notify: &Notify, items: Vec<ItemId>) {
    for item in items {
        notify(LibraryNote::Event(
            LibraryEvent::Artwork {
                item,
                choices: Err(LibraryError::Unreachable),
            },
            Vec::new(),
        ));
    }
}

impl FetchThread {
    pub(super) fn run(mut self, ready: std::sync::mpsc::Receiver<bool>) {
        if !ready.recv().unwrap_or(false) {
            return unreachable(&self.notify, self.shared.go_idle());
        }
        let Some(mut net) = self.transport.take() else {
            log!("library: this build has no HTTPS: nothing is asked of TMDB");
            return unreachable(&self.notify, self.shared.go_idle());
        };
        let Some(mut lib) = super::open(&self.path) else {
            return unreachable(&self.notify, self.shared.go_idle());
        };
        let mut pace = Pace::default();
        let mut report = Report {
            progress_every: self.progress_every,
            log_every: self.log_every,
            told: None,
            logged: None,
            began: Instant::now(),
            tried: 0,
            start: pace,
        };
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
                if std::mem::take(&mut w.network_up) {
                    offline = 0;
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
            report.began = Instant::now();
            report.tried = 0;
            report.start = pace;
            report.told = None;
            let mut ctl = Ctl {
                shared: &self.shared,
                generation,
                wall: &self.wall,
                notify: &self.notify,
                language: &prefs.language,
                report: &mut report,
                asked: None,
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
            // artwork asked and not answered: the round ended on it, or can't ask at all
            let mut unanswered: Vec<ItemId> = ctl.asked.take().into_iter().collect();
            if !matches!(outcome, Outcome::Done | Outcome::Interrupted) {
                unanswered.extend(FetchShared::drain(&mut self.shared.lock()));
            }
            unreachable(&self.notify, unanswered);
            // backdrops TMDB's image server has no such size of: said once a round
            let fallbacks = pace.fallbacks - report.start.fallbacks;
            if fallbacks > 0 {
                log!(
                    "library: TMDB has {fallbacks} backdrop(s) not at the size set: fetched at \
                     their original size"
                );
            }
            // an answer this round: the network works, the waits start again
            let answered = pace.answered > report.start.answered;
            let activity = match &outcome {
                Outcome::Done | Outcome::NoKey | Outcome::Interrupted => {
                    offline = 0;
                    None
                }
                Outcome::Stopped => return,
                Outcome::BadKey => {
                    log!("library: TMDB refused the key: nothing more until it changes");
                    offline = 0;
                    Some(MatchActivity::KeyRefused)
                }
                Outcome::Offline(why) => {
                    offline = if answered { 1 } else { offline + 1 };
                    log!(
                        "library: TMDB can't be reached ({why}): tried again in {} s",
                        self.wait(offline).as_secs()
                    );
                    Some(MatchActivity::Offline {
                        retry_in: self.wait(offline),
                    })
                }
                Outcome::Store(why) => {
                    offline += 1;
                    log!("library: the store failed while matching: {why}");
                    Some(MatchActivity::Offline {
                        retry_in: self.wait(offline),
                    })
                }
            };
            let activity = activity.unwrap_or(match outcome {
                Outcome::NoKey => MatchActivity::NoKey,
                Outcome::Interrupted => MatchActivity::Running,
                _ => MatchActivity::Done,
            });
            self.round_end(&mut lib, &prefs, &pace, &mut report, activity);
            if outcome == Outcome::BadKey {
                // waits for a kick with a new key: no recheck of a refused one
                self.wait_for_change(generation);
            }
        }
    }

    /// A round's end: `Matching` for a UI, and the journal's line when the round matched
    /// something, failed, or a line is due.
    fn round_end(
        &self,
        lib: &mut Library,
        prefs: &LibraryPrefs,
        pace: &Pace,
        report: &mut Report,
        activity: MatchActivity,
    ) {
        let Some(t) = Report::tally(lib, (self.wall)(), &prefs.language) else {
            return;
        };
        (self.notify)(LibraryNote::Event(
            LibraryEvent::Matching {
                progress: conv::match_progress(&t, activity),
            },
            Vec::new(),
        ));
        let now = Instant::now();
        let asked = pace.requests > report.start.requests;
        let due = report
            .logged
            .is_none_or(|l| now.saturating_duration_since(l) >= report.log_every);
        let failed = !matches!(activity, MatchActivity::Done | MatchActivity::Running);
        if asked && (report.tried > 0 || failed || due) {
            report.logged = Some(now);
            let next = match activity {
                MatchActivity::Offline { retry_in } => format!("in {} s", retry_in.as_secs()),
                MatchActivity::KeyRefused => "when the key changes".to_string(),
                MatchActivity::Running => "at once, with the new settings".to_string(),
                MatchActivity::Done | MatchActivity::NoKey => format!(
                    "when something new comes, else in {} h",
                    self.recheck.as_secs() / 3600
                ),
            };
            log!(
                "library: TMDB: {}; next round {next}",
                line(&t, pace, &report.start)
            );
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

    /// Waits until the settings change (or the end). Meanwhile no artwork is taken (it is
    /// answered at once that it can't be had), and what waits is answered so now: both in
    /// one locked step, so that no wish is left in the queue.
    fn wait_for_change(&self, generation: u64) {
        let waiting = {
            let mut w = self.shared.lock();
            if w.generation == generation {
                w.refused = true;
                FetchShared::drain(&mut w)
            } else {
                Vec::new()
            }
        };
        unreachable(&self.notify, waiting);
        let mut w = self.shared.lock();
        while !w.stop && w.generation == generation {
            w = self
                .shared
                .changed
                .wait(w)
                .unwrap_or_else(|p| p.into_inner());
        }
        w.refused = false;
        w.kick = true;
    }
}

/// Whether the wait before the next round ends now: at the end; when kicked, unless the
/// last round failed (TMDB down, answering `429`, or the store) and the settings are the
/// same: then a kick (a picture asked, a scan) waits for the round due after the failure's
/// wait, and only new settings (another key, the language) or a share mounted (the network
/// is up) start one at once.
fn wakes(w: &FetchWish, offline: usize, last: Option<u64>) -> bool {
    w.stop
        || w.network_up
        || !w.artwork.is_empty()
        || (w.kick && (offline == 0 || last != Some(w.generation)))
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
        News::Changed { group, kind } => (group, kind),
    };
    tell_group(notify, lib, group, kind);
}

/// The items of `group` as they are now, each said changed (a show's own item too).
pub(super) fn tell_group(notify: &Notify, lib: &mut Library, group: GroupId, kind: TitleKind) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// After a failure only new settings or a share mounted wake the thread early; a kick
    /// (a picture asked, a scan of the SD card) waits for the retry.
    #[test]
    fn what_ends_the_wait_after_a_failure() {
        let w = |kick, network_up, generation| FetchWish {
            kick,
            network_up,
            generation,
            ..FetchWish::default()
        };
        assert!(wakes(&w(true, false, 1), 0, Some(1)), "no failure: a kick");
        assert!(
            !wakes(&w(true, false, 1), 1, Some(1)),
            "failed: a kick waits"
        );
        assert!(wakes(&w(true, false, 2), 1, Some(1)), "new settings");
        assert!(wakes(&w(true, true, 1), 3, Some(1)), "a share mounted");
        assert!(!wakes(&w(false, false, 1), 0, Some(1)), "nothing");
        // artwork the user waits for: at once, after a failure too
        let mut wish = w(false, false, 1);
        wish.artwork.push_back((ItemId(5), TitleKind::Film, 501));
        assert!(wakes(&wish, 3, Some(1)), "artwork asked");
        assert!(wakes(&wish, 0, Some(1)), "artwork asked");
    }

    fn prefs(key: &str) -> LibraryPrefs {
        LibraryPrefs {
            tmdb_key: Some(key.into()),
            ..LibraryPrefs::default()
        }
    }

    type Heard = Arc<Mutex<Vec<LibraryNote>>>;

    /// A TMDB thread with no HTTPS (unless a test runs a part of it alone), its news kept.
    fn thread(shared: &Arc<FetchShared>) -> (FetchThread, Heard) {
        let heard: Heard = Arc::default();
        let h = heard.clone();
        let notify: Notify = Arc::new(move |n| {
            if let Ok(mut h) = h.lock() {
                h.push(n);
            }
        });
        let t = FetchThread {
            path: PathBuf::from("/nonexistent/library.sqlite"),
            transport: None,
            cache: Cache::new(std::env::temp_dir().join("tern-fetcher-unused")),
            wall: Arc::new(|| 1_800_000_000),
            notify,
            shared: shared.clone(),
            recheck: Duration::from_secs(3600),
            retry: Vec::new(),
            progress_every: Duration::ZERO,
            log_every: Duration::ZERO,
        };
        (t, heard)
    }

    /// The items answered "can't be had now".
    fn unreachable_of(heard: &Heard) -> Vec<ItemId> {
        heard
            .lock()
            .map(|h| {
                h.iter()
                    .filter_map(|n| match n {
                        LibraryNote::Event(
                            LibraryEvent::Artwork {
                                item,
                                choices: Err(LibraryError::Unreachable),
                            },
                            _,
                        ) => Some(*item),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A wish is taken only while something will answer it: not before the settings come,
    /// nor past the queue's room; one queued while the thread finds it can ask nothing (no
    /// HTTPS here) is answered as it stops taking them, and none is taken after.
    #[test]
    fn a_wish_queued_as_the_thread_goes_idle_is_answered() {
        let shared = Arc::new(FetchShared::default());
        assert!(
            !shared.want_artwork(ItemId(1), TitleKind::Film, 1),
            "no settings yet"
        );
        shared.set_prefs(prefs("k"));
        for i in 0..ARTWORK_WAITING as u64 {
            assert!(shared.want_artwork(ItemId(i), TitleKind::Film, 1));
        }
        assert!(
            !shared.want_artwork(ItemId(99), TitleKind::Film, 1),
            "the queue full"
        );
        let (t, heard) = thread(&shared);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(true).expect("ready");
        t.run(rx);
        let answered = unreachable_of(&heard);
        assert_eq!(answered.len(), ARTWORK_WAITING, "{answered:?}");
        assert!(shared.lock().artwork.is_empty());
        assert!(!shared.want_artwork(ItemId(50), TitleKind::Show, 2), "idle");
        // the store never opened: the same
        let shared = Arc::new(FetchShared::default());
        shared.set_prefs(prefs("k"));
        assert!(shared.want_artwork(ItemId(7), TitleKind::Film, 1));
        let (t, heard) = thread(&shared);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(false).expect("no store");
        t.run(rx);
        assert_eq!(unreachable_of(&heard), [ItemId(7)]);
        assert!(!shared.want_artwork(ItemId(8), TitleKind::Film, 1));
    }

    /// While TMDB refuses the key, what waits is answered at once and nothing is queued
    /// (the worker answers it can't be had); a new key takes wishes again.
    #[test]
    fn a_refused_key_answers_every_wish() {
        let shared = Arc::new(FetchShared::default());
        shared.set_prefs(prefs("refused"));
        assert!(shared.want_artwork(ItemId(3), TitleKind::Film, 1));
        let generation = shared.lock().generation;
        let (t, heard) = thread(&shared);
        std::thread::scope(|s| {
            let waiting = s.spawn(move || t.wait_for_change(generation));
            let end = Instant::now() + Duration::from_secs(10);
            while unreachable_of(&heard).is_empty() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(unreachable_of(&heard), [ItemId(3)]);
            assert!(
                !shared.want_artwork(ItemId(4), TitleKind::Film, 1),
                "refused"
            );
            assert!(shared.lock().artwork.is_empty());
            assert!(!waiting.is_finished(), "waits for another key");
            shared.set_prefs(prefs("another"));
            waiting.join().expect("the wait ends");
        });
        assert!(
            shared.want_artwork(ItemId(5), TitleKind::Film, 1),
            "a new key"
        );
        let w = shared.lock();
        assert!(w.kick && !w.refused);
    }

    /// The backdrop size a chosen backdrop must be of: the settings', 1080p before any.
    #[test]
    fn the_backdrop_size_in_use_is_the_settings() {
        let shared = FetchShared::default();
        assert_eq!(shared.backdrop_size(), "w1920");
        shared.set_prefs(LibraryPrefs {
            backdrop: BackdropSize::Uhd,
            ..prefs("k")
        });
        assert_eq!(shared.backdrop_size(), "w3840_and_h2160_bestv2");
        // a new size is new settings: the round under way ends, another starts
        let generation = shared.lock().generation;
        shared.set_prefs(LibraryPrefs {
            backdrop: BackdropSize::Original,
            ..prefs("k")
        });
        assert_eq!(shared.lock().generation, generation + 1);
        assert_eq!(shared.backdrop_size(), "original");
    }

    /// The waits after TMDB was unreachable: short while the network comes up, then longer.
    #[test]
    fn the_retries_start_short() {
        let secs: Vec<u64> = crate::library::FETCH_RETRY
            .iter()
            .map(Duration::as_secs)
            .collect();
        assert_eq!(&secs[..5], [2, 4, 8, 15, 30]);
        assert!(secs.windows(2).all(|p| p[0] < p[1]), "{secs:?}");
    }

    /// The journal's line: counts only.
    #[test]
    fn the_journal_line_is_counts() {
        let k = |total, matched, unmatched, to_do| tern_library::store::meta::KindTally {
            total,
            matched,
            unmatched,
            to_do,
        };
        let t = MatchTally {
            films: k(120, 25, 5, 90),
            shows: k(30, 2, 0, 28),
            pictures: 14,
            pictures_to_fetch: 380,
        };
        let start = Pace::default();
        let mut pace = start;
        pace.requests = 300;
        pace.failures = 2;
        assert_eq!(
            line(&t, &pace, &start),
            "films 25 matched, 5 unmatched, 90 to do of 120; shows 2 matched, 0 unmatched, 28 \
             to do of 30; pictures 14 cached, 380 to fetch; 300 requests, 2 failed this round"
        );
    }
}
