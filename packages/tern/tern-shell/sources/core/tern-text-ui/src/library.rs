// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library screen's model (the reference use of `tern_api::library`): a menu of the
//! shelves (Films and TV, each with its "Resume", "Recently added" and "All" page), a page of
//! items as the core answered it, and an item's actions. No paths: an item is played by its
//! id (`LibraryRequest::Play`), and the core opens its file at its resume point.
//!
//! Keys, remote first:
//! - The menu: Up and Down move, OK or Right opens a page, Back, Left or Exit return to the
//!   top list.
//! - A page: Up and Down move (Page and Channel keys by a page), OK or Play plays the item,
//!   Right opens its actions, Back, Left or Exit return to the menu. "All" has a first row,
//!   its order: OK on it changes the order (title, year, date added) and asks again.
//! - An item's actions (Play; Mark watched or unwatched; Clear the resume point, when it has
//!   one): Up and Down choose, OK does it, Back, Left or Exit return to the page.
//!
//! The pages follow the core: a row or list it says changed is asked again (the focus kept by
//! its place), an item it says changed is updated in place.

use std::time::Duration;

use tern_api::Request;
use tern_api::input::Key;
use tern_api::library::{
    Item, ItemId, Kind, LibraryError, LibraryEvent, LibraryRequest, NotYet, QueryId, Row,
    ScanCounts, Sort, Title,
};

use crate::app::{ROWS_VISIBLE, scroll_top};
use crate::format;
use crate::media;

/// The items a row page asks for.
pub const ROW_LIMIT: u16 = 50;
/// The orders "All" goes through, in turn.
pub const SORTS: [Sort; 3] = [Sort::Title, Sort::Year, Sort::DateAdded];

/// A page of a kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Resume,
    Recent,
    All,
}

/// The menu's rows, in order: each kind's three pages.
pub const MENU: [(Kind, Page); 6] = [
    (Kind::Films, Page::Resume),
    (Kind::Films, Page::Recent),
    (Kind::Films, Page::All),
    (Kind::Shows, Page::Resume),
    (Kind::Shows, Page::Recent),
    (Kind::Shows, Page::All),
];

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
    Watched(bool),
    ClearResume,
}

/// The actions of an item, as it is now.
pub fn actions(item: &Item) -> Vec<Action> {
    let mut out = vec![Action::Play, Action::Watched(!item.state.watched)];
    if item.state.resume.is_some() {
        out.push(Action::ClearResume);
    }
    out
}

/// What a key does on the library screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// Up and Down (held too), the page keys by a page.
    Move(isize),
    Ok,
    Play,
    Right,
    Back,
    None,
}

impl Act {
    fn of(key: Key, pressed: bool) -> Act {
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
            Page::All => LibraryRequest::All {
                id,
                kind: open.kind,
                sort: open.sort,
            },
        };
        vec![r.into()]
    }

    /// A key, pressed (`pressed`) or held.
    pub fn key(&mut self, key: Key, pressed: bool) -> Outcome {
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
                    self.actions = None;
                    return match chosen {
                        Some(Action::Play) => Outcome::Play(id, name),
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
                Act::Back => self.open = None,
                Act::None => {}
            }
            return Outcome::Nothing;
        }
        match act {
            Act::Move(by) => {
                self.menu_focus =
                    (self.menu_focus as isize + by).clamp(0, MENU.len() as isize - 1) as usize;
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
                    });
                    return Outcome::Ask(self.ask());
                }
            }
            Act::Back => return Outcome::Leave,
            Act::Play | Act::None => {}
        }
        Outcome::Nothing
    }

    /// The core's library news: answers fill the open page, changes ask it again or update
    /// an item in place, a scan's counts are kept. Returns what to ask of the core.
    pub fn event(&mut self, e: LibraryEvent) -> Vec<Request> {
        match e {
            LibraryEvent::Row { id, items, .. } => {
                self.answered(id, items.map(|items| (items, false)));
                Vec::new()
            }
            LibraryEvent::All { id, list, .. } => {
                self.answered(id, list.map(|l| (l.items, l.truncated)));
                Vec::new()
            }
            LibraryEvent::Item { item } => {
                if let Some(open) = self.open.as_mut()
                    && let Some(i) = open.items.iter_mut().find(|i| i.id == item.id)
                {
                    *i = item.clone();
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
                    Row::TopOfYear | Row::Continue => None,
                };
                match &self.open {
                    Some(open) if Some(open.page) == page && open.kind == kind => self.ask(),
                    Some(_) | None => Vec::new(),
                }
            }
            LibraryEvent::ListChanged { kind } => match &self.open {
                Some(open) if open.page == Page::All && open.kind == kind => self.ask(),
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
            // the places aren't this screen's; a refusal is the app's to say
            LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::Refused { .. } => Vec::new(),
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
        Page::All => "All",
    }
}

pub fn sort_label(s: Sort) -> &'static str {
    match s {
        Sort::Title => "Title",
        Sort::Year => "Year",
        Sort::DateAdded => "Date added",
        Sort::Rating => "Rating",
        Sort::Runtime => "Runtime",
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
        Title::Unknown { name } => name.clone(),
    }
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
            Page::Recent | Page::All => {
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
        LibraryError::NoLibrary => "The library isn't available".to_string(),
        LibraryError::Store { code } => format!("The library failed (SQLite error {code})"),
        LibraryError::Busy => "The library is busy: try again".to_string(),
        LibraryError::NoSuchItem => "That item is no longer in the library".to_string(),
        LibraryError::Missing => "Its file is missing (its place offline?)".to_string(),
        LibraryError::Playback(r) => media::playback_refusal(*r).to_string(),
        LibraryError::Backlog => "Too much asked at once: try again".to_string(),
    }
}

/// The power screen's "Update library" detail: the last scan's counts.
pub fn scan_detail(scan: Option<&(ScanCounts, bool)>) -> String {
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
            menu_focus: 2, // Films · All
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
        };
        assert_eq!(item_label(&ep), "Harbour Lights S01E02 · Low Tide");
        assert_eq!(item_detail(&ep), "12:00 of 45:00");
        assert_eq!(
            scan_detail(Some(&(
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
            ))),
            "Done: 10 files, 3 new, 0 missing, 1 offline"
        );
    }
}
