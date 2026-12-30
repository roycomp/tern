// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home's side of the core's library (`tern_api::library`): the rows of each shelf and the
//! full list asked under ids of Home's own, an answer kept only when it is the last asked for
//! what it answers (an older one, still on its way, is dropped), and asked again when the core
//! says it changed (`RowChanged`, after a scan) or was too busy to answer (`Busy`, `Backlog`:
//! again [`RETRY_AFTER`] later). What the answers mean to the screen is Home's (`crate::home`);
//! this only keeps the bookkeeping, and says what came ([`Update`]). A show's seasons and
//! episodes are asked the same way; the pictures are the picture store's (`crate::pictures`).
//! A search is asked under a new id at each key typed: only the last one's answers are kept
//! (the core answers a superseded one late, or not at all), and the text is never logged.
//! Nothing it says names a file or a folder: the library hands out items, never paths.
//!
//! Data credits: the library's titles, pictures and details come from TMDB, its ratings
//! from MDBList, episodes' intros and credits partly from IntroDB. "This product uses the
//! TMDB API but is not endorsed or certified by TMDB." "Ratings data via MDBList." "Contains
//! data from IntroDB (introdb.app), available under the ODbL." Kept here in the source; the
//! UI shows no notice.

use std::collections::HashMap;
use std::time::Duration;

use tern_api::Request;
use tern_api::library::{
    ArrApp, ArrSeason, Arrival, Details, Explore, ExploreError, ExploreList, FileInfo, HookAction,
    HookFailure, HookPreview, InstanceChoices, Item, ItemId, Kind, LibraryError, LibraryEvent,
    LibraryRequest, List, MatchProgress, QueryId, RequestError, RequestOutcome, Row, ScanCounts,
    SearchQuery, SearchResults, SeasonPick, ShowEpisodes, ShowId, Sort, StoreHealth, StoreRepair,
    TitleState, Window,
};

use crate::requests::{HookAsk, Statuses};

pub mod words;

/// The items a row is asked for (the design's "about 50").
pub const ROW_LIMIT: u16 = 50;
/// The window a shelf's "Top rated" row opens on (Explore's own: `crate::explore`).
pub const DEFAULT_TOP: Window = Window::Year;
/// The rows a shelf shows, top to bottom (an empty one, or one the core can't answer yet, is
/// left out), "Top rated" in its first window.
pub const ROW_ORDER: [Row; 3] = [Row::Resume, Row::RecentlyAdded, Row::TopRated(DEFAULT_TOP)];

/// The rows of a shelf, top to bottom, "Top rated" in the window `top`: TV's first is the
/// core's Continue (one tile per series: its episode in progress, or the next after the one
/// watched last), the films' their Resume.
pub fn row_order(kind: Kind, top: Window) -> [Row; 3] {
    match kind {
        Kind::Films => [Row::Resume, Row::RecentlyAdded, Row::TopRated(top)],
        Kind::Shows => [Row::Continue, Row::RecentlyAdded, Row::TopRated(top)],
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
    /// An Explore list.
    Explore(ExploreList),
    /// An Explore title's details, by its kind and TMDB id.
    ExploreDetails(Kind, u64),
    /// A library item as it is now, by its id.
    Details(ItemId),
    /// What a library item's file is (read from it).
    FileInfo(ItemId),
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
            Asked::Explore(list) => LibraryRequest::Explore { id, list },
            Asked::ExploreDetails(kind, tmdb_id) => {
                LibraryRequest::ExploreDetails { id, kind, tmdb_id }
            }
            Asked::Details(item) => LibraryRequest::Details { id, item },
            Asked::FileInfo(item) => LibraryRequest::FileInfo { id, item },
        }
    }

    fn of(r: &LibraryRequest) -> Option<Asked> {
        match r {
            LibraryRequest::Row { row, kind, .. } => Some(Asked::Row(*kind, *row)),
            LibraryRequest::All { kind, sort, .. } => Some(Asked::All(*kind, *sort)),
            LibraryRequest::Episodes { show, .. } => Some(Asked::Episodes(*show)),
            LibraryRequest::Explore { list, .. } => Some(Asked::Explore(*list)),
            LibraryRequest::ExploreDetails { kind, tmdb_id, .. } => {
                Some(Asked::ExploreDetails(*kind, *tmdb_id))
            }
            LibraryRequest::Details { item, .. } => Some(Asked::Details(*item)),
            LibraryRequest::FileInfo { item, .. } => Some(Asked::FileInfo(*item)),
            // a search is kept apart (its query isn't `Copy`): `Library::search`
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
            | LibraryRequest::SetSeasonWatched { .. }
            | LibraryRequest::RemoveSeason { .. }
            | LibraryRequest::ResetArtwork
            | LibraryRequest::CheckStore
            | LibraryRequest::RepairStore
            | LibraryRequest::Search { .. } => None,
            // kept apart, each answered once: `Library::ask_request`, `Library::ask_arr_status`,
            // `Library::ask_hook`, `Library::ask_arr_state`, `Library::ask_choices`
            LibraryRequest::RequestTitle { .. }
            | LibraryRequest::RequestSeasons { .. }
            | LibraryRequest::ArrStatus { .. }
            | LibraryRequest::ArrHookPreview { .. }
            | LibraryRequest::ArrHookInstall { .. }
            | LibraryRequest::ArrHookRemove { .. }
            | LibraryRequest::ArrTitleState { .. }
            | LibraryRequest::ArrChoices { .. } => None,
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
    /// A show's own item with its seasons and episodes, or why there are none.
    Episodes {
        show: ShowId,
        episodes: Result<Box<ShowEpisodes>, LibraryError>,
    },
    /// One item as it is now.
    Item(Item),
    /// An item asked by id ([`Library::ask_item`]), or why it can't be had.
    Details {
        item: tern_api::library::ItemId,
        details: Result<Item, LibraryError>,
    },
    /// An Explore list, or why it has nothing.
    Explore {
        list: ExploreList,
        explore: Result<Explore, ExploreError>,
    },
    /// An Explore list was fetched again (ask it again) or couldn't be.
    ExploreChanged {
        list: ExploreList,
        error: Option<ExploreError>,
    },
    /// An Explore title's details, or why there are none.
    ExploreDetails {
        kind: Kind,
        tmdb_id: u64,
        details: Result<Box<Details>, ExploreError>,
    },
    /// The last search's answer (each the whole list), or why there is none.
    Search(Result<SearchResults, LibraryError>),
    /// Ratings of a kind's titles came (its rows are said changed too).
    RatingsChanged(Kind),
    /// A title's posters and backdrops to choose from, or why there are none.
    Artwork {
        item: tern_api::library::ItemId,
        choices: Result<tern_api::library::ArtworkChoices, LibraryError>,
    },
    /// A kind's full list changed: the full list, if open, is asked again.
    ListChanged(Kind),
    /// A show's seasons or episodes changed: its view, if open, asks them again.
    EpisodesChanged(ShowId),
    Scanning(ScanCounts),
    Scanned(ScanCounts),
    /// Where matching with TMDB stands (the debug overlay's).
    Matching(MatchProgress),
    /// The artwork was reset (Settings' Reset artwork): `titles` are fetched again.
    ArtworkReset {
        titles: u32,
        pictures: u32,
    },
    /// What the check of the library's database found (Settings).
    StoreChecked(StoreHealth),
    /// The database is being repaired: the program restarts in a moment.
    StoreRepairing,
    /// How the repair at this start of the program went; none: it couldn't be done.
    StoreRepaired(Option<StoreRepair>),
    /// The item a library Play plays (a show's: the episode the core chose).
    Playing {
        session: tern_api::playback::SessionId,
        item: Item,
    },
    /// What the episode playing has to skip, and the one after it.
    Marks {
        session: tern_api::playback::SessionId,
        marks: Box<tern_api::library::Marks>,
    },
    /// The answer to a title asked of Radarr or Sonarr (a refused request as `Busy` or
    /// `Backlog`).
    TitleRequested {
        kind: Kind,
        tmdb_id: u64,
        result: Result<RequestOutcome, RequestError>,
    },
    /// Radarr's and Sonarr's states; none: the core couldn't ask them now.
    ArrStatus(Option<Statuses>),
    /// What adding Tern's entry to an instance would do (the one hook request asked last).
    HookPreview {
        app: ArrApp,
        result: Result<HookPreview, HookFailure>,
    },
    /// An install's or a removal's answer (the one asked last).
    HookDone {
        app: ArrApp,
        action: HookAction,
        result: Result<(), HookFailure>,
    },
    /// A title's state on its instance (a refused ask as `Busy` or `Backlog`).
    ArrTitleState {
        kind: Kind,
        tmdb_id: u64,
        state: Result<TitleState, RequestError>,
        /// A show's seasons there (none for a film, or when they couldn't be told).
        seasons: Vec<ArrSeason>,
    },
    /// An instance's profiles and folders for a pick list (the last asked; a refused ask as
    /// `Busy` or `Backlog`).
    ArrChoices {
        app: ArrApp,
        choices: Result<InstanceChoices, RequestError>,
    },
    /// A title's state on its instance changed (taken out, a file imported): asked again
    /// where it shows.
    ArrNews {
        kind: Kind,
        tmdb_id: u64,
    },
    /// What a library item's file is, or why it can't be read.
    FileInfo {
        item: ItemId,
        info: Result<Box<FileInfo>, LibraryError>,
    },
    /// Something Radarr or Sonarr fetched is in the library now (the arrival notice's).
    Arrived(Arrival),
    /// A request of Home's own the core didn't carry out (a play, a scan).
    Refused {
        request: LibraryRequest,
        refusal: LibraryError,
    },
}

/// A hook request the core refused, as the API's failure.
fn hook_refusal(refusal: LibraryError) -> HookFailure {
    if refusal == LibraryError::Busy {
        HookFailure::Busy
    } else {
        HookFailure::Backlog
    }
}

/// A request to an instance the core refused, as the API's error.
fn arr_refusal(refusal: LibraryError) -> RequestError {
    if refusal == LibraryError::Busy {
        RequestError::Busy
    } else {
        RequestError::Backlog
    }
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
        | LibraryError::Probe(_)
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
    /// The last search asked, under its id: only its answers are kept.
    search: Option<(QueryId, SearchQuery)>,
    /// The core was too busy for it: asked again then.
    search_retry: Option<Duration>,
    /// Titles asked of Radarr or Sonarr, not answered yet.
    titles: HashMap<QueryId, (Kind, u64)>,
    /// The instances' states asked, not answered yet.
    arr_status: Option<QueryId>,
    /// The last hook request asked (a preview, an install, a removal), not answered yet.
    hook: Option<QueryId>,
    /// Titles' states asked of their instance, not answered yet.
    arr_titles: HashMap<QueryId, (Kind, u64)>,
    /// The last instance's choices asked, not answered yet.
    choices: Option<QueryId>,
    /// The window each shelf's "Top rated" row shows (none: [`DEFAULT_TOP`]).
    top: [Option<Window>; 2],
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
            for row in self.order(kind) {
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

    /// An Explore list.
    pub fn ask_explore(&mut self, list: ExploreList) {
        self.ask(Asked::Explore(list));
    }

    /// An Explore title's fuller details.
    pub fn ask_explore_details(&mut self, kind: Kind, tmdb_id: u64) {
        self.ask(Asked::ExploreDetails(kind, tmdb_id));
    }

    /// A library item as it is now.
    pub fn ask_item(&mut self, item: ItemId) {
        self.ask(Asked::Details(item));
    }

    /// What a library item's file is, read from it (the core answers at once what it read
    /// before).
    pub fn ask_file_info(&mut self, item: ItemId) {
        self.ask(Asked::FileInfo(item));
    }

    /// The window `kind`'s "Top rated" row shows.
    pub fn top(&self, kind: Kind) -> Window {
        self.top[shelf_of(kind)].unwrap_or(DEFAULT_TOP)
    }

    /// The rows of `kind`'s shelf as it shows them now.
    fn order(&self, kind: Kind) -> [Row; 3] {
        row_order(kind, self.top(kind))
    }

    /// `kind`'s "Top rated" row in the window `w` from now on: asked (the other window's
    /// answer, still on its way, dropped).
    pub fn set_top(&mut self, kind: Kind, w: Window) {
        if self.top(kind) == w {
            return;
        }
        let old = Asked::Row(kind, Row::TopRated(self.top(kind)));
        self.retry.retain(|(a, _)| *a != old);
        if let Some(id) = self.latest.remove(&old) {
            self.asked.remove(&id);
        }
        self.top[shelf_of(kind)] = Some(w);
        self.ask(Asked::Row(kind, Row::TopRated(w)));
    }

    /// A search for `query` under a new id (the earlier ones' answers dropped); none: an
    /// empty search under a new id, so the core drops the query it was still waiting to send
    /// to TMDB, its answer ignored like an answer on its way.
    pub fn ask_search(&mut self, query: Option<SearchQuery>) {
        self.search_retry = None;
        let id = QueryId(self.next_id);
        self.next_id += 1;
        self.requests.push(Request::Library(LibraryRequest::Search {
            id,
            query: query.clone().unwrap_or_else(|| SearchQuery::new("")),
        }));
        self.search = query.map(|query| (id, query));
    }

    /// Ask Radarr (a film) or Sonarr (a show) for a title by its TMDB id.
    pub fn ask_request(&mut self, kind: Kind, tmdb_id: u64) {
        let id = self.id();
        self.titles.insert(id, (kind, tmdb_id));
        self.requests
            .push(Request::Library(LibraryRequest::RequestTitle {
                id,
                kind,
                tmdb_id,
            }));
    }

    /// Ask Sonarr for some seasons of a show by its TMDB id (answered as a show's request).
    pub fn ask_seasons(&mut self, tmdb_id: u64, seasons: SeasonPick) {
        let id = self.id();
        self.titles.insert(id, (Kind::Shows, tmdb_id));
        self.requests
            .push(Request::Library(LibraryRequest::RequestSeasons {
                id,
                tmdb_id,
                seasons,
            }));
    }

    /// Whether Radarr and Sonarr answer (only the last asked is kept).
    pub fn ask_arr_status(&mut self) {
        let id = self.id();
        self.arr_status = Some(id);
        self.requests
            .push(Request::Library(LibraryRequest::ArrStatus { id }));
    }

    /// Tern's entry on `app`: what an install would add, the install, the removal (only the
    /// last asked is kept).
    pub fn ask_hook(&mut self, app: ArrApp, ask: HookAsk) {
        let id = self.id();
        self.hook = Some(id);
        let r = match ask {
            HookAsk::Preview => LibraryRequest::ArrHookPreview { id, app },
            HookAsk::Install => LibraryRequest::ArrHookInstall { id, app },
            HookAsk::Remove => LibraryRequest::ArrHookRemove { id, app },
        };
        self.requests.push(Request::Library(r));
    }

    /// A title's state on Radarr (a film) or Sonarr (a show), by its TMDB id.
    pub fn ask_arr_state(&mut self, kind: Kind, tmdb_id: u64) {
        let id = self.id();
        self.arr_titles.insert(id, (kind, tmdb_id));
        self.requests
            .push(Request::Library(LibraryRequest::ArrTitleState {
                id,
                kind,
                tmdb_id,
            }));
    }

    /// An instance's quality profiles and root folders (only the last asked is kept).
    pub fn ask_choices(&mut self, app: ArrApp) {
        let id = self.id();
        self.choices = Some(id);
        self.requests
            .push(Request::Library(LibraryRequest::ArrChoices { id, app }));
    }

    fn id(&mut self) -> QueryId {
        let id = QueryId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Whether `id` is the last search's.
    fn is_search(&self, id: QueryId) -> bool {
        self.search.as_ref().is_some_and(|(s, _)| *s == id)
    }

    /// The last search's answer: kept, or (a busy core) asked again in a moment.
    fn search_answered(
        &mut self,
        results: Result<SearchResults, LibraryError>,
        now: Duration,
    ) -> Vec<Update> {
        match results {
            Err(e) if passes(e) => {
                if !std::mem::replace(&mut self.said_busy, true) {
                    self.lines.push(format!(
                        "home-ui: the library answered a search {e:?}: asked again in a moment"
                    ));
                }
                self.search_retry = Some(now + RETRY_AFTER);
                Vec::new()
            }
            results => {
                self.said_busy = false;
                vec![Update::Search(results)]
            }
        }
    }

    /// The full list closed: nothing more is asked for it (nor for a show's episodes), and
    /// an answer on its way is dropped.
    pub fn forget_all(&mut self) {
        let keep = |w: &Asked| !matches!(w, Asked::All(..) | Asked::Episodes(_));
        self.retry.retain(|(w, _)| keep(w));
        self.latest.retain(|w, _| keep(w));
        self.asked.retain(|_, w| keep(w));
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
            LibraryEvent::Episodes { id, show, episodes } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match episodes {
                    Err(e) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    episodes => vec![Update::Episodes { show, episodes }],
                }
            }
            LibraryEvent::Item { item } | LibraryEvent::ItemChanged { item } => {
                vec![Update::Item(item)]
            }
            LibraryEvent::RowChanged { row, kind } => {
                let order = self.order(kind);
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
            LibraryEvent::Refused {
                request: LibraryRequest::Search { id, .. },
                refusal,
            } => {
                if self.is_search(id) {
                    self.search_answered(Err(refusal), now)
                } else {
                    Vec::new()
                }
            }
            LibraryEvent::Refused {
                request:
                    LibraryRequest::RequestTitle { id, .. } | LibraryRequest::RequestSeasons { id, .. },
                refusal,
            } => match self.titles.remove(&id) {
                Some((kind, tmdb_id)) => {
                    let e = if refusal == LibraryError::Busy {
                        RequestError::Busy
                    } else {
                        RequestError::Backlog
                    };
                    vec![Update::TitleRequested {
                        kind,
                        tmdb_id,
                        result: Err(e),
                    }]
                }
                None => Vec::new(),
            },
            LibraryEvent::Refused {
                request: LibraryRequest::ArrStatus { id },
                ..
            } => {
                if self.arr_status == Some(id) {
                    self.arr_status = None;
                    vec![Update::ArrStatus(None)]
                } else {
                    Vec::new()
                }
            }
            // Tern's entry: refused as a failure of the last asked
            LibraryEvent::Refused {
                request: LibraryRequest::ArrHookPreview { id, app },
                refusal,
            } if self.hook == Some(id) => {
                self.hook = None;
                vec![Update::HookPreview {
                    app,
                    result: Err(hook_refusal(refusal)),
                }]
            }
            LibraryEvent::Refused {
                request: LibraryRequest::ArrHookInstall { id, app },
                refusal,
            } if self.hook == Some(id) => {
                self.hook = None;
                vec![Update::HookDone {
                    app,
                    action: HookAction::Install,
                    result: Err(hook_refusal(refusal)),
                }]
            }
            LibraryEvent::Refused {
                request: LibraryRequest::ArrHookRemove { id, app },
                refusal,
            } if self.hook == Some(id) => {
                self.hook = None;
                vec![Update::HookDone {
                    app,
                    action: HookAction::Remove,
                    result: Err(hook_refusal(refusal)),
                }]
            }
            LibraryEvent::Refused {
                request: LibraryRequest::ArrTitleState { id, .. },
                refusal,
            } => match self.arr_titles.remove(&id) {
                Some((kind, tmdb_id)) => vec![Update::ArrTitleState {
                    kind,
                    tmdb_id,
                    state: Err(arr_refusal(refusal)),
                    seasons: Vec::new(),
                }],
                None => Vec::new(),
            },
            LibraryEvent::Refused {
                request: LibraryRequest::ArrChoices { id, app },
                refusal,
            } => {
                if self.choices == Some(id) {
                    self.choices = None;
                    vec![Update::ArrChoices {
                        app,
                        choices: Err(arr_refusal(refusal)),
                    }]
                } else {
                    Vec::new()
                }
            }
            LibraryEvent::Refused { request, refusal } => match Asked::of(&request) {
                Some(what) => {
                    // a row or a list the core never saw: asked again, if still wanted
                    let id = match &request {
                        LibraryRequest::Row { id, .. }
                        | LibraryRequest::All { id, .. }
                        | LibraryRequest::Episodes { id, .. }
                        | LibraryRequest::Explore { id, .. }
                        | LibraryRequest::ExploreDetails { id, .. }
                        | LibraryRequest::Details { id, .. }
                        | LibraryRequest::FileInfo { id, .. } => *id,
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
                        | LibraryRequest::SetSeasonWatched { .. }
                        | LibraryRequest::RemoveSeason { .. }
                        | LibraryRequest::ResetArtwork
                        | LibraryRequest::CheckStore
                        | LibraryRequest::RepairStore
                        | LibraryRequest::Search { .. } => return Vec::new(),
                        // answered above
                        LibraryRequest::RequestTitle { .. }
                        | LibraryRequest::RequestSeasons { .. }
                        | LibraryRequest::ArrStatus { .. }
                        | LibraryRequest::ArrHookPreview { .. }
                        | LibraryRequest::ArrHookInstall { .. }
                        | LibraryRequest::ArrHookRemove { .. }
                        | LibraryRequest::ArrTitleState { .. }
                        | LibraryRequest::ArrChoices { .. } => {
                            return Vec::new();
                        }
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
            LibraryEvent::Details { id, item, details } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match details {
                    Err(e) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    details => vec![Update::Details { item, details }],
                }
            }
            LibraryEvent::Explore { id, list, explore } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match explore {
                    Err(ExploreError::Library(e)) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    explore => vec![Update::Explore { list, explore }],
                }
            }
            LibraryEvent::ExploreDetails {
                id,
                kind,
                tmdb_id,
                details,
            } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match details {
                    Err(ExploreError::Library(e)) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    details => vec![Update::ExploreDetails {
                        kind,
                        tmdb_id,
                        details,
                    }],
                }
            }
            LibraryEvent::ExploreChanged { list, error } => {
                vec![Update::ExploreChanged { list, error }]
            }
            // the rows come with `RowChanged`; the rest is asked again by the front
            LibraryEvent::RatingsChanged { kind } => vec![Update::RatingsChanged(kind)],
            // the pictures are the store's (`crate::pictures`); Home asks for no places
            LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::Picture { .. }
            | LibraryEvent::PictureReady { .. } => Vec::new(),
            LibraryEvent::FileInfo { id, item, info } => {
                let Some(what) = self.answered(id) else {
                    return Vec::new();
                };
                match info {
                    Err(e) if passes(e) => {
                        self.later(what, e, now);
                        Vec::new()
                    }
                    info => vec![Update::FileInfo { item, info }],
                }
            }
            LibraryEvent::Arrived { arrival } => vec![Update::Arrived(arrival)],
            // the rows and lists come again with `RowChanged`, `ListChanged`, `ExploreChanged`
            LibraryEvent::ArtworkReset { titles, pictures } => {
                vec![Update::ArtworkReset { titles, pictures }]
            }
            LibraryEvent::StoreChecked { health } => vec![Update::StoreChecked(health)],
            LibraryEvent::StoreRepairing => vec![Update::StoreRepairing],
            LibraryEvent::StoreRepaired { repair } => vec![Update::StoreRepaired(repair)],
            LibraryEvent::Playing { session, item } => vec![Update::Playing { session, item }],
            LibraryEvent::Marks { session, marks } => vec![Update::Marks { session, marks }],
            // a season marked or removed: the show's view, if open, asks again
            LibraryEvent::EpisodesChanged { show } => vec![Update::EpisodesChanged(show)],
            // only the last search's answers: an older one's (late, or still asking TMDB) dropped
            LibraryEvent::Search { id, results } => {
                if self.is_search(id) {
                    self.search_answered(results, now)
                } else {
                    Vec::new()
                }
            }
            // a title asked of Radarr or Sonarr: answered once
            LibraryEvent::TitleRequested {
                id,
                kind,
                tmdb_id,
                result,
            } => match self.titles.remove(&id) {
                Some(_) => vec![Update::TitleRequested {
                    kind,
                    tmdb_id,
                    result,
                }],
                None => Vec::new(),
            },
            // only the last asked: an older one's dropped
            LibraryEvent::ArrStatus {
                id,
                radarr,
                sonarr,
                radarr_hook,
                sonarr_hook,
            } => {
                if self.arr_status == Some(id) {
                    self.arr_status = None;
                    vec![Update::ArrStatus(Some(Statuses {
                        radarr,
                        sonarr,
                        radarr_hook,
                        sonarr_hook,
                    }))]
                } else {
                    Vec::new()
                }
            }
            // Tern's entry: the last asked only
            LibraryEvent::ArrHookPreview { id, app, result } => {
                if self.hook == Some(id) {
                    self.hook = None;
                    vec![Update::HookPreview { app, result }]
                } else {
                    Vec::new()
                }
            }
            LibraryEvent::ArrHookDone {
                id,
                app,
                action,
                result,
            } => {
                if self.hook == Some(id) {
                    self.hook = None;
                    vec![Update::HookDone {
                        app,
                        action,
                        result,
                    }]
                } else {
                    Vec::new()
                }
            }
            // a title's state: answered once, each asked
            LibraryEvent::ArrTitleState {
                id,
                kind,
                tmdb_id,
                state,
                seasons,
            } => match self.arr_titles.remove(&id) {
                Some(_) => vec![Update::ArrTitleState {
                    kind,
                    tmdb_id,
                    state,
                    seasons,
                }],
                None => Vec::new(),
            },
            // an instance's choices: the last asked only
            LibraryEvent::ArrChoices { id, app, choices } => {
                if self.choices == Some(id) {
                    self.choices = None;
                    vec![Update::ArrChoices { app, choices }]
                } else {
                    Vec::new()
                }
            }
            LibraryEvent::ArrTitleGone { kind, tmdb_id }
            | LibraryEvent::ArrTitleChanged { kind, tmdb_id } => {
                vec![Update::ArrNews { kind, tmdb_id }]
            }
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
        if self.search_retry.is_some_and(|at| now >= at) {
            let query = self.search.take().map(|(_, q)| q);
            self.ask_search(query);
        }
    }

    /// When something is next asked again, for the loop's wait.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.retry
            .iter()
            .map(|(_, at)| *at)
            .chain(self.search_retry)
            .min()
    }
}

#[cfg(test)]
mod tests;
