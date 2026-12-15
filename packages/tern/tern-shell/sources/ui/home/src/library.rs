// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The stand-in for the library v1 has not got: the entries of the places' folders, through
//! the browse API (ADR-0011, point 2: the core lists, read-only; the UI never opens a folder
//! itself). The places are listed first; their folders, in order (each network share, then
//! the SD card's videos, then each USB drive), are the candidates: the Movies tab shows the
//! first one's entries, the TV tab the second's. A folder tile's Play lists it here too, to
//! play the first video in it, and the folder browser's folders are listed here.
//!
//! A shelf's folder whose listing failed in a way that may pass (a share not mounted yet, its
//! server not reachable yet: the network comes up after Home) is asked again by itself, 2, 4
//! and 8 seconds after each failure, then every 10 seconds while its tab shows; and at once
//! when its tab is moved onto or its bar item's OK is pressed ([`Library::retry_now`]). The
//! tab fills in when an answer comes. Nothing it says names a folder.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use tern_api::Request;
use tern_api::browse::{
    BrowseRequest, Entry, EntryKind, ListError, ListErrorKind, ListId, Listing, Root, RootKind,
};

/// What a tab's shelf holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shelf {
    /// The places or the folder are being listed.
    Looking,
    /// Nothing to show: no folder for this tab, or an empty one.
    Empty,
    /// The folder couldn't be listed.
    Failed(ListErrorKind),
    Ready(Vec<Entry>),
}

/// What a listing was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Purpose {
    Root(usize),
    Shelf(usize),
    /// A folder tile's Play: its first video plays.
    Play {
        title: String,
    },
    /// A folder opened in the browser.
    Browse(PathBuf),
}

/// What a listing changed, for the front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listed {
    Nothing,
    /// The shelves changed: show them again.
    Shelves,
    /// A folder to play from was listed: its first video, if any.
    Play {
        title: String,
        video: Option<Entry>,
    },
    /// A folder opened in the browser was listed (or failed).
    Folder {
        dir: PathBuf,
        listing: Result<Listing, ListError>,
    },
}

/// The shelves: Movies (0) and TV (1).
pub const SHELVES: usize = 2;

/// The waits before asking a failed shelf again, by the failures so far (1, 2, 3); after
/// that [`RETRY_EVERY`], while its tab shows.
pub const BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];
pub const RETRY_EVERY: Duration = Duration::from_secs(10);

/// Whether a listing that failed so may succeed when asked again: the share's mount failed,
/// or its server can't be reached (yet).
pub fn retries(kind: ListErrorKind) -> bool {
    match kind {
        ListErrorKind::NotMounted | ListErrorKind::Unreachable { .. } => true,
        ListErrorKind::NoShares
        | ListErrorKind::NotFound
        | ListErrorKind::Permission { .. }
        | ListErrorKind::NotADirectory
        | ListErrorKind::Other { .. }
        | ListErrorKind::TimedOut { .. }
        | ListErrorKind::StillWaiting
        | ListErrorKind::Busy { .. }
        | ListErrorKind::NoThread { .. }
        | ListErrorKind::Backlog => false,
    }
}

/// A failed shelf's next try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Retry {
    /// Failures in a row so far.
    failures: usize,
    /// When to ask again.
    at: Duration,
}

/// A shelf's name in a line (never its folder's).
fn shelf_word(k: usize) -> &'static str {
    if k == 0 { "Movies" } else { "TV" }
}

pub struct Library {
    next_id: u64,
    roots: Vec<Root>,
    /// Each root's listing once answered (none: failed or timed out).
    root_lists: Vec<Option<Option<Vec<Entry>>>>,
    chosen: bool,
    pub shelves: [Shelf; SHELVES],
    /// Each shelf's folder, when it has one to list.
    dirs: [Option<PathBuf>; SHELVES],
    retry: [Option<Retry>; SHELVES],
    asked: HashMap<ListId, Purpose>,
    requests: Vec<Request>,
    lines: Vec<String>,
}

impl Library {
    /// Lists every place.
    pub fn new(roots: &[Root]) -> Library {
        let mut l = Library {
            next_id: 1,
            roots: roots.to_vec(),
            root_lists: vec![None; roots.len()],
            chosen: false,
            shelves: [Shelf::Looking, Shelf::Looking],
            dirs: [None, None],
            retry: [None, None],
            asked: HashMap::new(),
            requests: Vec::new(),
            lines: Vec::new(),
        };
        for (i, r) in roots.iter().enumerate() {
            l.list(r.path.clone(), Purpose::Root(i));
        }
        if roots.is_empty() {
            l.choose();
        }
        l
    }

    fn list(&mut self, dir: PathBuf, purpose: Purpose) {
        let id = ListId(self.next_id);
        self.next_id += 1;
        self.asked.insert(id, purpose);
        self.requests.push(BrowseRequest::List { id, dir }.into());
    }

    /// The requests to send.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// Lines for the journal (no folder named).
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// Whether shelf `k`'s listing is on its way.
    fn listing(&self, k: usize) -> bool {
        self.asked.values().any(|p| *p == Purpose::Shelf(k))
    }

    /// Shelf `k` asked again now, if its listing failed in a way that may pass and none is
    /// on its way; whether it was.
    pub fn retry_now(&mut self, k: usize, now: Duration) -> bool {
        let failed = matches!(self.shelves.get(k), Some(Shelf::Failed(kind)) if retries(*kind));
        let Some(dir) = self.dirs.get(k).cloned().flatten() else {
            return false;
        };
        if !failed || self.listing(k) {
            return false;
        }
        if let Some(r) = self.retry.get_mut(k).and_then(Option::as_mut) {
            // the next wait counts from this try
            r.at = now + RETRY_EVERY;
        }
        self.list(dir, Purpose::Shelf(k));
        true
    }

    /// The time moved on: each failed shelf whose wait is over asked again (past the first
    /// waits, only the shelf of the tab shown, `visible`); whether any was.
    pub fn tick(&mut self, now: Duration, visible: Option<usize>) -> bool {
        let mut asked = false;
        for k in 0..SHELVES {
            let Some(r) = self.retry[k] else {
                continue;
            };
            let due = now >= r.at && (r.failures <= BACKOFF.len() || visible == Some(k));
            if due && !self.listing(k) {
                asked |= self.retry_now(k, now);
            }
        }
        asked
    }

    /// When a failed shelf is next asked again, for the loop's wait.
    pub fn next_deadline(&self, visible: Option<usize>) -> Option<Duration> {
        (0..SHELVES)
            .filter(|k| !self.listing(*k))
            .filter_map(|k| self.retry[k].map(|r| (k, r)))
            .filter(|(k, r)| r.failures <= BACKOFF.len() || visible == Some(*k))
            .map(|(_, r)| r.at)
            .min()
    }

    /// A shelf's listing answered at `now`: a failure that may pass is asked again later.
    fn shelf_answered(&mut self, k: usize, shelf: &Shelf, now: Duration) {
        match shelf {
            Shelf::Failed(kind) if retries(*kind) => {
                let failures = self.retry[k].map_or(0, |r| r.failures) + 1;
                let wait = BACKOFF.get(failures - 1).copied().unwrap_or(RETRY_EVERY);
                if failures == 1 {
                    self.lines.push(format!(
                        "home-ui: the {} tab's folder couldn't be listed ({kind:?}): asked \
                         again by itself",
                        shelf_word(k)
                    ));
                }
                self.retry[k] = Some(Retry {
                    failures,
                    at: now + wait,
                });
            }
            Shelf::Ready(_) | Shelf::Empty => {
                if let Some(r) = self.retry[k].take() {
                    self.lines.push(format!(
                        "home-ui: the {} tab's folder listed after {} failed tries",
                        shelf_word(k),
                        r.failures
                    ));
                }
            }
            Shelf::Failed(_) | Shelf::Looking => self.retry[k] = None,
        }
    }

    /// A folder tile's Play: list it to play its first video.
    pub fn play_folder(&mut self, dir: PathBuf, title: String) {
        self.list(dir, Purpose::Play { title });
    }

    /// A folder opened in the browser: list it.
    pub fn browse(&mut self, dir: PathBuf) {
        self.list(dir.clone(), Purpose::Browse(dir));
    }

    /// An answer of the core's, at `now`.
    pub fn on_listed(
        &mut self,
        id: ListId,
        listing: Result<Listing, ListError>,
        now: Duration,
    ) -> Listed {
        let Some(purpose) = self.asked.get(&id).cloned() else {
            return Listed::Nothing;
        };
        // a time-out may be followed by the late result: keep the id for it
        let timed_out = matches!(
            &listing,
            Err(ListError {
                kind: ListErrorKind::TimedOut { .. },
                ..
            })
        );
        if !timed_out {
            self.asked.remove(&id);
        }
        match purpose {
            Purpose::Root(i) => {
                if self.chosen {
                    return Listed::Nothing;
                }
                if let Some(slot) = self.root_lists.get_mut(i) {
                    *slot = Some(listing.ok().map(|l| l.into_parts().0));
                }
                if self.root_lists.iter().all(Option::is_some) {
                    self.choose();
                    return Listed::Shelves;
                }
                Listed::Nothing
            }
            Purpose::Shelf(k) => {
                let shelf = match listing {
                    Ok(l) if l.is_empty() => Shelf::Empty,
                    Ok(l) => Shelf::Ready(l.into_parts().0),
                    Err(e) => Shelf::Failed(e.kind),
                };
                if k < SHELVES {
                    self.shelf_answered(k, &shelf, now);
                }
                match self.shelves.get_mut(k) {
                    Some(s) => *s = shelf,
                    None => return Listed::Nothing,
                }
                Listed::Shelves
            }
            Purpose::Play { title } => {
                if timed_out {
                    // the late result plays nothing: the user has moved on
                    self.asked.remove(&id);
                }
                let video = listing.ok().and_then(|l| {
                    l.into_parts()
                        .0
                        .into_iter()
                        .find(|e| e.kind == EntryKind::Video)
                });
                Listed::Play { title, video }
            }
            Purpose::Browse(dir) => {
                // a late result after a time-out is dropped: the folder shows the time-out
                self.asked.remove(&id);
                Listed::Folder { dir, listing }
            }
        }
    }

    /// The places answered: the candidates in order, the first two shelves filled from them.
    fn choose(&mut self) {
        self.chosen = true;
        enum Candidate {
            Folder(PathBuf),
            Listed(Vec<Entry>),
        }
        let mut candidates = Vec::new();
        for kind in [RootKind::Shares, RootKind::Videos, RootKind::Usb] {
            for (root, listed) in self.roots.iter().zip(&self.root_lists) {
                if root.kind != kind {
                    continue;
                }
                let Some(Some(entries)) = listed else {
                    continue;
                };
                match kind {
                    // each share, each drive: a folder of its own
                    RootKind::Shares | RootKind::Usb => candidates.extend(
                        entries
                            .iter()
                            .filter(|e| e.kind == EntryKind::Folder)
                            .map(|e| Candidate::Folder(e.path.clone())),
                    ),
                    RootKind::Videos if !entries.is_empty() => {
                        candidates.push(Candidate::Listed(entries.clone()))
                    }
                    RootKind::Videos => {}
                }
            }
        }
        let mut candidates = candidates.into_iter();
        for k in 0..SHELVES {
            let shelf = match candidates.next() {
                Some(Candidate::Folder(dir)) => {
                    self.dirs[k] = Some(dir.clone());
                    self.list(dir, Purpose::Shelf(k));
                    Shelf::Looking
                }
                Some(Candidate::Listed(entries)) => Shelf::Ready(entries),
                None => Shelf::Empty,
            };
            self.shelves[k] = shelf;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;
    use std::time::Duration;

    use tern_api::CoreEvent;
    use tern_api::browse::{BrowseEvent, Place};
    use tern_api::fake::FakeCore;

    /// Carries the library's requests to the fake core.
    fn send(l: &mut Library, fake: &mut FakeCore) {
        for r in l.take_requests() {
            fake.send(r);
        }
    }

    fn feed(l: &mut Library, events: Vec<CoreEvent>) -> Vec<Listed> {
        events
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                    Some(l.on_listed(id, listing, Duration::ZERO))
                }
                CoreEvent::Input(_)
                | CoreEvent::Tv(_)
                | CoreEvent::Settings(_)
                | CoreEvent::Power(_)
                | CoreEvent::Playback(_)
                | CoreEvent::Library(_) => None,
            })
            .collect()
    }

    fn names(s: &Shelf) -> Vec<String> {
        match s {
            Shelf::Ready(e) => e.iter().map(|e| e.name.clone()).collect(),
            Shelf::Looking | Shelf::Empty | Shelf::Failed(_) => Vec::new(),
        }
    }

    #[test]
    fn movies_come_from_the_first_share_and_tv_from_the_second() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&FakeCore::roots());
        send(&mut l, &mut fake);
        assert_eq!(fake.waiting().len(), 3, "every place listed");
        // the fake answers the folder asked for last first: the drives, the SD card, shares
        let ev = fake.answer::<&str>(&[]);
        assert_eq!(feed(&mut l, ev), vec![Listed::Nothing]);
        let ev = fake.answer(&[("clip.mkv", EntryKind::Video)]);
        feed(&mut l, ev);
        assert_eq!(l.shelves[0], Shelf::Looking);
        let ev = fake.answer(&[("films", EntryKind::Folder), ("series", EntryKind::Folder)]);
        assert_eq!(feed(&mut l, ev), vec![Listed::Shelves]);
        send(&mut l, &mut fake);
        assert_eq!(
            fake.waiting(),
            vec![
                Path::new("/storage/network/films").to_path_buf(),
                Path::new("/storage/network/series").to_path_buf()
            ]
        );
        let ev = fake.fail(ListError {
            place: Place::Share,
            kind: ListErrorKind::NotMounted,
        });
        feed(&mut l, ev);
        assert_eq!(l.shelves[1], Shelf::Failed(ListErrorKind::NotMounted));
        let ev = fake.answer(&[("A.mkv", EntryKind::Video), ("B", EntryKind::Folder)]);
        assert_eq!(feed(&mut l, ev), vec![Listed::Shelves]);
        assert_eq!(names(&l.shelves[0]), vec!["A.mkv", "B"]);
    }

    #[test]
    fn with_no_share_the_sd_card_s_videos_fill_movies_and_tv_is_empty() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&FakeCore::roots());
        send(&mut l, &mut fake);
        let ev = fake.answer::<&str>(&[]);
        feed(&mut l, ev);
        let ev = fake.answer(&[("home.mp4", EntryKind::Video)]);
        feed(&mut l, ev);
        // the shares' folder doesn't answer in time: it counts as holding nothing
        let ev = fake.time_out(Duration::from_secs(10));
        assert_eq!(feed(&mut l, ev), vec![Listed::Shelves], "a time-out counts");
        assert_eq!(names(&l.shelves[0]), vec!["home.mp4"]);
        assert_eq!(l.shelves[1], Shelf::Empty);
        send(&mut l, &mut fake);
        // its late answer changes nothing now
        let ev = fake.fail(ListError {
            place: Place::Shares,
            kind: ListErrorKind::NoShares,
        });
        assert_eq!(feed(&mut l, ev), vec![Listed::Nothing]);
        assert!(Library::new(&[]).shelves.iter().all(|s| *s == Shelf::Empty));
    }

    #[test]
    fn a_folder_tile_plays_its_first_video() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&[]);
        l.play_folder(PathBuf::from("/var/media/drive/Film"), "Film".into());
        send(&mut l, &mut fake);
        let ev = fake.answer(&[
            ("extras", EntryKind::Folder),
            ("film.mkv", EntryKind::Video),
            ("other.mkv", EntryKind::Video),
        ]);
        let got = feed(&mut l, ev);
        let [Listed::Play { title, video }] = &got[..] else {
            panic!("{got:?}");
        };
        assert_eq!(title, "Film");
        assert_eq!(video.as_ref().map(|v| v.name.as_str()), Some("film.mkv"));
        l.play_folder(PathBuf::from("/x"), "X".into());
        send(&mut l, &mut fake);
        let ev = fake.answer(&[("only", EntryKind::Folder)]);
        assert_eq!(
            feed(&mut l, ev),
            vec![Listed::Play {
                title: "X".into(),
                video: None
            }]
        );
        // an answer to nothing asked is ignored
        assert_eq!(
            l.on_listed(ListId(999), Ok(Listing::default()), Duration::ZERO),
            Listed::Nothing
        );
    }

    /// The places answered with two shares; both shelves' folders asked.
    fn shares(l: &mut Library, fake: &mut FakeCore) {
        send(l, fake);
        let ev = fake.answer::<&str>(&[]);
        feed(l, ev);
        let ev = fake.answer::<&str>(&[]);
        feed(l, ev);
        let ev = fake.answer(&[("films", EntryKind::Folder), ("series", EntryKind::Folder)]);
        feed(l, ev);
        send(l, fake);
    }

    fn not_mounted() -> ListError {
        ListError {
            place: Place::Share,
            kind: ListErrorKind::NotMounted,
        }
    }

    fn at(l: &mut Library, id_events: Vec<CoreEvent>, now: Duration) -> Vec<Listed> {
        id_events
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                    Some(l.on_listed(id, listing, now))
                }
                CoreEvent::Input(_)
                | CoreEvent::Tv(_)
                | CoreEvent::Settings(_)
                | CoreEvent::Power(_)
                | CoreEvent::Playback(_)
                | CoreEvent::Library(_) => None,
            })
            .collect()
    }

    #[test]
    fn a_share_not_mounted_yet_is_asked_again_with_a_backoff_and_fills_in() {
        let s = Duration::from_secs;
        let mut fake = FakeCore::new();
        let mut l = Library::new(&FakeCore::roots());
        shares(&mut l, &mut fake);
        // the TV shelf's share answers; the Movies one's mount fails at boot
        let ev = fake.answer(&[("Show", EntryKind::Folder)]);
        at(&mut l, ev, s(4));
        let ev = fake.fail(not_mounted());
        assert_eq!(at(&mut l, ev, s(4)), vec![Listed::Shelves]);
        assert_eq!(l.shelves[0], Shelf::Failed(ListErrorKind::NotMounted));
        assert_eq!(l.next_deadline(None), Some(s(6)));
        // 2, 4 and 8 seconds after each failure, whatever tab shows
        let mut now = s(4);
        for wait in [2, 4, 8] {
            assert!(!l.tick(now + s(wait) - Duration::from_millis(1), None));
            now += s(wait);
            assert!(l.tick(now, None), "asked again {wait} s after");
            send(&mut l, &mut fake);
            assert_eq!(
                fake.waiting(),
                vec![PathBuf::from("/storage/network/films")]
            );
            assert!(!l.tick(now, None), "once while it is on its way");
            assert_eq!(l.next_deadline(Some(0)), None);
            let ev = fake.fail(not_mounted());
            at(&mut l, ev, now);
        }
        // then every 10 seconds, only while its tab shows
        assert_eq!(l.next_deadline(None), None);
        assert_eq!(l.next_deadline(Some(1)), None);
        assert_eq!(l.next_deadline(Some(0)), Some(now + RETRY_EVERY));
        assert!(!l.tick(now + s(30), Some(1)));
        assert!(l.tick(now + s(30), Some(0)));
        send(&mut l, &mut fake);
        let ev = fake.answer(&[("A.mkv", EntryKind::Video)]);
        assert_eq!(at(&mut l, ev, now + s(31)), vec![Listed::Shelves]);
        assert_eq!(names(&l.shelves[0]), vec!["A.mkv"]);
        assert_eq!(l.next_deadline(Some(0)), None);
        assert!(!l.tick(now + s(100), Some(0)));
        // what it said names no folder
        let lines = l.take_lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|x| !x.contains('/') && !x.contains("films"))
        );
    }

    #[test]
    fn asked_at_once_on_demand_and_never_for_a_failure_that_stays() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&FakeCore::roots());
        shares(&mut l, &mut fake);
        let ev = fake.fail(ListError {
            place: Place::Share,
            kind: ListErrorKind::Unreachable { errno: 113 },
        });
        at(&mut l, ev, Duration::ZERO);
        assert_eq!(
            l.shelves[1],
            Shelf::Failed(ListErrorKind::Unreachable { errno: 113 })
        );
        // the tab moved onto, or its OK: asked now; again while on its way: not twice
        assert!(l.retry_now(1, Duration::from_millis(500)));
        assert!(!l.retry_now(1, Duration::from_millis(600)));
        assert!(
            !l.retry_now(0, Duration::ZERO),
            "the other shelf is listing"
        );
        send(&mut l, &mut fake);
        // not allowed to read it: that stays, so nothing is asked again
        let ev = fake.fail(ListError {
            place: Place::Share,
            kind: ListErrorKind::Permission { errno: 13 },
        });
        at(&mut l, ev, Duration::from_secs(1));
        assert_eq!(l.next_deadline(Some(1)), None);
        assert!(!l.retry_now(1, Duration::from_secs(2)));
        assert!(!l.tick(Duration::from_secs(60), Some(1)));
        assert!(retries(ListErrorKind::NotMounted));
        assert!(!retries(ListErrorKind::NoShares));
    }
}
