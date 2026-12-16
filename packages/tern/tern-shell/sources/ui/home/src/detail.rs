// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen: its backdrop over the whole frame, and at the bottom left what the
//! hero shows of it (its logo or title, its facts, its overview) over two buttons: Play (or
//! Resume) and Options. Options opens a short menu over its button: mark watched or
//! unwatched, choose the artwork (not yet), remove from the library (asked twice: OK, then OK
//! again). Removing asks the core to forget the item; nothing of the file is touched, and the
//! next library update finds it again.
//!
//! Keys: Left and Right between the buttons; OK acts; Play plays from either; Back closes the
//! menu, then the screen. In the menu Up and Down move, OK acts.

use tern_api::input::Key;
use tern_api::library::{Item, ItemId};

/// The screen's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Play,
    Options,
}

/// The Options menu's rows, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Watched,
    Artwork,
    Remove,
}

impl Choice {
    pub const ALL: [Choice; 3] = [Choice::Watched, Choice::Artwork, Choice::Remove];
}

/// What a key on the screen asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    Play(Item),
    SetWatched(ItemId, bool),
    Remove(Item),
    /// Something to say (what isn't there yet).
    Say(&'static str),
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailView {
    pub item: Item,
    pub button: Button,
    /// The Options menu open: its focused row.
    pub menu: Option<usize>,
    /// Remove was chosen once: OK again removes.
    pub sure: bool,
}

impl DetailView {
    pub fn open(item: Item) -> DetailView {
        DetailView {
            item,
            button: Button::Play,
            menu: None,
            sure: false,
        }
    }

    /// The item as it is now, in place; whether it changed.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        if self.item.id == item.id && self.item != *item {
            self.item = item.clone();
            return true;
        }
        false
    }

    /// A menu row's words as it is now.
    pub fn word(&self, c: Choice) -> &'static str {
        match c {
            Choice::Watched if self.item.state.watched => "Mark as unwatched",
            Choice::Watched => "Mark as watched",
            Choice::Artwork => "Choose artwork",
            Choice::Remove if self.sure => "Press OK again to remove",
            Choice::Remove => "Remove from library",
        }
    }

    /// Whether a menu row can be chosen yet.
    pub fn offered(c: Choice) -> bool {
        match c {
            Choice::Watched | Choice::Remove => true,
            Choice::Artwork => false,
        }
    }

    pub fn key(&mut self, key: Key, repeat: bool) -> Step {
        let moves = matches!(key, Key::Up | Key::Down | Key::Left | Key::Right);
        if repeat && !moves {
            return Step::Nothing;
        }
        match self.menu {
            Some(row) => self.key_menu(key, row),
            None => self.key_buttons(key),
        }
    }

    fn key_buttons(&mut self, key: Key) -> Step {
        match key {
            Key::Left => self.button = Button::Play,
            Key::Right => self.button = Button::Options,
            Key::Select if self.button == Button::Options => {
                self.menu = Some(0);
                self.sure = false;
            }
            Key::Select | Key::Play | Key::PlayPause => return Step::Play(self.item.clone()),
            Key::Back | Key::Exit => return Step::Close,
            Key::Menu | Key::Info => {
                self.button = Button::Options;
                self.menu = Some(0);
                self.sure = false;
            }
            Key::Up
            | Key::Down
            | Key::PageUp
            | Key::PageDown
            | Key::ChannelUp
            | Key::ChannelDown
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
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
        Step::Nothing
    }

    fn key_menu(&mut self, key: Key, row: usize) -> Step {
        let last = Choice::ALL.len() - 1;
        match key {
            Key::Up => {
                self.menu = Some(row.saturating_sub(1));
                self.sure = false;
            }
            Key::Down => {
                self.menu = Some((row + 1).min(last));
                self.sure = false;
            }
            Key::Back | Key::Exit | Key::Menu | Key::Left | Key::Right => {
                self.menu = None;
                self.sure = false;
            }
            Key::Select => match Choice::ALL[row.min(last)] {
                Choice::Watched => {
                    self.menu = None;
                    return Step::SetWatched(self.item.id, !self.item.state.watched);
                }
                Choice::Artwork => return Step::Say("Choosing artwork comes in a later version"),
                Choice::Remove if self.sure => return Step::Remove(self.item.clone()),
                Choice::Remove => self.sure = true,
            },
            Key::Play
            | Key::PlayPause
            | Key::PageUp
            | Key::PageDown
            | Key::ChannelUp
            | Key::ChannelDown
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
    use super::*;
    use crate::testing::films;

    fn view() -> DetailView {
        DetailView::open(films(1, 1).remove(0))
    }

    #[test]
    fn the_buttons_play_and_open_the_menu_and_back_leaves() {
        let mut v = view();
        assert_eq!(v.button, Button::Play);
        assert_eq!(v.key(Key::Select, false), Step::Play(v.item.clone()));
        v.key(Key::Right, false);
        assert_eq!(v.button, Button::Options);
        // Play plays from either button
        assert_eq!(v.key(Key::Play, false), Step::Play(v.item.clone()));
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(v.menu, Some(0));
        // Back closes the menu, then the screen
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert_eq!(v.menu, None);
        assert_eq!(v.key(Key::Back, false), Step::Close);
        // a held OK does nothing more
        assert_eq!(v.key(Key::Select, true), Step::Nothing);
        assert_eq!(v.menu, None);
    }

    #[test]
    fn the_menu_marks_and_removes_only_when_asked_twice() {
        let mut v = view();
        v.key(Key::Right, false);
        v.key(Key::Select, false);
        assert_eq!(v.word(Choice::Watched), "Mark as watched");
        assert_eq!(v.key(Key::Select, false), Step::SetWatched(v.item.id, true));
        assert_eq!(v.menu, None);
        // the core's answer: the row says the other thing
        let mut seen = v.item.clone();
        seen.state.watched = true;
        assert!(v.item_changed(&seen));
        assert_eq!(v.word(Choice::Watched), "Mark as unwatched");
        v.key(Key::Select, false);
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetWatched(v.item.id, false)
        );
        // artwork: not yet
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        assert!(matches!(v.key(Key::Select, false), Step::Say(_)));
        assert!(!DetailView::offered(Choice::Artwork));
        // remove: OK, then OK again; moving away forgets the first
        v.key(Key::Down, false);
        v.key(Key::Down, false);
        assert_eq!(v.menu, Some(2));
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(v.word(Choice::Remove), "Press OK again to remove");
        v.key(Key::Up, false);
        v.key(Key::Down, false);
        assert_eq!(v.word(Choice::Remove), "Remove from library");
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(v.key(Key::Select, false), Step::Remove(v.item.clone()));
    }
}
