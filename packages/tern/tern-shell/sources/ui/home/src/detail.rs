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
//! menu, then the screen. In the menu Up and Down move, OK acts. The menu is
//! [`crate::options`]'s, a show's and its seasons' and episodes' too; the artwork chooser
//! ([`ArtView`]) a show's too.
//!
//! Down from the buttons turns the screen to the film's information ([`Part::Info`]): its
//! words rise to the top, its overview whole on the left half, and on the right who made
//! it, its length, its date and ratings, then its file as the core reads it (asked the first
//! time the part shows: [`FileState`]). Up (or Back) returns to the buttons.

use tern_api::input::Key;
use tern_api::library::{
    ArtworkChoice, ArtworkChoices, FileInfo, Item, ItemId, LibraryError, MatchState, PictureId,
    ProbeError,
};

use crate::options::{Choice, Options, Picked, Scope};

pub mod words;

/// The screen's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Play,
    Options,
}

/// Which part of the screen shows: the title and its buttons, or its information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Buttons,
    Info,
}

/// What the screen knows of the film's file (asked when its information first shows).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileState {
    /// Asked of the core, which reads the file.
    Reading,
    Ready(Box<FileInfo>),
    Failed(LibraryError),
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
    /// What the film's file is, asked of the core (its information shows).
    AskFileInfo(ItemId),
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
    /// The Options menu, open.
    pub menu: Option<Options>,
    /// The artwork to choose from, over the screen.
    pub art: Option<ArtView>,
    /// Opened by the hero's Details: the hero's cluster stays where it was and its Details
    /// button becomes Options, which keeps the focus (`crate::view::Morph`).
    pub from_hero: bool,
    /// The buttons, or the information.
    pub part: Part,
    /// The file as the core read it; none until the information first shows.
    pub file: Option<FileState>,
}

/// What there is to choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choices {
    /// Asked of the core, which asks TMDB.
    Loading,
    Failed(LibraryError),
    Ready(ArtworkChoices),
}

/// What a key in the artwork chooser asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtKey {
    Stay,
    /// Back: the chooser closes.
    Leave,
    /// One chosen: the title's poster or its backdrop.
    Chose {
        poster: Option<PictureId>,
        backdrop: Option<PictureId>,
    },
}

/// What a film's or a show's chooser of artwork says while TMDB can't offer any.
pub const NO_ARTWORK: &str = "TMDB doesn't know this title: there is no artwork to choose";

/// The title's posters (row 0) and backdrops (row 1), each a row scrolled sideways.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtView {
    pub choices: Choices,
    pub row: usize,
    /// Each row's focused picture.
    pub col: [usize; 2],
}

impl ArtView {
    /// Asked of the core: nothing to choose from yet.
    pub fn new() -> ArtView {
        ArtView {
            choices: Choices::Loading,
            row: 0,
            col: [0, 0],
        }
    }

    /// A row's pictures (none until they came).
    pub fn pictures(&self, row: usize) -> &[ArtworkChoice] {
        match (&self.choices, row) {
            (Choices::Ready(c), 0) => &c.posters,
            (Choices::Ready(c), _) => &c.backdrops,
            (Choices::Loading | Choices::Failed(_), _) => &[],
        }
    }

    /// The answer: the focus on the first row that has pictures.
    pub fn answered(&mut self, choices: Result<ArtworkChoices, LibraryError>) {
        self.choices = match choices {
            Ok(c) => Choices::Ready(c),
            Err(e) => Choices::Failed(e),
        };
        self.col = [0, 0];
        self.row = usize::from(self.pictures(0).is_empty() && !self.pictures(1).is_empty());
    }

    pub fn key(&mut self, key: Key) -> ArtKey {
        let n = self.pictures(self.row).len();
        match key {
            Key::Back | Key::Exit | Key::Menu => return ArtKey::Leave,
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
                    return ArtKey::Chose { poster, backdrop };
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
        ArtKey::Stay
    }
}

impl DetailView {
    pub fn open(item: Item) -> DetailView {
        DetailView {
            item,
            button: Button::Play,
            menu: None,
            art: None,
            from_hero: false,
            part: Part::Buttons,
            file: None,
        }
    }

    /// The core's answer to the file asked for `item`; whether it was this screen's.
    pub fn file_answered(
        &mut self,
        item: ItemId,
        info: Result<Box<FileInfo>, LibraryError>,
    ) -> bool {
        if item != self.item.id || self.file != Some(FileState::Reading) {
            return false;
        }
        self.file = Some(match info {
            Ok(f) => FileState::Ready(f),
            Err(e) => FileState::Failed(e),
        });
        true
    }

    /// The information shown: the file asked the first time (again after it
    /// took too long, which the core may have read since).
    fn show_info(&mut self) -> Step {
        self.part = Part::Info;
        let ask = match &self.file {
            None | Some(FileState::Failed(LibraryError::Probe(ProbeError::TimedOut))) => true,
            Some(FileState::Reading | FileState::Ready(_) | FileState::Failed(_)) => false,
        };
        if ask {
            self.file = Some(FileState::Reading);
            Step::AskFileInfo(self.item.id)
        } else {
            Step::Nothing
        }
    }

    /// The keys on the information (nothing on it takes the focus): Up or Back to the
    /// buttons, Play plays; Menu opens the menu over its button.
    fn key_info(&mut self, key: Key) -> Step {
        match key {
            Key::Up | Key::Back | Key::Exit => self.part = Part::Buttons,
            Key::Play | Key::PlayPause => return Step::Play(self.item.clone()),
            Key::Menu => {
                self.part = Part::Buttons;
                self.button = Button::Options;
                self.open_menu();
            }
            Key::Left
            | Key::Right
            | Key::Down
            | Key::Select
            | Key::Info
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

    /// Opened by the hero's Details: the focus stays on the button it morphs into.
    pub fn from_hero(item: Item) -> DetailView {
        DetailView {
            button: Button::Options,
            from_hero: true,
            ..DetailView::open(item)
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
            if let Some(m) = self.menu.as_mut() {
                m.watched = item.state.watched;
            }
            return true;
        }
        false
    }

    /// The Options menu, opened: artwork only of a title TMDB knows.
    fn open_menu(&mut self) {
        let mut m = Options::new(Scope::Film, self.item.state.watched, false);
        if self.item.matched != MatchState::Matched {
            m = m.off(Choice::Artwork, NO_ARTWORK);
        }
        self.menu = Some(m);
    }

    pub fn key(&mut self, key: Key, repeat: bool) -> Step {
        let moves = matches!(key, Key::Up | Key::Down | Key::Left | Key::Right);
        if repeat && !moves {
            return Step::Nothing;
        }
        if let Some(a) = self.art.as_mut() {
            return match a.key(key) {
                ArtKey::Stay => Step::Nothing,
                ArtKey::Leave => {
                    self.art = None;
                    Step::Nothing
                }
                ArtKey::Chose { poster, backdrop } => Step::SetArtwork {
                    item: self.item.id,
                    poster,
                    backdrop,
                },
            };
        }
        match self.menu.as_mut().map(|m| m.key(key)) {
            Some(picked) => self.picked(picked),
            None if self.part == Part::Info => self.key_info(key),
            None => self.key_buttons(key),
        }
    }

    fn key_buttons(&mut self, key: Key) -> Step {
        match key {
            Key::Left => self.button = Button::Play,
            Key::Right => self.button = Button::Options,
            Key::Select if self.button == Button::Options => self.open_menu(),
            Key::Select | Key::Play | Key::PlayPause => return Step::Play(self.item.clone()),
            Key::Back | Key::Exit => return Step::Close,
            Key::Menu | Key::Info => {
                self.button = Button::Options;
                self.open_menu();
            }
            Key::Down => return self.show_info(),
            Key::Up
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

    /// What the menu's key chose, carried out.
    fn picked(&mut self, picked: Picked) -> Step {
        match picked {
            Picked::Nothing => Step::Nothing,
            Picked::Say(why) => Step::Say(why),
            Picked::Close => {
                self.menu = None;
                Step::Nothing
            }
            Picked::Chose(c) => {
                self.menu = None;
                match c {
                    Choice::Watched => Step::SetWatched(self.item.id, !self.item.state.watched),
                    Choice::Artwork => {
                        self.art = Some(ArtView::new());
                        Step::AskArtwork(self.item.id)
                    }
                    Choice::Remove => Step::Remove(self.item.clone()),
                    // not a film's row
                    Choice::StartOver => Step::Nothing,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::films;

    /// The menu's focused row and its words for `c`.
    fn row(v: &DetailView) -> Option<usize> {
        v.menu.as_ref().map(|m| m.row)
    }

    fn word(v: &DetailView, c: Choice) -> &'static str {
        v.menu.as_ref().map_or("", |m| m.word(c))
    }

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
        assert_eq!(row(&v), Some(0));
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
        assert_eq!(word(&v, Choice::Watched), "Mark as watched");
        assert_eq!(v.key(Key::Select, false), Step::SetWatched(v.item.id, true));
        assert_eq!(v.menu, None);
        // the core's answer: the row says the other thing
        let mut seen = v.item.clone();
        seen.state.watched = true;
        assert!(v.item_changed(&seen));
        v.key(Key::Select, false);
        assert_eq!(word(&v, Choice::Watched), "Mark as unwatched");
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetWatched(v.item.id, false)
        );
        // artwork: not of a title TMDB doesn't know
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        assert!(matches!(v.key(Key::Select, false), Step::Say(_)));
        assert!(v.menu.as_ref().is_some_and(|m| !m.offered(Choice::Artwork)));
        // remove: OK, then OK again; moving away forgets the first
        v.key(Key::Down, false);
        assert_eq!(row(&v), Some(2));
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(word(&v, Choice::Remove), "Press OK again to remove");
        v.key(Key::Up, false);
        v.key(Key::Down, false);
        assert_eq!(word(&v, Choice::Remove), "Remove from library");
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

    #[test]
    fn down_shows_the_information_reads_the_file_once_and_up_returns() {
        let mut v = view();
        let id = v.item.id;
        assert_eq!(v.key(Key::Down, false), Step::AskFileInfo(id));
        assert_eq!(v.part, Part::Info);
        assert_eq!(v.file, Some(FileState::Reading));
        // nothing there takes the focus: the arrows and Down again leave it as it is
        for k in [Key::Left, Key::Right, Key::Down] {
            assert_eq!(v.key(k, false), Step::Nothing);
            assert_eq!(v.part, Part::Info);
        }
        // Play plays from here; OK does nothing; Up returns to the buttons
        assert_eq!(v.key(Key::Play, false), Step::Play(v.item.clone()));
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(v.key(Key::Up, false), Step::Nothing);
        assert_eq!(v.part, Part::Buttons);
        // another item's answer isn't this screen's; this one's is kept
        let info = Err(LibraryError::Probe(ProbeError::TimedOut));
        assert!(!v.file_answered(ItemId(999), info.clone()));
        assert!(v.file_answered(id, info.clone()));
        assert!(!v.file_answered(id, info));
        // too slow: asked again the next time it shows; read: not again
        assert_eq!(v.key(Key::Down, false), Step::AskFileInfo(id));
        v.key(Key::Back, false);
        assert_eq!(v.part, Part::Buttons);
        assert!(v.file_answered(id, Err(LibraryError::Probe(ProbeError::NotMedia))));
        assert_eq!(v.key(Key::Down, false), Step::Nothing);
        // Back from the information returns to the buttons, Back again leaves
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert_eq!(v.key(Key::Back, false), Step::Close);
    }
}
