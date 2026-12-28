// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions to choose from as it is played (the user, 2026-12-19; ADR-0018): Play
//! (Resume) on a film the core lists two or more versions of ([`Item::versions`]) unfolds
//! the Play capsule into a small list, one row per version, instead of playing; one
//! version alone plays at once, as before. Opened from a hero's Play (Home's shelves',
//! Explore's) or a film's own screen's (its title hero or its details); a tile's Play and
//! OK keep playing the version played last at once.
//!
//! The list's focus starts on the version played last (the item standing for the film),
//! else the first; Up and Down move, OK (or Play) plays the version from its own resume
//! point, Back folds the list back into the capsule. More than [`VISIBLE`] versions scroll,
//! with a scroll bar at their right (`crate::scrollbar`). The words of a row are [`row_words`];
//! the motion and the drawing are `crate::view`'s and `crate::layout::versions`'.

use tern_api::input::Key;
use tern_api::library::{Item, ItemId, Title, Version};

use crate::library::words;

/// The rows shown at once (a longer list scrolls: `crate::scrollbar`).
pub const VISIBLE: usize = 8;

/// Where the Play capsule the list unfolds from is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerAt {
    /// A hero's (a shelf's, Explore's).
    Hero,
    /// A film's own screen's (its title hero, its details).
    Detail,
}

/// A film's versions, offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionPicker {
    /// The film as the screen has it (the item of its version played last, else its first).
    pub film: Item,
    pub versions: Vec<Version>,
    /// The focused row.
    pub row: usize,
    pub at: PickerAt,
}

/// What a key in the list asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    Stay,
    /// Back: the list folds back into the capsule.
    Close,
    /// A version chosen: its item, to play as the film would (from its resume point).
    Play(Item),
}

impl VersionPicker {
    /// The film's versions offered from `at`, when it has two or more; none when there is
    /// nothing to choose (one version: Play plays it).
    pub fn offer(film: &Item, at: PickerAt) -> Option<VersionPicker> {
        let versions = film.versions();
        if versions.len() < 2 {
            return None;
        }
        let row = versions.iter().position(|v| v.item == film.id).unwrap_or(0);
        Some(VersionPicker {
            film: film.clone(),
            versions: versions.to_vec(),
            row,
            at,
        })
    }

    pub fn key(&mut self, key: Key, repeat: bool) -> Picked {
        let moves = matches!(key, Key::Up | Key::Down);
        if repeat && !moves {
            return Picked::Stay;
        }
        match key {
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(self.versions.len().saturating_sub(1)),
            Key::Select | Key::Play | Key::PlayPause => {
                if let Some(v) = self.versions.get(self.row) {
                    return Picked::Play(self.version_item(v));
                }
            }
            Key::Back | Key::Exit => return Picked::Close,
            Key::Left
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
            | Key::Power => {}
        }
        Picked::Stay
    }

    /// The version's own item: the film's as the screen has it, with the version's id, its
    /// edition and its state (what the player's heading and the core's `Play` need).
    fn version_item(&self, v: &Version) -> Item {
        let mut item = self.film.clone();
        item.id = v.item;
        item.state = v.state;
        if let Title::Film { edition, .. } = &mut item.title {
            edition.clone_from(&v.edition);
        }
        item
    }

    /// The film as it is now (`item`, any of its versions' items): its versions' states
    /// followed; whether it was this film.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        if !same_film(&self.film, item) {
            return false;
        }
        let now = item.versions();
        if now.len() >= 2 && now != self.versions.as_slice() {
            // the focus stays on its version
            let on = self.versions.get(self.row).map(|v| v.item);
            self.versions = now.to_vec();
            self.row = on
                .and_then(|id| self.versions.iter().position(|v| v.item == id))
                .unwrap_or(0)
                .min(self.versions.len() - 1);
            return true;
        }
        false
    }
}

/// Whether `a` and `b` stand for the same film: the same item, or one of the other's
/// versions (the core gives a film by its version played last, which a play changes).
pub fn same_film(a: &Item, b: &Item) -> bool {
    a.id == b.id || has_version(a, b.id) || has_version(b, a.id)
}

/// Whether `item`'s versions include the item `id`.
pub fn has_version(item: &Item, id: ItemId) -> bool {
    item.versions().iter().any(|v| v.item == id)
}

/// A row's words: its label, and its length and where the user is with it, as far as
/// known ("2 h 11 min · Resumes at 30:00", "Watched").
pub fn row_words(v: &Version) -> (String, String) {
    let mut facts = Vec::new();
    if let Some(r) = v.runtime.or(v.state.duration) {
        facts.push(words::runtime(r));
    }
    if v.state.watched {
        facts.push("Watched".to_string());
    } else if let Some(r) = v.state.resume {
        facts.push(format!("Resumes at {}", crate::player::words::clock(r)));
    }
    (v.label.clone(), facts.join("  \u{b7}  "))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tern_api::library::UserState;

    use super::*;
    use crate::testing::{films, two_versions};

    #[test]
    fn one_version_offers_nothing_two_start_on_the_one_played_last() {
        assert_eq!(VersionPicker::offer(&films(1, 1)[0], PickerAt::Hero), None);
        let film = two_versions();
        let p = VersionPicker::offer(&film, PickerAt::Detail).expect("two versions");
        assert_eq!(p.row, 1);
        assert_eq!(p.at, PickerAt::Detail);
        // none played: the first
        let mut fresh = film.clone();
        fresh.id = ItemId(40);
        assert_eq!(
            VersionPicker::offer(&fresh, PickerAt::Hero).map(|p| p.row),
            Some(0)
        );
    }

    #[test]
    fn up_and_down_move_ok_plays_the_version_and_back_closes() {
        let mut p = VersionPicker::offer(&two_versions(), PickerAt::Hero).expect("two");
        assert_eq!(p.key(Key::Down, false), Picked::Stay);
        assert_eq!(p.row, 1, "held at the last");
        p.key(Key::Up, true);
        assert_eq!(p.row, 0);
        p.key(Key::Up, false);
        assert_eq!(p.row, 0, "held at the first");
        // a held OK does nothing
        assert_eq!(p.key(Key::Select, true), Picked::Stay);
        let Picked::Play(i) = p.key(Key::Select, false) else {
            panic!("a version played");
        };
        assert_eq!(i.id, ItemId(40));
        assert_eq!(i.state, UserState::default(), "its own state");

        p.key(Key::Down, false);
        let Picked::Play(i) = p.key(Key::Play, false) else {
            panic!("a version played");
        };
        assert_eq!(i.id, ItemId(41));
        assert!(matches!(&i.title, Title::Film { edition: Some(e), .. } if e == "Extended"));

        assert_eq!(p.key(Key::Left, false), Picked::Stay);
        assert_eq!(p.key(Key::Back, false), Picked::Close);
    }

    #[test]
    fn a_row_says_its_length_and_where_the_user_is() {
        let film = two_versions();
        let v = film.versions();
        assert_eq!(row_words(&v[0]), ("Film 000 (1990)".into(), String::new()));
        assert_eq!(
            row_words(&v[1]),
            (
                "Extended".into(),
                "2 h 11 min  \u{b7}  Resumes at 30:00".into()
            )
        );
        let mut seen = v[0].clone();
        seen.state.watched = true;
        assert_eq!(row_words(&seen).1, "Watched");
    }

    #[test]
    fn another_version_s_item_is_the_same_film_and_its_states_are_followed() {
        let film = two_versions();
        let mut p = VersionPicker::offer(&film, PickerAt::Hero).expect("two");
        // the plain one played since: it stands for the film now
        let mut now = film.clone();
        now.id = ItemId(40);
        if let Some(d) = now.details.as_mut() {
            d.versions[0].state.resume = Some(Duration::from_secs(60));
        }
        assert!(same_film(&film, &now));
        assert!(p.item_changed(&now));
        assert_eq!(p.row, 1, "the focus stays on its version");
        assert_eq!(p.versions[0].state.resume, Some(Duration::from_secs(60)));
        assert!(!p.item_changed(&films(1, 1)[0]));
    }
}
