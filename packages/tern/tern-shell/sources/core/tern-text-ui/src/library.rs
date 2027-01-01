// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library screen's model (the reference use of `tern_api::library`): a menu of the
//! shelves (Films and TV, each with its "Resume", "Recently added", "Top of the year" (the
//! best rated of the last 12 months, `Row::TopOfYear`) and "All" page, then
//! "Explore": [`crate::explore`]), a page of items as the core answered it, and an item's
//! actions. No paths: an item is played by its
//! id (`LibraryRequest::Play`), and the core opens its file at its resume point.
//!
//! Keys, remote first:
//! - The menu: Up and Down move, OK or Right opens a page, Back, Left or Exit return to the
//!   top list.
//! - A page: Up and Down move (Page and Channel keys by a page), OK or Play plays the item,
//!   Right opens its actions, Back, Left or Exit return to the menu. "All" has a first row,
//!   its order: OK on it changes the order (title, year, date added, rating, length) and asks
//!   again.
//! - An item's actions (Play; Mark watched or unwatched; Clear the resume point, when it has
//!   one; for a show, its Episodes): Up and Down choose, OK does it, Back, Left or Exit return
//!   to the page. Under them, what TMDB says of it (step 2): whether it is matched, then its
//!   overview, length, genres, certification, cast and director, as the core sent them; then
//!   its ratings (step 3, MDBList's), in words.
//! - TV's "All" lists the shows (`Title::Show`, its episodes as one): OK opens a show's
//!   episodes (`LibraryRequest::Episodes`), Play plays its next episode; Back returns to the
//!   shows, the focus where it was.
//!
//! The pages follow the core: a row or list it says changed is asked again (the focus kept by
//! its place), an item it says changed (`Item`, `ItemChanged`) is updated in place. Pictures
//! aren't this interface's: it never asks for one.

use std::time::Duration;

use tern_api::Request;
use tern_api::input::Key;
use tern_api::library::{
    Arrival, ExploreList, Item, ItemId, ItemKind, Kind, LibraryError, LibraryEvent, LibraryRequest,
    MatchActivity, MatchProgress, MatchState, NotYet, ProbeError, QueryId, Ratings, Row,
    ScanCounts, ShowId, Sort, Title,
};

use crate::app::{ROWS_VISIBLE, scroll_top};
use crate::explore::{ExplorePage, Step};
use crate::format;
use crate::media;

/// The items a row page asks for.
pub const ROW_LIMIT: u16 = 50;
/// The orders "All" goes through, in turn.
pub const SORTS: [Sort; 5] = [
    Sort::Title,
    Sort::Year,
    Sort::DateAdded,
    Sort::Rating,
    Sort::Runtime,
];

/// A page of a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Resume,
    Recent,
    /// The best rated of the last 12 months (`Row::TopOfYear`).
    Top,
    All,
    /// A show's episodes, in order (from TV's "All").
    Episodes(ShowId),
}

/// The menu's rows, in order: each kind's four pages (then Explore's, films' at
/// `MENU.len()` and TV's after: [`EXPLORE`]).
pub const MENU: [(Kind, Page); 8] = [
    (Kind::Films, Page::Resume),
    (Kind::Films, Page::Recent),
    (Kind::Films, Page::Top),
    (Kind::Films, Page::All),
    (Kind::Shows, Page::Resume),
    (Kind::Shows, Page::Recent),
    (Kind::Shows, Page::Top),
    (Kind::Shows, Page::All),
];

/// The Explore pages after the menu's rows, in order.
pub const EXPLORE: [Kind; 2] = [Kind::Films, Kind::Shows];

/// Where a page's answer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loaded {
    Pending,
    Ready,
    Failed(LibraryError),
}

/// An open page.
#[derive(Clone, Debug)]
pub struct Open {
    pub kind: Kind,
    pub page: Page,
    /// The order, for "All".
    pub sort: Sort,
    /// The id its answer comes under: one asked before is dropped.
    pub query: QueryId,
    pub loaded: Loaded,
    pub items: Vec<Item>,
    pub truncated: bool,
    /// The focused row (on "All", row 0 is the order's).
    pub focus: usize,
    pub top: usize,
    /// A show's page: the page it was opened from, back to it as it was.
    pub parent: Option<Box<Open>>,
}

impl Open {
    /// Rows before the items: "All"'s order.
    pub fn head(&self) -> usize {
        usize::from(self.page == Page::All)
    }

    pub fn rows(&self) -> usize {
        self.head() + self.items.len()
    }

    /// The focused item, if an item is focused.
    pub fn focused(&self) -> Option<&Item> {
        self.focus
            .checked_sub(self.head())
            .and_then(|i| self.items.get(i))
    }
}

/// An item's actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Play,
    /// A show's episodes.
    Episodes,
    Watched(bool),
    ClearResume,
}

/// The actions of an item, as it is now.
pub fn actions(item: &Item) -> Vec<Action> {
    let mut out = vec![Action::Play];
    if item.kind() == ItemKind::Show && item.show.is_some() {
        out.push(Action::Episodes);
    }
    out.push(Action::Watched(!item.state.watched));
    if item.state.resume.is_some() {
        out.push(Action::ClearResume);
    }
    out
}

/// What a key does on the library screen (and its Explore page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// Up and Down (held too), the page keys by a page.
    Move(isize),
    Ok,
    Play,
    Right,
    Back,
    None,
}

impl Act {
    pub(crate) fn of(key: Key, pressed: bool) -> Act {
        let page = ROWS_VISIBLE as isize - 1;
        match key {
            Key::Up => Act::Move(-1),
            Key::Down => Act::Move(1),
            Key::PageUp | Key::ChannelUp => Act::Move(-page),
            Key::PageDown | Key::ChannelDown => Act::Move(page),
            Key::Select if pressed => Act::Ok,
            Key::Play | Key::PlayPause if pressed => Act::Play,
            Key::Right if pressed => Act::Right,
            Key::Back | Key::Left | Key::Exit if pressed => Act::Back,
            // the rest do nothing here, nor the keys above when held
            Key::Select
            | Key::Play
            | Key::PlayPause
            | Key::Right
            | Key::Back
            | Key::Left
            | Key::Exit
            | Key::Stop
            | Key::Pause
            | Key::FastForward
            | Key::Rewind
            | Key::SkipForward
            | Key::SkipBackward
            | Key::Number(_)
            | Key::Red
            | Key::Green
            | Key::Yellow
            | Key::Blue
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => Act::None,
        }
    }
}

/// What a key on the library screen leads to, beyond its own requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Ask(Vec<Request>),
    /// Play the item (the app opens a session for it), named for the overlay.
    Play(ItemId, String),
    /// Back to the top list.
    Leave,
}

/// The library screen's place, and the last scan's counts (the power screen shows them).
#[derive(Clone, Debug, Default)]
pub struct Shelves {
    pub menu_focus: usize,
    pub open: Option<Open>,
    /// The item whose actions show, and the focused action.
    pub actions: Option<(Item, usize)>,
    /// The scan's counts as last told, and whether it was done then.
    pub scan: Option<(ScanCounts, bool)>,
    /// Where matching with TMDB stands, as last told.
    pub matching: Option<MatchProgress>,
    /// The Explore page, when open (over the menu).
    pub explore: Option<ExplorePage>,
    last_query: u64,
}

impl Shelves {
    fn query(&mut self) -> QueryId {
        self.last_query += 1;
        QueryId(self.last_query)
    }

    /// The request for the open page, under a new id (its old answer, if still to come, is
    /// dropped).
    fn ask(&mut self) -> Vec<Request> {
        let id = self.query();
        let Some(open) = self.open.as_mut() else {
            return Vec::new();
        };
        open.query = id;
        open.loaded = Loaded::Pending;
        let r = match open.page {
            Page::Resume => LibraryRequest::Row {
                id,
                row: Row::Resume,
                kind: open.kind,
                limit: ROW_LIMIT,
            },
            Page::Recent => LibraryRequest::Row {
                id,
                row: Row::RecentlyAdded,
                kind: open.kind,
                limit: ROW_LIMIT,
            },
            Page::Top => LibraryRequest::Row {
                id,
                row: Row::TopOfYear,
                kind: open.kind,
                limit: ROW_LIMIT,
            },
            Page::All => LibraryRequest::All {
                id,
                kind: open.kind,
                sort: open.sort,
            },
            Page::Episodes(show) => LibraryRequest::Episodes { id, show },
        };
        vec![r.into()]
    }

    /// A show's episodes opened over the page it is on.
    fn open_show(&mut self, show: ShowId) -> Vec<Request> {
        self.actions = None;
        let parent = self.open.take().map(|mut p| {
            // a show's page over a show's page: back goes to the first
            match p.parent.take() {
                Some(first) => first,
                None => Box::new(p),
            }
        });
        self.open = Some(Open {
            kind: Kind::Shows,
            page: Page::Episodes(show),
            sort: Sort::Title,
            query: QueryId(0),
            loaded: Loaded::Pending,
            items: Vec::new(),
            truncated: false,
            focus: 0,
            top: 0,
            parent,
        });
        self.ask()
    }

    /// A key, pressed (`pressed`) or held.
    pub fn key(&mut self, key: Key, pressed: bool) -> Outcome {
        if self.actions.is_none() && self.explore.is_some() {
            let next = self.query();
            let Some(page) = self.explore.as_mut() else {
                return Outcome::Nothing;
            };
            return match page.key(key, pressed, next) {
                Step::Nothing => Outcome::Nothing,
                Step::Ask(r) => Outcome::Ask(r),
                Step::Play(id, name) => Outcome::Play(id, name),
                Step::Actions(item) => {
                    self.actions = Some((*item, 0));
                    Outcome::Nothing
                }
                Step::Leave => {
                    self.explore = None;
                    Outcome::Nothing
                }
            };
        }
        let act = Act::of(key, pressed);
        if let Some((item, focus)) = self.actions.as_mut() {
            let list = actions(item);
            match act {
                Act::Move(by) => {
                    *focus = (*focus as isize + by).clamp(0, list.len() as isize - 1) as usize;
                }
                Act::Ok => {
                    let id = item.id;
                    let name = item_label(item);
                    let chosen = list.get(*focus).copied();
                    let show = item.show;
                    self.actions = None;
                    return match chosen {
                        Some(Action::Play) => Outcome::Play(id, name),
                        Some(Action::Episodes) => match show {
                            Some(show) => Outcome::Ask(self.open_show(show)),
                            None => Outcome::Nothing,
                        },
                        Some(Action::Watched(watched)) => Outcome::Ask(vec![
                            LibraryRequest::SetWatched { item: id, watched }.into(),
                        ]),
                        Some(Action::ClearResume) => {
                            Outcome::Ask(vec![LibraryRequest::ClearResume { item: id }.into()])
                        }
                        None => Outcome::Nothing,
                    };
                }
                Act::Back => self.actions = None,
                Act::Play | Act::Right | Act::None => {}
            }
            return Outcome::Nothing;
        }
        if let Some(open) = self.open.as_mut() {
            let rows = open.rows();
            match act {
                Act::Move(by) => {
                    if rows > 0 {
                        open.focus =
                            (open.focus as isize + by).clamp(0, rows as isize - 1) as usize;
                        open.top = scroll_top(open.top, open.focus, rows);
                    }
                }
                Act::Ok if open.head() == 1 && open.focus == 0 => {
                    let at = SORTS.iter().position(|s| *s == open.sort).unwrap_or(0);
                    open.sort = SORTS[(at + 1) % SORTS.len()];
                    return Outcome::Ask(self.ask());
                }
                // a show opens on OK, plays its next episode on Play
                Act::Ok
                    if open
                        .focused()
                        .is_some_and(|i| i.kind() == ItemKind::Show && i.show.is_some()) =>
                {
                    if let Some(show) = open.focused().and_then(|i| i.show) {
                        return Outcome::Ask(self.open_show(show));
                    }
                }
                Act::Ok | Act::Play => {
                    if let Some(item) = open.focused() {
                        return Outcome::Play(item.id, item_label(item));
                    }
                }
                Act::Right => {
                    if let Some(item) = open.focused() {
                        self.actions = Some((item.clone(), 0));
                    }
                }
                Act::Back => self.open = self.open.take().and_then(|o| o.parent.map(|p| *p)),
                Act::None => {}
            }
            return Outcome::Nothing;
        }
        match act {
            Act::Move(by) => {
                // the last rows: Explore's
                let last = (MENU.len() + EXPLORE.len() - 1) as isize;
                self.menu_focus = (self.menu_focus as isize + by).clamp(0, last) as usize;
            }
            Act::Ok | Act::Right if self.menu_focus >= MENU.len() => {
                let Some(&kind) = EXPLORE.get(self.menu_focus - MENU.len()) else {
                    return Outcome::Nothing;
                };
                let (page, request) = ExplorePage::new(ExploreList::popular(kind), self.query());
                self.explore = Some(page);
                return Outcome::Ask(vec![request]);
            }
            Act::Ok | Act::Right => {
                if let Some(&(kind, page)) = MENU.get(self.menu_focus) {
                    self.open = Some(Open {
                        kind,
                        page,
                        sort: Sort::Title,
                        query: QueryId(0),
                        loaded: Loaded::Pending,
                        items: Vec::new(),
                        truncated: false,
                        focus: 0,
                        top: 0,
                        parent: None,
                    });
                    return Outcome::Ask(self.ask());
                }
            }
            Act::Back => return Outcome::Leave,
            Act::Play | Act::None => {}
        }
        Outcome::Nothing
    }

    /// The core's library news: answers fill the open page (or Explore's), changes ask it
    /// again or update an item in place, a scan's counts are kept. Returns what to ask of the
    /// core.
    pub fn event(&mut self, e: LibraryEvent) -> Vec<Request> {
        let mut out = Vec::new();
        if self.explore.is_some() {
            let next = self.query();
            match self.explore.as_mut().map(|p| p.event(&e, next)) {
                Some(Step::Ask(r)) => out.extend(r),
                Some(Step::Actions(item)) => self.actions = Some((*item, 0)),
                Some(Step::Nothing | Step::Play(..) | Step::Leave) | None => {}
            }
        }
        out.extend(self.shelves_event(e));
        out
    }

    fn shelves_event(&mut self, e: LibraryEvent) -> Vec<Request> {
        match e {
            LibraryEvent::Row { id, items, .. } => {
                self.answered(id, items.map(|items| (items, false)));
                Vec::new()
            }
            LibraryEvent::All { id, list, .. } => {
                self.answered(id, list.map(|l| (l.items, l.truncated)));
                Vec::new()
            }
            LibraryEvent::Item { item } | LibraryEvent::ItemChanged { item } => {
                if let Some(open) = self.open.as_mut() {
                    if let Some(i) = open.items.iter_mut().find(|i| i.id == item.id) {
                        *i = item.clone();
                    }
                    if let Some(parent) = open.parent.as_mut()
                        && let Some(i) = parent.items.iter_mut().find(|i| i.id == item.id)
                    {
                        *i = item.clone();
                    }
                }
                if let Some((shown, focus)) = self.actions.as_mut()
                    && shown.id == item.id
                {
                    *shown = item;
                    *focus = (*focus).min(actions(shown).len() - 1);
                }
                Vec::new()
            }
            LibraryEvent::RowChanged { row, kind } => {
                let page = match row {
                    Row::Resume => Some(Page::Resume),
                    Row::RecentlyAdded => Some(Page::Recent),
                    Row::TopOfYear => Some(Page::Top),
                    // not shown here
                    Row::Continue | Row::TopRated(_) => None,
                };
                if let Some(open) = self.open.as_mut()
                    && let Some(parent) = open.parent.as_mut()
                    && Some(parent.page) == page
                    && parent.kind == kind
                {
                    // asked again when it is back
                    parent.loaded = Loaded::Pending;
                }
                match &self.open {
                    Some(open) if Some(open.page) == page && open.kind == kind => self.ask(),
                    Some(_) | None => Vec::new(),
                }
            }
            LibraryEvent::ListChanged { kind } => match &self.open {
                Some(open)
                    if open.kind == kind && matches!(open.page, Page::All | Page::Episodes(_)) =>
                {
                    self.ask()
                }
                Some(_) | None => Vec::new(),
            },
            LibraryEvent::Episodes { id, episodes, .. } => {
                self.answered(
                    id,
                    episodes.map(|s| {
                        let all = s.seasons.into_iter().flat_map(|s| s.episodes);
                        (all.collect(), false)
                    }),
                );
                Vec::new()
            }
            // the show marked, or a season marked or removed: its episodes asked again
            LibraryEvent::EpisodesChanged { show } => match &self.open {
                Some(open) if open.page == Page::Episodes(show) => self.ask(),
                Some(_) | None => Vec::new(),
            },
            LibraryEvent::Scanning { counts } => {
                self.scan = Some((counts, false));
                Vec::new()
            }
            LibraryEvent::Scanned { counts } => {
                self.scan = Some((counts, true));
                Vec::new()
            }
            LibraryEvent::Matching { progress } => {
                self.matching = Some(progress);
                Vec::new()
            }
            // ratings came: a full list of the kind asked again (its rows come as
            // `RowChanged`)
            LibraryEvent::RatingsChanged { kind } => match &self.open {
                Some(open)
                    if open.kind == kind && matches!(open.page, Page::All | Page::Episodes(_)) =>
                {
                    self.ask()
                }
                Some(_) | None => Vec::new(),
            },
            // the places aren't this screen's; a refusal is the app's to say; this interface
            // shows no pictures, and an item's details come with it
            LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::Refused { .. }
            | LibraryEvent::ArtworkReset { .. }
            | LibraryEvent::StoreChecked { .. }
            | LibraryEvent::StoreRepairing
            | LibraryEvent::StoreRepaired { .. }
            | LibraryEvent::Picture { .. }
            | LibraryEvent::PictureReady { .. }
            | LibraryEvent::Artwork { .. }
            | LibraryEvent::Details { .. }
            // Explore's are its page's (above)
            | LibraryEvent::Explore { .. }
            | LibraryEvent::ExploreChanged { .. }
            | LibraryEvent::ExploreDetails { .. }
            // the text UI asks no search (the GPU UI's), nor Radarr or Sonarr
            | LibraryEvent::Search { .. }
            | LibraryEvent::TitleRequested { .. }
            | LibraryEvent::ArrStatus { .. }
            | LibraryEvent::ArrHookPreview { .. }
            | LibraryEvent::ArrHookDone { .. }
            | LibraryEvent::ArrTitleState { .. }
            | LibraryEvent::ArrChoices { .. }
            | LibraryEvent::ArrTitleGone { .. }
            | LibraryEvent::ArrTitleChanged { .. }
            // the text UI asks no file's information; an arrival is said by the app
            | LibraryEvent::FileInfo { .. }
            | LibraryEvent::Arrived { .. }
            // the text UI offers no next episode and skips no intro (the GPU UI's)
            | LibraryEvent::Marks { .. }
            // its player shows the name of the item it asked to play (a show's own, for a
            // show's item)
            | LibraryEvent::Playing { .. } => Vec::new(),
        }
    }

    fn answered(&mut self, id: QueryId, answer: Result<(Vec<Item>, bool), LibraryError>) {
        let Some(open) = self.open.as_mut().filter(|o| o.query == id) else {
            return;
        };
        match answer {
            Ok((items, truncated)) => {
                open.items = items;
                open.truncated = truncated;
                open.loaded = Loaded::Ready;
            }
            Err(e) => {
                open.items.clear();
                open.truncated = false;
                open.loaded = Loaded::Failed(e);
            }
        }
        let rows = open.rows();
        open.focus = open.focus.min(rows.saturating_sub(1));
        open.top = scroll_top(open.top, open.focus, rows);
        // an item whose actions show and that has gone from the page: they go
        if let Some((item, _)) = &self.actions
            && !open.items.iter().any(|i| i.id == item.id)
        {
            self.actions = None;
        }
    }
}

// --- words ---

/// A kind's name.
pub fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Films => "Films",
        Kind::Shows => "TV",
    }
}

pub fn page_label(p: Page) -> &'static str {
    match p {
        Page::Resume => "Resume",
        Page::Recent => "Recently added",
        Page::Top => "Top of the year",
        Page::All => "All",
        Page::Episodes(_) => "Episodes",
    }
}

pub fn sort_label(s: Sort) -> &'static str {
    match s {
        Sort::Title => "Title",
        Sort::Year => "Year",
        Sort::DateAdded => "Date added",
        Sort::Rating => "Rating",
        Sort::Runtime => "Length",
    }
}

/// An item's name: "Ten Lanterns (1999)", "Harbour Lights S01E02 · Low Tide".
pub fn item_label(item: &Item) -> String {
    match &item.title {
        Title::Film {
            title,
            edition,
            part,
        } => {
            let mut s = title.clone();
            if let Some(y) = item.year {
                s.push_str(&format!(" ({y})"));
            }
            if let Some(p) = part {
                s.push_str(&format!(" · Part {p}"));
            }
            if let Some(e) = edition {
                s.push_str(&format!(" · {e}"));
            }
            s
        }
        Title::Episode {
            show,
            season,
            episodes,
            hint,
            aired,
        } => {
            // TMDB's names once matched
            let show = item.show_details.as_ref().map_or(show, |d| &d.title);
            let hint = item
                .details
                .as_ref()
                .map(|d| &d.title)
                .filter(|t| !t.is_empty())
                .or(hint.as_ref());
            let mut s = show.clone();
            match (season, episodes.as_slice()) {
                (Some(season), [first, .., last]) => {
                    s.push_str(&format!(" S{season:02}E{first:02}-E{last:02}"))
                }
                (Some(season), [only]) => s.push_str(&format!(" S{season:02}E{only:02}")),
                (None, [first, ..]) => s.push_str(&format!(" E{first:02}")),
                (Some(season), []) => s.push_str(&format!(" S{season:02}")),
                (None, []) => {}
            }
            if let Some(d) = aired {
                s.push_str(&format!(" {:04}-{:02}-{:02}", d.year, d.month, d.day));
            }
            if let Some(h) = hint {
                s.push_str(&format!(" · {h}"));
            }
            s
        }
        Title::Show {
            name,
            episodes,
            seasons,
        } => {
            let mut s = name.clone();
            if let Some(y) = item.year {
                s.push_str(&format!(" ({y})"));
            }
            let eps = if *episodes == 1 {
                "episode"
            } else {
                "episodes"
            };
            s.push_str(&format!(" · {episodes} {eps}"));
            if *seasons > 1 {
                s.push_str(&format!(" in {seasons} seasons"));
            }
            s
        }
        Title::Unknown { name } => name.clone(),
    }
}

/// Where an item is with TMDB, for its actions' page.
pub fn match_label(m: MatchState) -> &'static str {
    match m {
        MatchState::Matched => "Matched",
        MatchState::Unmatched => "Unmatched: no clear answer (tried again weekly)",
        MatchState::Pending => "Waiting (a TMDB key is needed)",
        MatchState::NotAsked => "Not asked (not recognised)",
    }
}

/// What TMDB says of an item, as rows under its actions: (label, detail).
pub fn about(item: &Item) -> Vec<(String, String)> {
    let mut out = vec![("TMDB".to_string(), match_label(item.matched).to_string())];
    let own = item.details.as_deref();
    let show = item.show_details.as_deref();
    let main = own.filter(|_| show.is_none()).or(show);
    let Some(d) = main else {
        return out;
    };
    if let Some(e) = own.filter(|_| show.is_some()) {
        if let Some(o) = &e.overview {
            out.push(("Episode".into(), short(o)));
        }
    } else if let Some(o) = &d.overview {
        out.push(("Overview".into(), short(o)));
    }
    let runtime = own.and_then(|e| e.runtime).or(d.runtime);
    let mut facts: Vec<String> = Vec::new();
    if let Some(r) = runtime {
        facts.push(format!("{} min", r.as_secs() / 60));
    }
    if let Some(c) = &d.certification {
        facts.push(format!("Rated {c}"));
    }
    if !d.genres.is_empty() {
        facts.push(d.genres.join(", "));
    }
    if !facts.is_empty() {
        out.push(("About".into(), facts.join(" · ")));
    }
    if !d.cast.is_empty() {
        let names: Vec<&str> = d.cast.iter().take(4).map(|c| c.name.as_str()).collect();
        out.push(("Cast".into(), names.join(", ")));
    }
    if !d.directors.is_empty() {
        let who = if show.is_some() {
            "Created by"
        } else {
            "Directed by"
        };
        out.push((who.into(), d.directors.join(", ")));
    }
    if let Some(r) = item.ratings().and_then(ratings_text) {
        out.push(("Ratings".into(), r));
    }
    out
}

/// A title's ratings in words: "IMDb 7.4 · Critics 93% · Audience 88%"; none without any.
pub fn ratings_text(r: &Ratings) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(s) = r.imdb {
        parts.push(format!("IMDb {}.{}", s.value / 10, s.value % 10));
    }
    if let Some(s) = r.rt_critics {
        parts.push(format!("Critics {}%", s.value));
    }
    if let Some(s) = r.rt_audience {
        parts.push(format!("Audience {}%", s.value));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// A long text cut to a row's width.
pub(crate) fn short(text: &str) -> String {
    const MAX: usize = 90;
    let t = text.trim();
    if t.chars().count() <= MAX {
        return t.to_string();
    }
    let cut: String = t.chars().take(MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

/// An item's state, on the right: watched, where it stopped, or its length.
pub fn item_detail(item: &Item) -> String {
    let s = &item.state;
    match (s.watched, s.resume, s.duration) {
        (true, _, _) => "Watched".to_string(),
        (false, Some(at), Some(of)) => format!("{} of {}", format::time(at), format::time(of)),
        (false, Some(at), None) => format!("From {}", format::time(at)),
        (false, None, Some(of)) => format::time(of),
        (false, None, None) => String::new(),
    }
}

pub fn action_label(a: Action, item: &Item) -> (&'static str, String) {
    match a {
        Action::Play => (
            "Play",
            item.state
                .resume
                .map(|at| {
                    format!(
                        "From {}",
                        format::time(at.saturating_sub(Duration::from_secs(5)))
                    )
                })
                .unwrap_or_else(|| "From the start".to_string()),
        ),
        Action::Episodes => ("Episodes", "Every episode on the box".to_string()),
        Action::Watched(true) => ("Mark watched", String::new()),
        Action::Watched(false) => ("Mark unwatched", String::new()),
        Action::ClearResume => ("Clear resume point", String::new()),
    }
}

/// Why a page is empty, or why it failed.
pub fn page_notice(open: &Open) -> Option<String> {
    match &open.loaded {
        Loaded::Pending => Some("Loading…".to_string()),
        Loaded::Failed(e) => Some(library_failure(e)),
        Loaded::Ready if open.items.is_empty() => Some(match open.page {
            Page::Resume => "Nothing in progress".to_string(),
            Page::Top => "Nothing rated out in the last 12 months".to_string(),
            Page::Recent | Page::All | Page::Episodes(_) => {
                "Nothing here yet: Power › Update library scans the places".to_string()
            }
        }),
        Loaded::Ready => None,
    }
}

/// A library refusal or failure, in words.
pub fn library_failure(e: &LibraryError) -> String {
    match e {
        LibraryError::NotYet(NotYet::Ratings) => "Not available yet: needs ratings".to_string(),
        LibraryError::NotYet(NotYet::Details) => "Not available yet: needs details".to_string(),
        LibraryError::NotYet(NotYet::Episodes) => {
            "Not available yet: needs episode lists".to_string()
        }
        LibraryError::NotYet(NotYet::Picture) => "The picture is being fetched".to_string(),
        LibraryError::NoPicture => "No picture".to_string(),
        LibraryError::Unreachable => "TMDB can't be reached".to_string(),
        LibraryError::NoLibrary => "The library isn't available".to_string(),
        LibraryError::Store { code } => format!("The library failed (SQLite error {code})"),
        LibraryError::Busy => "The library is busy: try again".to_string(),
        LibraryError::NoSuchItem => "That item is no longer in the library".to_string(),
        LibraryError::Missing => "Its file is missing (its place offline?)".to_string(),
        LibraryError::Playback(r) => media::playback_refusal(*r).to_string(),
        LibraryError::Backlog => "Too much asked at once: try again".to_string(),
        LibraryError::Probe(p) => match p {
            ProbeError::NotFound => "The file isn't there".to_string(),
            ProbeError::Unreadable => "The file can't be read".to_string(),
            ProbeError::NotMedia => "The file isn't media FFmpeg reads".to_string(),
            ProbeError::TimedOut => "Reading the file took too long".to_string(),
            ProbeError::NoProbe => "This build can't read files".to_string(),
        },
    }
}

/// An arrival, in words: "Downloaded: <title>" for a title asked for through Tern, else
/// "New: <title>"; a show's episode by its number, several by their count.
pub fn arrival_words(a: &Arrival) -> String {
    let lead = if a.requested { "Downloaded" } else { "New" };
    match (a.kind, a.episode, a.count) {
        (Kind::Shows, _, n) if n > 1 => format!("{lead}: {} ({n} episodes)", a.title),
        (Kind::Shows, Some((s, e)), _) => format!("{lead}: {} S{s:02}E{e:02}", a.title),
        (Kind::Films | Kind::Shows, _, _) => format!("{lead}: {}", a.title),
    }
}

/// The power screen's "Update library" detail: the last scan's counts, then where
/// matching stands while it has something to say.
pub fn scan_detail(scan: Option<&(ScanCounts, bool)>, matching: Option<&MatchProgress>) -> String {
    let scan = scan_only(scan);
    match matching.and_then(matching_detail) {
        Some(m) => format!("{scan}; {m}"),
        None => scan,
    }
}

/// Where matching stands, in a few words; none when there is nothing to say (done with
/// nothing unmatched, no key).
pub fn matching_detail(m: &MatchProgress) -> Option<String> {
    let total = m.films.total + m.shows.total;
    let done = total.saturating_sub(m.films.to_do + m.shows.to_do);
    match m.activity {
        MatchActivity::Running => Some(format!("matching {done} of {total}")),
        MatchActivity::Offline { retry_in } => Some(format!(
            "TMDB can't be reached: tried again in {} s",
            retry_in.as_secs().max(1)
        )),
        MatchActivity::KeyRefused => Some("TMDB refused the key".to_string()),
        MatchActivity::Done | MatchActivity::NoKey => None,
    }
}

fn scan_only(scan: Option<&(ScanCounts, bool)>) -> String {
    match scan {
        None => "Scan the places for new files".to_string(),
        Some((c, false)) => format!(
            "Scanning: place {} of {}, {} files, {} new",
            (c.places_done + 1).min(c.places.max(1)),
            c.places,
            c.files,
            c.new
        ),
        Some((c, true)) => {
            let mut s = format!(
                "Done: {} files, {} new, {} missing",
                c.files, c.new, c.missing
            );
            if c.offline > 0 {
                s.push_str(&format!(", {} offline", c.offline));
            }
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::UserState;

    fn film(id: u64, title: &str, resume: Option<u64>, watched: bool) -> Item {
        Item {
            id: ItemId(id),
            title: Title::Film {
                title: title.into(),
                edition: None,
                part: None,
            },
            year: Some(1999),
            state: UserState {
                resume: resume.map(Duration::from_secs),
                duration: Some(Duration::from_secs(5400)),
                watched,
            },
            artwork: None,
            show: None,
            matched: MatchState::Pending,
            details: None,
            show_details: None,
        }
    }

    fn query_of(r: &[Request]) -> QueryId {
        match r {
            [Request::Library(LibraryRequest::Row { id, .. } | LibraryRequest::All { id, .. })] => {
                *id
            }
            other => panic!("not one query: {other:?}"),
        }
    }

    #[test]
    fn the_menu_opens_pages_and_back_leaves() {
        let mut s = Shelves::default();
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("a page asked")
        };
        assert!(matches!(
            r.as_slice(),
            [Request::Library(LibraryRequest::Row {
                row: Row::Resume,
                kind: Kind::Films,
                limit: ROW_LIMIT,
                ..
            })]
        ));
        assert_eq!(s.key(Key::Back, true), Outcome::Nothing);
        assert!(s.open.is_none());
        for _ in 0..10 {
            s.key(Key::Down, true);
        }
        // the last rows: Explore's, TV's last, its Popular first; Back returns to the menu
        assert_eq!(s.menu_focus, MENU.len() + 1);
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("Explore asked")
        };
        assert!(matches!(
            r.as_slice(),
            [Request::Library(LibraryRequest::Explore {
                list: ExploreList::PopularShows,
                ..
            })]
        ));
        assert!(s.explore.is_some());
        assert_eq!(s.key(Key::Back, true), Outcome::Nothing);
        assert!(s.explore.is_none() && s.open.is_none());
        // the films' above it
        s.key(Key::Up, true);
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("Explore asked")
        };
        assert!(matches!(
            r.as_slice(),
            [Request::Library(LibraryRequest::Explore {
                list: ExploreList::Popular,
                ..
            })]
        ));
        assert_eq!(s.key(Key::Back, true), Outcome::Nothing);
        s.key(Key::Up, true);
        assert_eq!(s.menu_focus, MENU.len() - 1);
        let Outcome::Ask(r) = s.key(Key::Right, true) else {
            panic!("a page asked")
        };
        assert!(matches!(
            r.as_slice(),
            [Request::Library(LibraryRequest::All {
                kind: Kind::Shows,
                sort: Sort::Title,
                ..
            })]
        ));
        s.key(Key::Left, true);
        assert_eq!(s.key(Key::Exit, true), Outcome::Leave);
    }

    #[test]
    fn a_page_plays_changes_order_and_follows_the_core() {
        let mut s = Shelves {
            menu_focus: 3, // Films · All
            ..Shelves::default()
        };
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("asked")
        };
        let id = query_of(&r);
        let items = vec![film(1, "A", None, false), film(2, "B", Some(600), false)];
        // an answer under another id is dropped
        s.event(LibraryEvent::All {
            id: QueryId(99),
            kind: Kind::Films,
            sort: Sort::Title,
            list: Ok(tern_api::library::List {
                items: vec![],
                truncated: false,
            }),
        });
        assert_eq!(
            s.open.as_ref().map(|o| o.loaded.clone()),
            Some(Loaded::Pending)
        );
        s.event(LibraryEvent::All {
            id,
            kind: Kind::Films,
            sort: Sort::Title,
            list: Ok(tern_api::library::List {
                items: items.clone(),
                truncated: false,
            }),
        });
        // OK on the order's row: the next order, asked again
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("asked again")
        };
        assert!(matches!(
            r.as_slice(),
            [Request::Library(LibraryRequest::All {
                sort: Sort::Year,
                ..
            })]
        ));
        let id = query_of(&r);
        s.event(LibraryEvent::All {
            id,
            kind: Kind::Films,
            sort: Sort::Year,
            list: Ok(tern_api::library::List {
                items,
                truncated: false,
            }),
        });
        s.key(Key::Down, true);
        s.key(Key::Down, true);
        assert_eq!(
            s.key(Key::Play, true),
            Outcome::Play(ItemId(2), "B (1999)".into())
        );
        // the list changed: asked again, the focus kept
        let r = s.event(LibraryEvent::ListChanged { kind: Kind::Films });
        assert_eq!(r.len(), 1);
        assert!(
            s.event(LibraryEvent::ListChanged { kind: Kind::Shows })
                .is_empty()
        );
        assert!(
            s.event(LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: Kind::Films
            })
            .is_empty(),
            "not this page's"
        );
        assert_eq!(s.open.as_ref().map(|o| o.focus), Some(2));
    }

    #[test]
    fn an_item_s_actions_follow_its_state() {
        let mut s = Shelves::default();
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("asked")
        };
        let id = query_of(&r);
        s.event(LibraryEvent::Row {
            id,
            row: Row::Resume,
            kind: Kind::Films,
            items: Ok(vec![film(5, "C", Some(2400), false)]),
        });
        s.key(Key::Right, true);
        let (item, _) = s.actions.clone().expect("actions");
        assert_eq!(
            actions(&item),
            [Action::Play, Action::Watched(true), Action::ClearResume]
        );
        assert_eq!(action_label(Action::Play, &item).1, "From 39:55");
        s.key(Key::Down, true);
        assert_eq!(
            s.key(Key::Select, true),
            Outcome::Ask(vec![
                LibraryRequest::SetWatched {
                    item: ItemId(5),
                    watched: true
                }
                .into()
            ])
        );
        assert!(s.actions.is_none());
        // the core's word on the item: updated in place
        s.event(LibraryEvent::Item {
            item: film(5, "C", None, true),
        });
        let open = s.open.as_ref().expect("open");
        assert_eq!(item_detail(&open.items[0]), "Watched");
        s.key(Key::Right, true);
        s.key(Key::Down, true);
        s.key(Key::Down, true);
        assert_eq!(
            s.key(Key::Select, true),
            Outcome::Ask(vec![
                LibraryRequest::SetWatched {
                    item: ItemId(5),
                    watched: false
                }
                .into()
            ]),
            "two actions only: no resume point to clear"
        );
        s.key(Key::Right, true);
        assert!(s.actions.is_some());
        s.key(Key::Back, true);
        assert!(s.actions.is_none() && s.open.is_some());
    }

    #[test]
    fn words() {
        let ep = Item {
            id: ItemId(1),
            title: Title::Episode {
                show: "Harbour Lights".into(),
                season: Some(1),
                episodes: vec![2],
                hint: Some("Low Tide".into()),
                aired: None,
            },
            year: None,
            state: UserState {
                resume: Some(Duration::from_secs(720)),
                duration: Some(Duration::from_secs(2700)),
                watched: false,
            },
            artwork: None,
            show: None,
            matched: MatchState::NotAsked,
            details: None,
            show_details: None,
        };
        assert_eq!(item_label(&ep), "Harbour Lights S01E02 · Low Tide");
        assert_eq!(item_detail(&ep), "12:00 of 45:00");
        assert_eq!(
            scan_detail(
                Some(&(
                    ScanCounts {
                        places: 2,
                        places_done: 2,
                        offline: 1,
                        files: 10,
                        new: 3,
                        missing: 0,
                        ..ScanCounts::default()
                    },
                    true
                )),
                None
            ),
            "Done: 10 files, 3 new, 0 missing, 1 offline"
        );
        // matching, after the scan's counts while it has something to say
        let counts = |total, to_do| tern_api::library::MatchCounts {
            total,
            matched: total - to_do,
            unmatched: 0,
            to_do,
        };
        let mut m = MatchProgress {
            activity: MatchActivity::Running,
            films: counts(140, 20),
            shows: counts(30, 30),
            pictures: 40,
            picture_bytes: 0,
            pictures_to_fetch: 500,
        };
        let done = Some(&(
            ScanCounts {
                files: 10,
                ..ScanCounts::default()
            },
            true,
        ));
        assert_eq!(
            scan_detail(done, Some(&m)),
            "Done: 10 files, 0 new, 0 missing; matching 120 of 170"
        );
        m.activity = MatchActivity::Offline {
            retry_in: std::time::Duration::from_secs(8),
        };
        assert_eq!(
            matching_detail(&m).as_deref(),
            Some("TMDB can't be reached: tried again in 8 s")
        );
        for quiet in [MatchActivity::Done, MatchActivity::NoKey] {
            m.activity = quiet;
            assert_eq!(scan_detail(None, Some(&m)), "Scan the places for new files");
        }
    }

    #[test]
    fn a_show_opens_its_episodes_and_back_returns_to_the_shows() {
        use tern_api::library::{CastMember, Details, List, Season, ShowEpisodes};
        let mut s = Shelves {
            menu_focus: 7, // TV · All
            ..Shelves::default()
        };
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("asked")
        };
        let id = query_of(&r);
        let show = Item {
            id: ItemId(1 << 62 | 4),
            title: Title::Show {
                name: "Harbour Lights".into(),
                episodes: 3,
                seasons: 2,
            },
            year: Some(2019),
            show: Some(ShowId(4)),
            matched: MatchState::Matched,
            details: Some(Box::new(Details {
                title: "Harbour Lights".into(),
                overview: Some("A keeper and her neighbours.".into()),
                runtime: Some(Duration::from_secs(42 * 60)),
                genres: vec!["Drama".into()],
                certification: Some("12".into()),
                cast: vec![CastMember {
                    name: "Gil Park".into(),
                    character: None,
                    profile: None,
                }],
                directors: vec!["Fen Hale".into()],
                ..Details::default()
            })),
            ..film(0, "x", None, false)
        };
        s.event(LibraryEvent::All {
            id,
            kind: Kind::Shows,
            sort: Sort::Title,
            list: Ok(List {
                items: vec![show.clone()],
                truncated: false,
            }),
        });
        assert_eq!(
            item_label(&show),
            "Harbour Lights (2019) · 3 episodes in 2 seasons"
        );
        // its actions: Episodes among them, and what TMDB says
        s.key(Key::Down, true);
        s.key(Key::Right, true);
        let (shown, _) = s.actions.clone().expect("actions");
        assert_eq!(
            actions(&shown),
            [Action::Play, Action::Episodes, Action::Watched(true)]
        );
        let rows = about(&shown);
        assert_eq!(rows[0], ("TMDB".into(), "Matched".into()));
        assert!(rows.contains(&("About".into(), "42 min · Rated 12 · Drama".into())));
        assert!(rows.contains(&("Directed by".into(), "Fen Hale".into())));
        s.key(Key::Back, true);
        // OK on a show: its episodes
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("its episodes asked")
        };
        let [
            Request::Library(LibraryRequest::Episodes {
                id,
                show: ShowId(4),
            }),
        ] = r.as_slice()
        else {
            panic!("{r:?}")
        };
        let mut ep = film(7, "x", None, false);
        ep.title = Title::Episode {
            show: "harbour lights".into(),
            season: Some(1),
            episodes: vec![1],
            hint: None,
            aired: None,
        };
        ep.show = Some(ShowId(4));
        ep.details = Some(Box::new(Details {
            title: "Fog".into(),
            ..Details::default()
        }));
        ep.show_details = show.details.clone();
        s.event(LibraryEvent::Episodes {
            id: *id,
            show: ShowId(4),
            episodes: Ok(Box::new(ShowEpisodes {
                item: show.clone(),
                seasons: vec![Season {
                    number: Some(1),
                    name: Some("Season 1".into()),
                    poster: None,
                    episodes: vec![ep.clone()],
                }],
            })),
        });
        let open = s.open.as_ref().expect("the show's page");
        assert_eq!(open.page, Page::Episodes(ShowId(4)));
        assert_eq!(item_label(&open.items[0]), "Harbour Lights S01E01 · Fog");
        assert_eq!(
            s.key(Key::Select, true),
            Outcome::Play(ItemId(7), "Harbour Lights S01E01 · Fog".into())
        );
        // a season of it marked or removed: its episodes asked again; another show's: not
        assert!(
            s.event(LibraryEvent::EpisodesChanged { show: ShowId(5) })
                .is_empty()
        );
        assert!(matches!(
            s.event(LibraryEvent::EpisodesChanged { show: ShowId(4) })
                .as_slice(),
            [Request::Library(LibraryRequest::Episodes {
                show: ShowId(4),
                ..
            })]
        ));
        // Back: the shows again, the focus where it was
        s.key(Key::Back, true);
        let open = s.open.as_ref().expect("the shows");
        assert_eq!((open.page, open.focus), (Page::All, 1));
        // marked there: the show's own item, every episode of it
        let marked = |s: &mut Shelves| {
            s.key(Key::Right, true);
            let (item, _) = s.actions.clone().expect("actions");
            let at = actions(&item)
                .iter()
                .position(|a| *a == Action::Watched(true))
                .expect("a mark");
            for _ in 0..at {
                s.key(Key::Down, true);
            }
            s.key(Key::Select, true)
        };
        let mark = |item| {
            let watched = true;
            Outcome::Ask(vec![LibraryRequest::SetWatched { item, watched }.into()])
        };
        assert_eq!(marked(&mut s), mark(show.id));
        // in "Recently added" the show stands as its newest episode, named as that episode:
        // the mark is that episode's, no action there is for the whole show
        s.key(Key::Back, true);
        s.menu_focus = 5;
        assert_eq!(MENU[s.menu_focus], (Kind::Shows, Page::Recent));
        let Outcome::Ask(r) = s.key(Key::Select, true) else {
            panic!("the row asked")
        };
        let [Request::Library(LibraryRequest::Row { id, row, kind, .. })] = r.as_slice() else {
            panic!("{r:?}")
        };
        s.event(LibraryEvent::Row {
            id: *id,
            row: *row,
            kind: *kind,
            items: Ok(vec![ep.clone()]),
        });
        assert_eq!(item_label(&ep), "Harbour Lights S01E01 · Fog");
        assert_eq!(actions(&ep), [Action::Play, Action::Watched(true)]);
        assert_eq!(marked(&mut s), mark(ep.id));
        // an unmatched film says so
        let mut f = film(9, "Quiet", None, false);
        f.matched = MatchState::Unmatched;
        assert!(about(&f)[0].1.starts_with("Unmatched"));
        assert_eq!(about(&f).len(), 1);
    }
}
