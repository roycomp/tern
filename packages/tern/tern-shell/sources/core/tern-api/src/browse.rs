// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Browsing: the places media comes from, a folder's listing, and why a folder can't be
//! listed. The core lists (read-only, on threads of its own, each with a deadline). A listing
//! holds folders and video files only, hidden entries left out, in natural order ("Episode 2"
//! before "Episode 10"), folders first.
//!
//! # What a UI gets for a request
//!
//! A UI asks with [`BrowseRequest::List`], under an id of its own minting ([`ListId`], a new
//! one each time), and the answers are [`BrowseEvent::Listed`] events with that id. A UI
//! matches an answer to its request by the id, not by the folder: the same folder may be asked
//! more than once, and its answers may cross.
//!
//! - Every id is answered while the core runs (none once it is stopping), and in the end by
//!   one final answer: a listing, or any failure but [`ListErrorKind::TimedOut`].
//! - [`ListErrorKind::TimedOut`] (the listing passed the core's deadline) is the one answer
//!   that may be followed by another for the same id: the listing's late result, a listing
//!   or a failure, which is final. It may also never come (a share that never answers). A
//!   UI that has shown the folder as not available is free to ignore it.
//! - A folder asked again while its listing is on its way is not listed twice: that
//!   listing's answers go to every id that asked for it (the same answers, each under its
//!   own id).
//! - A folder asked again after its listing timed out, still without a result, is answered
//!   [`ListErrorKind::StillWaiting`] at once, which is final: the late result goes only to
//!   the ids that asked before the deadline.
//! - Past the listings that may run at once, [`ListErrorKind::Busy`]; with no thread to
//!   list on, [`ListErrorKind::NoThread`]: both final, at once. A request the link had no
//!   room for never reaches the core: [`ListErrorKind::Backlog`], final, at once.
//!
//! The core stops reading a folder at [`MAX_ENTRIES`] folders and videos, so the memory a
//! listing takes is bounded where it is read (the time is bounded by what the folder holds
//! besides; the core's deadline bounds the wait). A folder is read in no particular order (the
//! file system's), so a cut listing ([`Listing::truncated`]) holds an arbitrary subset of the
//! folder's entries, which are then put in order.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The most entries one listing carries. The core reads no more of a folder than these and
/// one more (to know there were more); a folder with more is cut there, and says so
/// ([`Listing::truncated`]): which entries are kept is the file system's order, not the
/// listing's.
///
/// Why 10 000: far above any folder of films or episodes (a remote moves 14 rows a screen, so
/// 10 000 rows are already 700 screens), the same bound as the subtitle files' listing beside
/// a video (tern-media), and small enough that a listing stays a few megabytes (a name and a
/// path each, at most four listings on their way at once) on a channel bounded by count.
pub const MAX_ENTRIES: usize = 10_000;

/// A listing request's id, minted by the UI (a new one each time: a counter will do); the
/// core answers under it ([`BrowseEvent::Listed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListId(pub u64);

/// What a place holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RootKind {
    /// The network shares' folder: one folder per share, mounted when entered.
    Shares,
    /// The SD card's videos.
    Videos,
    /// The USB drives' folder: one folder per drive.
    Usb,
}

/// A place to look for media: a UI shows these first.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Root {
    pub kind: RootKind,
    pub path: PathBuf,
}

/// What an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A folder (a share in the shares' folder, a drive in the USB drives'): list it.
    Folder,
    /// A file with a video container's extension: open it.
    Video,
}

/// One entry of a listing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    /// The name to show: the file system's, with what isn't UTF-8 replaced (U+FFFD).
    pub name: String,
    /// Where it is, byte for byte as the file system names it: what to list or to open.
    pub path: PathBuf,
    pub kind: EntryKind,
}

impl Entry {
    /// The entry `name` in the folder `dir`.
    pub fn new(dir: &Path, name: &OsStr, kind: EntryKind) -> Entry {
        Entry {
            name: name.to_string_lossy().into_owned(),
            path: dir.join(name),
            kind,
        }
    }
}

/// A folder's entries, at most [`MAX_ENTRIES`], in the order the core gave them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Listing {
    entries: Vec<Entry>,
    truncated: bool,
}

impl Listing {
    /// `entries`, of a folder that held more when `truncated` (the core stopped reading it);
    /// past [`MAX_ENTRIES`] they are cut here too, and the listing says so.
    pub fn new(mut entries: Vec<Entry>, truncated: bool) -> Listing {
        let cut = entries.len() > MAX_ENTRIES;
        entries.truncate(MAX_ENTRIES);
        Listing {
            entries,
            truncated: truncated || cut,
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether the folder held more entries than the listing carries: the core stopped reading
    /// it at [`MAX_ENTRIES`], so these are an arbitrary subset of its entries, put in order.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries, and whether there were more.
    pub fn into_parts(self) -> (Vec<Entry>, bool) {
        (self.entries, self.truncated)
    }
}

/// Takes at most [`MAX_ENTRIES`] and one more to know whether there were more (then
/// [`Listing::truncated`]): the rest of the iterator isn't consumed.
impl FromIterator<Entry> for Listing {
    fn from_iter<I: IntoIterator<Item = Entry>>(iter: I) -> Listing {
        let mut iter = iter.into_iter();
        let entries: Vec<Entry> = iter.by_ref().take(MAX_ENTRIES).collect();
        let truncated = iter.next().is_some();
        Listing { entries, truncated }
    }
}

/// What a folder is to the core: where it is decides what a failure means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// What `dir` is, the network shares' folder being `shares` (the place of kind
    /// [`RootKind::Shares`]): the core's own rule, which tern-host's tests hold this to. The
    /// boundary words a listing it refuses with it ([`crate::ui`]).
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
/// The folder's path goes beside it ([`BrowseEvent::Listed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListError {
    pub place: Place,
    pub kind: ListErrorKind,
}

/// What went wrong in a listing: the file system's failures first, then the core's lister's,
/// then the link's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListErrorKind {
    /// The shares' folder holds no share: none is set up.
    NoShares,
    /// The folder isn't there (`ENOENT`): a place whose folder doesn't exist (no share set
    /// up, no USB drive), or a folder gone since its parent was listed.
    NotFound,
    /// The share isn't mounted on its folder: its mount failed, there or in a folder below.
    NotMounted,
    /// The server can't be reached, or didn't answer in the kernel's time (`ETIMEDOUT`,
    /// `EHOSTUNREACH`, `ENETUNREACH`, `ECONNREFUSED`, …).
    Unreachable { errno: i32 },
    /// Not allowed to read it (`EACCES`, `EPERM`).
    Permission { errno: i32 },
    /// Not a folder (`ENOTDIR`).
    NotADirectory,
    /// Any other error the system gave (`EIO`, `ESTALE`, …).
    Other { errno: i32 },
    /// No answer within the core's deadline, `after`.
    TimedOut { after: Duration },
    /// Asked again while its last listing, past its deadline, still has no answer.
    StillWaiting,
    /// As many listings as may run at once (`waiting`) still wait for an answer.
    Busy { waiting: usize },
    /// The core couldn't start a thread to list it (`errno`).
    NoThread { errno: i32 },
    /// The core never saw the request: [`crate::ui::REQUESTS`] of the UI's requests were
    /// waiting for it already (more asked at once than it takes between two passes, or a loop
    /// that isn't taking them), and the link refused it. Nothing was listed; ask again
    /// ([`crate::playback::Refusal::Backlog`]).
    Backlog,
}

/// Linux's numbers for the two kinds that carry none (asm-generic/errno-base.h, the same on
/// every architecture); tern-host's tests hold them to libc's.
const ENOENT: i32 = 2;
const ENOTDIR: i32 = 20;

impl ListErrorKind {
    /// The system's error number behind it, if there is one: for a UI that words it as the
    /// system does (`std::io::Error::from_raw_os_error`).
    pub fn errno(&self) -> Option<i32> {
        match *self {
            ListErrorKind::NotFound => Some(ENOENT),
            ListErrorKind::NotADirectory => Some(ENOTDIR),
            ListErrorKind::Unreachable { errno }
            | ListErrorKind::Permission { errno }
            | ListErrorKind::Other { errno }
            | ListErrorKind::NoThread { errno } => Some(errno),
            ListErrorKind::NoShares
            | ListErrorKind::NotMounted
            | ListErrorKind::TimedOut { .. }
            | ListErrorKind::StillWaiting
            | ListErrorKind::Busy { .. }
            | ListErrorKind::Backlog => None,
        }
    }
}

/// What a UI asks of browsing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BrowseRequest {
    /// List `dir` (a place's path or an entry's), answered under `id` ([`BrowseEvent::Listed`];
    /// how often and which answer is final: the module's comment).
    List { id: ListId, dir: PathBuf },
}

/// What browsing tells a UI.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BrowseEvent {
    /// An answer to the [`BrowseRequest::List`] of `id`, for its folder `dir`.
    Listed {
        id: ListId,
        dir: PathBuf,
        listing: Result<Listing, ListError>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    fn video(i: usize) -> Entry {
        Entry::new(
            Path::new("/storage/videos"),
            OsStr::new(&format!("Episode {i}.mkv")),
            EntryKind::Video,
        )
    }

    #[test]
    fn a_listing_carries_at_most_the_cap_and_says_when_it_cut() {
        let empty = Listing::new(Vec::new(), false);
        assert!(empty.is_empty() && !empty.truncated());
        let full = Listing::new((0..MAX_ENTRIES).map(video).collect(), false);
        assert_eq!(full.len(), MAX_ENTRIES);
        assert!(!full.truncated(), "exactly the cap: nothing left out");
        // the core stopped reading the folder: it says so, whatever the count
        let cut = Listing::new((0..MAX_ENTRIES).map(video).collect(), true);
        assert_eq!((cut.len(), cut.truncated()), (MAX_ENTRIES, true));
        let few_of_more = Listing::new((0..3).map(video).collect(), true);
        assert_eq!((few_of_more.len(), few_of_more.truncated()), (3, true));
        // more than the cap is cut here too, and says so
        let more = Listing::new((0..MAX_ENTRIES + 1).map(video).collect(), false);
        assert_eq!(more.len(), MAX_ENTRIES);
        assert!(more.truncated());
        assert_eq!(more.entries()[0], video(0));
        assert_eq!(more.entries()[MAX_ENTRIES - 1], video(MAX_ENTRIES - 1));
        assert_eq!(more, cut);
        let (entries, truncated) = more.clone().into_parts();
        assert_eq!((entries.len(), truncated), (MAX_ENTRIES, true));
    }

    #[test]
    fn a_listing_from_an_iterator_takes_only_one_past_the_cap() {
        let mut made = 0;
        let listing: Listing = (0..3 * MAX_ENTRIES)
            .map(|i| {
                made += 1;
                video(i)
            })
            .collect();
        assert_eq!(made, MAX_ENTRIES + 1, "the rest is never made");
        assert!(listing.truncated());
        assert_eq!(
            listing,
            Listing::new((0..MAX_ENTRIES).map(video).collect(), true)
        );
        let few: Listing = (0..3).map(video).collect();
        assert_eq!((few.len(), few.truncated()), (3, false));
    }

    #[test]
    fn an_entry_keeps_its_name_s_bytes_in_its_path() {
        // "caf\xe9.mkv": Latin-1, not UTF-8
        let name = OsString::from_vec(b"caf\xe9.mkv".to_vec());
        let e = Entry::new(Path::new("/storage/videos/Films"), &name, EntryKind::Video);
        assert_eq!(e.name, "caf\u{fffd}.mkv", "shown with the replacement");
        assert_eq!(
            e.path.as_os_str().as_bytes(),
            b"/storage/videos/Films/caf\xe9.mkv",
            "opened byte for byte"
        );
        let plain = Entry::new(Path::new("/x"), OsStr::new("Films"), EntryKind::Folder);
        assert_eq!(
            (plain.name.as_str(), plain.path.as_path()),
            ("Films", Path::new("/x/Films"))
        );
    }

    #[test]
    fn a_folder_s_place_is_where_it_is_against_the_shares() {
        let shares = Path::new("/storage/network");
        for (dir, place) in [
            ("/storage/network", Place::Shares),
            ("/storage/network/films", Place::Share),
            ("/storage/network/films/2024", Place::InShare),
            ("/storage/videos", Place::Local),
            ("/storage/networks", Place::Local),
            ("/", Place::Local),
        ] {
            assert_eq!(Place::of(Path::new(dir), shares), place, "{dir}");
        }
    }

    #[test]
    fn the_failures_with_a_number_give_it() {
        assert_eq!(ListErrorKind::NotFound.errno(), Some(ENOENT));
        assert_eq!(ListErrorKind::NotADirectory.errno(), Some(ENOTDIR));
        for errno in [1, 5, 113] {
            assert_eq!(ListErrorKind::Unreachable { errno }.errno(), Some(errno));
            assert_eq!(ListErrorKind::Permission { errno }.errno(), Some(errno));
            assert_eq!(ListErrorKind::Other { errno }.errno(), Some(errno));
            assert_eq!(ListErrorKind::NoThread { errno }.errno(), Some(errno));
        }
        for kind in [
            ListErrorKind::NoShares,
            ListErrorKind::NotMounted,
            ListErrorKind::TimedOut {
                after: Duration::from_secs(10),
            },
            ListErrorKind::StillWaiting,
            ListErrorKind::Busy { waiting: 4 },
            ListErrorKind::Backlog,
        ] {
            assert_eq!(kind.errno(), None, "{kind:?}");
        }
    }
}
