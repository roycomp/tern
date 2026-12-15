// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library (docs/decisions/0013-the-library.md, step 1: the library from names alone):
//! films and episodes as the core recognised them from the files' names, with the user's
//! state, in rows and a full list per kind; a library item played by its id; the user's marks;
//! the scan and what it found, in counts.
//!
//! # Asking and being answered
//!
//! - A row ([`LibraryRequest::Row`]) or the full list ([`LibraryRequest::All`]) is asked under
//!   a [`QueryId`] the UI mints (a new one each time: a counter will do) and answered once,
//!   [`LibraryEvent::Row`] or [`LibraryEvent::All`] with that id: the items, or why there are
//!   none ([`LibraryError`]). The rows and sorts that need what later steps fetch answer
//!   [`LibraryError::NotYet`] with what they wait for.
//! - The core says when what it answered has changed: [`LibraryEvent::RowChanged`] (a row of a
//!   kind: ask it again), [`LibraryEvent::ListChanged`] (the full list of a kind) and
//!   [`LibraryEvent::Item`] (one item's state, as it is now: a UI may update it in place).
//! - [`LibraryRequest::Play`] plays an item: the core finds its file and opens it as a playback
//!   session under the UI's [`SessionId`], as a `PlaybackRequest::Open` would, at the item's
//!   resume point less [`RESUME_BACK`]; the session's events follow as for any `Open`
//!   (`crate::playback`'s comment), a seek to the resume point among them (its `Seeking` and
//!   `Seeked`, which no `SeekBy` asked). A UI never handles a library item's path. Refused,
//!   it is answered [`LibraryEvent::Refused`] (no session begins): an item the core doesn't
//!   know or whose file is missing, or the playback refusal an `Open` would get
//!   ([`LibraryError::Playback`]). A playback request for the session may follow the `Play` at
//!   once, as after an `Open`. Rarely, for an item the core hasn't answered in this run (an id
//!   kept from elsewhere), the core looks the item up first: its `Opening` comes once found,
//!   and the playback requests for the session asked meanwhile are carried out after it, in
//!   order (refused `NotCurrent` if it doesn't open). A file opened meanwhile goes first: the
//!   `Play` is then refused `Playback(NotCurrent)`.
//! - [`LibraryRequest::SetWatched`] and [`LibraryRequest::ClearResume`] are answered with the
//!   item as it is then ([`LibraryEvent::Item`]), and the rows they change are said to have
//!   changed; or refused.
//! - [`LibraryRequest::Scan`] scans every place now (the Power menu's "Update library"): the
//!   scan's counts come as [`LibraryEvent::Scanning`] while it runs (merged while they wait:
//!   only the latest matters) and [`LibraryEvent::Scanned`] once it has been through every
//!   place; a `Scan` while one runs is that scan. The core also scans on its own: at start,
//!   once a day, and a place that was offline again after a while. Each scan's changes are
//!   said as rows and lists changed.
//! - [`LibraryRequest::Places`] lists the places the library scans, with what each holds;
//!   [`LibraryRequest::SetPlace`] says outright what a place holds (its files are recognised
//!   again at the next scan, which the core starts at once).
//!
//! # What the core records
//!
//! For every file played (through the library or the browser), the core keeps where it
//! stopped: at a pause, at a stop (the UI's, the TV's policies'), every [`SAVE_EVERY`] of
//! playback, and at the end. A file is watched once played past [`WATCHED_SHARE`] of it (or,
//! for a file longer than [`WATCHED_LAST_ABOVE`], into its last [`WATCHED_LAST`], whichever
//! comes first), or to its end; a watched file has no resume point. A position in the first
//! [`NO_RESUME_BEFORE`] leaves none either, nor does any position in a file shorter than
//! [`RESUME_FROM_LENGTH`] ([`Recording::of`]); but only a stop the user asked of the file (a
//! `Stop`, another file opened) takes a resume point away so: the records while it plays and
//! the ends it didn't ask (a failure, the TV's policies, the display mode gone) keep the one it
//! had ([`Recording::at`]). A new resume point of a watched file (played again, stopped part of
//! the way) takes its watched mark away: it is being watched again.

use std::path::PathBuf;
use std::time::Duration;

use crate::playback::{End, Refusal, SessionId};

/// The fake library, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// A row's or a list's request id, minted by the UI; the answer carries it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QueryId(pub u64);

/// A library item: one file. Stable while the core runs and across its restarts: the same
/// file keeps its id through rescans, and through a move or rename within its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

/// A place the library scans (a share, the SD card's videos, a USB drive).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlaceId(pub u64);

/// Which shelf: films, or TV (episodes). A file not recognised goes where its place says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Films,
    Shows,
}

/// The rows, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    /// Files started and not finished, the last played first.
    Resume,
    /// The files added last.
    RecentlyAdded,
    /// The best rated of the last 12 months: [`NotYet::Ratings`] until ratings come.
    TopOfYear,
    /// TV: the episode to resume, or the next of a series: [`NotYet::Episodes`] until
    /// seasons and episodes come.
    Continue,
}

/// The full list's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sort {
    /// By title (without regard to case; a show's episodes in order), then year.
    Title,
    /// The newest first; those without a year last.
    Year,
    /// The files added last first.
    DateAdded,
    /// [`NotYet::Ratings`] until ratings come.
    Rating,
    /// [`NotYet::Details`] until the titles' details come.
    Runtime,
}

/// What an item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Film,
    Episode,
    /// Not recognised: shown under its file's name.
    Unknown,
}

/// A day (an episode's air date, as its file names it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

/// What an item is called, in parts, for a UI to word.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Title {
    /// A film: its title, and the edition and part a file may be ("Director's Cut", part 2).
    Film {
        title: String,
        edition: Option<String>,
        part: Option<u8>,
    },
    /// An episode: its show, its season and number(s) when the name says (several for a
    /// multi-episode file; none for a dated one), the title its name hints at, its air date
    /// for a dated episode.
    Episode {
        show: String,
        season: Option<u16>,
        episodes: Vec<u16>,
        hint: Option<String>,
        aired: Option<Date>,
    },
    /// Not recognised: the file's name without its extension.
    Unknown { name: String },
}

/// The user's state of an item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct UserState {
    /// Where it resumes (where it stopped; playing starts [`RESUME_BACK`] before); none: from
    /// the start.
    pub resume: Option<Duration>,
    /// Its length, once it has been played (none before: a later step knows it from the
    /// title's details).
    pub duration: Option<Duration>,
    pub watched: bool,
}

/// A picture's handle, for a later step (none yet: no item has artwork).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArtworkId(pub u64);

/// An item's pictures (a later step's; none yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Artwork {
    pub id: ArtworkId,
}

/// One item of a row or a list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Item {
    pub id: ItemId,
    pub title: Title,
    /// A film's year, or its show's.
    pub year: Option<u16>,
    pub state: UserState,
    /// None yet (step 2 brings pictures).
    pub artwork: Option<Artwork>,
}

impl Item {
    /// What it is: a film, an episode, or unknown.
    pub fn kind(&self) -> ItemKind {
        match self.title {
            Title::Film { .. } => ItemKind::Film,
            Title::Episode { .. } => ItemKind::Episode,
            Title::Unknown { .. } => ItemKind::Unknown,
        }
    }
}

/// The full list as answered: at most [`MAX_ITEMS`], and whether there were more.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct List {
    pub items: Vec<Item>,
    /// More than [`MAX_ITEMS`]: the list stops there.
    pub truncated: bool,
}

/// What a later step brings, that a row or a sort waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotYet {
    /// Ratings (step 3).
    Ratings,
    /// The titles' details, a runtime among them (step 2).
    Details,
    /// A show's seasons and episodes (step 4).
    Episodes,
}

/// Why a library request has no answer but this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryError {
    /// Not yet: a later step brings what it needs.
    NotYet(NotYet),
    /// The core has no library: its store couldn't be opened (no SQLite, the card not
    /// writable), or none is set up (a test's core).
    NoLibrary,
    /// The store failed on it (SQLite's result code).
    Store { code: i32 },
    /// Too many library requests wait for the store; ask again.
    Busy,
    /// No item has this id.
    NoSuchItem,
    /// The item's file is missing (its place offline, or the file gone since the last scan).
    Missing,
    /// The `Open` the `Play` became was refused, as a `PlaybackRequest::Open` would be.
    Playback(Refusal),
    /// The core never saw the request: [`crate::ui::REQUESTS`] waited already. Ask again
    /// (the same in every area: [`crate::playback::Refusal::Backlog`]).
    Backlog,
}

/// What a place holds, as the user says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceSetting {
    /// By its content: each file as recognised; one not recognised under what the place
    /// mostly holds.
    Auto,
    Films,
    Shows,
}

/// A place the library scans.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PlaceInfo {
    pub id: PlaceId,
    /// Its folder on the box (the last part names it: the share's, the drive's).
    pub root: PathBuf,
    pub setting: PlaceSetting,
    /// What its files mostly are, by its last whole scan; none: neither, or not scanned yet.
    pub holds: Option<Kind>,
    /// Its files there now.
    pub files: u64,
}

/// A scan's counts so far (or in all, once done), across every place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScanCounts {
    /// Places to scan in this round, and done (scanned, or offline).
    pub places: u32,
    pub places_done: u32,
    /// Places that couldn't be listed (a share offline, a drive gone): tried again later.
    pub offline: u32,
    pub folders: u64,
    /// Video files found.
    pub files: u64,
    pub new: u64,
    pub changed: u64,
    pub moved: u64,
    pub missing: u64,
}

/// What a UI asks of the library.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LibraryRequest {
    /// A row of a kind, at most `limit` items (a UI asks 50; [`MAX_ROW`] at most).
    Row {
        id: QueryId,
        row: Row,
        kind: Kind,
        limit: u16,
    },
    /// Every item of a kind, in an order.
    All { id: QueryId, kind: Kind, sort: Sort },
    /// Play the item, as a new playback session (the module's comment).
    Play { session: SessionId, item: ItemId },
    /// Mark the item watched (its resume point goes) or not.
    SetWatched { item: ItemId, watched: bool },
    /// The item starts from the beginning next time.
    ClearResume { item: ItemId },
    /// Scan every place now.
    Scan,
    /// The places, with what each holds.
    Places { id: QueryId },
    /// Says what a place holds.
    SetPlace {
        place: PlaceId,
        setting: PlaceSetting,
    },
}

/// What the library tells a UI.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LibraryEvent {
    /// The answer to [`LibraryRequest::Row`].
    Row {
        id: QueryId,
        row: Row,
        kind: Kind,
        items: Result<Vec<Item>, LibraryError>,
    },
    /// The answer to [`LibraryRequest::All`].
    All {
        id: QueryId,
        kind: Kind,
        sort: Sort,
        list: Result<List, LibraryError>,
    },
    /// The answer to [`LibraryRequest::Places`].
    Places {
        id: QueryId,
        places: Result<Vec<PlaceInfo>, LibraryError>,
    },
    /// The answer to [`LibraryRequest::SetPlace`]: the place as it is now.
    Place { place: PlaceInfo },
    /// An item as it is now: the answer to a mark, or its state changed as it played.
    Item { item: Item },
    /// A row of a kind changed: ask it again to show it.
    RowChanged { row: Row, kind: Kind },
    /// The full list of a kind changed (files came, went, or were recognised again).
    ListChanged { kind: Kind },
    /// A scan runs: its counts so far.
    Scanning { counts: ScanCounts },
    /// A scan has been through every place: its counts.
    Scanned { counts: ScanCounts },
    /// A request not carried out, and why.
    Refused {
        request: LibraryRequest,
        refusal: LibraryError,
    },
}

/// The most items a row carries, whatever its `limit`.
pub const MAX_ROW: u16 = 200;
/// The most items the full list carries ([`List::truncated`] beyond).
pub const MAX_ITEMS: usize = 10_000;
/// An item plays from this much before its resume point (to find the thread again).
pub const RESUME_BACK: Duration = Duration::from_secs(5);
/// The core records where a playing file is this often.
pub const SAVE_EVERY: Duration = Duration::from_secs(30);
/// A file played past this share of it (in percent) is watched...
pub const WATCHED_SHARE: u32 = 90;
/// ...or, if it is longer than [`WATCHED_LAST_ABOVE`], into its last this much, whichever
/// comes first.
pub const WATCHED_LAST: Duration = Duration::from_secs(180);
/// Only a file longer than this is watched by [`WATCHED_LAST`] (in a short one the last 3
/// minutes are much of it).
pub const WATCHED_LAST_ABOVE: Duration = Duration::from_secs(20 * 60);
/// A position before this leaves no resume point.
pub const NO_RESUME_BEFORE: Duration = Duration::from_secs(60);
/// A file shorter than this has no resume point at all (it plays from its start again).
pub const RESUME_FROM_LENGTH: Duration = Duration::from_secs(5 * 60);

/// What the core records for a file stopped at a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Recording {
    /// Where to resume.
    Resume(Duration),
    /// In its first minute: no resume point (any there was goes).
    NoResume,
    /// Watched: no resume point, one more play.
    Watched,
}

impl Recording {
    /// The core's rule (the module's comment) for `position` of a file of `duration` (none, or
    /// zero, when the file doesn't say: never watched by position then, and resumable by its
    /// position alone).
    pub fn of(position: Duration, duration: Option<Duration>) -> Recording {
        if let Some(d) = duration.filter(|d| !d.is_zero()) {
            if position >= watched_from(d) {
                return Recording::Watched;
            }
            if d < RESUME_FROM_LENGTH {
                return Recording::NoResume;
            }
        }
        if position < NO_RESUME_BEFORE {
            Recording::NoResume
        } else {
            Recording::Resume(position)
        }
    }
}

impl Recording {
    /// What the core records (the module's comment) at a record while the file plays (`end`
    /// none: a pause, every [`SAVE_EVERY`]) or at its `end`, for `position` of a file of
    /// `duration`: [`Recording::of`], except that only a stop the user asked records
    /// [`Recording::NoResume`] (none else: nothing is recorded).
    pub fn at(end: Option<End>, position: Duration, duration: Option<Duration>) -> Option<Self> {
        let user_stop = match end {
            Some(End::Finished) => return Some(Recording::Watched),
            Some(End::Stopped | End::Replaced) => true,
            Some(End::TvStandby | End::SourceLost | End::ModeGone | End::Failed(_)) | None => false,
        };
        match Recording::of(position, duration) {
            Recording::NoResume if !user_stop => None,
            r => Some(r),
        }
    }
}

/// Where a file of `duration` counts as watched: [`WATCHED_SHARE`] of it, or, for a file
/// longer than [`WATCHED_LAST_ABOVE`], its last [`WATCHED_LAST`] if that comes first.
pub fn watched_from(duration: Duration) -> Duration {
    let share = duration * WATCHED_SHARE / 100;
    if duration > WATCHED_LAST_ABOVE {
        share.min(duration.saturating_sub(WATCHED_LAST))
    } else {
        share
    }
}

/// Where a file resumed at `resume` starts playing.
pub fn start_at(resume: Duration) -> Duration {
    resume.saturating_sub(RESUME_BACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recording_rule() {
        let film = Some(Duration::from_secs(7200));
        let s = Duration::from_secs;
        // 90 % of two hours is 6480 s, before its last 3 minutes (7020 s)
        assert_eq!(watched_from(s(7200)), s(6480));
        // 25 minutes (longer than 20): its last 3 minutes (1320 s) come before 90 % (1350 s)
        assert_eq!(watched_from(s(1500)), s(1320));
        // 20 minutes exactly, or ten: 90 % only, whatever the last 3 minutes say
        assert_eq!(watched_from(s(1200)), s(1080));
        assert_eq!(watched_from(s(1201)), s(1021));
        assert_eq!(watched_from(s(600)), s(540));
        // two minutes: 90 % still, not watched from the start
        assert_eq!(watched_from(s(120)), s(108));
        assert_eq!(Recording::of(s(30), film), Recording::NoResume);
        assert_eq!(Recording::of(s(59), film), Recording::NoResume);
        assert_eq!(Recording::of(s(60), film), Recording::Resume(s(60)));
        assert_eq!(Recording::of(s(6479), film), Recording::Resume(s(6479)));
        assert_eq!(Recording::of(s(6480), film), Recording::Watched);
        // ten minutes: 430 s is in its last 3 minutes, but it's no longer than 20: resumable
        assert_eq!(
            Recording::of(s(430), Some(s(600))),
            Recording::Resume(s(430))
        );
        assert_eq!(Recording::of(s(540), Some(s(600))), Recording::Watched);
        assert_eq!(Recording::of(s(1330), Some(s(1500))), Recording::Watched);
        // shorter than 5 minutes: never a resume point, watched at 90 %
        assert_eq!(Recording::of(s(200), Some(s(299))), Recording::NoResume);
        assert_eq!(Recording::of(s(270), Some(s(299))), Recording::Watched);
        assert_eq!(Recording::of(s(10), Some(s(100))), Recording::NoResume);
        // five minutes exactly: resumable past the first minute
        assert_eq!(
            Recording::of(s(200), Some(s(300))),
            Recording::Resume(s(200))
        );
        // no duration: never watched by its position
        assert_eq!(Recording::of(s(9000), None), Recording::Resume(s(9000)));
        assert_eq!(
            Recording::of(s(9000), Some(Duration::ZERO)),
            Recording::Resume(s(9000))
        );
        // at a record or an end: a resume point goes only at a stop the user asked
        let early = s(30);
        assert_eq!(Recording::at(None, early, film), None);
        assert_eq!(
            Recording::at(Some(End::Stopped), early, film),
            Some(Recording::NoResume)
        );
        assert_eq!(
            Recording::at(Some(End::Replaced), early, film),
            Some(Recording::NoResume)
        );
        let failed = End::Failed(crate::playback::Failure {
            kind: crate::playback::FailureKind::Unreadable,
            errno: Some(5),
        });
        for end in [End::TvStandby, End::SourceLost, End::ModeGone, failed] {
            assert_eq!(Recording::at(Some(end), early, film), None, "{end:?}");
            assert_eq!(
                Recording::at(Some(end), s(900), film),
                Some(Recording::Resume(s(900)))
            );
            assert_eq!(
                Recording::at(Some(end), s(7000), film),
                Some(Recording::Watched)
            );
        }
        assert_eq!(
            Recording::at(Some(End::Finished), early, film),
            Some(Recording::Watched)
        );
        assert_eq!(
            Recording::at(None, s(900), film),
            Some(Recording::Resume(s(900)))
        );
        assert_eq!(start_at(s(600)), s(595));
        assert_eq!(start_at(s(3)), Duration::ZERO);
    }

    #[test]
    fn an_item_says_its_kind() {
        let item = |title| Item {
            id: ItemId(1),
            title,
            year: None,
            state: UserState::default(),
            artwork: None,
        };
        let film = item(Title::Film {
            title: "Ten Lanterns".into(),
            edition: None,
            part: None,
        });
        assert_eq!(film.kind(), ItemKind::Film);
        let episode = item(Title::Episode {
            show: "Harbour Lights".into(),
            season: Some(1),
            episodes: vec![2],
            hint: None,
            aired: None,
        });
        assert_eq!(episode.kind(), ItemKind::Episode);
        assert_eq!(
            item(Title::Unknown { name: "x".into() }).kind(),
            ItemKind::Unknown
        );
    }
}
