// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Explore tab as decisions, no drawing (docs/ui/design.md, "Explore"): two halves,
//! **Movies** and **TV**, chosen at a switch at the top of the page (Movies first; the one
//! chosen kept for the session), each with the core's two lists of its kind
//! ([`tern_api::library::ExploreList`]) as two rows, **Popular** and **Top rated** (in a
//! window chosen at the row's title: this week, month, year or all time; This year first,
//! kept for the session, each half its own), each row's scroll and focus, the title the hero
//! shows and where the focus was last ([`Half`]); and the library's items behind the titles
//! that are in the library (a film's, a show's: asked of the core by id, so their watched
//! mark, progress, details screen, series view and Play are the library's). A title not in
//! the library opens a
//! screen of its own ([`ExploreDetail`]): its fuller details asked of the core, what the list
//! carried shown until they come. Those details bring its logo, so they are asked for the
//! title the hero shows too, and for the next one ([`Told`]: each once, the last kept).

use std::collections::{HashMap, VecDeque};

use tern_api::library::{
    self as lib, Details, Explore, ExploreError, ExploreItem, ExploreList, ItemId, Kind,
    RatingSource, Window,
};

use crate::home::{Focus, VISIBLE};
use crate::rotation::Rotation;

/// The rows, top to bottom.
pub const POPULAR: usize = 0;
pub const TOP: usize = 1;
pub const ROWS: usize = 2;
/// The window "Top rated" opens on.
pub const DEFAULT_WINDOW: Window = Window::Year;
/// The halves, in the switch's order: Movies, TV.
pub const HALVES: [Kind; 2] = [Kind::Films, Kind::Shows];

/// A half's place in the switch.
pub fn half_of(kind: Kind) -> usize {
    match kind {
        Kind::Films => 0,
        Kind::Shows => 1,
    }
}

/// A half's word in the switch (the bar's own words for the two).
pub fn half_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Films => "Movies",
        Kind::Shows => "TV",
    }
}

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

/// One half of the page, films or shows: its window, its rows' scroll and focus, its hero,
/// where the focus was last in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Half {
    pub kind: Kind,
    pub window: Window,
    pub rows: [RowAt; ROWS],
    /// The title the hero shows (its TMDB id).
    pub hero: Option<u64>,
    /// The heroes shown last and when it last changed: it rotates through Popular
    /// (`crate::rotation`).
    pub rot: Rotation<u64>,
    /// Where the focus was last in it (Down from the bar returns there).
    pub last: Option<Focus>,
}

impl Half {
    fn new(kind: Kind) -> Half {
        Half {
            kind,
            window: DEFAULT_WINDOW,
            rows: [RowAt::default(); ROWS],
            hero: None,
            rot: Rotation::default(),
            last: None,
        }
    }

    /// The list a row of it shows now.
    pub fn list(&self, row: usize) -> ExploreList {
        if row == POPULAR {
            ExploreList::popular(self.kind)
        } else {
            ExploreList::top_rated(self.kind, self.window)
        }
    }
}

/// What OK asked of a title the library has, before the core said what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// OK on its poster: a film's screen (or it plays, in progress), a show's episodes.
    Poster,
    /// The hero's Details: a film's screen, a show's own.
    Details,
}

/// The titles' fuller details kept at most: the last answered.
const TOLD: usize = 64;

/// The fuller details of titles not in the library (a title: its kind and TMDB id): what
/// was answered last, what is on its way, and what couldn't be had.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Told {
    kept: VecDeque<((Kind, u64), Box<Details>)>,
    asking: Vec<(Kind, u64)>,
    /// Not asked again by the hero (their own screen does) until the page is come to anew.
    failed: Vec<(Kind, u64)>,
}

impl Told {
    pub fn of(&self, kind: Kind, tmdb: u64) -> Option<&Details> {
        self.kept
            .iter()
            .find(|(t, _)| *t == (kind, tmdb))
            .map(|(_, d)| d.as_ref())
    }

    /// Whether the hero is to ask for a title's: neither kept, on their way, nor failed.
    pub fn lacks(&self, title: (Kind, u64)) -> bool {
        self.of(title.0, title.1).is_none()
            && !self.asking.contains(&title)
            && !self.failed.contains(&title)
    }

    /// A title's to be asked now, for the hero or its own screen: whether they are, neither
    /// kept nor on their way.
    pub fn ask(&mut self, title: (Kind, u64)) -> bool {
        self.failed.retain(|t| *t != title);
        let ask = self.lacks(title);
        if ask {
            self.asking.push(title);
        }
        ask
    }

    fn answered(&mut self, title: (Kind, u64), details: Option<Box<Details>>) {
        self.asking.retain(|t| *t != title);
        match details {
            Some(d) => {
                self.kept.retain(|(t, _)| *t != title);
                self.kept.push_back((title, d));
                if self.kept.len() > TOLD {
                    self.kept.pop_front();
                }
            }
            None if self.failed.contains(&title) => {}
            None => self.failed.push(title),
        }
    }

    /// What was kept may name pictures that are gone (the artwork reset): asked anew.
    pub fn forget(&mut self) {
        self.kept.clear();
        self.failed.clear();
    }

    /// The page come to anew: what couldn't be had may be asked again.
    pub fn try_again(&mut self) {
        self.failed.clear();
    }
}

/// A library title chosen before its item came: opened when it comes, if the focus is still
/// where it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: ItemId,
    pub open: Open,
    pub focus: Focus,
}

/// A title not in the library, on its own screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreDetail {
    pub item: ExploreItem,
    /// Its fuller details, once the core answered.
    pub details: Option<Box<Details>>,
    /// Why they can't be had (what the list carried stays).
    pub failed: Option<ExploreError>,
    /// Opened by the hero's Details: the hero's cluster held as the screen comes
    /// (`crate::view::Morph`).
    pub from_hero: bool,
    /// Its details showing (the two halves), reached only by its Details button (as a
    /// film's screen's, `crate::detail::DetailView::open`).
    pub open: bool,
    /// The focus on the Details button (Options, once open); else on Request (or Request
    /// more).
    pub on_details: bool,
    /// Opened by OK on a poster whose title Explore's hero showed: that hero comes down to
    /// this screen's (`crate::layout::film_slide`), as a film's of Movies' Recently added.
    pub slides: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExploreView {
    /// The lists answered, of both kinds: Popular and every window asked this session.
    lists: HashMap<ExploreList, Shelf>,
    /// Movies, TV ([`HALVES`]).
    pub halves: [Half; 2],
    /// The half shown.
    pub half: usize,
    /// The library's items behind the titles in the library, as the core answered them.
    pub known: HashMap<ItemId, lib::Item>,
    /// The library items asked for and not answered yet.
    asking: Vec<ItemId>,
    /// The score "Top rated" is ordered by, as the setting says (until a list says).
    pub by_setting: RatingSource,
    /// OK on a library title before its item came: opened when it comes.
    pub pending: Option<Pending>,
    /// The fuller details of the titles not in the library: the hero's words say them, and
    /// the title's own screen.
    pub told: Told,
}

impl ExploreView {
    pub fn new(by_setting: RatingSource) -> ExploreView {
        ExploreView {
            lists: HashMap::new(),
            halves: HALVES.map(Half::new),
            half: 0,
            known: HashMap::new(),
            asking: Vec::new(),
            by_setting,
            pending: None,
            told: Told::default(),
        }
    }

    /// The half shown.
    pub fn shown_half(&self) -> &Half {
        &self.halves[self.half.min(1)]
    }

    pub fn shown_half_mut(&mut self) -> &mut Half {
        &mut self.halves[self.half.min(1)]
    }

    /// The kind the half shown explores.
    pub fn kind(&self) -> Kind {
        self.shown_half().kind
    }

    /// The window of the half shown.
    pub fn window(&self) -> Window {
        self.shown_half().window
    }

    /// The list a row of the half shown shows now.
    pub fn list(&self, row: usize) -> ExploreList {
        self.shown_half().list(row)
    }

    /// The lists the half shown shows now.
    pub fn shown(&self) -> [ExploreList; ROWS] {
        [self.list(POPULAR), self.list(TOP)]
    }

    /// The lists either half shows now (the other's shows when the switch turns to it).
    fn current(&self) -> impl Iterator<Item = ExploreList> + '_ {
        self.halves
            .iter()
            .flat_map(|h| [h.list(POPULAR), h.list(TOP)])
    }

    /// What a row of half `half` has.
    pub fn shelf_of(&self, half: usize, row: usize) -> &Shelf {
        let list = self.halves[half.min(1)].list(row);
        self.lists.get(&list).unwrap_or(&Shelf::Loading)
    }

    /// What a row of the half shown has.
    pub fn shelf(&self, row: usize) -> &Shelf {
        self.shelf_of(self.half, row)
    }

    pub fn items_of(&self, half: usize, row: usize) -> &[ExploreItem] {
        self.shelf_of(half, row).items()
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

    /// A title of half `half`, by its TMDB id (a film's and a show's may be the same number).
    pub fn find_in(&self, half: usize, tmdb: u64) -> Option<&ExploreItem> {
        (0..ROWS)
            .flat_map(|r| self.items_of(half, r))
            .find(|i| i.tmdb_id == tmdb)
    }

    /// A title of the half shown, by its TMDB id.
    pub fn find(&self, tmdb: u64) -> Option<&ExploreItem> {
        self.find_in(self.half, tmdb)
    }

    /// The TMDB ids of half `h`'s Popular, which its hero rotates through.
    pub fn popular(&self, h: usize) -> Vec<u64> {
        self.items_of(h, POPULAR)
            .iter()
            .map(|i| i.tmdb_id)
            .collect()
    }

    /// The title the hero of the half shown shows.
    pub fn hero_item(&self) -> Option<&ExploreItem> {
        self.find(self.shown_half().hero?)
    }

    /// The library's item behind a title, once the core answered it.
    pub fn library_item(&self, e: &ExploreItem) -> Option<&lib::Item> {
        self.known.get(&e.in_library?)
    }

    /// A list's titles as shown, when it has any.
    fn kept(&self, list: ExploreList) -> Option<Explore> {
        match self.lists.get(&list) {
            Some(Shelf::Ready(e)) if !e.items.is_empty() => Some(e.clone()),
            Some(Shelf::Ready(_) | Shelf::Loading | Shelf::Failed(_)) | None => None,
        }
    }

    /// A list's answer; the library items behind its titles still unknown, to ask for.
    pub fn answered(
        &mut self,
        list: ExploreList,
        explore: Result<Explore, ExploreError>,
    ) -> Vec<ItemId> {
        let shelf = match explore {
            Ok(e) => Shelf::Ready(e),
            // titles kept stay through a failure to fetch them again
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
        let h = half_of(list.kind());
        let was = self.halves[h].hero;
        let mut hero = was;
        if hero.is_none_or(|t| self.find_in(h, t).is_none()) {
            hero = self
                .items_of(h, POPULAR)
                .first()
                .or_else(|| self.items_of(h, TOP).first())
                .map(|i| i.tmdb_id);
        }
        // the heroes shown that are still in Popular, the one showing last among them
        let pool = self.popular(h);
        let half = &mut self.halves[h];
        half.rot.follow(&pool, was, hero);
        half.hero = hero;
        for r in 0..ROWS {
            let n = self.items_of(h, r).len();
            let at = &mut self.halves[h].rows[r];
            if at.col >= n {
                let col = n.saturating_sub(1);
                at.show(col);
            }
        }
        wanted
    }

    /// The core says a list changed (`error` none: ask it again) or couldn't be fetched; the
    /// list to ask now (one either half shows). A window not shown is forgotten, asked again
    /// when chosen.
    pub fn changed(
        &mut self,
        list: ExploreList,
        error: Option<ExploreError>,
    ) -> Option<ExploreList> {
        let shown = self.current().any(|l| l == list);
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

    /// The window of the half shown moved by `step` (Left -1, Right +1); the list to ask,
    /// when it moved.
    pub fn move_window(&mut self, step: i32) -> Option<ExploreList> {
        let at = window_index(self.window()) as i32 + step;
        let w = *Window::ALL.get(usize::try_from(at).ok()?)?;
        self.shown_half_mut().window = w;
        let n = self.items(TOP).len();
        let half = self.shown_half_mut();
        half.rows[TOP] = RowAt::default();
        if n > 0 {
            half.rows[TOP].show(0);
        }
        Some(half.list(TOP))
    }

    /// The switch moved by `step` (Left -1, Right +1); whether the half shown changed.
    pub fn move_half(&mut self, step: i32) -> bool {
        let at = self.half as i32 + step;
        match usize::try_from(at).ok().filter(|h| *h < HALVES.len()) {
            Some(h) => {
                self.half = h;
                true
            }
            None => false,
        }
    }

    /// A library item as it is now: kept if a title shown is it (or it was asked for);
    /// whether what shows changed.
    pub fn item(&mut self, item: &lib::Item) -> bool {
        let asked = self.asking.contains(&item.id);
        self.asking.retain(|id| *id != item.id);
        let ours = asked
            || self.known.contains_key(&item.id)
            || self
                .lists
                .values()
                .any(|s| s.items().iter().any(|i| i.in_library == Some(item.id)));
        if !ours || self.known.get(&item.id) == Some(item) {
            return false;
        }
        self.known.insert(item.id, item.clone());
        true
    }

    /// A title's fuller details answered, or not to be had.
    pub fn details_answered(&mut self, kind: Kind, tmdb: u64, details: Option<Box<Details>>) {
        self.told.answered((kind, tmdb), details);
    }

    /// A library item asked for couldn't be had: it may be asked again later.
    pub fn item_failed(&mut self, id: ItemId) {
        self.asking.retain(|a| *a != id);
    }

    /// The library items of `kind` behind the titles shown, for asking again (their ratings
    /// changed).
    pub fn library_ids(&self, kind: Kind) -> Vec<ItemId> {
        let mut ids: Vec<ItemId> = self
            .known
            .values()
            .filter(|i| kind_of(i) == kind)
            .map(|i| i.id)
            .collect();
        ids.sort_by_key(|i| i.0);
        ids
    }
}

/// The kind a library item is of: a show's and an episode's are TV's.
fn kind_of(item: &lib::Item) -> Kind {
    match item.kind() {
        lib::ItemKind::Show | lib::ItemKind::Episode => Kind::Shows,
        lib::ItemKind::Film | lib::ItemKind::Unknown => Kind::Films,
    }
}

impl ExploreDetail {
    pub fn open(item: ExploreItem) -> ExploreDetail {
        ExploreDetail {
            item,
            details: None,
            failed: None,
            from_hero: false,
            open: false,
            on_details: false,
            slides: false,
        }
    }

    /// Its details answered; whether they were this screen's (its kind's and its id's).
    pub fn answered(
        &mut self,
        kind: Kind,
        tmdb: u64,
        details: Result<Box<Details>, ExploreError>,
    ) -> bool {
        if (kind, tmdb) != (self.item.kind, self.item.tmdb_id) {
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
        assert_eq!(v.halves[0].hero, Some(1));
        assert_eq!(v.library_ids(lib::Kind::Films), Vec::<ItemId>::new());
    }

    #[test]
    fn each_half_has_its_own_lists_window_and_hero() {
        let mut v = ExploreView::new(RatingSource::Imdb);
        let mut show = film(1, None);
        show.kind = lib::Kind::Shows;
        v.answered(ExploreList::Popular, Ok(list(vec![film(1, None)])));
        v.answered(
            ExploreList::PopularShows,
            Ok(list(vec![show, film(2, None)])),
        );
        assert_eq!(v.items(POPULAR).len(), 1);
        assert_eq!(
            v.shown(),
            [ExploreList::Popular, ExploreList::TopRated(Window::Year)]
        );
        assert!(!v.move_half(-1));
        assert!(v.move_half(1));
        assert!(!v.move_half(1));
        assert_eq!(v.kind(), lib::Kind::Shows);
        assert_eq!(v.items(POPULAR).len(), 2);
        assert_eq!(v.halves[1].hero, Some(1));
        // the window is the half's own
        assert_eq!(
            v.move_window(1),
            Some(ExploreList::TopRatedShows(Window::AllTime))
        );
        assert_eq!(v.halves[0].window, Window::Year);
        // a change of either half's shown lists is asked again; another window's isn't
        assert_eq!(
            v.changed(ExploreList::TopRated(Window::Year), None),
            Some(ExploreList::TopRated(Window::Year))
        );
        assert_eq!(
            v.changed(ExploreList::TopRatedShows(Window::Week), None),
            None
        );
    }
}
