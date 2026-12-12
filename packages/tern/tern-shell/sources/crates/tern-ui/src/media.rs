// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The media the file list shows: the three places test media comes from
//! (docs/workflows/build.md, "Test media"), and directory listings: folders first, then video
//! files by extension, hidden entries left out, in natural order ("Episode 2" before
//! "Episode 10").
//!
//! Listing happens on threads of its own with a deadline ([`Lister`]): a network share that
//! stops answering must not stall the main loop, which also answers the TV over CEC.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use tern_core::readonly;

/// A place to look for media.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub label: String,
    pub path: PathBuf,
}

/// The network share (`TERN_MEDIA_MOUNT`), the SD card's videos, and USB drives.
pub fn default_roots() -> Vec<Root> {
    [
        ("Network share", NETWORK_SHARE),
        ("Videos", "/storage/videos"),
        ("USB drives", "/var/media"),
    ]
    .into_iter()
    .map(|(label, path)| Root {
        label: label.to_string(),
        path: PathBuf::from(path),
    })
    .collect()
}

/// One entry of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

/// What a listing produced: the entries, or why there are none.
pub type Listing = Result<Vec<Entry>, String>;

/// Extensions of the containers FFmpeg opens that hold video.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "ts", "m2ts", "mts", "m2t", "avi", "webm", "mpg", "mpeg", "vob",
    "wmv", "flv", "ogv", "hevc", "h265", "265",
];

pub fn is_video(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            VIDEO_EXTENSIONS.iter().any(|v| v.eq_ignore_ascii_case(ext))
        }
        _ => false,
    }
}

/// Keeps folders and videos, drops hidden entries, and sorts: folders first, then files,
/// each in natural order.
pub fn arrange(entries: Vec<Entry>) -> Vec<Entry> {
    let mut kept: Vec<Entry> = entries
        .into_iter()
        .filter(|e| !e.name.starts_with('.'))
        .filter(|e| e.is_dir || is_video(&e.name))
        .collect();
    kept.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    kept
}

/// Compares names as people read them: runs of digits by their value, the rest without
/// regard to case.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(|c| c.is_ascii_digit()) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| nb.len().cmp(&na.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Why a folder that doesn't exist isn't listed ([`list_dir`]); for a place's own folder the
/// view says "Not set up".
pub const NO_SUCH_FOLDER: &str = "the folder doesn't exist";

/// The network share's folder: the OS mounts `TERN_MEDIA_MOUNT` there, read-only.
pub const NETWORK_SHARE: &str = "/storage/network";

/// Why the share's folder isn't listed when nothing is mounted on it: the folder is then an
/// empty local one, and "No folders or videos here" would hide the failure. An automount
/// that fails ends here too (its `read_dir` error is not shown raw), as does a folder below
/// the share's that answers `ENODEV` (the automount failed after an idle unmount).
pub const SHARE_NOT_MOUNTED: &str = "not available (the share isn't mounted)";

/// Lists `dir` with [`list_place`]; [`NETWORK_SHARE`] is a share's root.
pub fn list_dir(dir: &Path) -> Listing {
    list_place(dir, dir == Path::new(NETWORK_SHARE))
}

/// Lists `dir` from the file system, read-only ([`tern_core::readonly`]): symbolic links
/// followed (a link to a folder is a folder), entries that can't be read skipped. The kind
/// comes with the directory entry (`d_type`), so a share is asked once per folder, not once
/// per file; only links and entries without a kind cost a `stat`.
///
/// `share_root`: `dir` is where a share is mounted. Missing, it is [`NO_SUCH_FOLDER`] (no
/// share set up; `stat` doesn't trigger an automount); not listable or not a mount point
/// once listed (listing triggers an automount), it is [`SHARE_NOT_MOUNTED`].
pub fn list_place(dir: &Path, share_root: bool) -> Listing {
    if share_root
        && let Err(e) = readonly::metadata(dir)
        && e.kind() == std::io::ErrorKind::NotFound
    {
        return Err(NO_SUCH_FOLDER.to_string());
    }
    let read = match readonly::read_dir(dir) {
        Ok(read) => read,
        Err(_) if share_root => return Err(SHARE_NOT_MOUNTED.to_string()),
        Err(e) if readonly::is_no_device(&e) && dir.starts_with(NETWORK_SHARE) => {
            return Err(SHARE_NOT_MOUNTED.to_string());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(NO_SUCH_FOLDER.to_string());
        }
        Err(e) => return Err(e.to_string()),
    };
    if share_root && !readonly::is_mount_point(dir).unwrap_or(false) {
        return Err(SHARE_NOT_MOUNTED.to_string());
    }
    let mut entries = Vec::new();
    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let is_dir = match item.file_type() {
            Ok(t) if t.is_dir() => true,
            Ok(t) if t.is_file() => false,
            // a link, or a kind the entry doesn't tell: follow it
            _ => match readonly::metadata(&item.path()) {
                Ok(meta) => meta.is_dir(),
                Err(_) => continue,
            },
        };
        entries.push(Entry { name, is_dir });
    }
    Ok(arrange(entries))
}

/// How long a listing may take before its folder shows as not available.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// Listings running at once. Each has a thread of its own, so one stuck on a share that
/// stopped answering holds only its own; past this many, folders show as not available.
pub const MAX_LISTINGS: usize = 4;

/// What lists a folder (`list_dir`, or a stand-in in tests).
pub type ListFn = Arc<dyn Fn(&Path) -> Listing + Send + Sync>;
/// Called on a lister's thread when a listing is ready: it wakes the main loop.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

struct Waiting {
    dir: PathBuf,
    since: Duration,
    /// Already answered "not available" (its deadline passed); the thread still runs.
    timed_out: bool,
}

/// Lists folders on threads of their own, with a deadline: a network share that doesn't
/// answer must not stall the main loop, which also answers the TV over CEC, nor the listings
/// of other places. Results come back through a bounded channel and `notify` wakes the loop
/// to [`Lister::poll`] them; a listing past [`LIST_TIMEOUT`] is answered "not available"
/// (and its late result, if it ever comes, goes out too: the model takes it only for a
/// folder still waiting). Threads are joined once done; on drop, one still stuck in the
/// kernel on a dead share is left to end with the process rather than hang it.
pub struct Lister {
    list: ListFn,
    notify: Notify,
    timeout: Duration,
    tx: SyncSender<(PathBuf, Listing)>,
    rx: Receiver<(PathBuf, Listing)>,
    threads: Vec<JoinHandle<()>>,
    waiting: Vec<Waiting>,
    /// Answers given without a thread, out at the next poll.
    ready: Vec<(PathBuf, Listing)>,
}

impl Lister {
    /// Lists the file system with [`list_dir`] and [`LIST_TIMEOUT`].
    pub fn new(notify: Notify) -> Lister {
        Lister::with(Arc::new(list_dir), LIST_TIMEOUT, notify)
    }

    pub fn with(list: ListFn, timeout: Duration, notify: Notify) -> Lister {
        // a result is sent only by a thread still in `waiting`, and there are at most
        // MAX_LISTINGS of those, so a send never waits
        let (tx, rx) = mpsc::sync_channel(MAX_LISTINGS);
        Lister {
            list,
            notify,
            timeout,
            tx,
            rx,
            threads: Vec::new(),
            waiting: Vec::new(),
            ready: Vec::new(),
        }
    }

    /// Starts listing `dir` (`now` on the caller's clock, for the deadline). Never blocks;
    /// when it can't start one, the answer ("not available: …") is ready at the next poll.
    pub fn request(&mut self, dir: &Path, now: Duration) {
        if self.waiting.iter().any(|w| w.dir == dir && w.timed_out) {
            self.ready.push((
                dir.to_path_buf(),
                Err("not available (its last listing still has no answer)".to_string()),
            ));
            return;
        }
        if self.waiting.iter().any(|w| w.dir == dir) {
            // already on its way: that answer serves this request too
            return;
        }
        if self.waiting.len() >= MAX_LISTINGS {
            self.ready.push((
                dir.to_path_buf(),
                Err(format!(
                    "not available ({} listings still wait for an answer)",
                    self.waiting.len()
                )),
            ));
            return;
        }
        let (list, notify, tx) = (self.list.clone(), self.notify.clone(), self.tx.clone());
        let path = dir.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("tern-ui-lister".into())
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
                });
            }
            Err(e) => self.ready.push((
                dir.to_path_buf(),
                Err(format!("not available (no thread to list it: {e})")),
            )),
        }
    }

    /// The listings finished by `now`, and "not available" for those past their deadline.
    pub fn poll(&mut self, now: Duration) -> Vec<(PathBuf, Listing)> {
        let mut out = std::mem::take(&mut self.ready);
        while let Ok((dir, listing)) = self.rx.try_recv() {
            if let Some(i) = self.waiting.iter().position(|w| w.dir == dir) {
                self.waiting.remove(i);
            }
            out.push((dir, listing));
        }
        for w in self.waiting.iter_mut() {
            if !w.timed_out && now >= w.since + self.timeout {
                w.timed_out = true;
                out.push((
                    w.dir.clone(),
                    Err(format!(
                        "not available (no answer within {} s)",
                        self.timeout.as_secs()
                    )),
                ));
            }
        }
        self.join_finished();
        out
    }

    /// When the next listing times out, if one is waiting.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.waiting
            .iter()
            .filter(|w| !w.timed_out)
            .map(|w| w.since + self.timeout)
            .min()
    }

    /// Listings started and not finished (those timed out included).
    pub fn in_progress(&self) -> usize {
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
                "tern-ui: {} listing(s) still waiting for a share; not waiting for them",
                self.threads.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, is_dir: bool) -> Entry {
        Entry {
            name: name.to_string(),
            is_dir,
        }
    }

    #[test]
    fn video_files_by_extension() {
        assert!(is_video("Film (2020).mkv"));
        assert!(is_video("clip.MP4"));
        assert!(is_video("stream.m2ts"));
        assert!(is_video("raw.hevc"));
        assert!(!is_video("notes.txt"));
        assert!(!is_video("cover.jpg"));
        assert!(!is_video("Film.mkv.part"));
        assert!(!is_video(".mkv"));
        assert!(!is_video("mkv"));
    }

    #[test]
    fn folders_first_then_videos_in_natural_order() {
        let listed = arrange(vec![
            e("Episode 10.mkv", false),
            e("episode 2.mkv", false),
            e("Extras", true),
            e(".hidden", true),
            e("poster.jpg", false),
            e("Episode 1.mkv", false),
            e("A folder", true),
            e("subs.srt", false),
            e(".partial.mkv", false),
        ]);
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "A folder",
                "Extras",
                "Episode 1.mkv",
                "episode 2.mkv",
                "Episode 10.mkv"
            ]
        );
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("a2", "a10"), Ordering::Less);
        assert_eq!(natural_cmp("a10", "a2"), Ordering::Greater);
        assert_eq!(natural_cmp("A", "a"), Ordering::Equal);
        assert_eq!(natural_cmp("x007", "x7"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "abcd"), Ordering::Less);
        assert_eq!(natural_cmp("1999", "2001"), Ordering::Less);
    }

    #[test]
    fn the_three_places() {
        let roots = default_roots();
        let paths: Vec<&Path> = roots.iter().map(|r| r.path.as_path()).collect();
        assert_eq!(
            paths,
            [
                Path::new("/storage/network"),
                Path::new("/storage/videos"),
                Path::new("/var/media")
            ]
        );
    }

    fn wait_for(lister: &mut Lister, now: Duration) -> Vec<(PathBuf, Listing)> {
        for _ in 0..400 {
            let got = lister.poll(now);
            if !got.is_empty() {
                return got;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Vec::new()
    }

    #[test]
    fn listing_a_real_directory_on_a_thread() {
        let dir = std::env::temp_dir().join(format!("tern-ui-media-{}", std::process::id()));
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
        lister.request(&dir, now);
        assert_eq!(lister.next_deadline(), Some(now + LIST_TIMEOUT));
        let result = wait_for(&mut lister, now);
        drop(lister);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            woken.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "woken once"
        );
        let (listed_dir, listing) = result.into_iter().next().expect("a result");
        assert_eq!(listed_dir, dir);
        assert_eq!(
            listing,
            Ok(vec![
                e("Linked", true),
                e("Season 1", true),
                e("b.mkv", false)
            ])
        );
        assert_eq!(
            list_dir(Path::new("/nonexistent/tern")),
            Err(NO_SUCH_FOLDER.to_string())
        );
    }

    /// The mode, size and mtime of every path under `dir` (and `dir`).
    fn snapshot(dir: &Path) -> Vec<(PathBuf, u32, u64, std::time::SystemTime)> {
        use std::os::unix::fs::MetadataExt;
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(p) = todo.pop() {
            let m = std::fs::symlink_metadata(&p).expect("stat");
            if m.is_dir() {
                for e in std::fs::read_dir(&p).expect("walk") {
                    todo.push(e.expect("entry").path());
                }
            }
            out.push((p, m.mode(), m.len(), m.modified().expect("mtime")));
        }
        out.sort();
        out
    }

    fn chmod(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }

    #[test]
    fn a_read_only_tree_is_listed_and_left_as_it_was() {
        let dir = std::env::temp_dir().join(format!("tern-ui-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Film")).expect("scratch");
        std::fs::write(dir.join("Film/film.mkv"), b"x").expect("scratch");
        std::fs::write(dir.join("e01.mkv"), b"y").expect("scratch");
        for (p, mode) in [
            (dir.join("Film/film.mkv"), 0o444),
            (dir.join("e01.mkv"), 0o444),
            (dir.join("Film"), 0o555),
            (dir.clone(), 0o555),
        ] {
            chmod(&p, mode);
        }
        let before = snapshot(&dir);
        let top = list_place(&dir, false);
        // a file whose folder can't be written: listed, and opened as the player opens it
        let inner = list_place(&dir.join("Film"), false);
        let opened = readonly::MediaFile::open(&dir.join("Film/film.mkv")).map(|f| f.len());
        let after = snapshot(&dir);
        chmod(&dir, 0o755);
        chmod(&dir.join("Film"), 0o755);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(top, Ok(vec![e("Film", true), e("e01.mkv", false)]));
        assert_eq!(inner, Ok(vec![e("film.mkv", false)]));
        assert_eq!(opened.ok().and_then(|l| l.ok()), Some(1));
        assert_eq!(after, before, "the tree changed");
    }

    #[test]
    fn a_share_root_that_is_not_mounted_is_not_available() {
        let dir = std::env::temp_dir().join(format!("tern-ui-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(dir.join("stray.mkv"), b"").expect("scratch");
        // an empty (or stray) local folder where the share should be mounted
        let unmounted = list_place(&dir, true);
        // a folder that can't be listed, as an automount that failed: no raw OS error (as
        // root the listing succeeds and the mount check answers the same)
        chmod(&dir, 0o000);
        let failed = list_place(&dir, true);
        chmod(&dir, 0o755);
        // the same folder as an ordinary place lists
        let plain = list_place(&dir, false);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(unmounted, Err(SHARE_NOT_MOUNTED.to_string()));
        assert_eq!(failed, Err(SHARE_NOT_MOUNTED.to_string()));
        assert_eq!(plain, Ok(vec![e("stray.mkv", false)]));
        // a share that isn't set up (no folder) stays "Not set up"; a mount point lists
        assert_eq!(
            list_place(&dir, true),
            Err(NO_SUCH_FOLDER.to_string()),
            "no folder"
        );
        assert!(
            list_place(Path::new("/proc"), true).is_ok(),
            "a mount point"
        );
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
                Ok(vec![e("late.mkv", false)])
            } else {
                Ok(vec![e("x.mkv", false)])
            }
        });
        let timeout = Duration::from_secs(10);
        let mut lister = Lister::with(list, timeout, Arc::new(|| {}));
        let t0 = Duration::from_secs(100);
        lister.request(Path::new("/dead"), t0);
        assert!(lister.poll(t0).is_empty(), "nothing yet, and no wait");
        // another place lists meanwhile
        lister.request(Path::new("/videos"), t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(PathBuf::from("/videos"), Ok(vec![e("x.mkv", false)]))]
        );
        // the deadline passes: not available
        assert_eq!(lister.next_deadline(), Some(t0 + timeout));
        let got = lister.poll(t0 + timeout);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, PathBuf::from("/dead"));
        assert!(
            matches!(&got[0].1, Err(m) if m.starts_with("not available")),
            "{got:?}"
        );
        assert_eq!(lister.next_deadline(), None, "answered");
        // asked again while still stuck: answered at once, no second thread
        lister.request(Path::new("/dead"), t0 + timeout);
        let again = lister.poll(t0 + timeout);
        assert!(matches!(&again[..], [(_, Err(m))] if m.contains("still has no answer")));
        assert_eq!(lister.in_progress(), 1);
        // more stuck shares than threads: the rest are not available at once
        for i in 0..MAX_LISTINGS {
            lister.request(&PathBuf::from(format!("/dead/{i}")), t0);
        }
        let full = lister.poll(t0);
        assert!(
            matches!(&full[..], [(_, Err(m))] if m.contains("still wait")),
            "{full:?}"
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
        assert!(
            late.iter()
                .any(|(d, l)| d == Path::new("/dead") && l.is_ok())
        );
    }
}
