// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A collection's own view (the user, 2026-12-19; ADR-0018): the core shows a TMDB
//! collection with two or more of its films on the box as one entry in place of its films
//! (an [`Item`] whose [`Item::collection`] is set); selecting it opens this view, laid out as
//! Movies' home: the collection's hero (its backdrop, logo or name, facts, overview and
//! Play) over one row of its films on the box, in release order (the entry's
//! [`Collection::members`], asked of the core as the view opens).
//!
//! The focus starts on Play, which plays what the core picks (its film played last while
//! unwatched, else its first not watched). Down reaches the row, where Left and Right move
//! and the hero follows the film the focus rests on (after [`HERO_FOLLOWS_AFTER`], as
//! Movies' does); Up returns to Play, the hero to the collection. OK on a film is OK on a
//! film anywhere (its hero; a film in progress resumes); the Play key plays it at once, as
//! on a tile. Back leaves, to where the view was opened.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{Collection, Item, ItemId};

use crate::home::{HERO_FOLLOWS_AFTER, VISIBLE};
use crate::versions::same_film;

/// The collection's films, as far as the core told them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Members {
    /// Asked of the core.
    Loading,
    Ready(Vec<Item>),
    /// The core couldn't say.
    Failed,
}

/// Where the focus is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// The hero's Play (the collection's).
    Play,
    /// A film of the row, by its place.
    Film(usize),
}

/// What a key asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// The collection played: the core picks the film.
    Play(Item),
    /// A film chosen (OK): what OK on a film does anywhere.
    Open(Item),
    /// A film played at once (the Play key on it).
    PlayFilm(Item),
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionView {
    /// The collection's entry, as the core gave it last.
    pub entry: Item,
    pub members: Members,
    pub at: At,
    /// The row's focused film, kept while the focus is on Play.
    pub col: usize,
    /// The row's first film shown (it scrolls to keep the focused one whole).
    pub first: usize,
    /// The film the hero shows (none: the collection).
    pub hero: Option<usize>,
    /// When the focus last moved along the row (the hero follows it after a rest).
    pub moved: Duration,
    /// Opened from Movies' Recently added: it slides in from below the frame and back down
    /// out of it on Back (`crate::view::Morph::SlideIn`); else it cross-fades.
    pub slides: bool,
}

impl CollectionView {
    /// The view of the collection `entry`: its films asked of the core (none when it isn't
    /// a collection's entry). Its members, when the entry came with them, show at once.
    pub fn open(entry: Item) -> Option<(CollectionView, ItemId)> {
        let c = entry.collection()?;
        let members = if c.members.is_empty() {
            Members::Loading
        } else {
            Members::Ready(c.members.clone())
        };
        let id = entry.id;
        Some((
            CollectionView {
                entry,
                members,
                at: At::Play,
                col: 0,
                first: 0,
                hero: None,
                moved: Duration::ZERO,
                slides: false,
            },
            id,
        ))
    }

    /// What the collection is.
    pub fn collection(&self) -> Option<&Collection> {
        self.entry.collection()
    }

    /// Its films on the box (none until the core told them).
    pub fn films(&self) -> &[Item] {
        match &self.members {
            Members::Ready(m) => m,
            Members::Loading | Members::Failed => &[],
        }
    }

    /// What the hero shows: the film it follows, else the collection.
    pub fn hero_item(&self) -> &Item {
        self.hero
            .and_then(|i| self.films().get(i))
            .unwrap_or(&self.entry)
    }

    /// The core's answer for the entry (its films with it); whether it was this view's.
    pub fn answered(&mut self, item: &Item) -> bool {
        if item.id != self.entry.id {
            return false;
        }
        let Some(c) = item.collection() else {
            return false;
        };
        let members = c.members.clone();
        self.entry = item.clone();
        if !members.is_empty() || self.members == Members::Loading {
            let n = members.len();
            self.members = Members::Ready(members);
            self.col = self.col.min(n.saturating_sub(1));
            self.hero = self.hero.filter(|h| *h < n);
            if n == 0 {
                self.at = At::Play;
            } else if let At::Film(c) = self.at {
                self.at = At::Film(c.min(n - 1));
            }
            self.show(self.col);
        }
        true
    }

    /// The entry couldn't be had.
    pub fn failed(&mut self, id: ItemId) -> bool {
        if id != self.entry.id || self.members != Members::Loading {
            return false;
        }
        self.members = Members::Failed;
        true
    }

    /// An item as it is now (a film marked or played): kept in its place; whether it was
    /// one of the view's.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        let mut changed = false;
        if let Members::Ready(m) = &mut self.members {
            for f in m.iter_mut().filter(|f| same_film(f, item)) {
                if f != item {
                    *f = item.clone();
                    changed = true;
                }
            }
        }
        changed
    }

    /// The row scrolled so `col` is whole among the [`VISIBLE`] shown.
    fn show(&mut self, col: usize) {
        if col < self.first {
            self.first = col;
        } else if col >= self.first + VISIBLE {
            self.first = col + 1 - VISIBLE;
        }
    }

    /// The hero follows the film the focus rests on, from `now`; whether it changed.
    pub fn follow(&mut self, now: Duration) -> bool {
        match self.at {
            At::Film(c) if self.hero != Some(c) && now >= self.moved + HERO_FOLLOWS_AFTER => {
                self.hero = Some(c);
                true
            }
            At::Film(_) | At::Play => false,
        }
    }

    /// When the hero next follows the focus, if it waits to.
    pub fn deadline(&self) -> Option<Duration> {
        match self.at {
            At::Film(c) if self.hero != Some(c) => Some(self.moved + HERO_FOLLOWS_AFTER),
            At::Film(_) | At::Play => None,
        }
    }

    pub fn key(&mut self, key: Key, repeat: bool, now: Duration) -> Step {
        let moves = matches!(key, Key::Up | Key::Down | Key::Left | Key::Right);
        if repeat && !moves {
            return Step::Nothing;
        }
        let n = self.films().len();
        match (self.at, key) {
            (_, Key::Back | Key::Exit) => return Step::Close,
            (At::Play, Key::Select | Key::Play | Key::PlayPause) => {
                return Step::Play(self.entry.clone());
            }
            (At::Play, Key::Down) if n > 0 => {
                self.at = At::Film(self.col.min(n - 1));
                self.moved = now;
            }
            (At::Film(_), Key::Up) => {
                // the hero is the collection's again, under its Play
                self.at = At::Play;
                self.hero = None;
            }
            (At::Film(c), Key::Left) if c > 0 => self.to(c - 1, now),
            (At::Film(c), Key::Right) if c + 1 < n => self.to(c + 1, now),
            (At::Film(c), Key::Select) => {
                if let Some(f) = self.films().get(c) {
                    return Step::Open(f.clone());
                }
            }
            (At::Film(c), Key::Play | Key::PlayPause) => {
                if let Some(f) = self.films().get(c) {
                    return Step::PlayFilm(f.clone());
                }
            }
            (
                At::Play | At::Film(_),
                Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::Menu
                | Key::Info
                | Key::Pause
                | Key::Stop
                | Key::FastForward
                | Key::Rewind
                | Key::SkipForward
                | Key::SkipBackward
                | Key::PageUp
                | Key::PageDown
                | Key::ChannelUp
                | Key::ChannelDown
                | Key::Number(_)
                | Key::Red
                | Key::Green
                | Key::Yellow
                | Key::Blue
                | Key::Subtitle
                | Key::Audio
                | Key::Power,
            ) => {}
        }
        Step::Nothing
    }

    /// The focus on the row's `col`, at `now`.
    fn to(&mut self, col: usize, now: Duration) {
        self.at = At::Film(col);
        self.col = col;
        self.moved = now;
        self.show(col);
    }
}

#[cfg(test)]
mod tests {
    use tern_api::library::fake::{FakeLibrary, loft_item};

    use super::*;

    /// The fake core's "The Loft Trilogy" as a row gives it (no films), and as its
    /// `Details` answers it.
    fn loft() -> (Item, Item) {
        let mut lib = FakeLibrary::new();
        lib.add_versions_and_collections();
        let whole = lib.item(loft_item()).expect("the collection");
        let mut row = whole.clone();
        if let Some(c) = row.details.as_mut().and_then(|d| d.collection.as_mut()) {
            c.members.clear();
        }
        (row, whole)
    }

    const T: Duration = Duration::from_secs(10);

    #[test]
    fn a_film_isn_t_a_collection_and_the_entry_asks_its_films() {
        assert!(CollectionView::open(crate::testing::films(1, 1).remove(0)).is_none());
        let (row, whole) = loft();
        let (mut v, ask) = CollectionView::open(row).expect("a collection");
        assert_eq!(ask, loft_item());
        assert_eq!(v.members, Members::Loading);
        assert_eq!(v.at, At::Play);
        // nothing below Play until the films come
        assert_eq!(v.key(Key::Down, false, T), Step::Nothing);
        assert_eq!(v.at, At::Play);
        assert!(!v.answered(&crate::testing::films(1, 1)[0]));
        assert!(v.answered(&whole));
        let names: Vec<String> = v
            .films()
            .iter()
            .map(|f| crate::library::words::tile_lines(f).0)
            .collect();
        assert_eq!(names, ["Loft", "Loft Returns"], "in release order");
        assert_eq!(
            v.hero_item().id,
            loft_item(),
            "the hero is the collection's"
        );
    }

    #[test]
    fn the_hero_follows_the_film_the_focus_rests_on_and_up_returns_to_the_collection() {
        let (_, whole) = loft();
        let (mut v, _) = CollectionView::open(whole).expect("a collection");
        assert_eq!(v.key(Key::Down, false, T), Step::Nothing);
        assert_eq!(v.at, At::Film(0));
        assert!(!v.follow(T), "not before it rests");
        assert_eq!(v.deadline(), Some(T + HERO_FOLLOWS_AFTER));
        assert!(v.follow(T + HERO_FOLLOWS_AFTER));
        assert_eq!(v.hero, Some(0));
        let t2 = T + Duration::from_secs(1);
        v.key(Key::Right, false, t2);
        assert_eq!(v.at, At::Film(1));
        v.key(Key::Right, false, t2);
        assert_eq!(v.at, At::Film(1), "held at the last");
        assert!(v.follow(t2 + HERO_FOLLOWS_AFTER));
        assert_eq!(
            crate::library::words::tile_lines(v.hero_item()).0,
            "Loft Returns"
        );
        assert_eq!(v.deadline(), None);
        // OK: the film's own; Play: played at once
        assert!(matches!(v.key(Key::Select, false, t2), Step::Open(f) if f.id == v.films()[1].id));
        assert!(
            matches!(v.key(Key::Play, false, t2), Step::PlayFilm(f) if f.id == v.films()[1].id)
        );
        // Up: the collection's Play, the hero the collection's; Down: back where it was
        v.key(Key::Up, false, t2);
        assert_eq!((v.at, v.hero), (At::Play, None));
        assert!(matches!(v.key(Key::Select, false, t2), Step::Play(e) if e.id == loft_item()));
        v.key(Key::Down, false, t2);
        assert_eq!(v.at, At::Film(1));
        // Back leaves, from either place
        assert_eq!(v.key(Key::Back, false, t2), Step::Close);
        v.key(Key::Up, false, t2);
        assert_eq!(v.key(Key::Back, false, t2), Step::Close);
    }

    #[test]
    fn a_film_changed_is_kept_in_its_place_and_a_failure_is_kept() {
        let (row, whole) = loft();
        let (mut v, _) = CollectionView::open(whole).expect("a collection");
        let mut seen = v.films()[1].clone();
        seen.state.watched = true;
        assert!(v.item_changed(&seen));
        assert!(v.films()[1].state.watched);
        assert!(!v.item_changed(&seen));
        let (mut v, _) = CollectionView::open(row).expect("a collection");
        assert!(!v.failed(ItemId(1)));
        assert!(v.failed(loft_item()));
        assert_eq!(v.members, Members::Failed);
        assert_eq!(v.key(Key::Down, false, T), Step::Nothing);
    }
}
