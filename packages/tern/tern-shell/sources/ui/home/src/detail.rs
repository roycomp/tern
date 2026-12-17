// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen: its backdrop over the whole frame, and at the bottom left what the
//! hero shows of it (its logo or title, its facts, its overview) over two buttons: Play (or
//! Resume) and Options. Options opens a short menu over its button: mark watched or
//! unwatched, choose the artwork, remove from the library (asked twice: OK, then OK again).
//! Choosing artwork asks the core for every poster and backdrop TMDB has of the title (asked
//! only then) and shows them as two rows ([`ArtView`]): OK on one makes it the title's.
//! Removing asks the core to forget the item; nothing of the file is touched, and the next
//! library update finds it again.
//!
//! Keys: Left and Right between the buttons; OK acts; Play plays from either; Back closes the
//! menu, then the screen. In the menu Up and Down move, OK acts.

use tern_api::input::Key;
use tern_api::library::{
    ArtworkChoice, ArtworkChoices, Item, ItemId, LibraryError, MatchState, PictureId,
};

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
    /// The title's posters and backdrops are asked of the core.
    AskArtwork(ItemId),
    /// One chosen: the title's poster or its backdrop.
    SetArtwork {
        item: ItemId,
        poster: Option<PictureId>,
        backdrop: Option<PictureId>,
    },
    /// Something to say (why a row can't be chosen).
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
    /// The artwork to choose from, over the screen.
    pub art: Option<ArtView>,
}

/// What there is to choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choices {
    /// Asked of the core, which asks TMDB.
    Loading,
    Failed(LibraryError),
    Ready(ArtworkChoices),
}

/// The title's posters (row 0) and backdrops (row 1), each a row scrolled sideways.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtView {
    pub choices: Choices,
    pub row: usize,
    /// Each row's focused picture.
    pub col: [usize; 2],
}

impl ArtView {
    /// A row's pictures (none until they came).
    pub fn pictures(&self, row: usize) -> &[ArtworkChoice] {
        match (&self.choices, row) {
            (Choices::Ready(c), 0) => &c.posters,
            (Choices::Ready(c), _) => &c.backdrops,
            (Choices::Loading | Choices::Failed(_), _) => &[],
        }
    }

    /// The answer: the focus on the first row that has pictures.
    fn answered(&mut self, choices: Result<ArtworkChoices, LibraryError>) {
        self.choices = match choices {
            Ok(c) => Choices::Ready(c),
            Err(e) => Choices::Failed(e),
        };
        self.col = [0, 0];
        self.row = usize::from(self.pictures(0).is_empty() && !self.pictures(1).is_empty());
    }

    fn key(&mut self, key: Key, item: ItemId) -> Option<Step> {
        let n = self.pictures(self.row).len();
        match key {
            Key::Back | Key::Exit | Key::Menu => return None,
            Key::Left => self.col[self.row] = self.col[self.row].saturating_sub(1),
            Key::Right if n > 0 => self.col[self.row] = (self.col[self.row] + 1).min(n - 1),
            Key::Up if !self.pictures(0).is_empty() => self.row = 0,
            Key::Down if !self.pictures(1).is_empty() => self.row = 1,
            Key::Select => {
                if let Some(p) = self
                    .pictures(self.row)
                    .get(self.col[self.row])
                    .map(|c| c.picture)
                {
                    let (poster, backdrop) = if self.row == 0 {
                        (Some(p), None)
                    } else {
                        (None, Some(p))
                    };
                    return Some(Step::SetArtwork {
                        item,
                        poster,
                        backdrop,
                    });
                }
            }
            Key::Right
            | Key::Up
            | Key::Down
            | Key::Info
            | Key::Play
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
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
        Some(Step::Nothing)
    }
}

impl DetailView {
    pub fn open(item: Item) -> DetailView {
        DetailView {
            item,
            button: Button::Play,
            menu: None,
            sure: false,
            art: None,
        }
    }

    /// The core's answer to the artwork asked for `item`; whether it was this screen's.
    pub fn artwork_answered(
        &mut self,
        item: ItemId,
        choices: Result<ArtworkChoices, LibraryError>,
    ) -> bool {
        match self.art.as_mut() {
            Some(a) if item == self.item.id && a.choices == Choices::Loading => {
                a.answered(choices);
                true
            }
            Some(_) | None => false,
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

    /// Whether a menu row can be chosen: artwork only of a title TMDB knows.
    pub fn offered(&self, c: Choice) -> bool {
        match c {
            Choice::Watched | Choice::Remove => true,
            Choice::Artwork => self.item.matched == MatchState::Matched,
        }
    }

    pub fn key(&mut self, key: Key, repeat: bool) -> Step {
        let moves = matches!(key, Key::Up | Key::Down | Key::Left | Key::Right);
        if repeat && !moves {
            return Step::Nothing;
        }
        if let Some(a) = self.art.as_mut() {
            return match a.key(key, self.item.id) {
                Some(step) => step,
                None => {
                    self.art = None;
                    Step::Nothing
                }
            };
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
                Choice::Artwork if self.offered(Choice::Artwork) => {
                    self.menu = None;
                    self.art = Some(ArtView {
                        choices: Choices::Loading,
                        row: 0,
                        col: [0, 0],
                    });
                    return Step::AskArtwork(self.item.id);
                }
                Choice::Artwork => {
                    return Step::Say(
                        "TMDB doesn't know this title: there is no artwork to choose",
                    );
                }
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

    fn choice(picture: u64, preview: u64) -> ArtworkChoice {
        ArtworkChoice {
            picture: PictureId(picture),
            preview: PictureId(preview),
        }
    }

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
        // artwork: not of a title TMDB doesn't know
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        assert!(matches!(v.key(Key::Select, false), Step::Say(_)));
        assert!(!v.offered(Choice::Artwork));
        // remove: OK, then OK again; moving away forgets the first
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

    #[test]
    fn artwork_is_asked_then_chosen_from_two_rows() {
        let mut v = view();
        v.item.matched = MatchState::Matched;
        let id = v.item.id;
        v.key(Key::Right, false);
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        assert_eq!(v.key(Key::Select, false), Step::AskArtwork(id));
        assert_eq!(v.art.as_ref().map(|a| &a.choices), Some(&Choices::Loading));
        // nothing to choose until the answer; another item's answer isn't this screen's
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        let found = ArtworkChoices {
            posters: [11, 21, 31].map(|p| choice(p, p)).to_vec(),
            // a backdrop's preview is another picture
            backdrops: [(12, 112), (22, 122)].map(|(p, s)| choice(p, s)).to_vec(),
        };
        assert!(!v.artwork_answered(ItemId(999), Ok(found.clone())));
        assert!(v.artwork_answered(id, Ok(found)));
        // the posters' row: Right moves and stops at the last, OK chooses
        for _ in 0..5 {
            v.key(Key::Right, true);
        }
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetArtwork {
                item: id,
                poster: Some(PictureId(31)),
                backdrop: None
            }
        );
        // Down: the backdrops, each row keeping its place
        v.key(Key::Down, false);
        v.key(Key::Right, false);
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetArtwork {
                item: id,
                poster: None,
                backdrop: Some(PictureId(22))
            }
        );
        v.key(Key::Up, false);
        assert_eq!(v.art.as_ref().map(|a| (a.row, a.col)), Some((0, [2, 1])));
        // Back: the film's screen again, then out
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert!(v.art.is_none() && v.menu.is_none());
        assert_eq!(v.key(Key::Back, false), Step::Close);
        // a failure is shown, and only Back leaves it
        let mut v = view();
        v.item.matched = MatchState::Matched;
        v.key(Key::Right, false);
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        v.key(Key::Select, false);
        assert!(v.artwork_answered(id, Err(LibraryError::Unreachable)));
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(v.key(Key::Down, false), Step::Nothing);
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert!(v.art.is_none());
    }
}
