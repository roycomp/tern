// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Listing folders without stalling the main loop: each listing (`tern_core::browse`) on a
//! thread of its own, `lister`, with a deadline. A network share that stops answering must
//! not stall the loop, which also answers the TV over CEC, nor the listings of other places.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use tern_api::browse::ListId;
use tern_core::browse::{self, ListError, ListErrorKind, Listing, Place};

/// How long a listing may take before its folder shows as not available.
pub(crate) const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// Listings running at once. Each has a thread of its own, so one stuck on a share that
/// stopped answering holds only its own; past this many, folders show as not available.
pub(crate) const MAX_LISTINGS: usize = 4;

/// What lists a folder (`browse::list_dir`, or a stand-in in tests).
pub(crate) type ListFn = Arc<dyn Fn(&Path) -> Listing + Send + Sync>;
/// Called on a lister's thread when a listing is ready: it wakes the main loop.
pub(crate) type Notify = Arc<dyn Fn() + Send + Sync>;
/// An answer: the requests' ids it answers, the folder, the listing or why there is none.
pub(crate) type Answer = (Vec<ListId>, PathBuf, Listing);

struct Waiting {
    dir: PathBuf,
    since: Duration,
    /// Already answered "not available" (its deadline passed); the thread still runs.
    timed_out: bool,
    /// The requests it answers: the first, and those that asked again before its deadline.
    ids: Vec<ListId>,
}

/// Lists folders on threads of their own, with a deadline, and answers each request's id by
/// the API's contract (`tern_api::browse`): a folder asked again while it is being listed
/// adds its id to that listing's; a listing past its deadline is answered
/// [`ListErrorKind::TimedOut`], and its late result, if it ever comes, goes to the same ids;
/// asked again meanwhile, [`ListErrorKind::StillWaiting`] at once. Results come back through
/// a bounded channel and `notify` wakes the loop to [`Lister::poll`] them. Threads are joined
/// once done; on drop, one still stuck in the kernel on a dead share is left to end with the
/// process rather than hang it.
pub(crate) struct Lister {
    list: ListFn,
    /// The shares' folder, for the place of the lister's own failures ([`Place::of`]).
    shares: PathBuf,
    notify: Notify,
    timeout: Duration,
    tx: SyncSender<(PathBuf, Listing)>,
    rx: Receiver<(PathBuf, Listing)>,
    threads: Vec<JoinHandle<()>>,
    waiting: Vec<Waiting>,
    /// Answers given without a thread, out at the next poll.
    ready: Vec<Answer>,
}

impl Lister {
    /// Lists the file system with `browse::list_dir` (the shares in
    /// [`browse::NETWORK_SHARE`]) and [`LIST_TIMEOUT`].
    pub(crate) fn new(notify: Notify) -> Lister {
        Lister::with(
            Arc::new(browse::list_dir),
            Path::new(browse::NETWORK_SHARE),
            LIST_TIMEOUT,
            notify,
        )
    }

    /// Lists with `list`, `shares` being the shares' folder it lists by.
    pub(crate) fn with(list: ListFn, shares: &Path, timeout: Duration, notify: Notify) -> Lister {
        // a result is sent only by a thread still in `waiting`, and there are at most
        // MAX_LISTINGS of those, so a send never waits
        let (tx, rx) = mpsc::sync_channel(MAX_LISTINGS);
        Lister {
            list,
            shares: shares.to_path_buf(),
            notify,
            timeout,
            tx,
            rx,
            threads: Vec::new(),
            waiting: Vec::new(),
            ready: Vec::new(),
        }
    }

    fn failed(&self, ids: Vec<ListId>, dir: &Path, kind: ListErrorKind) -> Answer {
        let place = Place::of(dir, &self.shares);
        (ids, dir.to_path_buf(), Err(ListError { place, kind }))
    }

    /// Starts listing `dir` for the request `id` (`now` on the caller's clock, for the
    /// deadline). Never blocks; when it can't start one, the answer (not available, and why)
    /// is ready at the next poll.
    pub(crate) fn request(&mut self, id: ListId, dir: &Path, now: Duration) {
        if self.waiting.iter().any(|w| w.dir == dir && w.timed_out) {
            let answer = self.failed(vec![id], dir, ListErrorKind::StillWaiting);
            self.ready.push(answer);
            return;
        }
        if let Some(w) = self.waiting.iter_mut().find(|w| w.dir == dir) {
            // already on its way: its answer goes to this request too
            w.ids.push(id);
            return;
        }
        if self.waiting.len() >= MAX_LISTINGS {
            let waiting = self.waiting.len();
            let answer = self.failed(vec![id], dir, ListErrorKind::Busy { waiting });
            self.ready.push(answer);
            return;
        }
        let (list, notify, tx) = (self.list.clone(), self.notify.clone(), self.tx.clone());
        let path = dir.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("lister".into())
            .spawn(move || {
                let listing = list(&path);
                if tx.send((path, listing)).is_ok() {
                    notify();
                }
            });
        match spawned {
            Ok(thread) => {
                self.threads.push(thread);
                self.waiting.push(Waiting {
                    dir: dir.to_path_buf(),
                    since: now,
                    timed_out: false,
                    ids: vec![id],
                });
            }
            Err(e) => {
                let errno = browse::errno_of(&e);
                let answer = self.failed(vec![id], dir, ListErrorKind::NoThread { errno });
                self.ready.push(answer);
            }
        }
    }

    /// The listings finished by `now`, and "timed out" for those past their deadline.
    pub(crate) fn poll(&mut self, now: Duration) -> Vec<Answer> {
        let mut out = std::mem::take(&mut self.ready);
        while let Ok((dir, listing)) = self.rx.try_recv() {
            // every thread is waited for until its result, so its ids are there
            let ids = match self.waiting.iter().position(|w| w.dir == dir) {
                Some(i) => self.waiting.remove(i).ids,
                None => Vec::new(),
            };
            out.push((ids, dir, listing));
        }
        let after = self.timeout;
        let mut late = Vec::new();
        for w in self.waiting.iter_mut() {
            if !w.timed_out && now >= w.since + after {
                w.timed_out = true;
                late.push((w.ids.clone(), w.dir.clone()));
            }
        }
        for (ids, dir) in late {
            out.push(self.failed(ids, &dir, ListErrorKind::TimedOut { after }));
        }
        self.join_finished();
        out
    }

    /// When the next listing times out, if one is waiting.
    pub(crate) fn next_deadline(&self) -> Option<Duration> {
        self.waiting
            .iter()
            .filter(|w| !w.timed_out)
            .map(|w| w.since + self.timeout)
            .min()
    }

    /// Listings started and not finished (those timed out included).
    #[cfg(test)]
    pub(crate) fn in_progress(&self) -> usize {
        self.waiting.len()
    }

    fn join_finished(&mut self) {
        let mut i = 0;
        while i < self.threads.len() {
            if self.threads[i].is_finished() {
                let _ = self.threads.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
    }
}

impl Drop for Lister {
    fn drop(&mut self) {
        self.join_finished();
        if !self.threads.is_empty() {
            // blocked in the kernel on a share that doesn't answer: joining could hang the
            // exit for minutes; the process ending takes them with it
            eprintln!(
                "tern-shell: {} listing(s) still waiting for a share; not waiting for them",
                self.threads.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::browse::Entry;

    fn e(name: &str, is_dir: bool) -> Entry {
        Entry::new(name, is_dir)
    }

    fn wait_for(lister: &mut Lister, now: Duration) -> Vec<Answer> {
        for _ in 0..400 {
            let got = lister.poll(now);
            if !got.is_empty() {
                return got;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Vec::new()
    }

    fn kind_of(listing: &Listing) -> Option<ListErrorKind> {
        listing.as_ref().err().map(|e| e.kind)
    }

    fn ids(ids: &[u64]) -> Vec<ListId> {
        ids.iter().map(|&i| ListId(i)).collect()
    }

    #[test]
    fn listing_a_real_directory_on_a_thread() {
        let dir = std::env::temp_dir().join(format!("tern-host-lister-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Season 1")).expect("scratch");
        std::fs::write(dir.join("b.mkv"), b"").expect("scratch");
        std::fs::write(dir.join("a.txt"), b"").expect("scratch");
        std::os::unix::fs::symlink(dir.join("Season 1"), dir.join("Linked")).expect("scratch");
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let w = woken.clone();
        let mut lister = Lister::new(Arc::new(move || {
            w.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        let now = Duration::from_secs(5);
        lister.request(ListId(1), &dir, now);
        assert_eq!(lister.next_deadline(), Some(now + LIST_TIMEOUT));
        let result = wait_for(&mut lister, now);
        drop(lister);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            woken.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "woken once"
        );
        let (answered, listed_dir, listing) = result.into_iter().next().expect("a result");
        assert_eq!(answered, ids(&[1]));
        assert_eq!(listed_dir, dir);
        assert_eq!(
            listing,
            Ok(vec![e("Linked", true), e("Season 1", true), e("b.mkv", false)].into())
        );
        assert_eq!(
            browse::list_dir(Path::new("/nonexistent/tern")),
            Err(ListError {
                place: Place::Local,
                kind: ListErrorKind::NotFound
            })
        );
    }

    #[test]
    fn a_share_that_fails_is_not_available_and_is_tried_again_on_the_next_entry() {
        // the shares' folder as the core lists it, a share with a film, one with nothing to
        // play, a local place (tern_core::browse's tests list the real file system)
        let shares = PathBuf::from("/storage/network");
        let (films, shows) = (shares.join("films"), shares.join("shows"));
        // the first mount of "films" fails, the next works; "shows" never answers
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let (a, top) = (attempts.clone(), shares.clone());
        let list: ListFn = Arc::new(move |dir: &Path| {
            if dir == top {
                return Ok(vec![e("films", true), e("shows", true)].into());
            }
            if dir == top.join("films") {
                if a.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    let failed = std::io::Error::from_raw_os_error(libc::ENODEV);
                    return Err(browse::listing_error(&failed, Place::Share));
                }
                return Ok(vec![e("Film (2020).mkv", false)].into());
            }
            if dir == top.join("shows") {
                let _ = release_rx
                    .lock()
                    .map(|rx| rx.recv_timeout(Duration::from_secs(20)));
                return Ok(vec![].into());
            }
            Ok(vec![e("Films", true), e("clip.mkv", false)].into())
        });
        let timeout = Duration::from_secs(10);
        let mut lister = Lister::with(list, &shares, timeout, Arc::new(|| {}));
        let t0 = Duration::from_secs(50);
        lister.request(ListId(1), &shares, t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(
                ids(&[1]),
                shares.clone(),
                Ok(vec![e("films", true), e("shows", true)].into())
            )]
        );
        // shows hangs; films fails, then works when entered again
        lister.request(ListId(2), &shows, t0);
        lister.request(ListId(3), &films, t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(
                ids(&[3]),
                films.clone(),
                Err(ListError {
                    place: Place::Share,
                    kind: ListErrorKind::NotMounted
                })
            )]
        );
        lister.request(ListId(4), &films, t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(
                ids(&[4]),
                films.clone(),
                Ok(vec![e("Film (2020).mkv", false)].into())
            )]
        );
        // the local places list meanwhile
        lister.request(ListId(5), Path::new("/storage/videos"), t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(got.len(), 1);
        assert!(got[0].2.is_ok(), "{got:?}");
        // shows: not available at its deadline, a share's folder; the shares' folder still
        // lists
        let got = lister.poll(t0 + timeout);
        assert_eq!(
            got,
            vec![(
                ids(&[2]),
                shows.clone(),
                Err(ListError {
                    place: Place::Share,
                    kind: ListErrorKind::TimedOut { after: timeout }
                })
            )]
        );
        lister.request(ListId(6), &shares, t0 + timeout);
        assert!(wait_for(&mut lister, t0 + timeout)[0].2.is_ok());
        // it answers at last (the stuck listing and the next one): entered again, it lists
        let _ = release_tx.send(());
        let _ = release_tx.send(());
        for _ in 0..400 {
            lister.poll(t0 + timeout);
            if lister.in_progress() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        lister.request(ListId(7), &shows, t0 + timeout);
        let got = wait_for(&mut lister, t0 + timeout);
        assert_eq!(got, vec![(ids(&[7]), shows.clone(), Ok(vec![].into()))]);
    }

    #[test]
    fn a_share_that_does_not_answer_is_not_available_and_holds_nothing_else() {
        // "/dead" blocks until the test lets it go, as a share that stopped answering
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let list: ListFn = Arc::new(move |dir: &Path| {
            if dir.starts_with("/dead") {
                let _ = release_rx
                    .lock()
                    .map(|rx| rx.recv_timeout(Duration::from_secs(20)));
                Ok(vec![e("late.mkv", false)].into())
            } else {
                Ok(vec![e("x.mkv", false)].into())
            }
        });
        let timeout = Duration::from_secs(10);
        // the shares' folder is "/": "/dead" is a share, "/dead/0" a folder in it
        let mut lister = Lister::with(list, Path::new("/"), timeout, Arc::new(|| {}));
        let t0 = Duration::from_secs(100);
        lister.request(ListId(1), Path::new("/dead"), t0);
        assert!(lister.poll(t0).is_empty(), "nothing yet, and no wait");
        // asked again while on its way: no second listing, its answers go to both
        lister.request(ListId(2), Path::new("/dead"), t0);
        assert_eq!(lister.in_progress(), 1);
        // another place lists meanwhile
        lister.request(ListId(3), Path::new("/videos"), t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(
                ids(&[3]),
                PathBuf::from("/videos"),
                Ok(vec![e("x.mkv", false)].into())
            )]
        );
        // the deadline passes: not available, with the place it is
        assert_eq!(lister.next_deadline(), Some(t0 + timeout));
        let got = lister.poll(t0 + timeout);
        assert_eq!(
            got,
            vec![(
                ids(&[1, 2]),
                PathBuf::from("/dead"),
                Err(ListError {
                    place: Place::Share,
                    kind: ListErrorKind::TimedOut { after: timeout }
                })
            )]
        );
        assert_eq!(lister.next_deadline(), None, "answered");
        // asked again while still stuck: answered at once, no second thread
        lister.request(ListId(4), Path::new("/dead"), t0 + timeout);
        let again = lister.poll(t0 + timeout);
        assert!(
            matches!(&again[..], [(i, _, l)]
                if *i == ids(&[4]) && kind_of(l) == Some(ListErrorKind::StillWaiting)),
            "{again:?}"
        );
        assert_eq!(lister.in_progress(), 1);
        // more stuck shares than threads: the rest are not available at once
        for i in 0..MAX_LISTINGS {
            let id = ListId(10 + i as u64);
            lister.request(id, &PathBuf::from(format!("/dead/{i}")), t0);
        }
        let full = lister.poll(t0);
        assert_eq!(
            full,
            vec![(
                ids(&[10 + MAX_LISTINGS as u64 - 1]),
                PathBuf::from(format!("/dead/{}", MAX_LISTINGS - 1)),
                Err(ListError {
                    place: Place::InShare,
                    kind: ListErrorKind::Busy {
                        waiting: MAX_LISTINGS
                    }
                })
            )]
        );
        // the share answers after all: the late listings come out
        for _ in 0..MAX_LISTINGS {
            let _ = release_tx.send(());
        }
        let mut late = Vec::new();
        for _ in 0..400 {
            late.extend(lister.poll(t0 + timeout));
            if lister.in_progress() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(lister.in_progress(), 0, "every thread done");
        // "/dead"'s late result: to the ids that asked before its deadline, not the one
        // answered StillWaiting
        let dead: Vec<&Answer> = late
            .iter()
            .filter(|(_, d, _)| d == Path::new("/dead"))
            .collect();
        assert!(
            matches!(&dead[..], [(i, _, Ok(_))] if *i == ids(&[1, 2])),
            "{dead:?}"
        );
    }
}
