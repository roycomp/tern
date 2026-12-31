// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's own pictures read ahead into memory (`library-warm`): once the store is
//! open, the files the picture cache keeps of the titles there and the collections shown are
//! read through once, into a buffer thrown away, so that they are in the kernel's page cache
//! when a UI asks for them (`library-pictures` then waits on no card: one that stalls for
//! seconds would hold every poster up). Posters first, then backdrops, logos, and the rest.
//! The program keeps nothing; the kernel takes the memory back when it wants it.
//!
//! - **Bounded:** at most a quarter of the memory available when a pass begins
//!   (`MemAvailable`) and [`MOST`]; what doesn't fit is left out.
//! - **It steps back** while a file plays, and between two reads while a UI waits for a
//!   picture; at the lowest priority (`crate::nice`), one read of [`BUFFER`] at a time.
//! - **Again after each file played:** a long film's stream may have pushed them out. What is
//!   still there costs no read of the card. A file that stops for less than the settling time
//!   ([`SETTLE`]) starts no pass; one that starts during a pass ends it (done again after).
//!
//! A line in the journal for each pass: counts, size, time, never a name.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_library::pictures::Cache;
use tern_library::store::meta::Which;

use super::Shared;

/// The most read ahead in a pass, however much memory is free.
pub(super) const MOST: u64 = 512 << 20;
/// Of the memory available, a pass takes at most one part in this many.
const SHARE: u64 = 4;
/// Read at once, and thrown away.
const BUFFER: usize = 128 << 10;
/// How long nothing has played before a pass: the UI has the screen back, and asks for its
/// own first.
pub(crate) const SETTLE: Duration = Duration::from_secs(5);
/// How often a pass looks again whether a UI still waits for a picture.
const YIELD: Duration = Duration::from_millis(20);
/// How long the program's end waits for it; in a read the card holds up, it is left.
const PATIENCE: Duration = Duration::from_millis(250);

/// The memory available, in bytes; none when it can't be told.
pub(crate) type Available = Arc<dyn Fn() -> Option<u64> + Send + Sync>;

/// The kernel's `MemAvailable`.
pub(crate) fn available() -> Option<u64> {
    in_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn in_meminfo(text: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kib.checked_mul(1024)
}

/// What a pass may read, of `available` bytes.
fn bound(available: u64) -> u64 {
    (available / SHARE).min(MOST)
}

/// What a pass read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Pass {
    pub(super) posters: u32,
    pub(super) backdrops: u32,
    pub(super) logos: u32,
    pub(super) others: u32,
    pub(super) bytes: u64,
    /// Gone from the cache, or unreadable.
    pub(super) unread: u32,
    /// Left out: past the bound.
    pub(super) left: u32,
    pub(super) took: Duration,
}

impl Pass {
    fn count(&mut self, which: Which) -> &mut u32 {
        match which {
            Which::Poster => &mut self.posters,
            Which::Backdrop => &mut self.backdrops,
            Which::Logo => &mut self.logos,
            Which::Other => &mut self.others,
        }
    }

    fn line(&self) -> String {
        let mut line = format!(
            "library: pictures read ahead into memory: {} posters, {} backdrops, {} logos, {} \
             others, {} MB in {:.1} s",
            self.posters,
            self.backdrops,
            self.logos,
            self.others,
            self.bytes >> 20,
            self.took.as_secs_f64()
        );
        if self.left > 0 {
            line.push_str(&format!("; {} left out for the memory free", self.left));
        }
        if self.unread > 0 {
            line.push_str(&format!("; {} couldn't be read", self.unread));
        }
        line
    }
}

/// Tells a pass done: the journal's line (a test's own).
pub(super) type Said = Box<dyn Fn(&Pass) + Send>;

/// The journal's line of a pass; none of one with nothing to read.
pub(super) fn journal() -> Said {
    Box::new(|p| {
        if *p
            != (Pass {
                took: p.took,
                ..Pass::default()
            })
        {
            log!("{}", p.line());
        }
    })
}

pub(super) struct WarmThread {
    pub(super) path: PathBuf,
    pub(super) cache: Cache,
    pub(super) shared: Arc<Shared>,
    /// The pictures a UI waits for.
    pub(super) waiting: Arc<AtomicUsize>,
    pub(super) available: Available,
    pub(super) settle: Duration,
    pub(super) said: Said,
}

impl WarmThread {
    pub(super) fn run(self, ready: Receiver<bool>) {
        if !ready.recv().unwrap_or(false) {
            return;
        }
        // the first at once
        let mut settle = Duration::ZERO;
        while self.quiet(settle) {
            settle = self.settle;
            let Some(pass) = self.pass() else {
                continue;
            };
            (self.said)(&pass);
            if !self.until_playing() {
                return;
            }
        }
    }

    /// Waits until no file has played for `settle`; false: the end.
    fn quiet(&self, settle: Duration) -> bool {
        let mut since = None::<Instant>;
        let mut w = self.shared.lock();
        loop {
            if w.stop {
                return false;
            }
            let left = if w.playing {
                since = None;
                None
            } else {
                let since = *since.get_or_insert_with(Instant::now);
                Some(settle.saturating_sub(since.elapsed()))
            };
            w = match left {
                Some(Duration::ZERO) => return true,
                Some(left) => self
                    .shared
                    .changed
                    .wait_timeout(w, left)
                    .map(|(g, _)| g)
                    .unwrap_or_else(|p| p.into_inner().0),
                None => self
                    .shared
                    .changed
                    .wait(w)
                    .unwrap_or_else(|p| p.into_inner()),
            };
        }
    }

    /// Waits until a file plays; false: the end.
    fn until_playing(&self) -> bool {
        let mut w = self.shared.lock();
        while !w.stop && !w.playing {
            w = self
                .shared
                .changed
                .wait(w)
                .unwrap_or_else(|p| p.into_inner());
        }
        !w.stop
    }

    /// Whether the pass goes on: not at the end, nor while a file plays; waits while a UI
    /// waits for a picture.
    fn goes_on(&self) -> bool {
        let mut w = self.shared.lock();
        loop {
            if w.stop || w.playing {
                return false;
            }
            if self.waiting.load(Ordering::Relaxed) == 0 {
                return true;
            }
            w = self
                .shared
                .changed
                .wait_timeout(w, YIELD)
                .map(|(g, _)| g)
                .unwrap_or_else(|p| p.into_inner().0);
        }
    }

    /// The pictures read through once; none when it was cut short.
    fn pass(&self) -> Option<Pass> {
        let began = Instant::now();
        let mut pass = Pass::default();
        let Some(available) = (self.available)() else {
            log!("library: pictures not read ahead: the memory free can't be told");
            return Some(pass);
        };
        let kept = super::open(&self.path)
            .and_then(|mut lib| {
                lib.own_pictures_kept()
                    .inspect_err(|e| log!("library: pictures not read ahead: {e}"))
                    .ok()
            })
            .unwrap_or_default();
        let mut room = bound(available);
        let mut buf = vec![0; BUFFER];
        for p in kept {
            if !self.goes_on() {
                return None;
            }
            if p.bytes > room {
                pass.left += 1;
                continue;
            }
            match self
                .cache
                .read_through(&p.file, &mut buf, &mut || self.goes_on())
            {
                Ok(Some(read)) => {
                    *pass.count(p.which) += 1;
                    pass.bytes += read;
                    room = room.saturating_sub(read);
                }
                Ok(None) => return None,
                Err(_) => pass.unread += 1,
            }
        }
        pass.took = began.elapsed();
        Some(pass)
    }
}

/// Joins the thread if it ends soon; else leaves it to end with the process (it only reads).
pub(super) fn leave(t: JoinHandle<()>) {
    let end = Instant::now() + PATIENCE;
    while !t.is_finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    if t.is_finished() && t.join().is_err() {
        log!("library: the pictures' read ahead panicked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::tests::{Scratch, no_sqlite};
    use std::path::Path;
    use std::sync::mpsc;
    use tern_library::pictures::file_name;
    use tern_library::store::Library;
    use tern_library::store::meta::{Need, PictureRef, TitleRecord};

    const NOW: i64 = 1_900_000_000;
    /// Each picture's size: more than one read's.
    const SIZE: usize = BUFFER + 1000;

    /// A library of two films, each with its three pictures in the cache.
    fn library(scratch: &Scratch) -> (PathBuf, Cache) {
        let path = scratch.db();
        let mut lib = super::super::open(&path).expect("the store");
        let fs = crate::library::tests::Fs::with(&[
            ("/media/videos/Low Tide (2020).mkv", 5),
            ("/media/videos/Quiet Meadow (2004).mkv", 5),
        ]);
        let cancel = Never;
        tern_library::scan::scan(
            &mut lib,
            &mut fs.clone(),
            Path::new("/media/videos"),
            NOW,
            &cancel,
        )
        .expect("scanned");
        // where the program's own is: a real path, as the cache's writer asks for one
        let real = std::fs::canonicalize(path.parent().expect("its folder")).expect("there");
        let cache = Cache::new(real.join("pictures"));
        for task in lib.groups_to_match(NOW, "en", 10).expect("tasks") {
            assert_eq!(task.need, Need::Match);
            let n = task.id.0;
            let pic = |what: &str, size| {
                Some(PictureRef {
                    path: format!("/{what}{n}.jpg"),
                    size,
                })
            };
            let record = TitleRecord {
                tmdb: 500 + n,
                title: task.name.clone(),
                poster: pic("p", "w342"),
                backdrop: pic("b", "w1920"),
                logo: pic("l", "w500"),
                ..TitleRecord::default()
            };
            let title = lib.put_title(task.kind, &record, "en", NOW).expect("title");
            lib.set_matched(task.id, title, NOW).expect("matched");
        }
        for p in lib.pictures_to_fetch(NOW, 100).expect("to fetch") {
            let file = file_name(&p.size, &p.path);
            cache.save(&file, &vec![7; SIZE]).expect("saved");
            lib.picture_fetched(p.id, &file, SIZE as u64, NOW)
                .expect("fetched");
        }
        (path, cache)
    }

    struct Never;
    impl tern_library::scan::Control for Never {
        fn cancelled(&self) -> bool {
            false
        }
    }

    struct Rig {
        shared: Arc<Shared>,
        waiting: Arc<AtomicUsize>,
        passes: Receiver<Pass>,
        thread: Option<JoinHandle<()>>,
    }

    impl Rig {
        fn start(path: PathBuf, cache: Cache, free: u64, playing: bool) -> Rig {
            let shared = Arc::new(Shared::default());
            shared.set(|w| w.playing = playing);
            let waiting = Arc::new(AtomicUsize::new(0));
            let (tx, passes) = mpsc::channel();
            let (ready, is_ready) = mpsc::channel();
            let t = WarmThread {
                path,
                cache,
                shared: shared.clone(),
                waiting: waiting.clone(),
                available: Arc::new(move || Some(free)),
                settle: Duration::from_millis(30),
                said: Box::new(move |p| {
                    let _ = tx.send(*p);
                }),
            };
            let thread = std::thread::spawn(move || t.run(is_ready));
            ready.send(true).expect("ready");
            Rig {
                shared,
                waiting,
                passes,
                thread: Some(thread),
            }
        }

        fn play(&self, playing: bool) {
            self.shared.set(|w| w.playing = playing);
        }

        fn pass(&self) -> Pass {
            self.passes
                .recv_timeout(Duration::from_secs(10))
                .expect("a pass")
        }

        fn none(&self) {
            let got = self.passes.recv_timeout(Duration::from_millis(150));
            assert!(got.is_err(), "{got:?}");
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.shared.set(|w| w.stop = true);
            if let Some(t) = self.thread.take() {
                assert!(t.join().is_ok());
            }
        }
    }

    fn six() -> Pass {
        Pass {
            posters: 2,
            backdrops: 2,
            logos: 2,
            bytes: 6 * SIZE as u64,
            ..Pass::default()
        }
    }

    /// Once the store is open, and again after each file played: all the library has, not
    /// while one plays, nor while a UI waits for a picture.
    #[test]
    fn a_pass_at_the_start_and_after_each_file_played() {
        if no_sqlite() {
            return;
        }
        let scratch = Scratch::new(line!());
        let (path, cache) = library(&scratch);
        let r = Rig::start(path, cache, 1 << 30, false);
        let read = |p: Pass| Pass {
            took: Duration::ZERO,
            ..p
        };
        assert_eq!(read(r.pass()), six());
        r.none();
        r.play(true);
        r.none();
        r.play(false);
        assert_eq!(read(r.pass()), six());
        // a UI waits for its own: after it
        r.play(true);
        r.none();
        r.waiting.store(1, Ordering::Relaxed);
        r.play(false);
        r.none();
        r.waiting.store(0, Ordering::Relaxed);
        assert_eq!(read(r.pass()), six());
    }

    #[test]
    fn a_file_playing_at_the_start_is_waited_for() {
        if no_sqlite() {
            return;
        }
        let scratch = Scratch::new(line!());
        let (path, cache) = library(&scratch);
        let r = Rig::start(path, cache, 1 << 30, true);
        r.none();
        r.play(false);
        assert_eq!(r.pass().bytes, six().bytes);
    }

    /// The end is seen at once, a UI's picture waited for or not.
    #[test]
    fn the_end_is_not_held_up() {
        if no_sqlite() {
            return;
        }
        let scratch = Scratch::new(line!());
        let (path, cache) = library(&scratch);
        for waiting in [0, 1] {
            let mut r = Rig::start(path.clone(), cache.clone(), 1 << 30, waiting == 0);
            r.waiting.store(waiting, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(30));
            let began = Instant::now();
            r.shared.set(|w| w.stop = true);
            leave(r.thread.take().expect("running"));
            assert!(began.elapsed() < PATIENCE, "{:?}", began.elapsed());
        }
    }

    /// Past the bound the rest is left out, the posters read first; a file gone is counted.
    #[test]
    fn a_pass_is_bounded_and_the_posters_come_first() {
        if no_sqlite() {
            return;
        }
        let scratch = Scratch::new(line!());
        let (path, cache) = library(&scratch);
        // room for three
        let free = SHARE * 3 * SIZE as u64;
        let p = Rig::start(path.clone(), cache.clone(), free, false).pass();
        assert_eq!((p.posters, p.backdrops, p.logos, p.left), (2, 1, 0, 3));
        let kept = Library::open(&path)
            .expect("the store")
            .own_pictures_kept()
            .expect("kept");
        cache.remove(&kept[0].file).expect("removed");
        let p = Rig::start(path, cache, 1 << 30, false).pass();
        assert_eq!((p.posters, p.backdrops, p.logos, p.unread), (1, 2, 2, 1));
        assert!(p.line().contains("1 posters, 2 backdrops, 2 logos"));
        assert!(!p.line().contains(&kept[0].file));
    }

    #[test]
    fn the_bound_is_a_quarter_of_what_is_free_and_512_mb() {
        let text = "MemTotal:        8245476 kB\nMemFree:          301456 kB\n\
                    MemAvailable:    1048576 kB\nBuffers:               0 kB\n";
        assert_eq!(in_meminfo(text), Some(1 << 30));
        assert_eq!(bound(1 << 30), 256 << 20);
        assert_eq!(bound(8 << 30), MOST);
        for odd in ["", "MemAvailable:", "MemAvailable: x kB", "MemAvailable: 5"] {
            assert_eq!(in_meminfo(odd), None, "{odd:?}");
        }
        assert!(available().is_some(), "this machine's");
    }
}
