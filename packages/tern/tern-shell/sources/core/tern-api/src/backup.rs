// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Backups (docs/decisions/0023-weekly-backup.md; the user, 2026-12-31): what the box holds
//! that the internet couldn't give again, copied once a week ([`EVERY`]), the last [`KEEP`]
//! kept, restored part by part ([`Part`]). Pictures, titles' details and ratings are never in
//! one: they are fetched again.
//!
//! The core makes them by itself, on the box's own storage, and one when the user asks
//! ([`BackupRequest::Make`]), which counts as any other: the oldest goes for it, and the next
//! weekly one is [`EVERY`] after it. None is made in place of a good one from a library that
//! lost what it had ([`Held`]).
//!
//! # Asking and being answered
//!
//! A UI asks with a [`BackupRequest`] under an id of its own minting ([`BackupId`]). Each is
//! answered once, under its id:
//! - [`BackupRequest::List`] by [`BackupEvent::Listed`]: the backups kept, the newest first,
//!   each part read and checked now ([`PartState`]).
//! - [`BackupRequest::Look`] by [`BackupEvent::Looked`]: what restoring [`Part::Watched`]
//!   would do to the library as it is; nothing is changed.
//! - [`BackupRequest::Restore`] by [`BackupEvent::Restored`]: each part asked for restored in
//!   turn, and how each went; one that fails is as it was, and the others are still restored.
//!   Refused [`BackupError::Busy`] while a file is open. What changed is told as ever (the
//!   settings', the sources' and the library's own events).
//! - [`BackupRequest::Make`] by [`BackupEvent::Made`]: one made now, however old the newest
//!   is, once it was read back from the card; or why not, and those kept stay. One at a time:
//!   [`BackupError::Busy`] while one asked for is being made, too.
//!
//! [`BackupEvent::Changed`] says the list changed (a backup was made, or held back).
//!
//! # Restoring
//!
//! - [`Part::Watched`]: every title the backup knew is as it was then: watched, not watched,
//!   or left part way. A title added since keeps its own. One that isn't in the library any
//!   more isn't brought back; its marks wait, and are its own again if it returns (a
//!   backup holds those that waited when it was made, too).
//! - [`Part::Settings`]: every setting as it was, the keys and the accounts among them. What
//!   the box is (`setup.done`, what it learnt of the TV) stays.
//! - [`Part::Sources`]: the list of media sources and their passwords, in place of today's.
//! - [`Part::WireGuard`]: the config; a restore switches it on when it was on, never off.
//! - [`Part::Library`]: the artwork the user picked, when each file was added, what a folder
//!   was said to hold, and the titles asked for.
//!
//! SSH's password and keys are in no backup.

use std::time::Duration;

/// The backups' fake, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// How often a backup is made.
pub const EVERY: Duration = Duration::from_secs(7 * 24 * 3600);
/// How many are kept.
pub const KEEP: usize = 2;

/// A backup request's id, minted by the UI; the core answers under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BackupId(pub u64);

/// Which backup: when it was made, in seconds since 1970 (UTC).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BackupAt(pub u64);

/// What can be restored by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    /// What was watched, how often and when, and where each title was left.
    Watched,
    /// The settings, the keys and the accounts.
    Settings,
    /// The media sources and their passwords.
    Sources,
    /// WireGuard's config.
    WireGuard,
    /// The user's choices in the library: artwork picked, dates added, folders' kinds, titles
    /// asked for.
    Library,
}

impl Part {
    pub const ALL: [Part; 5] = [
        Part::Watched,
        Part::Settings,
        Part::Sources,
        Part::WireGuard,
        Part::Library,
    ];
}

/// A part of a backup, as it reads now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartState {
    /// Whole. `entries`: the titles with marks, the settings set, the sources, 1 for
    /// WireGuard's config, the library's choices (dates added not counted).
    Ready { entries: u32 },
    /// There was nothing of it when the backup was made: nothing to restore.
    Empty,
    /// It doesn't read as it was written: it can't be restored. The other parts can.
    Damaged,
}

/// A backup kept.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Backup {
    pub at: BackupAt,
    /// Every part, in [`Part::ALL`]'s order.
    pub parts: Vec<(Part, PartState)>,
}

/// Why a backup that is due wasn't made: those kept stay, and it is tried again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Held {
    /// The library's database is damaged (`crate::library::LibraryRequest::RepairStore`).
    StoreDamaged,
    /// Nothing is marked in the library, but a backup kept has marks: they were lost.
    NoMarks,
    /// It couldn't be written, or didn't read back as written.
    Failed,
}

/// The backups, as they stand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Backups {
    /// The newest first: [`KEEP`] at most, or more while files copied onto the box wait for the
    /// next backup, which leaves [`KEEP`].
    pub kept: Vec<Backup>,
    /// Why the one that is due wasn't made; none before it was tried since the start.
    pub held: Option<Held>,
}

/// What restoring [`Part::Watched`] does, in titles (films and episodes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Marks {
    /// Those whose marks change.
    pub changed: u32,
    /// Those marked in the backup that aren't in the library now: their marks wait.
    pub gone: u32,
    /// Those marked now that the backup didn't know (added since): theirs stay.
    pub since: u32,
}

/// How a part's restoring went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PartDone {
    Restored,
    /// Restored; some of it is taken at the program's next start.
    AtNextStart,
    /// It couldn't be: as it was before.
    Failed,
}

/// What a restore did.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Restored {
    /// Each part asked for, in [`Part::ALL`]'s order.
    pub parts: Vec<(Part, PartDone)>,
    /// What [`Part::Watched`] did, when it was restored.
    pub marks: Option<Marks>,
}

/// Why a request has no other answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackupError {
    /// A file is open, or another restore, the database's repair or the program's end is under
    /// way.
    Busy,
    /// No such backup is kept any more, or a part asked for isn't [`PartState::Ready`].
    NotThere,
    /// The library can't be opened or its database failed.
    Store,
    /// The backups can't be read on this box.
    Unavailable,
    /// The core never saw the request: ask again (`crate::ui::REQUESTS` waited already).
    Backlog,
    /// None is made now ([`BackupRequest::Make`]): what holds the weekly one back holds this
    /// one back too.
    Held(Held),
    /// None is made now: the library's folders are being read; ask again once they are.
    Scanning,
    /// None is made now: the box doesn't know the time yet, by which backups are told apart.
    NoClock,
}

/// What a UI asks about the backups. Each is answered once, under its id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BackupRequest {
    List {
        id: BackupId,
    },
    Look {
        id: BackupId,
        backup: BackupAt,
    },
    /// `parts`: at least one, each once.
    Restore {
        id: BackupId,
        backup: BackupAt,
        parts: Vec<Part>,
    },
    /// A backup now.
    Make {
        id: BackupId,
    },
}

impl BackupRequest {
    pub fn id(&self) -> BackupId {
        match self {
            BackupRequest::List { id }
            | BackupRequest::Look { id, .. }
            | BackupRequest::Restore { id, .. }
            | BackupRequest::Make { id } => *id,
        }
    }

    /// The answer that says why there is no other.
    pub fn refused(&self, error: BackupError) -> BackupEvent {
        match self {
            BackupRequest::List { id } => BackupEvent::Listed {
                id: *id,
                backups: Err(error),
            },
            BackupRequest::Look { id, .. } => BackupEvent::Looked {
                id: *id,
                marks: Err(error),
            },
            BackupRequest::Restore { id, .. } => BackupEvent::Restored {
                id: *id,
                done: Err(error),
            },
            BackupRequest::Make { id } => BackupEvent::Made {
                id: *id,
                made: Err(error),
            },
        }
    }
}

/// What the core says about the backups.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BackupEvent {
    Listed {
        id: BackupId,
        backups: Result<Backups, BackupError>,
    },
    Looked {
        id: BackupId,
        marks: Result<Marks, BackupError>,
    },
    Restored {
        id: BackupId,
        done: Result<Restored, BackupError>,
    },
    /// The one asked for is on the card and reads ([`BackupEvent::Changed`] comes too).
    Made {
        id: BackupId,
        made: Result<BackupAt, BackupError>,
    },
    /// A backup was made or held back: ask for the list again.
    Changed,
}
