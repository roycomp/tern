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
    "wmv", "flv", "ogv", "hevc", "h265", "265", "asf", "divx", "3gp", "ogm", "m2v", "h264", "264",
    "avc", "vc1", "ivf", "obu",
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

/// The network shares' folder: the OS mounts each share of `TERN_MEDIA_MOUNT` by itself,
/// read-only, on an automount point of its own in it (`/storage/network/<name>`), also when
/// there is only one. The folder itself is a plain local one.
pub const NETWORK_SHARE: &str = "/storage/network";

/// Why the shares' folder lists nothing: it holds no share (the view says "Not set up").
pub const NO_SHARES: &str = "no network share is set up";

/// Why a share's folder isn't listed when its share isn't mounted there: the folder is then
/// an empty local one, and "No folders or videos here" would hide the failure. Also what an
/// automount that failed answers (`ENODEV`, `EHOSTDOWN`: [`readonly::is_automount_failure`];
/// `ENOENT` from an automount whose daemon is gone), there or in a folder below.
pub const SHARE_NOT_MOUNTED: &str = "not available (the share isn't mounted)";

/// What a folder is to the lister.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A local folder (the SD card's videos, a USB drive).
    Local,
    /// The shares' folder: one mount point per share, listed without touching them.
    Shares,
    /// A share's folder (its mount point): listing it mounts the share.
    Share,
    /// A folder inside a share.
    InShare,
}

impl Place {
    /// What `dir` is, `shares` being the shares' folder.
    pub fn of(dir: &Path, shares: &Path) -> Place {
        if dir == shares {
            Place::Shares
        } else if dir.parent() == Some(shares) {
            Place::Share
        } else if dir.starts_with(shares) {
            Place::InShare
        } else {
            Place::Local
        }
    }
}

/// Lists `dir` from the file system, read-only, with [`NETWORK_SHARE`] as the shares'
/// folder: [`list_in`].
pub fn list_dir(dir: &Path) -> Listing {
    list_in(dir, Path::new(NETWORK_SHARE))
}

/// Lists `dir` from the file system, read-only ([`tern_core::readonly`]), `shares` being
/// the folder of the shares' mount points ([`Place`]). Symbolic links are followed (a link
/// to a folder is a folder), entries that can't be read skipped. The kind comes with the
/// directory entry (`d_type`), so a share is asked once per folder, not once per file; only
/// links and entries without a kind cost a `stat`.
///
/// - The shares' folder: missing, [`NO_SUCH_FOLDER`]; empty, [`NO_SHARES`] (both "Not set
///   up"). It holds only the shares' mount points, so every entry not hidden is listed as a
///   share without asking its kind: not even `DirEntry::file_type`, which `stat`s an entry
///   whose kind the file system doesn't give (`DT_UNKNOWN`), and a `stat` (Rust's `statx`,
///   without `AT_NO_AUTOMOUNT`) would mount the share behind it, or wait on one that
///   doesn't answer. A link there is a share too, not followed.
/// - A share's folder: listing it mounts the share (the automount); a failed mount, or a
///   folder that turns out not to be a mount point (no automount on it), is
///   [`SHARE_NOT_MOUNTED`]; any other error (`EIO`, `ETIMEDOUT`, `EHOSTUNREACH`, …) is
///   shown as it is. Entering it again tries again.
pub fn list_in(dir: &Path, shares: &Path) -> Listing {
    list_with(dir, Place::of(dir, shares), &|d| {
        readonly::is_mount_point(d).unwrap_or(false)
    })
}

/// [`list_in`] with the mount point check given (tests).
fn list_with(dir: &Path, place: Place, mounted: &dyn Fn(&Path) -> bool) -> Listing {
    let read = match readonly::read_dir(dir) {
        Ok(read) => read,
        Err(e) => return Err(listing_error(&e, place)),
    };
    if place == Place::Share && !mounted(dir) {
        return Err(SHARE_NOT_MOUNTED.to_string());
    }
    let mut entries = Vec::new();
    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if place == Place::Shares {
            // a share's mount point: its kind isn't asked (see above)
            entries.push(Entry { name, is_dir: true });
            continue;
        }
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
    let entries = arrange(entries);
    if place == Place::Shares && entries.is_empty() {
        return Err(NO_SHARES.to_string());
    }
    Ok(entries)
}

/// Why `dir` (a `place`) can't be listed, from the error its listing gave.
pub fn listing_error(e: &std::io::Error, place: Place) -> String {
    let in_share = matches!(place, Place::Share | Place::InShare);
    if in_share && readonly::is_automount_failure(e) {
        return SHARE_NOT_MOUNTED.to_string();
    }
    if e.kind() == std::io::ErrorKind::NotFound {
        // the mount point was there a moment ago: an automount whose daemon is gone
        // (the kernel's catatonic autofs answers ENOENT)
        if place == Place::Share {
            return SHARE_NOT_MOUNTED.to_string();
        }
        return NO_SUCH_FOLDER.to_string();
    }
    e.to_string()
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
        // the software decoders' raw streams and containers
        assert!(is_video("clip.ivf") && is_video("raw.h264") && is_video("film.VC1"));
        assert!(is_video("old.divx") && is_video("talk.asf") && is_video("av1.obu"));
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
        let top = list_with(&dir, Place::Local, &|_| false);
        // a file whose folder can't be written: listed, and opened as the player opens it
        let inner = list_with(&dir.join("Film"), Place::Local, &|_| false);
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

    /// A scratch `/storage`: `network` with the share folders `films` and `shows` (and what
    /// `extra` adds), `videos` with a film; deleted on drop.
    struct Storage(PathBuf);

    impl Storage {
        fn new(tag: &str) -> Storage {
            let root = std::env::temp_dir().join(format!("tern-ui-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for d in ["network/films", "network/shows", "videos/Films"] {
                std::fs::create_dir_all(root.join(d)).expect("scratch");
            }
            // what the share would show once mounted, here in the folder itself
            std::fs::write(root.join("network/films/Film (2020).mkv"), b"").expect("scratch");
            std::fs::write(root.join("network/shows/notes.txt"), b"").expect("scratch");
            std::fs::write(root.join("videos/clip.mkv"), b"").expect("scratch");
            Storage(root)
        }

        fn shares(&self) -> PathBuf {
            self.0.join("network")
        }

        /// Lists like `list_in` with `self.shares()`, the share folders named in `mounted`
        /// counting as mount points.
        fn list(&self, dir: &Path, mounted: &[&str]) -> Listing {
            let shares = self.shares();
            let names: Vec<PathBuf> = mounted.iter().map(|n| shares.join(n)).collect();
            list_with(dir, Place::of(dir, &shares), &|d| {
                names.iter().any(|n| n == d)
            })
        }
    }

    impl Drop for Storage {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn places_by_path() {
        let shares = Path::new(NETWORK_SHARE);
        let of = |p: &str| Place::of(Path::new(p), shares);
        assert_eq!(of("/storage/network"), Place::Shares);
        assert_eq!(of("/storage/network/films"), Place::Share);
        assert_eq!(of("/storage/network/films/Classics"), Place::InShare);
        assert_eq!(of("/storage/network/shows/Show/Season 1"), Place::InShare);
        assert_eq!(of("/storage/videos"), Place::Local);
        assert_eq!(of("/storage/videos/Films"), Place::Local);
        assert_eq!(of("/var/media"), Place::Local);
        assert_eq!(of("/var/media/USB/network"), Place::Local);
        assert_eq!(of("/storage/networks"), Place::Local, "by component");
    }

    #[test]
    fn the_shares_folder_lists_one_folder_per_share_without_touching_them() {
        let st = Storage::new("shares");
        let shares = st.shares();
        // a link nothing answers at (as a share whose automount hangs would be): listed as a
        // share, not followed; in a local folder the same link is skipped (its stat fails)
        std::os::unix::fs::symlink("/nonexistent/tern-share", shares.join("old")).expect("scratch");
        std::os::unix::fs::symlink("/nonexistent/tern-share", st.0.join("videos/old"))
            .expect("scratch");
        std::fs::write(shares.join(".hidden"), b"").expect("scratch");
        // the folder holds only mount points, so no entry's kind is asked: a stray file
        // there shows as a share too (entering it says "Not a directory")
        std::fs::write(shares.join("readme.txt"), b"").expect("scratch");
        // the share folders' permissions don't matter: they are never opened or stat'ed
        chmod(&shares.join("shows"), 0o000);
        let listed = st.list(&shares, &[]);
        chmod(&shares.join("shows"), 0o755);
        assert_eq!(
            listed,
            Ok(vec![
                e("films", true),
                e("old", true),
                e("readme.txt", true),
                e("shows", true)
            ])
        );
        assert_eq!(
            st.list(&st.0.join("videos"), &[]),
            Ok(vec![e("Films", true), e("clip.mkv", false)]),
            "a local place: the dangling link skipped"
        );
    }

    #[test]
    fn dot_entries_are_hidden_everywhere() {
        // what a Mac leaves on a share: AppleDouble `._*` companions (with the video's own
        // extension), `.DS_Store`, `.Trashes`; a NAS's `.@__thumb` folders
        let st = Storage::new("dots");
        let shares = st.shares();
        let films = shares.join("films");
        let classics = films.join("Classics");
        let videos = st.0.join("videos");
        std::fs::create_dir_all(&classics).expect("scratch");
        for dir in [&shares, &films, &classics, &videos] {
            for d in [".Trashes", ".@__thumb", ".AppleDouble"] {
                std::fs::create_dir_all(dir.join(d)).expect("scratch");
            }
            std::fs::write(dir.join(".DS_Store"), b"").expect("scratch");
        }
        for (dir, name) in [
            (&films, "._Film (2020).mkv"),
            (&classics, "._Old (1950).mp4"),
            (&videos, "._clip.mkv"),
        ] {
            std::fs::write(dir.join(name), b"").expect("scratch");
        }
        std::fs::write(classics.join("Old (1950).mp4"), b"").expect("scratch");
        // the shares' folder, a share, a folder in it, a local place
        assert_eq!(
            st.list(&shares, &[]),
            Ok(vec![e("films", true), e("shows", true)])
        );
        assert_eq!(
            st.list(&films, &["films"]),
            Ok(vec![e("Classics", true), e("Film (2020).mkv", false)])
        );
        assert_eq!(
            st.list(&classics, &[]),
            Ok(vec![e("Old (1950).mp4", false)])
        );
        assert_eq!(
            st.list(&videos, &[]),
            Ok(vec![e("Films", true), e("clip.mkv", false)])
        );
    }

    #[test]
    fn a_shares_folder_missing_or_empty_is_not_set_up() {
        let st = Storage::new("noshares");
        let shares = st.shares();
        std::fs::remove_dir_all(&shares).expect("scratch");
        assert_eq!(st.list(&shares, &[]), Err(NO_SUCH_FOLDER.to_string()));
        std::fs::create_dir(&shares).expect("scratch");
        assert_eq!(st.list(&shares, &[]), Err(NO_SHARES.to_string()));
        std::fs::write(shares.join(".keep"), b"").expect("scratch");
        assert_eq!(
            st.list(&shares, &[]),
            Err(NO_SHARES.to_string()),
            "hidden only"
        );
    }

    #[test]
    fn a_share_lists_once_mounted_and_says_why_when_it_is_not() {
        let st = Storage::new("share");
        let films = st.shares().join("films");
        let shows = st.shares().join("shows");
        // mounted: its contents
        assert_eq!(
            st.list(&films, &["films"]),
            Ok(vec![e("Film (2020).mkv", false)])
        );
        // mounted and empty: an empty share, said as such by the view
        assert_eq!(st.list(&shows, &["shows"]), Ok(vec![]));
        // no automount on its folder: a local folder, whatever it holds, is not the share
        assert_eq!(st.list(&films, &[]), Err(SHARE_NOT_MOUNTED.to_string()));
        // a folder that went away since the shares were listed
        assert_eq!(
            st.list(&st.shares().join("gone"), &["gone"]),
            Err(SHARE_NOT_MOUNTED.to_string())
        );
        // the other places are as they were
        assert_eq!(
            st.list(&st.0.join("videos"), &[]),
            Ok(vec![e("Films", true), e("clip.mkv", false)])
        );
        assert_eq!(st.list(&st.0.join("videos/Films"), &[]), Ok(vec![]));
        assert_eq!(
            st.list(&st.0.join("media"), &[]),
            Err(NO_SUCH_FOLDER.to_string()),
            "no USB drive folder: the view says Not set up"
        );
    }

    /// Linux's errno values (asm-generic/errno*.h; tern-text-ui has no libc).
    const ENOENT: i32 = 2;
    const EIO: i32 = 5;
    const ENODEV: i32 = 19;
    const ETIMEDOUT: i32 = 110;
    const EHOSTDOWN: i32 = 112;
    const EHOSTUNREACH: i32 = 113;

    #[test]
    fn what_a_share_that_fails_answers() {
        let err = |errno| std::io::Error::from_raw_os_error(errno);
        // the automount failed (systemd answers ENODEV) or is going away (EHOSTDOWN)
        for errno in [ENODEV, EHOSTDOWN] {
            assert_eq!(
                listing_error(&err(errno), Place::Share),
                SHARE_NOT_MOUNTED,
                "{errno}"
            );
            assert_eq!(
                listing_error(&err(errno), Place::InShare),
                SHARE_NOT_MOUNTED
            );
            assert_ne!(listing_error(&err(errno), Place::Local), SHARE_NOT_MOUNTED);
        }
        // a server that doesn't answer or can't be reached: said as it is
        for errno in [EIO, ETIMEDOUT, EHOSTUNREACH] {
            let why = listing_error(&err(errno), Place::Share);
            assert_eq!(why, err(errno).to_string());
        }
        // ENOENT: the share's mount point (an automount whose daemon is gone), a folder
        // inside a share, a local one
        assert_eq!(listing_error(&err(ENOENT), Place::Share), SHARE_NOT_MOUNTED);
        assert_eq!(listing_error(&err(ENOENT), Place::InShare), NO_SUCH_FOLDER);
        assert_eq!(listing_error(&err(ENOENT), Place::Shares), NO_SUCH_FOLDER);
    }

    #[test]
    fn a_share_that_fails_is_not_available_and_is_tried_again_on_the_next_entry() {
        let st = Storage::new("retry");
        let shares = st.shares();
        // the first mount of "films" fails, the next works; "shows" never answers
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = std::sync::Mutex::new(release_rx);
        let (a, root) = (attempts.clone(), st.0.clone());
        let list: ListFn = Arc::new(move |dir: &Path| {
            let shares = root.join("network");
            if dir == shares.join("films")
                && a.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
            {
                return Err(listing_error(
                    &std::io::Error::from_raw_os_error(ENODEV),
                    Place::Share,
                ));
            }
            if dir == shares.join("shows") {
                let _ = release_rx
                    .lock()
                    .map(|rx| rx.recv_timeout(Duration::from_secs(20)));
            }
            list_with(dir, Place::of(dir, &shares), &|_| true)
        });
        let timeout = Duration::from_secs(10);
        let mut lister = Lister::with(list, timeout, Arc::new(|| {}));
        let t0 = Duration::from_secs(50);
        lister.request(&shares, t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(shares.clone(), Ok(vec![e("films", true), e("shows", true)]))]
        );
        // shows hangs; films fails, then works when entered again
        lister.request(&shares.join("shows"), t0);
        lister.request(&shares.join("films"), t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(shares.join("films"), Err(SHARE_NOT_MOUNTED.to_string()))]
        );
        lister.request(&shares.join("films"), t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(
            got,
            vec![(shares.join("films"), Ok(vec![e("Film (2020).mkv", false)]))]
        );
        // the local places list meanwhile
        lister.request(&st.0.join("videos"), t0);
        let got = wait_for(&mut lister, t0);
        assert_eq!(got.len(), 1);
        assert!(got[0].1.is_ok(), "{got:?}");
        // shows: not available at its deadline; the shares' folder still lists
        let got = lister.poll(t0 + timeout);
        assert!(
            matches!(&got[..], [(d, Err(m))] if *d == shares.join("shows") && m.contains("no answer")),
            "{got:?}"
        );
        lister.request(&shares, t0 + timeout);
        assert!(wait_for(&mut lister, t0 + timeout)[0].1.is_ok());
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
        lister.request(&shares.join("shows"), t0 + timeout);
        let got = wait_for(&mut lister, t0 + timeout);
        assert_eq!(got, vec![(shares.join("shows"), Ok(vec![]))]);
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
