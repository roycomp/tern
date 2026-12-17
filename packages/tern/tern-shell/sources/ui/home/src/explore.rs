// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Explore tab as decisions, no drawing (docs/ui/design.md, "Explore"): the core's two
//! film lists ([`tern_api::library::ExploreList`]) as two rows, **Popular** and **Top rated**
//! (in a window chosen at the row's title: this week, month, year or all time; This year
//! first, kept for the session), each row's scroll and focus, the film the hero shows, and
//! the library's items behind the films that are in the library (asked of the core by id, so
//! their watched mark, progress, details screen and Play are the library's). The places'
//! row (Folders) under them is Home's own (`crate::home`). A film not in the library opens a
//! screen of its own ([`ExploreDetail`]): its fuller details asked of the core, what the
//! list carried shown until they come.

use std::collections::HashMap;

use tern_api::library::{
    self as lib, Details, Explore, ExploreError, ExploreItem, ExploreList, ItemId, RatingSource,
    Window,
};

use crate::home::VISIBLE;

/// The rows, top to bottom.
pub const POPULAR: usize = 0;
pub const TOP: usize = 1;
pub const ROWS: usize = 2;
/// The window "Top rated" opens on.
pub const DEFAULT_WINDOW: Window = Window::Year;

/// A window's word in the chooser.
pub fn window_word(w: Window) -> &'static str {
    match w {
        Window::Week => "This week",
        Window::Month => "This month",
        Window::Year => "This year",
        Window::AllTime => "All time",
    }
}

/// A window's place in the chooser.
pub fn window_index(w: Window) -> usize {
    match w {
        Window::Week => 0,
        Window::Month => 1,
        Window::Year => 2,
        Window::AllTime => 3,
    }
}

/// A row's title.
pub fn row_title(row: usize) -> &'static str {
    if row == POPULAR {
        "Popular"
    } else {
        "Top rated"
    }
}

/// What the core answered for a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shelf {
    /// Not answered yet, or being fetched for the first time.
    Loading,
    Ready(Explore),
    /// Nothing to show, and why.
    Failed(ExploreError),
}

impl Shelf {
    pub fn items(&self) -> &[ExploreItem] {
        match self {
            Shelf::Ready(e) => &e.items,
            Shelf::Loading | Shelf::Failed(_) => &[],
        }
    }
}

/// A row's scroll and focus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowAt {
    /// The tile shown first.
    pub first: usize,
    /// The tile the focus was on last.
    pub col: usize,
}

impl RowAt {
    /// Scrolled so that tile `col` shows, [`VISIBLE`] at a time.
    pub fn show(&mut self, col: usize) {
        self.col = col;
        self.first = self.first.min(col).max((col + 1).saturating_sub(VISIBLE));
    }
}

/// A film not in the library, on its own screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreDetail {
    pub item: ExploreItem,
    /// Its fuller details, once the core answered.
    pub details: Option<Box<Details>>,
    /// Why they can't be had (what the list carried stays).
    pub failed: Option<ExploreError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreView {
    /// The lists answered, Popular and every window asked this session.
    lists: HashMap<ExploreList, Shelf>,
    pub window: Window,
    pub rows: [RowAt; ROWS],
    /// The film the hero shows (its TMDB id).
    pub hero: Option<u64>,
    /// The library's items behind the films in the library, as the core answered them.
    pub known: HashMap<ItemId, lib::Item>,
    /// The library items asked for and not answered yet.
    asking: Vec<ItemId>,
    /// The score "Top rated" is ordered by, as the setting says (until a list says).
    pub by_setting: RatingSource,
    /// OK on a library film before its item came: opened when it comes.
    pub pending: Option<ItemId>,
}

impl ExploreView {
    pub fn new(by_setting: RatingSource) -> ExploreView {
        ExploreView {
            lists: HashMap::new(),
            window: DEFAULT_WINDOW,
            rows: [RowAt::default(); ROWS],
            hero: None,
            known: HashMap::new(),
            asking: Vec::new(),
            by_setting,
            pending: None,
        }
    }

    /// The list a row shows now.
    pub fn list(&self, row: usize) -> ExploreList {
        if row == POPULAR {
            ExploreList::Popular
        } else {
            ExploreList::TopRated(self.window)
        }
    }

    /// The lists shown now.
    pub fn shown(&self) -> [ExploreList; ROWS] {
        [self.list(POPULAR), self.list(TOP)]
    }

    /// What a row has.
    pub fn shelf(&self, row: usize) -> &Shelf {
        self.lists.get(&self.list(row)).unwrap_or(&Shelf::Loading)
    }

    pub fn items(&self, row: usize) -> &[ExploreItem] {
        self.shelf(row).items()
    }

    /// Whether a row's list is being fetched again (its words say so).
    pub fn refreshing(&self, row: usize) -> bool {
        matches!(self.shelf(row), Shelf::Ready(e) if e.refreshing)
    }

    /// The score "Top rated" is ordered by: its answer's, else the setting's; none when the
    /// core orders it by TMDB's own votes (no MDBList key).
    pub fn by(&self) -> Option<RatingSource> {
        match self.shelf(TOP) {
            Shelf::Ready(e) => e.by,
            Shelf::Loading | Shelf::Failed(_) => Some(self.by_setting),
        }
    }

    /// A film shown, by its TMDB id.
    pub fn find(&self, tmdb: u64) -> Option<&ExploreItem> {
        (0..ROWS)
            .flat_map(|r| self.items(r))
            .find(|i| i.tmdb_id == tmdb)
    }

    /// The film the hero shows.
    pub fn hero_item(&self) -> Option<&ExploreItem> {
        self.find(self.hero?)
    }

    /// The library's item behind a film, once the core answered it.
    pub fn library_item(&self, e: &ExploreItem) -> Option<&lib::Item> {
        self.known.get(&e.in_library?)
    }

    /// A list's films as shown, when it has any.
    fn kept(&self, list: ExploreList) -> Option<Explore> {
        match self.lists.get(&list) {
            Some(Shelf::Ready(e)) if !e.items.is_empty() => Some(e.clone()),
            Some(Shelf::Ready(_) | Shelf::Loading | Shelf::Failed(_)) | None => None,
        }
    }

    /// A list's answer; the library items behind its films still unknown, to ask for.
    pub fn answered(
        &mut self,
        list: ExploreList,
        explore: Result<Explore, ExploreError>,
    ) -> Vec<ItemId> {
        let shelf = match explore {
            Ok(e) => Shelf::Ready(e),
            // films kept stay through a failure to fetch them again
            Err(e) => match self.kept(list) {
                Some(mut kept) => {
                    kept.refreshing &= e == ExploreError::Loading;
                    Shelf::Ready(kept)
                }
                None if e == ExploreError::Loading => Shelf::Loading,
                None => Shelf::Failed(e),
            },
        };
        let wanted: Vec<ItemId> = shelf
            .items()
            .iter()
            .filter_map(|i| i.in_library)
            .filter(|id| !self.known.contains_key(id) && !self.asking.contains(id))
            .collect();
        self.asking.extend(wanted.iter().copied());
        self.lists.insert(list, shelf);
        if self.hero.is_none_or(|h| self.find(h).is_none()) {
            self.hero = self
                .items(POPULAR)
                .first()
                .or_else(|| self.items(TOP).first())
                .map(|i| i.tmdb_id);
        }
        for r in 0..ROWS {
            let n = self.items(r).len();
            let at = &mut self.rows[r];
            if at.col >= n {
                let col = n.saturating_sub(1);
                at.show(col);
            }
        }
        wanted
    }

    /// The core says a list changed (`error` none: ask it again) or couldn't be fetched; the
    /// lists to ask now (those shown). A window not shown is forgotten, asked again when
    /// chosen.
    pub fn changed(
        &mut self,
        list: ExploreList,
        error: Option<ExploreError>,
    ) -> Option<ExploreList> {
        let shown = self.shown().contains(&list);
        match error {
            None if shown => Some(list),
            None => {
                self.lists.remove(&list);
                None
            }
            Some(e) => {
                let next = match self.kept(list) {
                    Some(mut kept) => {
                        kept.refreshing = false;
                        Shelf::Ready(kept)
                    }
                    None => Shelf::Failed(e),
                };
                self.lists.insert(list, next);
                None
            }
        }
    }

    /// The window moved by `step` (Left -1, Right +1); the list to ask, when it moved.
    pub fn move_window(&mut self, step: i32) -> Option<ExploreList> {
        let at = window_index(self.window) as i32 + step;
        let w = *Window::ALL.get(usize::try_from(at).ok()?)?;
        self.window = w;
        let n = self.items(TOP).len();
        self.rows[TOP] = RowAt::default();
        if n > 0 {
            self.rows[TOP].show(0);
        }
        Some(ExploreList::TopRated(w))
    }

    /// A library item as it is now: kept if a film shown is it (or it was asked for);
    /// whether what shows changed.
    pub fn item(&mut self, item: &lib::Item) -> bool {
        let asked = self.asking.contains(&item.id);
        self.asking.retain(|id| *id != item.id);
        let ours = asked
            || self.known.contains_key(&item.id)
            || (0..ROWS).any(|r| self.items(r).iter().any(|i| i.in_library == Some(item.id)));
        if !ours || self.known.get(&item.id) == Some(item) {
            return false;
        }
        self.known.insert(item.id, item.clone());
        true
    }

    /// A library item asked for couldn't be had: it may be asked again later.
    pub fn item_failed(&mut self, id: ItemId) {
        self.asking.retain(|a| *a != id);
    }

    /// The library items behind the films shown, for asking again (their ratings changed).
    pub fn library_ids(&self) -> Vec<ItemId> {
        let mut ids: Vec<ItemId> = self.known.keys().copied().collect();
        ids.sort_by_key(|i| i.0);
        ids
    }
}

impl ExploreDetail {
    pub fn open(item: ExploreItem) -> ExploreDetail {
        ExploreDetail {
            item,
            details: None,
            failed: None,
        }
    }

    /// Its details answered; whether they were this screen's.
    pub fn answered(&mut self, tmdb: u64, details: Result<Box<Details>, ExploreError>) -> bool {
        if tmdb != self.item.tmdb_id {
            return false;
        }
        match details {
            Ok(d) => {
                self.details = Some(d);
                self.failed = None;
            }
            Err(e) => self.failed = Some(e),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::{Ratings, Window};

    pub fn film(tmdb: u64, in_library: Option<u64>) -> ExploreItem {
        ExploreItem {
            kind: lib::Kind::Films,
            tmdb_id: tmdb,
            title: format!("Film {tmdb}"),
            year: Some(2026),
            overview: None,
            poster: None,
            backdrop: None,
            ratings: Ratings::default(),
            rank: 1,
            in_library: in_library.map(ItemId),
        }
    }

    fn list(items: Vec<ExploreItem>) -> Explore {
        Explore {
            items,
            by: Some(RatingSource::Imdb),
            refreshing: false,
        }
    }

    #[test]
    fn a_failure_keeps_what_was_shown_and_says_why_only_when_nothing_was() {
        let mut v = ExploreView::new(RatingSource::Imdb);
        assert_eq!(v.shelf(POPULAR), &Shelf::Loading);
        v.answered(ExploreList::Popular, Err(ExploreError::NoKey));
        assert_eq!(v.shelf(POPULAR), &Shelf::Failed(ExploreError::NoKey));
        v.answered(ExploreList::Popular, Ok(list(vec![film(1, None)])));
        assert_eq!(v.items(POPULAR).len(), 1);
        v.answered(ExploreList::Popular, Err(ExploreError::Unreachable));
        assert_eq!(v.items(POPULAR).len(), 1);
        assert_eq!(
            v.changed(ExploreList::Popular, Some(ExploreError::Unreachable)),
            None
        );
        assert_eq!(v.items(POPULAR).len(), 1);
        // a window not shown is forgotten when it changes
        v.answered(
            ExploreList::TopRated(Window::Week),
            Ok(list(vec![film(2, None)])),
        );
        assert_eq!(v.changed(ExploreList::TopRated(Window::Week), None), None);
        assert_eq!(
            v.changed(ExploreList::TopRated(Window::Year), None),
            Some(ExploreList::TopRated(Window::Year))
        );
    }

    #[test]
    fn library_films_are_asked_once_and_kept() {
        let mut v = ExploreView::new(RatingSource::Imdb);
        let ask = v.answered(
            ExploreList::Popular,
            Ok(list(vec![
                film(1, Some(7)),
                film(2, None),
                film(3, Some(9)),
            ])),
        );
        assert_eq!(ask, vec![ItemId(7), ItemId(9)]);
        // asked again: nothing new while they are on their way
        let again = v.answered(ExploreList::Popular, Ok(list(vec![film(1, Some(7))])));
        assert!(again.is_empty());
        assert_eq!(v.hero, Some(1));
    }
}
