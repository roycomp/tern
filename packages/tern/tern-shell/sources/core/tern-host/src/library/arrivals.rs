// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Arrivals (`tern_api::library`'s comment, "Arrivals"): the rows an instance's import
//! added, said to the UI once their title is known.
//!
//! - **What counts:** the scanner, carrying out an import Radarr or Sonarr told (not an
//!   upgrade: no file replaced), finds the imported file's row new to its folder's scan
//!   ([`super::told`]): it hands the row here ([`Arrivals::came`]). Nothing an ordinary
//!   scan adds comes here.
//! - **When it is said:** once the row's title is matched (at once for a title the library
//!   has: a show's next episode; else when the TMDB thread matches its group, which checks
//!   after each match: [`Arrivals::check`]); a row still not matched [`ArrTiming::arrival_wait`]
//!   after it came is said under the name its file gave, with the instance's TMDB id (none:
//!   not said). A row gone or missing meanwhile is not said.
//! - **Bursts:** a title's rows are said together, once none of them came in the last
//!   [`ArrTiming::settle`]: a season's episodes imported one by one within seconds are one
//!   [`Arrival`] with their count and the first episode.
//! - **Asked for:** whether the title is among those asked for through Tern
//!   ([`super::requested`]).
//!
//! The journal says how many were said, never a title or an id.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tern_api::library::{Arrival, Kind, LibraryEvent};
use tern_library::store::meta::TitleKind;
use tern_library::store::{FileId, Library};

use super::requested::Requested;
use super::told::ArrTiming;
use super::{LibraryNote, Notify, WallClock};
use crate::api::library as conv;

/// The most rows waiting to be said (past it, the oldest is let go).
pub(crate) const ARRIVALS_WAITING: usize = 256;
/// A row settled and still waiting (its title not matched yet, or the store busy) is looked
/// at again this often, besides after each match.
pub(crate) const RECHECK: Duration = Duration::from_secs(30);

/// A row an import added, waiting to be said.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    file: FileId,
    came: Instant,
}

/// One that can be said: its title, and where in it.
struct Ready {
    file: FileId,
    came: Instant,
    kind: Kind,
    tmdb: u64,
    title: String,
    year: Option<u16>,
    episode: Option<(u16, u16)>,
}

/// The rows waiting, shared by the scanner (which hands them over and checks) and the TMDB
/// thread (which checks after each match).
pub(crate) struct Arrivals {
    waiting: Mutex<Vec<Waiting>>,
    requested: Arc<Requested>,
    wall: WallClock,
    notify: Notify,
    /// A row not matched within this is said under its file's name.
    wait: Duration,
    /// A title's rows are said once none came in this long.
    settle: Duration,
}

impl Arrivals {
    pub(crate) fn new(
        requested: Arc<Requested>,
        wall: WallClock,
        notify: Notify,
        timing: &ArrTiming,
    ) -> Arrivals {
        Arrivals {
            waiting: Mutex::new(Vec::new()),
            requested,
            wall,
            notify,
            wait: timing.arrival_wait,
            settle: timing.settle,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Waiting>> {
        self.waiting.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The rows an import added, at `now`.
    pub(crate) fn came(&self, files: &[FileId], now: Instant) {
        let mut w = self.lock();
        for f in files {
            if !w.iter().any(|x| x.file == *f) {
                w.push(Waiting {
                    file: *f,
                    came: now,
                });
            }
        }
        let over = w.len().saturating_sub(ARRIVALS_WAITING);
        if over > 0 {
            w.drain(..over);
            log!("library: {over} arrival(s) let go: too many wait");
        }
    }

    /// Whether a row waits to be said (its title's match goes on while a file plays).
    pub(crate) fn waiting(&self) -> bool {
        !self.lock().is_empty()
    }

    /// When a row waiting is next due to be looked at after `now`: its title's rows settled
    /// ([`ArrTiming::settle`] after it came), then its wait over (said unmatched) or
    /// [`RECHECK`] on, whichever is first; always later than `now`; none while none waits.
    pub(crate) fn next_due(&self, now: Instant) -> Option<Instant> {
        self.lock()
            .iter()
            .map(|w| {
                let settled = w.came + self.settle;
                if settled > now {
                    return settled;
                }
                let unmatched = w.came + self.wait;
                if unmatched > now {
                    unmatched.min(now + RECHECK)
                } else {
                    now + RECHECK
                }
            })
            .min()
    }

    /// The rows waiting looked at in `lib` at `now`: those that can be said are, a title's
    /// together once settled; those gone are let go; the rest wait.
    pub(crate) fn check(&self, lib: &mut Library, now: Instant) {
        let mut w = self.lock();
        if w.is_empty() {
            return;
        }
        let mut ready: Vec<Ready> = Vec::new();
        let mut keep: Vec<Waiting> = Vec::new();
        for x in w.drain(..) {
            let row = match lib.arrival(x.file) {
                Ok(Some(row)) if !row.missing => row,
                // gone, missing, not a film or an episode: never said
                Ok(Some(_) | None) => continue,
                // the store busy: looked at again later
                Err(_) => {
                    keep.push(x);
                    continue;
                }
            };
            let kind = match row.kind {
                TitleKind::Film => Kind::Films,
                TitleKind::Show => Kind::Shows,
            };
            let (tmdb, title, year) = match row.matched {
                Some((tmdb, title, year)) => (tmdb, title, year),
                None if now.saturating_duration_since(x.came) >= self.wait => {
                    match row.hinted {
                        Some(tmdb) => (tmdb, row.name, row.year),
                        // no title to say it by
                        None => continue,
                    }
                }
                None => {
                    keep.push(x);
                    continue;
                }
            };
            let Ok(tmdb) = u64::try_from(tmdb) else {
                continue;
            };
            ready.push(Ready {
                file: x.file,
                came: x.came,
                kind,
                tmdb,
                title,
                year,
                episode: row.season.zip(row.episode),
            });
        }
        // by title; a title whose last row came within `settle` waits whole
        let mut titles: BTreeMap<(u8, u64), Vec<Ready>> = BTreeMap::new();
        for r in ready {
            let k = match r.kind {
                Kind::Films => 1,
                Kind::Shows => 2,
            };
            titles.entry((k, r.tmdb)).or_default().push(r);
        }
        let mut said = 0;
        let wall = (self.wall)();
        for (_, mut rows) in titles {
            let last = rows.iter().map(|r| r.came).max().unwrap_or(now);
            if now.saturating_duration_since(last) < self.settle {
                keep.extend(rows.iter().map(|r| Waiting {
                    file: r.file,
                    came: r.came,
                }));
                continue;
            }
            rows.sort_by_key(|r| (r.episode.is_none(), r.episode, r.file.0));
            let first = &rows[0];
            let arrival = Arrival {
                kind: first.kind,
                tmdb_id: first.tmdb,
                title: first.title.clone(),
                year: first.year,
                episode: first.episode,
                count: u32::try_from(rows.len()).unwrap_or(u32::MAX),
                item: conv::item_id(first.file),
                requested: self.requested.contains(first.kind, first.tmdb, wall),
            };
            (self.notify)(LibraryNote::Event(
                LibraryEvent::Arrived { arrival },
                Vec::new(),
            ));
            said += 1;
        }
        *w = keep;
        if said > 0 {
            log!("library: {said} arrival(s) said");
        }
    }
}

/// The scanner's and the TMDB thread's way to [`Arrivals`] (none in a test that has none).
pub(crate) type SharedArrivals = Arc<Arrivals>;

/// How long a test lets a title's rows settle.
#[cfg(test)]
pub(crate) const TEST_SETTLE: Duration = Duration::from_millis(60);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::{Fs, Scratch, no_sqlite};
    use std::path::Path;
    use std::sync::mpsc;
    use tern_library::recognise::PlaceKind;
    use tern_library::scan::{self, Control, Hint};
    use tern_library::store::meta::TitleRecord;

    struct Go;
    impl Control for Go {
        fn cancelled(&self) -> bool {
            false
        }
        fn step(&self) {}
    }

    fn timing(wait_ms: u64) -> ArrTiming {
        ArrTiming {
            arrival_wait: Duration::from_millis(wait_ms),
            settle: TEST_SETTLE,
            ..ArrTiming::on_the_box()
        }
    }

    struct Rig {
        _scratch: Scratch,
        lib: Library,
        arrivals: Arrivals,
        requested: Arc<Requested>,
        heard: mpsc::Receiver<LibraryNote>,
        /// The shares, as the imports leave them.
        fs: Fs,
    }

    impl Rig {
        fn new(line: u32, wait_ms: u64) -> Option<Rig> {
            if no_sqlite() {
                return None;
            }
            let scratch = Scratch::new(line);
            let lib = super::super::open(&scratch.db()).expect("the store");
            let requested = Arc::new(Requested::new(scratch.db().with_file_name("asked.conf")));
            let (tx, heard) = mpsc::channel();
            let tx = Mutex::new(tx);
            let notify: Notify = Arc::new(move |n| {
                if let Ok(t) = tx.lock() {
                    let _ = t.send(n);
                }
            });
            let arrivals = Arrivals::new(
                requested.clone(),
                Arc::new(|| 1_800_000_000),
                notify,
                &timing(wait_ms),
            );
            Some(Rig {
                _scratch: scratch,
                lib,
                arrivals,
                requested,
                heard,
                fs: Fs::default(),
            })
        }

        fn said(&self) -> Vec<Arrival> {
            self.heard
                .try_iter()
                .filter_map(|n| match n {
                    LibraryNote::Event(LibraryEvent::Arrived { arrival }, _) => Some(arrival),
                    _ => None,
                })
                .collect()
        }
    }

    fn record(tmdb: i64, title: &str, year: u16) -> TitleRecord {
        TitleRecord {
            tmdb,
            title: title.into(),
            year: Some(year),
            ..TitleRecord::default()
        }
    }

    /// The row of `rel` in a place made for its kind, as an import's targeted scan would add
    /// it, with the instance's TMDB id.
    fn add(r: &mut Rig, rel: &str, film: bool, tmdb: Option<u32>) -> FileId {
        let lib = &mut r.lib;
        let root = Path::new(if film { "/films" } else { "/shows" });
        let place = lib.place(root).expect("place");
        let kind = if film {
            PlaceKind::Films
        } else {
            PlaceKind::Shows
        };
        lib.set_place_kind(place, kind).expect("kind");
        let path = root.join(rel);
        r.fs.add(path.to_str().expect("text"), 9);
        let mut fs = r.fs.clone();
        let folder = Path::new(rel)
            .parent()
            .map(|p| p.as_os_str().as_encoded_bytes().to_vec())
            .unwrap_or_default();
        let hint = Hint {
            film,
            tmdb,
            tvdb: None,
        };
        scan::scan_folder(lib, &mut fs, root, &folder, 1_800_000_000, &Go, Some(&hint))
            .expect("scanned");
        lib.file_at(&path).expect("read").expect("its row")
    }

    /// Matches every group due to `rec` (as the TMDB thread would).
    fn match_all(lib: &mut Library, kind: TitleKind, rec: &TitleRecord) {
        let title = lib
            .put_title(kind, rec, "en-US", 1_800_000_000)
            .expect("title");
        for g in lib
            .groups_to_match(1_800_000_000, "en-US", 50)
            .expect("due")
        {
            lib.set_matched(g.id, title, 1_800_000_000)
                .expect("matched");
        }
    }

    /// A film imported is said once matched, by TMDB's title, requested when it was asked
    /// for through Tern; not before it is matched, and only once.
    #[test]
    fn a_film_is_said_once_matched_and_requested_if_asked_for() {
        let Some(mut r) = Rig::new(line!(), 60_000) else {
            return;
        };
        r.requested.add(Kind::Films, 603, 1_800_000_000 - 3600);
        let f = add(
            &mut r,
            "The Matrix (1999)/The Matrix (1999).mkv",
            true,
            Some(603),
        );
        let t0 = Instant::now();
        r.arrivals.came(&[f], t0);
        r.arrivals.check(&mut r.lib, t0 + Duration::from_secs(1));
        assert!(r.said().is_empty(), "not matched yet");
        match_all(
            &mut r.lib,
            TitleKind::Film,
            &record(603, "The Matrix", 1999),
        );
        r.arrivals.check(&mut r.lib, t0 + Duration::from_secs(2));
        let said = r.said();
        assert_eq!(said.len(), 1, "{said:?}");
        let a = &said[0];
        assert_eq!(
            (a.kind, a.tmdb_id, a.title.as_str(), a.year, a.count),
            (Kind::Films, 603, "The Matrix", Some(1999), 1)
        );
        assert_eq!(
            (a.episode, a.item, a.requested),
            (None, conv::item_id(f), true)
        );
        r.arrivals.check(&mut r.lib, t0 + Duration::from_secs(3));
        assert!(r.said().is_empty(), "said once");
        assert_eq!(r.arrivals.next_due(t0), None);
    }

    /// A film not asked for through Tern is said not requested; one never matched is said
    /// under its file's name once the wait is over, by the instance's id.
    #[test]
    fn a_film_not_asked_for_and_one_never_matched() {
        let Some(mut r) = Rig::new(line!(), 500) else {
            return;
        };
        let f = add(&mut r, "Heat (1995)/Heat (1995).mkv", true, Some(949));
        let t0 = Instant::now();
        r.arrivals.came(&[f], t0);
        r.arrivals
            .check(&mut r.lib, t0 + Duration::from_millis(200));
        assert!(r.said().is_empty());
        r.arrivals
            .check(&mut r.lib, t0 + Duration::from_millis(600));
        let said = r.said();
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(
            (said[0].tmdb_id, said[0].title.as_str(), said[0].requested),
            (949, "Heat", false)
        );
    }

    /// A season's episodes imported in a burst are one arrival, with the first episode and
    /// the count; one more after the burst settled is another.
    #[test]
    fn episodes_in_a_burst_are_one_arrival() {
        let Some(mut r) = Rig::new(line!(), 60_000) else {
            return;
        };
        r.requested.add(Kind::Shows, 1399, 1_800_000_000);
        let t0 = Instant::now();
        let mut files = Vec::new();
        for e in [3, 1, 2] {
            let rel = format!("Dragons/Season 1/Dragons S01E0{e}.mkv");
            files.push(add(&mut r, &rel, false, Some(1399)));
        }
        r.arrivals.came(&files[..2], t0);
        r.arrivals.came(&files[2..], t0 + Duration::from_millis(40));
        match_all(&mut r.lib, TitleKind::Show, &record(1399, "Dragons", 2011));
        // the last came within the settle: the title waits whole
        r.arrivals.check(&mut r.lib, t0 + Duration::from_millis(50));
        assert!(r.said().is_empty());
        r.arrivals
            .check(&mut r.lib, t0 + Duration::from_millis(200));
        let said = r.said();
        assert_eq!(said.len(), 1, "{said:?}");
        let a = &said[0];
        assert_eq!(
            (a.kind, a.title.as_str(), a.episode, a.count, a.requested),
            (Kind::Shows, "Dragons", Some((1, 1)), 3, true)
        );
        assert_eq!(a.item, conv::item_id(files[1]), "the first episode's");
        let more = add(
            &mut r,
            "Dragons/Season 1/Dragons S01E04.mkv",
            false,
            Some(1399),
        );
        let t1 = t0 + Duration::from_secs(1);
        r.arrivals.came(&[more], t1);
        r.arrivals
            .check(&mut r.lib, t1 + Duration::from_millis(100));
        let said = r.said();
        assert_eq!(
            said.iter()
                .map(|a| (a.episode, a.count))
                .collect::<Vec<_>>(),
            [(Some((1, 4)), 1)]
        );
    }

    /// A row waiting for its title is next due always after now: at its settling, then at
    /// its wait's end or [`RECHECK`] on (never at once: the scanner would spin).
    #[test]
    fn a_row_waiting_unmatched_is_due_later_never_now() {
        let Some(mut r) = Rig::new(line!(), 600_000) else {
            return;
        };
        let f = add(&mut r, "Heat (1995)/Heat (1995).mkv", true, Some(949));
        let t0 = Instant::now();
        r.arrivals.came(&[f], t0);
        assert_eq!(r.arrivals.next_due(t0), Some(t0 + TEST_SETTLE));
        let wait = Duration::from_millis(600_000);
        for after in [
            TEST_SETTLE,
            TEST_SETTLE + Duration::from_millis(1),
            Duration::from_secs(9),
            Duration::from_secs(60),
            wait - Duration::from_secs(10),
            wait,
            wait + Duration::from_secs(5),
        ] {
            let now = t0 + after;
            // checked as the scanner does: still unmatched, it waits
            r.arrivals
                .check(&mut r.lib, now.min(t0 + wait - Duration::from_millis(1)));
            let due = r.arrivals.next_due(now).expect("it waits");
            assert!(due > now, "{after:?}: due at once");
            assert!(due <= now + RECHECK, "{after:?}: too far");
            assert!(due <= (t0 + wait).max(now + RECHECK));
        }
        assert_eq!(
            r.arrivals.next_due(t0 + wait - Duration::from_secs(10)),
            Some(t0 + wait),
            "its wait's end, sooner than a recheck"
        );
        assert!(r.said().is_empty());
    }

    /// A row gone before it is said is never said.
    #[test]
    fn a_row_gone_is_not_said() {
        let Some(mut r) = Rig::new(line!(), 0) else {
            return;
        };
        let f = add(&mut r, "Alien (1979)/Alien (1979).mkv", true, Some(348));
        r.arrivals.came(&[f], Instant::now());
        r.lib.drop_file(f).expect("dropped");
        r.arrivals
            .check(&mut r.lib, Instant::now() + Duration::from_secs(1));
        assert!(r.said().is_empty());
        assert_eq!(r.arrivals.next_due(Instant::now()), None);
    }
}
