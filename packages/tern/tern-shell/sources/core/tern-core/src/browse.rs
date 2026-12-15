// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Browsing media, the pure part: the three places media comes from (docs/workflows/build.md,
//! "Test media"), and a folder's listing: folders first, then video files by extension,
//! hidden entries left out, in natural order ("Episode 2" before "Episode 10"). Why a folder
//! can't be listed is a [`ListError`]: where it is and what went wrong, as data a UI words;
//! no sentence here.
//!
//! Folders are listed read-only, through [`crate::readonly`]. A listing can wait on a share
//! that stopped answering, so the program runs each on a thread of its own with a deadline
//! (tern-host's lister), which adds failures of its own (the `TimedOut`, `StillWaiting`,
//! `Busy` and `NoThread` kinds of [`ListErrorKind`]).

use std::cmp::Ordering;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::readonly;

/// What a place holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootKind {
    /// The network shares' folder ([`NETWORK_SHARE`]): one mount point per share.
    Shares,
    /// The SD card's videos.
    Videos,
    /// The USB drives' folder: one mount point per drive.
    Usb,
}

/// A place to look for media.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub kind: RootKind,
    pub path: PathBuf,
}

/// The network shares (`TERN_MEDIA_MOUNT`), the SD card's videos, and USB drives.
pub fn default_roots() -> Vec<Root> {
    [
        (RootKind::Shares, NETWORK_SHARE),
        (RootKind::Videos, "/storage/videos"),
        (RootKind::Usb, "/var/media"),
    ]
    .into_iter()
    .map(|(kind, path)| Root {
        kind,
        path: PathBuf::from(path),
    })
    .collect()
}

/// One entry of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The name to show and to order by: `file_name` with what isn't UTF-8 replaced.
    pub name: String,
    /// The name as the file system has it, byte for byte: what the entry's path is made of.
    pub file_name: OsString,
    pub is_dir: bool,
}

impl Entry {
    pub fn new(file_name: impl Into<OsString>, is_dir: bool) -> Entry {
        let file_name = file_name.into();
        Entry {
            name: file_name.to_string_lossy().into_owned(),
            file_name,
            is_dir,
        }
    }
}

/// The most entries (folders and videos) a listing keeps. Reading a folder stops at the one
/// after these (which says the folder has more), so the memory a listing takes is bounded
/// here, where it is read; the time is not (a folder of a great many other files is read
/// through), but the lister's deadline bounds the wait. Tern's UIs get it through `tern-api`,
/// whose own bound is the same (tern-host's tests hold them equal); why 10 000:
/// `tern_api::browse::MAX_ENTRIES`.
pub const MAX_ENTRIES: usize = 10_000;

/// A folder's entries as listed: in order (folders first, natural order), at most
/// [`MAX_ENTRIES`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed {
    pub entries: Vec<Entry>,
    /// The folder held more than [`MAX_ENTRIES`] folders and videos, and reading it stopped
    /// there. A folder is read in no particular order (the file system's), so a cut listing is
    /// an arbitrary subset of the folder's entries, then put in order.
    pub truncated: bool,
    /// Reading the folder failed part of the way (a `readdir` error), or an entry's kind
    /// couldn't be asked for a reason other than its being gone (a link to nowhere is simply
    /// left out): the entries are some of the folder's, not all of them. The library's scanner
    /// marks nothing below such a folder missing; a UI shows what came.
    pub partial: bool,
}

/// A whole folder's entries.
impl From<Vec<Entry>> for Listed {
    fn from(entries: Vec<Entry>) -> Listed {
        Listed {
            entries,
            truncated: false,
            partial: false,
        }
    }
}

/// What a listing produced: the entries, or why there are none.
pub type Listing = Result<Listed, ListError>;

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

/// Whether a listing keeps the entry: a folder or a video, not hidden.
pub fn is_kept(e: &Entry) -> bool {
    !e.name.starts_with('.') && (e.is_dir || is_video(&e.name))
}

/// Keeps folders and videos, drops hidden entries ([`is_kept`]), and sorts: folders first,
/// then files, each in natural order.
pub fn arrange(entries: Vec<Entry>) -> Vec<Entry> {
    let mut kept: Vec<Entry> = entries.into_iter().filter(is_kept).collect();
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

/// The network shares' folder: the OS mounts each share of `TERN_MEDIA_MOUNT` by itself,
/// read-only, on an automount point of its own in it (`/storage/network/<name>`), also when
/// there is only one. The folder itself is a plain local one. The settings store refuses to
/// write below it ([`crate::store::NETWORK_SHARES`] is this folder).
pub const NETWORK_SHARE: &str = "/storage/network";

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

/// Why a folder can't be listed: what the folder is and what went wrong, for a UI to word.
/// The folder's path goes beside it (the lister answers `(folder, Listing)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListError {
    /// The shares' folder, a share's, one inside a share, or a local one.
    pub place: Place,
    pub kind: ListErrorKind,
}

/// What went wrong in a listing. The file system's failures first, then the lister's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListErrorKind {
    /// The shares' folder holds no share: none is set up.
    NoShares,
    /// The folder isn't there (`ENOENT`): a place whose folder doesn't exist (no share set
    /// up, no USB drive), or a folder gone since its parent was listed.
    NotFound,
    /// The share isn't mounted on its folder: its automount failed (`ENODEV`, `EHOSTDOWN`:
    /// [`readonly::is_automount_failure`]) there or in a folder below, the automount's daemon
    /// is gone (`ENOENT` on the share's folder), or the share's folder turned out not to be a
    /// mount point (an empty local folder: "nothing here" would hide the failure).
    NotMounted,
    /// The server can't be reached, or didn't answer in the kernel's time: `ETIMEDOUT`,
    /// `EHOSTUNREACH`, `EHOSTDOWN` (outside a share), `ENETUNREACH`, `ENETDOWN`,
    /// `ECONNREFUSED`, `ECONNRESET`, `ECONNABORTED`, `ENOTCONN`.
    Unreachable { errno: i32 },
    /// Not allowed to read it: `EACCES`, `EPERM`.
    Permission { errno: i32 },
    /// Not a folder (`ENOTDIR`): a stray file in the shares' folder, entered as a share.
    NotADirectory,
    /// Any other error the system gave (`EIO`, `ESTALE`, …). One without a number (a name
    /// with a NUL byte, which no listed name has) counts as `EINVAL`.
    Other { errno: i32 },
    /// No answer within the lister's deadline, `after` (its listing still runs; a late
    /// answer still comes).
    TimedOut { after: Duration },
    /// Asked again while its last listing, past its deadline, still has no answer.
    StillWaiting,
    /// As many listings as may run at once (`waiting`) still wait for an answer.
    Busy { waiting: usize },
    /// No thread could be started to list it (`errno` from `pthread_create`).
    NoThread { errno: i32 },
}

impl ListErrorKind {
    /// The system's error number behind it, if there is one: for a UI that words it as the
    /// system does (`std::io::Error::from_raw_os_error`).
    pub fn errno(&self) -> Option<i32> {
        match *self {
            ListErrorKind::NotFound => Some(libc::ENOENT),
            ListErrorKind::NotADirectory => Some(libc::ENOTDIR),
            ListErrorKind::Unreachable { errno }
            | ListErrorKind::Permission { errno }
            | ListErrorKind::Other { errno }
            | ListErrorKind::NoThread { errno } => Some(errno),
            ListErrorKind::NoShares
            | ListErrorKind::NotMounted
            | ListErrorKind::TimedOut { .. }
            | ListErrorKind::StillWaiting
            | ListErrorKind::Busy { .. } => None,
        }
    }
}

/// The error number of `e`; `EINVAL` for one the system didn't give ([`ListErrorKind::Other`]).
pub fn errno_of(e: &io::Error) -> i32 {
    e.raw_os_error().unwrap_or(libc::EINVAL)
}

/// Lists `dir` from the file system, read-only, with [`NETWORK_SHARE`] as the shares'
/// folder: [`list_in`].
pub fn list_dir(dir: &Path) -> Listing {
    list_in(dir, Path::new(NETWORK_SHARE))
}

/// Lists `dir` from the file system, read-only ([`crate::readonly`]), `shares` being the
/// folder of the shares' mount points ([`Place`]). Symbolic links are followed (a link to a
/// folder is a folder), entries that can't be read skipped. The kind comes with the
/// directory entry (`d_type`), so a share is asked once per folder, not once per file; only
/// links and entries without a kind cost a `stat`. Reading stops past [`MAX_ENTRIES`] folders
/// and videos ([`Listed::truncated`]); a read that fails part of the way, or an entry whose kind
/// can't be asked (but a link to nothing, left out), makes it [`Listed::partial`].
///
/// - The shares' folder: missing, [`ListErrorKind::NotFound`]; empty,
///   [`ListErrorKind::NoShares`]. It holds only the shares' mount points, so every entry not
///   hidden is listed as a share without asking its kind: not even `DirEntry::file_type`,
///   which `stat`s an entry whose kind the file system doesn't give (`DT_UNKNOWN`), and a
///   `stat` (Rust's `statx`, without `AT_NO_AUTOMOUNT`) would mount the share behind it, or
///   wait on one that doesn't answer. A link there is a share too, not followed.
/// - A share's folder: listing it mounts the share (the automount); a failed mount, or a
///   folder that turns out not to be a mount point (no automount on it), is
///   [`ListErrorKind::NotMounted`]; any other error (`EIO`, `ETIMEDOUT`, `EHOSTUNREACH`, …)
///   keeps its number ([`listing_error`]). Entering it again tries again.
pub fn list_in(dir: &Path, shares: &Path) -> Listing {
    let mounted = |d: &Path| readonly::is_mount_point(d).unwrap_or(false);
    list_with(dir, Place::of(dir, shares), &mounted, MAX_ENTRIES)
}

/// [`list_in`] with the mount point check and the cap given (tests).
fn list_with(dir: &Path, place: Place, mounted: &dyn Fn(&Path) -> bool, cap: usize) -> Listing {
    let read = match readonly::read_dir(dir) {
        Ok(read) => read,
        Err(e) => return Err(listing_error(&e, place)),
    };
    if place == Place::Share && !mounted(dir) {
        return Err(ListError {
            place,
            kind: ListErrorKind::NotMounted,
        });
    }
    let mut entries = Vec::new();
    let mut truncated = false;
    let mut partial = false;
    for item in read {
        let item = match item {
            Ok(item) => item,
            // the rest of the folder can't be read: what came is part of it
            Err(_) => {
                partial = true;
                break;
            }
        };
        let name = item.file_name();
        let entry = if place == Place::Shares {
            // a share's mount point: its kind isn't asked (see above)
            Entry::new(name, true)
        } else {
            let is_dir = match item.file_type() {
                Ok(t) if t.is_dir() => true,
                Ok(t) if t.is_file() => false,
                // a link, or a kind the entry doesn't tell: follow it
                _ => match readonly::metadata(&item.path()) {
                    Ok(meta) => meta.is_dir(),
                    // a link to nothing: not an entry
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    // the kind unknown (an I/O error, a share's hiccup): left out, and said
                    Err(_) => {
                        partial = true;
                        continue;
                    }
                },
            };
            Entry::new(name, is_dir)
        };
        if !is_kept(&entry) {
            continue;
        }
        // one past the cap: the folder has more; read no further
        if entries.len() == cap {
            truncated = true;
            break;
        }
        entries.push(entry);
    }
    let entries = arrange(entries);
    if place == Place::Shares && entries.is_empty() {
        return Err(ListError {
            place,
            kind: ListErrorKind::NoShares,
        });
    }
    Ok(Listed {
        entries,
        truncated,
        partial,
    })
}

/// Why `dir` (a `place`) can't be listed, from the error its listing gave.
pub fn listing_error(e: &io::Error, place: Place) -> ListError {
    let in_share = matches!(place, Place::Share | Place::InShare);
    let errno = errno_of(e);
    let kind = match errno {
        _ if in_share && readonly::is_automount_failure(e) => ListErrorKind::NotMounted,
        // the mount point was there a moment ago: an automount whose daemon is gone (the
        // kernel's catatonic autofs answers ENOENT)
        libc::ENOENT if place == Place::Share => ListErrorKind::NotMounted,
        libc::ENOENT => ListErrorKind::NotFound,
        libc::ENOTDIR => ListErrorKind::NotADirectory,
        libc::EACCES | libc::EPERM => ListErrorKind::Permission { errno },
        libc::ETIMEDOUT
        | libc::EHOSTUNREACH
        | libc::EHOSTDOWN
        | libc::ENETUNREACH
        | libc::ENETDOWN
        | libc::ECONNREFUSED
        | libc::ECONNRESET
        | libc::ECONNABORTED
        | libc::ENOTCONN => ListErrorKind::Unreachable { errno },
        _ => ListErrorKind::Other { errno },
    };
    ListError { place, kind }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, is_dir: bool) -> Entry {
        Entry::new(name, is_dir)
    }

    fn failed(place: Place, kind: ListErrorKind) -> Listing {
        Err(ListError { place, kind })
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
        let places: Vec<(RootKind, &Path)> =
            roots.iter().map(|r| (r.kind, r.path.as_path())).collect();
        assert_eq!(
            places,
            [
                (RootKind::Shares, Path::new("/storage/network")),
                (RootKind::Videos, Path::new("/storage/videos")),
                (RootKind::Usb, Path::new("/var/media"))
            ]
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
        let dir = std::env::temp_dir().join(format!("tern-core-browse-ro-{}", std::process::id()));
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
        let top = list_with(&dir, Place::Local, &|_| false, MAX_ENTRIES);
        // a file whose folder can't be written: listed, and opened as the player opens it
        let inner = list_with(&dir.join("Film"), Place::Local, &|_| false, MAX_ENTRIES);
        let opened = readonly::MediaFile::open(&dir.join("Film/film.mkv")).map(|f| f.len());
        let after = snapshot(&dir);
        chmod(&dir, 0o755);
        chmod(&dir.join("Film"), 0o755);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(top, Ok(vec![e("Film", true), e("e01.mkv", false)].into()));
        assert_eq!(inner, Ok(vec![e("film.mkv", false)].into()));
        assert_eq!(opened.ok().and_then(|l| l.ok()), Some(1));
        assert_eq!(after, before, "the tree changed");
    }

    /// A scratch `/storage`: `network` with the share folders `films` and `shows`, `videos`
    /// with a film; deleted on drop.
    struct Storage(PathBuf);

    impl Storage {
        fn new(tag: &str) -> Storage {
            let root =
                std::env::temp_dir().join(format!("tern-core-browse-{tag}-{}", std::process::id()));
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
            let mounted = |d: &Path| names.iter().any(|n| n == d);
            list_with(dir, Place::of(dir, &shares), &mounted, MAX_ENTRIES)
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
        // there shows as a share too (entering it is NotADirectory)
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
            ]
            .into())
        );
        assert_eq!(
            st.list(&st.0.join("videos"), &[]),
            Ok(vec![e("Films", true), e("clip.mkv", false)].into()),
            "a local place: the dangling link skipped"
        );
    }

    /// A link whose kind can't be asked (here: it leads into a folder that may not be read)
    /// leaves the listing partial, so the library's scanner marks nothing below it missing; a
    /// link to nothing is only left out.
    #[test]
    fn an_entry_whose_kind_cant_be_asked_makes_the_listing_partial() {
        let st = Storage::new("partial");
        let videos = st.0.join("videos");
        std::fs::create_dir_all(st.0.join("locked/inner")).expect("scratch");
        std::os::unix::fs::symlink(st.0.join("locked/inner"), videos.join("hidden"))
            .expect("scratch");
        std::os::unix::fs::symlink("/nonexistent/tern-gone", videos.join("gone")).expect("scratch");
        let whole = st.list(&videos, &[]).expect("listed");
        assert!(
            !whole.partial,
            "a link to nothing is no hole in the listing"
        );
        chmod(&st.0.join("locked"), 0o000);
        let probe = std::fs::metadata(st.0.join("locked/inner"));
        let listed = st.list(&videos, &[]);
        chmod(&st.0.join("locked"), 0o755);
        if probe.is_ok() {
            // run as root: permissions don't stop it, nothing to show
            return;
        }
        let listed = listed.expect("listed");
        assert!(listed.partial);
        assert!(!listed.truncated);
        assert_eq!(listed.entries, [e("Films", true), e("clip.mkv", false)]);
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
            Ok(vec![e("films", true), e("shows", true)].into())
        );
        assert_eq!(
            st.list(&films, &["films"]),
            Ok(vec![e("Classics", true), e("Film (2020).mkv", false)].into())
        );
        assert_eq!(
            st.list(&classics, &[]),
            Ok(vec![e("Old (1950).mp4", false)].into())
        );
        assert_eq!(
            st.list(&videos, &[]),
            Ok(vec![e("Films", true), e("clip.mkv", false)].into())
        );
    }

    #[test]
    fn a_shares_folder_missing_or_empty_is_not_set_up() {
        let st = Storage::new("noshares");
        let shares = st.shares();
        std::fs::remove_dir_all(&shares).expect("scratch");
        assert_eq!(
            st.list(&shares, &[]),
            failed(Place::Shares, ListErrorKind::NotFound)
        );
        std::fs::create_dir(&shares).expect("scratch");
        assert_eq!(
            st.list(&shares, &[]),
            failed(Place::Shares, ListErrorKind::NoShares)
        );
        std::fs::write(shares.join(".keep"), b"").expect("scratch");
        assert_eq!(
            st.list(&shares, &[]),
            failed(Place::Shares, ListErrorKind::NoShares),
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
            Ok(vec![e("Film (2020).mkv", false)].into())
        );
        // mounted and empty: an empty share, said as such by the view
        assert_eq!(st.list(&shows, &["shows"]), Ok(vec![].into()));
        // no automount on its folder: a local folder, whatever it holds, is not the share
        assert_eq!(
            st.list(&films, &[]),
            failed(Place::Share, ListErrorKind::NotMounted)
        );
        // a folder that went away since the shares were listed
        assert_eq!(
            st.list(&st.shares().join("gone"), &["gone"]),
            failed(Place::Share, ListErrorKind::NotMounted)
        );
        // the other places are as they were
        assert_eq!(
            st.list(&st.0.join("videos"), &[]),
            Ok(vec![e("Films", true), e("clip.mkv", false)].into())
        );
        assert_eq!(st.list(&st.0.join("videos/Films"), &[]), Ok(vec![].into()));
        assert_eq!(
            st.list(&st.0.join("media"), &[]),
            failed(Place::Local, ListErrorKind::NotFound),
            "no USB drive folder: the view says Not set up"
        );
    }

    #[test]
    fn what_a_share_that_fails_answers() {
        use libc::{EHOSTDOWN, EHOSTUNREACH, EIO, ENODEV, ENOENT, ETIMEDOUT};
        let err = |errno| io::Error::from_raw_os_error(errno);
        let kind = |errno, place| listing_error(&err(errno), place).kind;
        // the automount failed (systemd answers ENODEV) or is going away (EHOSTDOWN)
        for errno in [ENODEV, EHOSTDOWN] {
            assert_eq!(
                kind(errno, Place::Share),
                ListErrorKind::NotMounted,
                "{errno}"
            );
            assert_eq!(kind(errno, Place::InShare), ListErrorKind::NotMounted);
            assert_ne!(kind(errno, Place::Local), ListErrorKind::NotMounted);
        }
        // a server that doesn't answer or can't be reached: said as it is, by its number
        for errno in [ETIMEDOUT, EHOSTUNREACH] {
            assert_eq!(
                kind(errno, Place::Share),
                ListErrorKind::Unreachable { errno }
            );
        }
        assert_eq!(kind(EIO, Place::Share), ListErrorKind::Other { errno: EIO });
        // ENOENT: the share's mount point (an automount whose daemon is gone), a folder
        // inside a share, a local one
        assert_eq!(kind(ENOENT, Place::Share), ListErrorKind::NotMounted);
        assert_eq!(kind(ENOENT, Place::InShare), ListErrorKind::NotFound);
        assert_eq!(kind(ENOENT, Place::Shares), ListErrorKind::NotFound);
    }

    #[test]
    fn a_failure_is_typed_with_its_place_and_its_number() {
        use libc::{EACCES, EHOSTDOWN, EINVAL, EIO, ENODEV, ENOENT, ENOTDIR, EPERM};
        let err = |errno| io::Error::from_raw_os_error(errno);
        // the place goes with every failure
        for place in [Place::Local, Place::Shares, Place::Share, Place::InShare] {
            assert_eq!(listing_error(&err(EIO), place).place, place);
        }
        let kind = |errno, place| listing_error(&err(errno), place).kind;
        assert_eq!(
            kind(EACCES, Place::InShare),
            ListErrorKind::Permission { errno: EACCES }
        );
        assert_eq!(
            kind(EPERM, Place::Local),
            ListErrorKind::Permission { errno: EPERM }
        );
        assert_eq!(kind(ENOTDIR, Place::Share), ListErrorKind::NotADirectory);
        // outside a share, an automount's answers are what they say
        assert_eq!(
            kind(EHOSTDOWN, Place::Local),
            ListErrorKind::Unreachable { errno: EHOSTDOWN }
        );
        assert_eq!(
            kind(ENODEV, Place::Local),
            ListErrorKind::Other { errno: ENODEV }
        );
        // an error the system gave no number for
        let odd = io::Error::new(io::ErrorKind::InvalidInput, "a NUL byte");
        assert_eq!(
            listing_error(&odd, Place::Local).kind,
            ListErrorKind::Other { errno: EINVAL }
        );
        // the number behind each kind, for a UI that words it as the system does
        assert_eq!(ListErrorKind::NotFound.errno(), Some(ENOENT));
        assert_eq!(ListErrorKind::NotADirectory.errno(), Some(ENOTDIR));
        assert_eq!(ListErrorKind::Other { errno: EIO }.errno(), Some(EIO));
        assert_eq!(ListErrorKind::NoThread { errno: 11 }.errno(), Some(11));
        for kind in [
            ListErrorKind::NoShares,
            ListErrorKind::NotMounted,
            ListErrorKind::TimedOut {
                after: Duration::from_secs(10),
            },
            ListErrorKind::StillWaiting,
            ListErrorKind::Busy { waiting: 4 },
        ] {
            assert_eq!(kind.errno(), None, "{kind:?}");
        }
        // on the file system: a file entered as a folder (a stray file among the shares)
        let st = Storage::new("typed");
        let stray = st.shares().join("readme.txt");
        std::fs::write(&stray, b"").expect("scratch");
        assert_eq!(
            st.list(&stray, &["readme.txt"]),
            failed(Place::Share, ListErrorKind::NotADirectory)
        );
        assert_eq!(
            list_in(&st.0.join("videos/clip.mkv"), &st.shares()),
            failed(Place::Local, ListErrorKind::NotADirectory)
        );
    }

    /// A name that isn't UTF-8 (Latin-1 from an old disc, say) is shown with a replacement
    /// and kept byte for byte, so the folder or file it names can be listed or opened.
    #[test]
    fn a_name_that_is_not_utf8_keeps_its_bytes() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let st = Storage::new("bytes");
        let videos = st.0.join("videos");
        let film = OsString::from_vec(b"caf\xe9.mkv".to_vec());
        let folder = OsString::from_vec(b"S\xe9ries".to_vec());
        std::fs::write(videos.join(&film), b"").expect("scratch");
        std::fs::create_dir(videos.join(&folder)).expect("scratch");
        let listed = st.list(&videos, &[]).expect("listed");
        let names: Vec<(&str, &[u8], bool)> = listed
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.file_name.as_bytes(), e.is_dir))
            .collect();
        assert_eq!(
            names,
            [
                ("Films", &b"Films"[..], true),
                ("S\u{fffd}ries", &b"S\xe9ries"[..], true),
                ("caf\u{fffd}.mkv", &b"caf\xe9.mkv"[..], false),
                ("clip.mkv", &b"clip.mkv"[..], false),
            ]
        );
        // entered by its bytes, it lists
        assert_eq!(st.list(&videos.join(&folder), &[]), Ok(Listed::default()));
        assert!(readonly::MediaFile::open(&videos.join(&film)).is_ok());
    }

    #[test]
    fn reading_stops_one_past_the_cap() {
        let st = Storage::new("cap");
        let dir = st.0.join("videos/Many");
        std::fs::create_dir(&dir).expect("scratch");
        for i in 0..5 {
            std::fs::write(dir.join(format!("{i}.mkv")), b"").expect("scratch");
        }
        // neither counts: hidden, or not a video
        std::fs::write(dir.join(".hidden.mkv"), b"").expect("scratch");
        std::fs::write(dir.join("notes.txt"), b"").expect("scratch");
        let list = |cap| list_with(&dir, Place::Local, &|_| false, cap).expect("listed");
        // the whole folder, exactly the cap or under it
        for cap in [5, 6, MAX_ENTRIES] {
            let whole = list(cap);
            assert!(!whole.truncated, "{cap}");
            let names: Vec<&str> = whole.entries.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(
                names,
                ["0.mkv", "1.mkv", "2.mkv", "3.mkv", "4.mkv"],
                "{cap}"
            );
        }
        // past it: the cap's worth, of the file system's choosing, in order, and cut
        for cap in [0, 1, 4] {
            let cut = list(cap);
            assert!(cut.truncated, "{cap}");
            assert_eq!(cut.entries.len(), cap);
            assert!(cut.entries.iter().all(|e| is_video(&e.name) && !e.is_dir));
            assert_eq!(cut.entries, arrange(cut.entries.clone()), "in order");
        }
    }
}
