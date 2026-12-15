// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Finding videos to play without a user: the places the core offers, listed through the API
//! one folder at a time, breadth first, until a few videos are found, a bound of listings is
//! reached or nothing is left to list. A listing says only names and kinds, not what a video
//! is: which one is 2160p HEVC is learnt by opening it (`crate::probe`).
//!
//! Nothing here is logged by path or name: the probe tells how many folders were listed, how
//! many failed and why (by kind), and how many videos were found.

use std::collections::VecDeque;
use std::path::PathBuf;

use tern_api::browse::{BrowseRequest, EntryKind, ListError, ListErrorKind, ListId, Listing, Root};

/// Videos to find before the walk stops.
pub const ENOUGH: usize = 6;
/// Folders listed at most.
pub const MAX_LISTINGS: u32 = 40;
/// Folders below a place listed at most this deep (a place is 0).
pub const MAX_DEPTH: u32 = 4;

#[derive(Debug, Default)]
pub struct Walk {
    /// Folders to list, with their depth.
    queue: VecDeque<(PathBuf, u32)>,
    /// The listing asked for and not answered yet: its id and its folder's depth.
    pending: Option<(ListId, u32)>,
    next_id: u64,
    listed: u32,
    failed: Vec<&'static str>,
    found: Vec<PathBuf>,
}

impl Walk {
    /// A walk over the places, in the order the core gives them.
    pub fn new(roots: &[Root]) -> Walk {
        Walk {
            queue: roots.iter().map(|r| (r.path.clone(), 0)).collect(),
            ..Walk::default()
        }
    }

    /// Whether it has stopped: enough videos, enough listings, or nothing left.
    pub fn finished(&self) -> bool {
        self.found.len() >= ENOUGH
            || (self.pending.is_none() && (self.queue.is_empty() || self.listed >= MAX_LISTINGS))
    }

    /// The next listing to ask for, if one is due (one at a time).
    pub fn next_request(&mut self) -> Option<BrowseRequest> {
        if self.pending.is_some() || self.finished() {
            return None;
        }
        let (dir, depth) = self.queue.pop_front()?;
        self.next_id += 1;
        let id = ListId(self.next_id);
        self.pending = Some((id, depth));
        self.listed += 1;
        Some(BrowseRequest::List { id, dir })
    }

    /// A listing's answer. Answers to other ids (a late one after a time-out) are ignored;
    /// a time-out counts as a failure and the walk goes on.
    pub fn on_listed(&mut self, id: ListId, listing: &Result<Listing, ListError>) {
        let Some((pending, depth)) = self.pending else {
            return;
        };
        if pending != id {
            return;
        }
        self.pending = None;
        match listing {
            Ok(l) => {
                for e in l.entries() {
                    match e.kind {
                        EntryKind::Video => self.found.push(e.path.clone()),
                        EntryKind::Folder if depth < MAX_DEPTH => {
                            self.queue.push_back((e.path.clone(), depth + 1));
                        }
                        EntryKind::Folder => {}
                    }
                }
            }
            Err(e) => self.failed.push(kind_name(e.kind)),
        }
    }

    pub fn found(&self) -> &[PathBuf] {
        &self.found
    }

    /// `N folders listed (M failed: kinds), K videos found`.
    pub fn summary(&self) -> String {
        let failed = if self.failed.is_empty() {
            String::new()
        } else {
            format!(
                " ({} failed: {})",
                self.failed.len(),
                self.failed.join(", ")
            )
        };
        format!(
            "{} folder{} listed{failed}, {} video{} found",
            self.listed,
            if self.listed == 1 { "" } else { "s" },
            self.found.len(),
            if self.found.len() == 1 { "" } else { "s" },
        )
    }
}

/// A listing failure's kind, as an identifier for the journal.
pub fn kind_name(kind: ListErrorKind) -> &'static str {
    match kind {
        ListErrorKind::NoShares => "NoShares",
        ListErrorKind::NotFound => "NotFound",
        ListErrorKind::NotMounted => "NotMounted",
        ListErrorKind::Unreachable { .. } => "Unreachable",
        ListErrorKind::Permission { .. } => "Permission",
        ListErrorKind::NotADirectory => "NotADirectory",
        ListErrorKind::Other { .. } => "Other",
        ListErrorKind::TimedOut { .. } => "TimedOut",
        ListErrorKind::StillWaiting => "StillWaiting",
        ListErrorKind::Busy { .. } => "Busy",
        ListErrorKind::NoThread { .. } => "NoThread",
        ListErrorKind::Backlog => "Backlog",
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use tern_api::BrowseEvent;
    use tern_api::CoreEvent;
    use tern_api::browse::Place;
    use tern_api::fake::FakeCore;

    use super::*;

    /// Feeds the walk's requests to the fake core and returns the answer for the folder.
    fn answer(walk: &mut Walk, core: &mut FakeCore, entries: &[(&str, EntryKind)]) {
        let Some(r) = walk.next_request() else {
            panic!("no request");
        };
        core.send(r.into());
        for e in core.answer(entries) {
            if let CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) = e {
                walk.on_listed(id, &listing);
            }
        }
    }

    #[test]
    fn it_walks_breadth_first_and_stops_at_enough() {
        let mut core = FakeCore::new();
        let mut w = Walk::new(&FakeCore::roots());
        // the shares' folder: two shares
        answer(
            &mut w,
            &mut core,
            &[("a", EntryKind::Folder), ("b", EntryKind::Folder)],
        );
        // the SD card: a film
        answer(&mut w, &mut core, &[("Film.mkv", EntryKind::Video)]);
        // USB: nothing there
        let r = w.next_request();
        let Some(BrowseRequest::List { id, .. }) = r else {
            panic!("no USB request");
        };
        let missing = Err(ListError {
            place: Place::Local,
            kind: ListErrorKind::NotFound,
        });
        w.on_listed(id, &missing);
        assert_eq!(w.found().len(), 1);
        // share a: five more
        let five: Vec<(String, EntryKind)> = (0..5)
            .map(|i| (format!("E{i}.mkv"), EntryKind::Video))
            .collect();
        let five: Vec<(&str, EntryKind)> = five.iter().map(|(n, k)| (n.as_str(), *k)).collect();
        answer(&mut w, &mut core, &five);
        assert!(w.finished());
        assert_eq!(w.next_request(), None);
        assert_eq!(w.found()[0], Path::new("/storage/videos/Film.mkv"));
        assert_eq!(
            w.summary(),
            "4 folders listed (1 failed: NotFound), 6 videos found"
        );
    }

    #[test]
    fn a_time_out_moves_on_and_its_late_answer_is_ignored() {
        let mut w = Walk::new(&FakeCore::roots()[..1]);
        let Some(BrowseRequest::List { id, .. }) = w.next_request() else {
            panic!("no request");
        };
        let late = Err(ListError {
            place: Place::Shares,
            kind: ListErrorKind::TimedOut {
                after: Duration::from_secs(5),
            },
        });
        w.on_listed(id, &late);
        assert!(w.finished(), "nothing left to list");
        // the late listing, under the same id: no longer waited for
        let listing: Listing = vec![].into_iter().collect();
        w.on_listed(id, &Ok(listing));
        assert!(w.found().is_empty());
        assert_eq!(
            w.summary(),
            "1 folder listed (1 failed: TimedOut), 0 videos found"
        );
    }

    #[test]
    fn it_lists_no_deeper_than_its_bound_and_no_more_than_its_count() {
        let mut core = FakeCore::new();
        let mut w = Walk::new(&FakeCore::roots()[1..2]);
        for _ in 0..=MAX_DEPTH {
            answer(&mut w, &mut core, &[("deeper", EntryKind::Folder)]);
        }
        assert!(w.finished(), "the folder at the bound's depth isn't listed");
        assert_eq!(w.listed, MAX_DEPTH + 1);
        let mut w = Walk::new(&FakeCore::roots()[1..2]);
        let many: Vec<(String, EntryKind)> = (0..100)
            .map(|i| (format!("f{i}"), EntryKind::Folder))
            .collect();
        let many: Vec<(&str, EntryKind)> = many.iter().map(|(n, k)| (n.as_str(), *k)).collect();
        answer(&mut w, &mut core, &many);
        while !w.finished() {
            answer(&mut w, &mut core, &[]);
        }
        assert_eq!(w.listed, MAX_LISTINGS);
    }
}
