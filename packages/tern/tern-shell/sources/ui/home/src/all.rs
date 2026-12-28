// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The full library of a shelf (docs/ui/design.md, "The full library"), as decisions: every
//! film or every show the core has (a show one tile, its episodes behind it), as a grid of
//! posters, seven a row, under a sort chooser
//! in a capsule (Title, Year, Date added, Rating, Runtime; by rating, the core says "not yet"
//! while no ratings were fetched, shown as the list's failure). It opens on OK on the Movies or TV icon, sorted as it was last.
//!
//! Keys: in the grid Left and Right move along a row, Up and Down by a row keeping the column
//! (into a shorter last row at its last tile), the page and channel keys by three rows; Up from
//! the first row reaches the chooser, where Left and Right move between the sorts that can be
//! chosen and OK chooses (the list is asked again in that order), Down returns to the grid
//! where it was. Right from a row's last tile goes onto the scroll bar of a list too long to
//! fit (`crate::scrollbar`). OK or Play on a tile plays it, except OK on a show, which opens
//! its seasons and episodes (`crate::show`; Play plays its next episode). Back, from either,
//! closes the list.

use tern_api::input::Key;
use tern_api::library::{Item, Kind, LibraryError, List, Sort};

/// Posters a row of the grid holds (the rows' columns).
pub const COLUMNS: usize = crate::home::VISIBLE;
/// The page keys move by three rows.
const PAGE: usize = 3 * COLUMNS;
/// The sorts, in the chooser's order.
pub const SORTS: [Sort; 5] = [
    Sort::Title,
    Sort::Year,
    Sort::DateAdded,
    Sort::Rating,
    Sort::Runtime,
];

/// Whether the chooser offers a sort: all of them, the core answering each (by rating:
/// "not yet" while no ratings were fetched).
pub fn offered(s: Sort) -> bool {
    match s {
        Sort::Title | Sort::Year | Sort::DateAdded | Sort::Rating | Sort::Runtime => true,
    }
}

/// A sort's place in the chooser.
pub fn sort_index(s: Sort) -> usize {
    SORTS.iter().position(|x| *x == s).unwrap_or(0)
}

/// Where the list's answer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loading {
    Pending,
    Ready,
    Failed(LibraryError),
}

/// What a key in the list asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Ask the list (again) in this order.
    Ask(Kind, Sort),
    /// The order shown was turned round (the list is already turned): to be remembered.
    Turned(Kind),
    Play(Item),
    /// Open a show's seasons and episodes.
    Open(Item),
    Close,
}

/// A shelf's order as it is remembered (the core's `ui.sort.films`, `ui.sort.shows`): the
/// order, and which orders are shown reversed from the core's own direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order {
    pub sort: usize,
    pub reversed: [bool; SORTS.len()],
}

impl Order {
    /// From the packed number (tern-api's `settings`, "A UI's memory"); an order not offered
    /// is Title.
    pub fn unpack(n: i64) -> Order {
        let n = u8::try_from(n).unwrap_or(0);
        let sort = usize::from(n & 7);
        let mut reversed = [false; SORTS.len()];
        for (i, r) in reversed.iter_mut().enumerate() {
            *r = n >> (3 + i) & 1 == 1;
        }
        Order {
            sort: if sort < SORTS.len() && offered(SORTS[sort]) {
                sort
            } else {
                0
            },
            reversed,
        }
    }

    pub fn pack(&self) -> i64 {
        let bits = self
            .reversed
            .iter()
            .enumerate()
            .fold(0i64, |n, (i, r)| n | (i64::from(*r) << (3 + i)));
        bits | (self.sort as i64 & 7)
    }
}

/// Whether an order runs upwards (A to Z, the shortest first) as the core gives it.
pub fn ascends(s: Sort) -> bool {
    match s {
        Sort::Title | Sort::Runtime => true,
        Sort::Year | Sort::DateAdded | Sort::Rating => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllView {
    pub kind: Kind,
    /// The order shown (or asked).
    pub sort: Sort,
    /// The orders shown reversed from the core's own direction, by their place in [`SORTS`].
    pub reversed: [bool; SORTS.len()],
    pub loading: Loading,
    pub items: Vec<Item>,
    /// The core's list stopped short.
    pub truncated: bool,
    /// The focused tile.
    pub focus: usize,
    /// The chooser has the focus: the sort focused in it.
    pub chooser: Option<Sort>,
}

impl AllView {
    /// The list of `kind` opened in `sort`: its request ([`Step::Ask`]).
    #[cfg(test)]
    pub fn open(kind: Kind, sort: Sort) -> (AllView, Step) {
        AllView::open_as(kind, sort, [false; SORTS.len()])
    }

    /// The same, with the orders' remembered directions.
    pub fn open_as(kind: Kind, sort: Sort, reversed: [bool; SORTS.len()]) -> (AllView, Step) {
        let v = AllView {
            kind,
            sort,
            reversed,
            loading: Loading::Pending,
            items: Vec::new(),
            truncated: false,
            focus: 0,
            chooser: None,
        };
        (v, Step::Ask(kind, sort))
    }

    /// The core's answer: kept if it is for this list as it is now; whether it was. The focus
    /// stays on the item it was on, if it is still there.
    pub fn answered(&mut self, kind: Kind, sort: Sort, list: Result<List, LibraryError>) -> bool {
        if (kind, sort) != (self.kind, self.sort) {
            return false;
        }
        let was = self.items.get(self.focus).map(|i| i.id);
        match list {
            Ok(l) => {
                self.items = l.items;
                if self.reversed[sort_index(sort)] {
                    self.items.reverse();
                }
                self.truncated = l.truncated;
                self.loading = Loading::Ready;
            }
            Err(e) => {
                self.items.clear();
                self.truncated = false;
                self.loading = Loading::Failed(e);
            }
        }
        self.focus = was
            .and_then(|id| self.items.iter().position(|i| i.id == id))
            .unwrap_or(self.focus)
            .min(self.items.len().saturating_sub(1));
        true
    }

    /// Whether the order shown runs upwards now.
    pub fn upwards(&self) -> bool {
        ascends(self.sort) != self.reversed[sort_index(self.sort)]
    }

    /// The order as it is to be remembered.
    pub fn order(&self) -> Order {
        Order {
            sort: sort_index(self.sort),
            reversed: self.reversed,
        }
    }

    /// An item as it is now, in place.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        let mut changed = false;
        for i in self.items.iter_mut().filter(|i| i.id == item.id) {
            if i != item {
                *i = item.clone();
                changed = true;
            }
        }
        changed
    }

    /// The chooser's sort to the left or right of `from`, skipping those not offered.
    fn next_offered(from: Sort, right: bool) -> Option<Sort> {
        let at = sort_index(from);
        let pick = |s: &&Sort| offered(**s);
        if right {
            SORTS.iter().skip(at + 1).find(pick).copied()
        } else {
            SORTS.iter().take(at).rev().find(pick).copied()
        }
    }

    /// A key (`repeat`: a held key's repeat; only the moves act on those).
    pub fn key(&mut self, key: Key, repeat: bool) -> Step {
        let moves = matches!(
            key,
            Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::PageUp
                | Key::PageDown
                | Key::ChannelUp
                | Key::ChannelDown
        );
        if repeat && !moves {
            return Step::Nothing;
        }
        if matches!(key, Key::Back | Key::Exit) {
            return Step::Close;
        }
        match self.chooser {
            Some(s) => self.key_chooser(key, s),
            None => self.key_grid(key),
        }
    }

    fn key_chooser(&mut self, key: Key, at: Sort) -> Step {
        match key {
            Key::Left | Key::Right => match AllView::next_offered(at, key == Key::Right) {
                Some(s) => self.chooser = Some(s),
                // Left off the first order: back to the top bar (the list closes, the
                // focus is where it was opened from)
                None if key == Key::Left => return Step::Close,
                None => {}
            },
            // Up from the orders: the top bar too
            Key::Up => return Step::Close,
            Key::Down => self.chooser = None,
            Key::Select => {
                if at != self.sort || matches!(self.loading, Loading::Failed(_)) {
                    self.sort = at;
                    self.loading = Loading::Pending;
                    self.focus = 0;
                    return Step::Ask(self.kind, at);
                }
                // the order shown: turned round, the focus on its first
                let i = sort_index(at);
                self.reversed[i] = !self.reversed[i];
                self.items.reverse();
                self.focus = 0;
                return Step::Turned(self.kind);
            }
            Key::PageUp
            | Key::PageDown
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::Back
            | Key::Exit
            | Key::Play
            | Key::PlayPause
            | Key::Pause
            | Key::Stop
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
            | Key::Power => {}
        }
        Step::Nothing
    }

    fn key_grid(&mut self, key: Key) -> Step {
        let n = self.items.len();
        let at = self.focus;
        match key {
            Key::Left => {
                if !at.is_multiple_of(COLUMNS) {
                    self.focus = at - 1;
                }
            }
            Key::Right => {
                if at % COLUMNS + 1 < COLUMNS && at + 1 < n {
                    self.focus = at + 1;
                }
            }
            Key::Up => {
                if at >= COLUMNS {
                    self.focus = at - COLUMNS;
                } else {
                    self.chooser = Some(self.sort);
                }
            }
            Key::Down => {
                // into the next row, at its last tile when it is shorter
                if at / COLUMNS + 1 < n.div_ceil(COLUMNS) {
                    self.focus = (at + COLUMNS).min(n - 1);
                }
            }
            Key::PageUp | Key::ChannelUp => self.focus = at.saturating_sub(PAGE),
            Key::PageDown | Key::ChannelDown => {
                if n > 0 {
                    self.focus = (at + PAGE).min(n - 1);
                }
            }
            Key::Select | Key::Play | Key::PlayPause => {
                if let Loading::Failed(_) = self.loading {
                    // asked again
                    if key == Key::Select {
                        self.loading = Loading::Pending;
                        return Step::Ask(self.kind, self.sort);
                    }
                    return Step::Nothing;
                }
                if let Some(i) = self.items.get(at) {
                    if key == Key::Select && i.kind() == tern_api::library::ItemKind::Show {
                        return Step::Open(i.clone());
                    }
                    return Step::Play(i.clone());
                }
            }
            Key::Back
            | Key::Exit
            | Key::Pause
            | Key::Stop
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
            | Key::Power => {}
        }
        Step::Nothing
    }
}

#[cfg(test)]
mod tests {
    use tern_api::library::{ItemId, NotYet, Title, UserState};

    use super::*;

    fn items(n: u64) -> List {
        List {
            items: (1..=n)
                .map(|i| Item {
                    id: ItemId(i),
                    title: Title::Unknown {
                        name: format!("Clip {i}"),
                    },
                    year: None,
                    state: UserState::default(),
                    artwork: None,
                    show: None,
                    matched: tern_api::library::MatchState::NotAsked,
                    details: None,
                    show_details: None,
                })
                .collect(),
            truncated: false,
        }
    }

    fn opened(n: u64) -> AllView {
        let (mut v, step) = AllView::open(Kind::Films, Sort::Title);
        assert_eq!(step, Step::Ask(Kind::Films, Sort::Title));
        assert!(v.answered(Kind::Films, Sort::Title, Ok(items(n))));
        v
    }

    #[test]
    fn ok_on_the_order_shown_turns_it_round_and_each_order_keeps_its_direction() {
        let (mut v, _) = AllView::open(Kind::Films, Sort::Title);
        assert!(v.answered(Kind::Films, Sort::Title, Ok(items(8))));
        let first = v.items[0].id;
        assert!(v.upwards());
        v.key(Key::Up, false);
        assert_eq!(v.key(Key::Select, false), Step::Turned(Kind::Films));
        assert!(!v.upwards());
        assert_eq!(v.items[7].id, first);
        assert_eq!((v.focus, v.chooser), (0, Some(Sort::Title)));
        // a fresh answer comes turned too
        assert!(v.answered(Kind::Films, Sort::Title, Ok(items(8))));
        assert_eq!(v.items[7].id, first);
        // another order has its own direction (the newest first: downwards)
        v.key(Key::Right, false);
        assert_eq!(
            v.key(Key::Select, false),
            Step::Ask(Kind::Films, Sort::Year)
        );
        assert!(v.answered(Kind::Films, Sort::Year, Ok(items(8))));
        assert!(!v.upwards());
        assert_eq!(v.items[0].id, first);
        assert_eq!(v.key(Key::Select, false), Step::Turned(Kind::Films));
        assert!(v.upwards());
        // remembered, packed and back
        let o = v.order();
        assert_eq!((o.sort, o.reversed), (1, [true, true, false, false, false]));
        assert_eq!(Order::unpack(o.pack()), o);
        assert_eq!(o.pack(), 1 | 1 << 3 | 1 << 4);
        // nonsense is Title; Rating is kept
        assert_eq!(Order::unpack(0), Order::default());
        assert_eq!(Order::unpack(3).sort, 3);
        assert_eq!(Order::unpack(7).sort, 0);
        assert_eq!(Order::unpack(-4), Order::default());
        assert_eq!(Order::unpack(4000), Order::default());
    }

    #[test]
    fn up_or_left_off_the_orders_goes_back_to_the_top_bar() {
        let (mut v, _) = AllView::open(Kind::Films, Sort::Title);
        assert!(v.answered(Kind::Films, Sort::Title, Ok(items(8))));
        v.key(Key::Up, false);
        assert_eq!(v.chooser, Some(Sort::Title));
        // Right then Left moves along the orders; Left at the first leaves
        v.key(Key::Right, false);
        assert_eq!(v.key(Key::Left, false), Step::Nothing);
        assert_eq!(v.chooser, Some(Sort::Title));
        assert_eq!(v.key(Key::Left, false), Step::Close);
        // Right at the last stays; Up leaves from anywhere
        for _ in 0..6 {
            assert_eq!(v.key(Key::Right, false), Step::Nothing);
        }
        assert_eq!(v.chooser, Some(Sort::Runtime));
        assert_eq!(v.key(Key::Up, false), Step::Close);
    }

    #[test]
    fn the_grid_keeps_its_columns_up_and_down_and_stops_at_its_edges() {
        let c = COLUMNS;
        let n = 2 * c + 2;
        let mut v = opened(n as u64);
        v.key(Key::Left, false);
        assert_eq!(v.focus, 0);
        for _ in 0..c + 4 {
            v.key(Key::Right, true);
        }
        assert_eq!(v.focus, c - 1, "a row's end");
        v.key(Key::Down, false);
        assert_eq!(v.focus, 2 * c - 1, "the same column");
        v.key(Key::Down, false);
        assert_eq!(v.focus, n - 1, "a shorter last row: its last tile");
        v.key(Key::Up, false);
        assert_eq!(v.focus, n - 1 - c);
        v.key(Key::PageUp, false);
        assert_eq!(v.focus, 0);
        v.key(Key::ChannelDown, true);
        assert_eq!(v.focus, n - 1);
        assert_eq!(v.key(Key::Select, true), Step::Nothing, "OK once only");
        let Step::Play(i) = v.key(Key::Select, false) else {
            panic!("a tile plays");
        };
        assert_eq!(i.id, ItemId(n as u64));
        assert!(matches!(v.key(Key::Play, false), Step::Play(_)));
        assert_eq!(v.key(Key::Back, false), Step::Close);
    }

    #[test]
    fn up_from_the_first_row_reaches_the_chooser_which_skips_what_cant_be_chosen() {
        let mut v = opened(8);
        v.key(Key::Right, false);
        v.key(Key::Right, false);
        v.key(Key::Up, false);
        assert_eq!(v.chooser, Some(Sort::Title));
        // Right to Year, Date added, Rating, Runtime, and no further
        for _ in 0..5 {
            v.key(Key::Right, false);
        }
        assert_eq!(v.chooser, Some(Sort::Runtime));
        v.key(Key::Left, false);
        assert_eq!(v.chooser, Some(Sort::Rating));
        v.key(Key::Left, false);
        assert_eq!(v.chooser, Some(Sort::DateAdded));
        v.key(Key::Left, false);
        assert_eq!(v.chooser, Some(Sort::Year));
        // OK asks the list again in that order, from its first tile
        assert_eq!(
            v.key(Key::Select, false),
            Step::Ask(Kind::Films, Sort::Year)
        );
        assert_eq!(
            (v.sort, v.focus, &v.loading),
            (Sort::Year, 0, &Loading::Pending)
        );
        // an answer for the order left behind is dropped
        assert!(!v.answered(Kind::Films, Sort::Title, Ok(items(3))));
        assert!(v.answered(Kind::Films, Sort::Year, Ok(items(8))));
        // Down: back to the grid, where it was
        v.key(Key::Down, false);
        assert_eq!(v.chooser, None);
        v.key(Key::Right, false);
        v.key(Key::Up, false);
        v.key(Key::Down, false);
        assert_eq!((v.chooser, v.focus), (None, 1));
        v.key(Key::Up, false);
        assert_eq!(v.key(Key::Back, false), Step::Close);
        assert!(SORTS.iter().all(|s| offered(*s)));
    }

    #[test]
    fn ok_on_a_show_opens_it_and_play_plays_its_next_episode() {
        let lib = tern_api::library::fake::FakeLibrary::new();
        let (mut v, _) = AllView::open(Kind::Shows, Sort::Title);
        let list = List {
            items: vec![lib.show()],
            truncated: false,
        };
        assert!(v.answered(Kind::Shows, Sort::Title, Ok(list)));
        assert_eq!(v.key(Key::Select, false), Step::Open(lib.show()));
        assert_eq!(v.key(Key::Play, false), Step::Play(lib.show()));
    }

    #[test]
    fn a_failed_list_says_why_ok_asks_again_and_items_change_in_place() {
        let (mut v, _) = AllView::open(Kind::Shows, Sort::Title);
        assert!(v.answered(
            Kind::Shows,
            Sort::Title,
            Err(LibraryError::NotYet(NotYet::Ratings))
        ));
        assert_eq!(
            v.loading,
            Loading::Failed(LibraryError::NotYet(NotYet::Ratings))
        );
        assert_eq!(v.key(Key::Play, false), Step::Nothing);
        assert_eq!(
            v.key(Key::Select, false),
            Step::Ask(Kind::Shows, Sort::Title)
        );
        assert!(v.answered(Kind::Shows, Sort::Title, Ok(items(3))));
        // the focus follows its item when the list comes again in another order
        v.key(Key::Right, false);
        let mut reordered = items(3);
        reordered.items.reverse();
        v.answered(Kind::Shows, Sort::Title, Ok(reordered));
        assert_eq!(v.items[v.focus].id, ItemId(2));
        let mut watched = v.items[0].clone();
        watched.state.watched = true;
        assert!(v.item_changed(&watched));
        assert!(!v.item_changed(&watched));
        assert!(v.items[0].state.watched);
    }
}
