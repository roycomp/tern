// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A collection's own view (the user, 2026-12-19; ADR-0018): the core shows a TMDB
//! collection with two or more of its films on the box as one entry in place of its films
//! (an [`Item`] whose [`Item::collection`] is set); selecting it opens this view.
//!
//! It is Movies' home with one row and no bars (the user, 2026-12-30: "make it the same as
//! the movies home view"): a page of Home's like a shelf's ([`crate::home::COLLECTION`]), its
//! row the collection's films on the box in release order (the entry's
//! [`tern_api::library::Collection::members`], asked of the core as the view opens), the
//! collection's name over them. The keys, the hero that follows the focus, its buttons, what
//! OK does and every place and motion are the shelves' own code (`crate::home`,
//! `crate::view`, `crate::layout`); what is here is what the page holds: the films, which of
//! them it opens on, and what it was opened from, which Back returns to.

use tern_api::library::{Item, ItemId, Kind, Row as LibRow};

use crate::all::AllView;
use crate::home::{Content, Focus, Row, Tab, in_progress};
use crate::versions::same_film;

/// The collection's films, as far as the core told them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    /// Asked of the core.
    Loading,
    Ready,
    /// The core couldn't say.
    Failed,
}

/// What the view was opened from: Back returns to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Behind {
    pub tab: Tab,
    pub focus: Focus,
    /// The full list open over the tab.
    pub all: Option<AllView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionView {
    /// The collection's entry, as the core gave it last.
    pub entry: Item,
    pub told: Told,
    /// Its page: the one row of its films, and the film the hero shows (none until they
    /// came).
    pub page: Content,
    pub behind: Behind,
}

impl CollectionView {
    /// The view of the collection `entry`, opened from the tab `tab` with the focus on
    /// `focus`; none when it isn't a collection's entry. Its films are to be asked of the
    /// core; those the entry came with show at once ([`CollectionView::answered`]).
    pub fn open(entry: Item, tab: Tab, focus: Focus, begun: &[Item]) -> Option<CollectionView> {
        let with_films = !entry.collection()?.members.is_empty();
        let mut page = Content::new(Kind::Films);
        page.rows = vec![Row {
            // as Movies' first row is drawn, and as OK on it opens a film
            which: LibRow::RecentlyAdded,
            // (the collection's name: [`CollectionView::name`])
            title: "",
            items: Vec::new(),
            first: 0,
            col: 0,
            span: 1,
            lead: 0,
        }];
        let mut v = CollectionView {
            entry: entry.clone(),
            told: Told::Loading,
            page,
            behind: Behind {
                tab,
                focus,
                all: None,
            },
        };
        if with_films {
            v.answered(&entry, begun);
        }
        Some(v)
    }

    /// The collection's name: its row's title.
    pub fn name(&self) -> &str {
        self.entry.collection().map_or("", |c| &c.name)
    }

    /// Its films on the box (none until the core told them).
    pub fn films(&self) -> &[Item] {
        self.page.rows.first().map_or(&[], |r| &r.items)
    }

    /// The film the view opens on: the one in progress (of several, the one played last:
    /// the first among `begun`, the core's films in progress), else the first not watched,
    /// else the first; as the core picks for the collection's own Play.
    fn opens_on(films: &[Item], begun: &[Item]) -> usize {
        begun
            .iter()
            .find_map(|b| films.iter().position(|f| in_progress(f) && same_film(f, b)))
            .or_else(|| films.iter().position(in_progress))
            .or_else(|| films.iter().position(|f| !f.state.watched))
            .unwrap_or(0)
    }

    /// The core's answer for the entry (its films with it); whether it was this view's. The
    /// first time the row is on the film the view opens on, the hero already that film's;
    /// after that each keeps its film while it is still there.
    pub fn answered(&mut self, item: &Item, begun: &[Item]) -> bool {
        if item.id != self.entry.id {
            return false;
        }
        let Some(c) = item.collection() else {
            return false;
        };
        let films = c.members.clone();
        self.entry = item.clone();
        if films.is_empty() && self.told != Told::Loading {
            return true;
        }
        let Content { rows, hero, .. } = &mut self.page;
        let Some(row) = rows.first_mut() else {
            return true;
        };
        // where the film `was` is now
        let now = |was: Option<&Item>| was.and_then(|w| films.iter().position(|f| same_film(f, w)));
        let last = films.len().saturating_sub(1);
        let col = if self.told == Told::Ready {
            now(row.items.get(row.col)).unwrap_or(row.col.min(last))
        } else {
            CollectionView::opens_on(&films, begun)
        };
        let shows = now(row.items.iter().find(|f| Some(f.id) == *hero)).unwrap_or(col);
        *hero = films.get(shows).map(|f| f.id);
        row.items = films;
        row.col = col;
        row.show(col);
        self.told = Told::Ready;
        true
    }

    /// The entry couldn't be had.
    pub fn failed(&mut self, id: ItemId) -> bool {
        if id != self.entry.id || self.told != Told::Loading {
            return false;
        }
        self.told = Told::Failed;
        true
    }

    /// An item as it is now (a film marked or played, by another of its versions too): kept
    /// in its place, and on the hero; whether it was one of the view's.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        let mut changed = false;
        let Content { rows, hero, .. } = &mut self.page;
        for f in rows.iter_mut().flat_map(|r| &mut r.items) {
            if same_film(f, item) && f != item {
                if *hero == Some(f.id) {
                    *hero = Some(item.id);
                }
                *f = item.clone();
                changed = true;
            }
        }
        changed
    }

    /// What is said in the films' place while there are none.
    pub fn line(&self) -> Option<&'static str> {
        match self.told {
            Told::Loading => Some("Loading the collection\u{2026}"),
            Told::Failed => Some("The collection's films can't be listed right now."),
            Told::Ready if self.films().is_empty() => {
                Some("None of its films is on this box any more.")
            }
            Told::Ready => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tern_api::library::fake::{FakeLibrary, loft_item};

    use super::*;
    use crate::home::VISIBLE;
    use crate::testing::films;

    /// The fake core's "The Loft Trilogy" as a row gives it (no films), and as its
    /// `Details` answers it.
    fn loft() -> (Item, Item) {
        let mut lib = FakeLibrary::new();
        lib.add_versions_and_collections();
        let whole = lib.item(loft_item()).expect("the collection");
        (with_films(&whole, Vec::new()), whole)
    }

    /// The collection's entry `whole` with these films.
    fn with_films(whole: &Item, films: Vec<Item>) -> Item {
        let mut entry = whole.clone();
        if let Some(c) = entry.details.as_mut().and_then(|d| d.collection.as_mut()) {
            c.members = films;
        }
        entry
    }

    fn open(entry: Item) -> CollectionView {
        let focus = Focus::Row { row: 0, col: 3 };
        CollectionView::open(entry, Tab::Movies, focus, &[]).expect("a collection")
    }

    /// The film the row is on and the hero's, by their places.
    fn at(v: &CollectionView) -> (usize, Option<usize>) {
        let hero = v.films().iter().position(|f| Some(f.id) == v.page.hero);
        (v.page.rows[0].col, hero)
    }

    #[test]
    fn a_film_isn_t_a_collection_and_a_collection_s_page_is_one_row_under_its_name() {
        let film = films(1, 1).remove(0);
        let focus = Focus::Row { row: 0, col: 0 };
        assert!(CollectionView::open(film, Tab::Movies, focus, &[]).is_none());
        let (row, whole) = loft();
        let mut v = open(row);
        assert_eq!((v.told, v.films().len()), (Told::Loading, 0));
        assert_eq!(v.page.hero, None, "no hero of the collection's own");
        assert!(v.line().is_some_and(|l| l.starts_with("Loading")));
        assert!(!v.answered(&films(1, 1)[0], &[]));
        assert!(v.answered(&whole, &[]));
        let names: Vec<String> = v
            .films()
            .iter()
            .map(|f| crate::library::words::tile_lines(f).0)
            .collect();
        assert_eq!(names, ["Loft", "Loft Returns"], "in release order");
        assert_eq!(v.page.rows.len(), 1);
        assert_eq!(v.name(), "The Loft Trilogy");
        assert_eq!((v.told, v.line()), (Told::Ready, None));
        // its films with it: there at once
        assert_eq!(open(whole).films().len(), 2);
    }

    #[test]
    fn it_opens_on_the_film_in_progress_else_the_first_not_watched_else_the_first() {
        let (_, whole) = loft();
        let entry = |f: Vec<Item>| with_films(&whole, f);
        let mut f = films(1, 9);
        assert_eq!(at(&open(entry(f.clone()))), (0, Some(0)));
        f[0].state.watched = true;
        f[1].state.watched = true;
        assert_eq!(at(&open(entry(f.clone()))), (2, Some(2)));
        for i in [4, 8] {
            f[i].state.resume = Some(Duration::from_secs(600));
        }
        assert_eq!(at(&open(entry(f.clone()))), (4, Some(4)));
        // of two, the one the core says was played last; the row scrolled to it
        let begun = [f[8].clone(), f[4].clone()];
        let focus = Focus::Row { row: 0, col: 0 };
        let v = CollectionView::open(entry(f.clone()), Tab::Movies, focus, &begun);
        let v = v.expect("a collection");
        assert_eq!(at(&v), (8, Some(8)));
        assert_eq!(v.page.rows[0].first, 9 - VISIBLE);
        for i in &mut f {
            i.state.watched = true;
        }
        assert_eq!(at(&open(entry(f))), (0, Some(0)), "all watched: the first");
    }

    #[test]
    fn told_again_the_row_and_the_hero_keep_their_films() {
        let (_, whole) = loft();
        let f = films(1, 4);
        let mut v = open(with_films(&whole, f.clone()));
        v.page.rows[0].col = 2;
        v.page.hero = Some(f[2].id);
        // the first removed: the same film, one place on
        assert!(v.answered(&with_films(&whole, f[1..].to_vec()), &[]));
        assert_eq!(at(&v), (1, Some(1)));
        // that one removed: the film in its place now, on the hero too
        let left = vec![f[1].clone(), f[3].clone()];
        assert!(v.answered(&with_films(&whole, left), &[]));
        assert_eq!((at(&v), v.page.hero), ((1, Some(1)), Some(f[3].id)));
        // one left
        assert!(v.answered(&with_films(&whole, vec![f[1].clone()]), &[]));
        assert_eq!(at(&v), (0, Some(0)));
    }

    #[test]
    fn a_film_changed_is_kept_in_its_place_and_a_failure_is_kept() {
        let (row, whole) = loft();
        let mut v = open(whole);
        let mut seen = v.films()[1].clone();
        seen.state.watched = true;
        assert!(v.item_changed(&seen));
        assert!(v.films()[1].state.watched);
        assert!(!v.item_changed(&seen));
        // another of a film's versions stands for it since it was played: the hero's too
        let two = crate::testing::two_versions();
        let mut v = open(with_films(&row, vec![two.clone()]));
        let mut other = two.clone();
        other.id = two.versions()[0].item;
        assert_ne!(other.id, two.id);
        assert!(v.item_changed(&other));
        assert_eq!(v.page.hero, Some(other.id));
        let mut v = open(row);
        assert!(!v.failed(ItemId(1)));
        assert!(v.failed(loft_item()));
        assert_eq!(v.told, Told::Failed);
        assert!(v.line().is_some_and(|l| l.contains("can't be listed")));
    }
}
