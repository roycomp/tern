// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home's side of the core's library (`tern_api::library`): the rows of each shelf and the
//! full list asked under ids of Home's own, an answer kept only when it is the last asked for
//! what it answers (an older one, still on its way, is dropped), and asked again when the core
//! says it changed (`RowChanged`, after a scan) or was too busy to answer (`Busy`, `Backlog`:
//! again [`RETRY_AFTER`] later). What the answers mean to the screen is Home's (`crate::home`);
//! this only keeps the bookkeeping, and says what came ([`Update`]). A show's seasons and
//! episodes are asked the same way; the pictures are the picture store's (`crate::pictures`).
//! Nothing it says names a file or a folder: the library hands out items, never paths.

use std::collections::HashMap;
use std::time::Duration;

use tern_api::Request;
use tern_api::library::{
    Item, Kind, LibraryError, LibraryEvent, LibraryRequest, List, MatchProgress, QueryId, Row,
    ScanCounts, Season, ShowId, Sort,
};

pub mod words;

/// The items a row is asked for (the design's "about 50").
pub const ROW_LIMIT: u16 = 50;
/// The rows a shelf shows, top to bottom (an empty one, or one the core can't answer yet, is
/// left out).
pub const ROW_ORDER: [Row; 3] = [Row::Resume, Row::RecentlyAdded, Row::TopOfYear];

/// The rows of a shelf, top to bottom: TV's first is the core's Continue (one tile per
/// series: its episode in progress, or the next after the one watched last), the films'
/// their Resume.
pub fn row_order(kind: Kind) -> [Row; 3] {
    match kind {
        Kind::Films => ROW_ORDER,
        Kind::Shows => [Row::Continue, Row::RecentlyAdded, Row::TopOfYear],
    }
}
/// The shelves, in the tabs' order: Movies, TV.
pub const KINDS: [Kind; 2] = [Kind::Films, Kind::Shows];
/// A request the core was too busy for is asked again this much later.
pub const RETRY_AFTER: Duration = Duration::from_secs(1);

/// A shelf's index (Movies 0, TV 1).
pub fn shelf_of(kind: Kind) -> usize {
    match kind {
        Kind::Films => 0,
        Kind::Shows => 1,
    }
}

/// What a query was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Asked {
    Row(Kind, Row),
    All(Kind, Sort),
    /// A show's seasons and episodes.
    Episodes(ShowId),
}

impl Asked {
    fn request(self, id: QueryId) -> LibraryRequest {
        match self {
            Asked::Row(kind, row) => LibraryRequest::Row {
                id,
                row,
                kind,
                limit: ROW_LIMIT,
            },
            Asked::All(kind, sort) => LibraryRequest::All { id, kind, sort },
            Asked::Episodes(show) => LibraryRequest::Episodes { id, show },
        }
    }

    fn of(r: &LibraryRequest) -> Option<Asked> {
        match r {
            LibraryRequest::Row { row, kind, .. } => Some(Asked::Row(*kind, *row)),
            LibraryRequest::All { kind, sort, .. } => Some(Asked::All(*kind, *sort)),
            LibraryRequest::Episodes { show, .. } => Some(Asked::Episodes(*show)),
            LibraryRequest::Play { .. }
            | LibraryRequest::SetWatched { .. }
            | LibraryRequest::ClearResume { .. }
            | LibraryRequest::Remove { .. }
            | LibraryRequest::Artwork { .. }
            | LibraryRequest::SetArtwork { .. }
            | LibraryRequest::Scan
            | LibraryRequest::Places { .. }
            | LibraryRequest::SetPlace { .. }
            | LibraryRequest::Picture { .. }
            | LibraryRequest::Details { .. }
            | LibraryRequest::Explore { .. }
            | LibraryRequest::ExploreDetails { .. } => None,
        }
    }
}

/// What came from the library, for Home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// A row's items, or why there are none.
    Row {
        kind: Kind,
        row: Row,
        items: Result<Vec<Item>, LibraryError>,
    },
    /// The full list, or why there is none.
    All {
        kind: Kind,
        sort: Sort,
        list: Result<List, LibraryError>,
    },
    /// A show's seasons and episodes, or why there are none.
    Episodes {
        show: ShowId,
        seasons: Result<Vec<Season>, LibraryError>,
    },
    /// One item as it is now.
    Item(Item),
    /// A title's posters and backdrops to choose from, or why there are none.
    Artwork {
        item: tern_api::library::ItemId,
        choices: Result<tern_api::library::ArtworkChoices, LibraryError>,
    },
    /// A kind's full list changed: the full list, if open, is asked again.
    ListChanged(Kind),
    Scanning(ScanCounts),
    Scanned(ScanCounts),
    /// Where matching with TMDB stands (the debug overlay's).
    Matching(MatchProgress),
    /// A request of Home's own the core didn't carry out (a play, a scan).
    Refused {
        request: LibraryRequest,
        refusal: LibraryError,
    },
}

/// Whether an answer that failed so is worth asking again by itself, soon.
fn passes(e: LibraryError) -> bool {
    match e {
        LibraryError::Busy | LibraryError::Backlog => true,
        LibraryError::NotYet(_)
        | LibraryError::NoLibrary
        | LibraryError::Store { .. }
        | LibraryError::NoSuchItem
        | LibraryError::Missing
        | LibraryError::Playback(_)
        | LibraryError::Unreachable
        | LibraryError::NoPicture => false,
    }
}

#[derive(Debug, Default)]
pub struct Library {
    next_id: u64,
    asked: HashMap<QueryId, Asked>,
    /// The last id asked for each thing: only its answer is kept.
    latest: HashMap<Asked, QueryId>,
    /// What to ask again, and when.
    retry: Vec<(Asked, Duration)>,
    requests: Vec<Request>,
    lines: Vec<String>,
    /// A busy core was said already (once, until it answers again).
    said_busy: bool,
}

impl Library {
    /// Every shelf's rows asked.
    pub fn new() -> Library {
        let mut l = Library {
            next_id: 1,
            ..Library::default()
        };
        l.ask_rows();
        l
    }

    fn ask(&mut self, what: Asked) {
        let id = QueryId(self.next_id);
        self.next_id += 1;
        self.asked.insert(id, what);
        if let Some(old) = self.latest.insert(what, id) {
            // its answer, if still to come, is dropped
            self.asked.remove(&old);
        }
        self.retry.retain(|(w, _)| *w != what);
        self.requests.push(Request::Library(what.request(id)));
    }

    /// Every row of every shelf, asked (again).
    pub fn ask_rows(&mut self) {
        for kind in KINDS {
            for row in row_order(kind) {
                self.ask(Asked::Row(kind, row));
            }
        }
    }

    /// The full list of `kind` in `sort`.
    pub fn ask_all(&mut self, kind: Kind, sort: Sort) {
        self.ask(Asked::All(kind, sort));
    }

    /// A show's seasons and episodes.
    pub fn ask_episodes(&mut self, show: ShowId) {
        self.ask(Asked::Episodes(show));
    }

    /// The full list closed: nothing more is asked for it (nor for a show's episodes), and
    /// an answer on its way is dropped.
    pub fn forget_all(&mut self) {
        self.retry.retain(|(w, _)| matches!(w, Asked::Row(..)));
        self.latest.retain(|w, _| matches!(w, Asked::Row(..)));
        self.asked.retain(|_, w| matches!(w, Asked::Row(..)));
    }

    /// A show's episodes closed: an answer on its way is dropped.
    pub fn forget_episodes(&mut self) {
        let keep = |w: &Asked| !matches!(w, Asked::Episodes(_));
        self.retry.retain(|(w, _)| keep(w));
        self.latest.retain(|w, _| keep(w));
        self.asked.retain(|_, w| keep(w));
    }

    /// The requests to send.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// Lines for the journal.
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// An answer to `id`: whether it is the one to keep (the last asked for it).
    fn answered(&mut self, id: QueryId) -> Option<Asked> {
        let what = self.asked.remove(&id)?;
        if self.latest.get(&what) == Some(&id) {
            self.latest.remove(&what);
            Some(what)
        } else {
            None
        }
    }

    /// Asked again [`RETRY_AFTER`] from `now`.
    fn later(&mut self, what: Asked, why: LibraryError, now: Duration) {
        if !std::mem::replace(&mut self.said_busy, true) {
            self.lines.push(format!(
                "home-ui: the library answered {why:?}: asked again in a moment"
            ));
        }
        if !self.retry.iter().any(|(w, _)| *w == what) {
            self.retry.push((what, now + RETRY_AFTER));
        }
    }

    /// An event of the library's, at `now`: what Home is to know of it.
    pub fn on_event(&mut self, e: LibraryEvent, now: Duration) -> Vec<Update> {
        match e {
            LibraryEvent::Row {
                id,
                row,
                kind,
                items,
            } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match items {
                    Err(e) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    items => {
                        self.said_busy = false;
                        vec![Update::Row { kind, row, items }]
                    }
                }
            }
            LibraryEvent::All {
                id,
                kind,
                sort,
                list,
            } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match list {
                    Err(e) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    list => vec![Update::All { kind, sort, list }],
                }
            }
            LibraryEvent::Episodes { id, show, seasons } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match seasons {
                    Err(e) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    seasons => vec![Update::Episodes { show, seasons }],
                }
            }
            LibraryEvent::Item { item } | LibraryEvent::ItemChanged { item } => {
                vec![Update::Item(item)]
            }
            LibraryEvent::RowChanged { row, kind } => {
                let order = row_order(kind);
                if order.contains(&row) {
                    self.ask(Asked::Row(kind, row));
                }
                // what plays or stops changes TV's Continue with its episodes in progress
                if row == Row::Resume && order.contains(&Row::Continue) {
                    self.ask(Asked::Row(kind, Row::Continue));
                }
                Vec::new()
            }
            LibraryEvent::Artwork { item, choices } => vec![Update::Artwork { item, choices }],
            LibraryEvent::ListChanged { kind } => vec![Update::ListChanged(kind)],
            LibraryEvent::Scanning { counts } => vec![Update::Scanning(counts)],
            LibraryEvent::Matching { progress } => vec![Update::Matching(progress)],
            LibraryEvent::Scanned { counts } => {
                // what the scan changed is said as rows changed too; asked once more here,
                // so a shelf filled by the first scan shows whatever the core said
                self.ask_rows();
                vec![Update::Scanned(counts)]
            }
            LibraryEvent::Refused { request, refusal } => match Asked::of(&request) {
                Some(what) => {
                    // a row or a list the core never saw: asked again, if still wanted
                    let id = match &request {
                        LibraryRequest::Row { id, .. }
                        | LibraryRequest::All { id, .. }
                        | LibraryRequest::Episodes { id, .. } => *id,
                        LibraryRequest::Play { .. }
                        | LibraryRequest::SetWatched { .. }
                        | LibraryRequest::ClearResume { .. }
                        | LibraryRequest::Remove { .. }
                        | LibraryRequest::Artwork { .. }
                        | LibraryRequest::SetArtwork { .. }
                        | LibraryRequest::Scan
                        | LibraryRequest::Places { .. }
                        | LibraryRequest::SetPlace { .. }
                        | LibraryRequest::Picture { .. }
                        | LibraryRequest::Details { .. }
                        | LibraryRequest::Explore { .. }
                        | LibraryRequest::ExploreDetails { .. } => return Vec::new(),
                    };
                    if self.answered(id).is_some() {
                        self.later(what, refusal, now);
                    }
                    Vec::new()
                }
                // a picture's refusal is the picture store's (`crate::pictures`)
                None if matches!(request, LibraryRequest::Picture { .. }) => Vec::new(),
                None => vec![Update::Refused { request, refusal }],
            },
            // the pictures are the store's (`crate::pictures`); Home asks for no places or
            // details (yet)
            LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::Picture { .. }
            | LibraryEvent::PictureReady { .. }
            | LibraryEvent::Details { .. }
            // ratings come with `RowChanged` for the rows; Explore isn't Home's (yet)
            | LibraryEvent::RatingsChanged { .. }
            | LibraryEvent::Explore { .. }
            | LibraryEvent::ExploreChanged { .. }
            | LibraryEvent::ExploreDetails { .. } => Vec::new(),
        }
    }

    /// The time moved on: what is due asked again.
    pub fn tick(&mut self, now: Duration) {
        let due: Vec<Asked> = self
            .retry
            .iter()
            .filter(|(_, at)| now >= *at)
            .map(|(w, _)| *w)
            .collect();
        for what in due {
            self.ask(what);
        }
    }

    /// When something is next asked again, for the loop's wait.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.retry.iter().map(|(_, at)| *at).min()
    }
}

#[cfg(test)]
mod tests;
