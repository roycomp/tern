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
//! Under the buttons, in the screen's bottom half, the film's information: who made it,
//! its length, its date and ratings, and its file as the core reads it (asked as the
//! screen opens: [`FileState`]). All of it shows at once: nothing scrolls, so Up and Down
//! do nothing on the buttons (the focus stays where it is).
//!
//! A series has the same screen (the user, 2026-12-29), opened from any of its episodes or
//! its own item by a hero's Details ([`DetailView::open_series`]) or, its details shut, by OK
//! on a tile of TV's ([`DetailView::series_hero`]; the user, 2026-12-30: "just as it does in
//! the movie view"): the show's words, never an episode's (shut, the hero's it came from);
//! in the bottom half who made it and what of it is on the box; a third button there,
//! Episodes, at Options' right, opens its seasons and episodes (`crate::show`), whose state
//! the screen holds meanwhile ([`DetailView::series`]). Its menu is the series', asked of the
//! show's own item, so it opens once the core gave that. A series waiting for its next
//! episode has nothing to play: its Play is greyed and never has the focus.

use tern_api::input::Key;
use tern_api::library::{
    ArtworkChoice, ArtworkChoices, FileInfo, Item, ItemId, LibraryError, MatchState, PictureId,
    ProbeError, ShowEpisodes, ShowId,
};

use crate::library::words::show_face;
use crate::options::{Choice, Options, Picked, Scope};
use crate::show::ShowView;

pub mod words;

/// The screen's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Play,
    Options,
    /// A series' only: its seasons and episodes.
    Episodes,
}

/// What the screen knows of the film's file (asked as the screen opens).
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
    /// What the film's file is, asked of the core (as the screen opens).
    AskFileInfo(ItemId),
    /// A series' own item with its seasons and episodes, asked of the core (as the screen
    /// opens).
    AskEpisodes(ShowId),
    /// A series' seasons and episodes, opened.
    Episodes,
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
    /// The film; a series' show, as far as what it was opened from says it, then its own item
    /// ([`DetailView::own`]).
    pub item: Item,
    /// A series: its seasons and episodes as its view shows them (`crate::show`), which
    /// Episodes opens and Back from it returns here. None for a film.
    pub series: Option<Box<ShowView>>,
    /// The series waits for its next episode: nothing to play, so Play never has the focus
    /// (Home's to say, before each key).
    pub waits: bool,
    pub button: Button,
    /// The Options menu, open.
    pub menu: Option<Options>,
    /// The artwork to choose from, over the screen.
    pub art: Option<ArtView>,
    /// Opened by the hero's Details: the hero's cluster stays where it was and its Details
    /// button becomes Options, which keeps the focus (`crate::view::Morph`).
    pub from_hero: bool,
    /// Its details showing (the two halves), reached only by its Details button: opened from
    /// a tile the screen is first the title's hero (its cluster at the hero's place, Play and
    /// Details), opened by a hero's Details it is open at once. Its second button reads
    /// Details while it is shut, Options while it is open.
    pub open: bool,
    /// Opened by OK on a tile of Movies' first row, of a collection's, of TV's or on an Explore
    /// poster, whose title the hero showed: that hero comes down to the title's as the screen opens
    /// and goes back up on Back (`crate::layout::film_slide`); from anywhere else it
    /// cross-fades.
    pub slides: bool,
    /// The file as the core read it; none until it is asked (as the screen opens).
    pub file: Option<FileState>,
    /// The name of the collection the film is of (`Details::in_collection`): its
    /// information's "Collection" line; none until the core named it.
    pub collection: Option<String>,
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
            series: None,
            waits: false,
            button: Button::Play,
            menu: None,
            art: None,
            from_hero: false,
            open: false,
            slides: false,
            file: None,
            collection: None,
        }
    }

    /// The screen of the series `item` is of (its own item or one of its episodes), by a
    /// hero's Details: its details show at once. Its request; none for an item of no series.
    pub fn open_series(item: Item) -> Option<(DetailView, Step)> {
        let (v, _) = ShowView::open(item)?;
        let show = v.show;
        let mut d = DetailView::open(show_face(&v.item));
        d.series = Some(Box::new(v));
        d.opened_from_hero();
        Some((d, Step::AskEpisodes(show)))
    }

    /// The same screen by OK on a tile of the series: first the title's hero, its details
    /// shut, the focus on Play, or on Details while the series `waits` for its next episode.
    pub fn series_hero(item: Item, waits: bool) -> Option<(DetailView, Step)> {
        let (mut d, step) = DetailView::open_series(item)?;
        d.from_hero = false;
        d.open = false;
        d.waits = waits;
        d.button = if waits { Button::Options } else { Button::Play };
        Some((d, step))
    }

    /// The item what is asked of the title is asked of: the film's; a series' show's own,
    /// once the core gave it, never the episode's the screen was opened from.
    pub fn own(&self) -> Option<ItemId> {
        match &self.series {
            Some(v) => v.own().map(|i| i.id),
            None => Some(self.item.id),
        }
    }

    /// The core's answer to the episodes asked for `show`; whether it was this screen's.
    pub fn episodes_answered(
        &mut self,
        show: ShowId,
        episodes: Result<Box<ShowEpisodes>, LibraryError>,
    ) -> bool {
        let ours = self
            .series
            .as_mut()
            .is_some_and(|v| v.answered(show, episodes));
        if ours {
            self.series_follows();
        }
        ours
    }

    /// A series' show and its menu's words as its episodes have them now.
    pub fn series_follows(&mut self) {
        let Some(v) = &self.series else {
            return;
        };
        self.item = show_face(&v.item);
        if let Some(m) = self.menu.as_mut() {
            m.watched = v.watched(Scope::Series);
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

    /// The file, asked of the core unless it is being read or was (again after a read that
    /// took too long, which the core may have done since: a screen opened again asks).
    pub fn ask_file(&mut self) -> Step {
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

    /// Opened by the hero's Details: the focus stays on the button it morphs into.
    pub fn opened_from_hero(&mut self) {
        self.from_hero = true;
        self.open = true;
        self.button = Button::Options;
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

    /// The item as it is now, in place; whether it changed. Another of the film's versions
    /// (one played since stands for it now) brings only the versions' states: the screen
    /// stays on the version, and the file, it shows.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        if let Some(v) = self.series.as_mut() {
            let changed = v.item_changed(item);
            if changed {
                self.series_follows();
            }
            return changed;
        }
        if self.item.id == item.id && self.item != *item {
            self.item = item.clone();
            if let Some(m) = self.menu.as_mut() {
                m.watched = item.state.watched;
            }
            return true;
        }
        if crate::versions::has_version(item, self.item.id) {
            let now = item.versions();
            if let Some(d) = self.item.details.as_mut()
                && now.len() >= 2
                && d.versions != now
            {
                d.versions = now.to_vec();
                return true;
            }
        }
        false
    }

    /// The core's answer for an item: the film's collection's entry names its collection;
    /// whether it was.
    pub fn collection_answered(&mut self, item: &Item) -> bool {
        let of = self.item.details.as_deref().and_then(|d| d.in_collection);
        match item.collection() {
            Some(c) if of == Some(item.id) && self.collection.as_ref() != Some(&c.name) => {
                self.collection = Some(c.name.clone());
                true
            }
            Some(_) | None => false,
        }
    }

    /// The Options menu, opened: artwork only of a title TMDB knows. A series', not before
    /// its own item is there.
    fn open_menu(&mut self) {
        let mut m = match &self.series {
            Some(v) if v.own().is_none() => return,
            Some(v) => Options::new(Scope::Series, v.watched(Scope::Series), false),
            None => Options::new(Scope::Film, self.item.state.watched, false),
        };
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
            None => self.key_buttons(key),
        }
    }

    fn key_buttons(&mut self, key: Key) -> Step {
        match key {
            Key::Left => {
                self.button = match self.button {
                    Button::Episodes => Button::Options,
                    Button::Options if self.waits => Button::Options,
                    Button::Play | Button::Options => Button::Play,
                }
            }
            Key::Right => {
                self.button = match self.button {
                    Button::Play => Button::Options,
                    // (Episodes comes with the details)
                    Button::Options | Button::Episodes if self.series.is_some() && self.open => {
                        Button::Episodes
                    }
                    Button::Options | Button::Episodes => Button::Options,
                }
            }
            Key::Select if self.button == Button::Episodes => return Step::Episodes,
            // Details: the details come; Options, once they show: its menu
            Key::Select if self.button == Button::Options && !self.open => self.open = true,
            Key::Select if self.button == Button::Options => self.open_menu(),
            Key::Select | Key::Play | Key::PlayPause => return Step::Play(self.item.clone()),
            // back from the details to the title's hero, when the screen began as it
            Key::Back if self.open && !self.from_hero => {
                self.open = false;
                // Episodes goes with them
                if self.button == Button::Episodes {
                    self.button = Button::Options;
                }
            }
            Key::Back | Key::Exit => return Step::Close,
            Key::Menu | Key::Info if !self.open => {
                self.button = Button::Options;
                self.open = true;
            }
            Key::Menu | Key::Info => {
                self.button = Button::Options;
                self.open_menu();
            }
            // the whole screen shows at once: nothing above or below the buttons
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
                let watched = self.menu.as_ref().is_some_and(|m| m.watched);
                self.menu = None;
                match c {
                    Choice::Watched => Step::SetWatched(self.item.id, !watched),
                    Choice::Artwork => {
                        self.art = Some(ArtView::new());
                        Step::AskArtwork(self.item.id)
                    }
                    Choice::Remove => Step::Remove(self.item.clone()),
                    // not a film's row, nor a series'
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

    /// The screen with its details showing (its Details chosen).
    fn opened() -> DetailView {
        let mut v = view();
        v.open = true;
        v
    }

    #[test]
    fn the_buttons_play_and_open_the_menu_and_back_leaves() {
        let mut v = view();
        // from a tile: the title's hero, its details shut
        assert!(!v.open);
        assert_eq!(v.button, Button::Play);
        assert_eq!(v.key(Key::Select, false), Step::Play(v.item.clone()));
        v.key(Key::Right, false);
        assert_eq!(v.button, Button::Options);
        // Play plays from either button
        assert_eq!(v.key(Key::Play, false), Step::Play(v.item.clone()));
        // Details: the details come, nothing else; the focus stays on it (now Options)
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert!(v.open && v.menu.is_none());
        assert_eq!(v.button, Button::Options);
        // Options: its menu
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(row(&v), Some(0));
        // Back closes the menu, then the details (back to the title's hero), then the screen
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert_eq!(v.menu, None);
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert!(!v.open);
        assert_eq!(v.key(Key::Back, false), Step::Close);
        // opened by a hero's Details: open at once, and Back leaves
        let mut v = view();
        v.opened_from_hero();
        assert!(v.open);
        assert_eq!(v.key(Key::Back, false), Step::Close);
        // a held OK does nothing more
        assert_eq!(v.key(Key::Select, true), Step::Nothing);
        assert_eq!(v.menu, None);
    }

    #[test]
    fn the_menu_marks_and_removes_only_when_asked_twice() {
        let mut v = opened();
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
        let mut v = opened();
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
        // Back: the film's screen again, its hero, then out
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert!(v.art.is_none() && v.menu.is_none());
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert_eq!(v.key(Key::Back, false), Step::Close);
        // a failure is shown, and only Back leaves it
        let mut v = opened();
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
    fn the_file_is_asked_once_and_up_and_down_move_nothing() {
        let mut v = view();
        let id = v.item.id;
        // asked as the screen opens; not again while it is read
        assert_eq!(v.ask_file(), Step::AskFileInfo(id));
        assert_eq!(v.file, Some(FileState::Reading));
        assert_eq!(v.ask_file(), Step::Nothing);
        // nothing scrolls: Up and Down leave the focus where it is, from either button
        for b in [Key::Left, Key::Right] {
            v.key(b, false);
            let at = v.button;
            for k in [Key::Down, Key::Up, Key::Down] {
                assert_eq!(v.key(k, false), Step::Nothing);
                assert_eq!(v.button, at);
                assert!(v.menu.is_none());
            }
        }
        // the buttons still answer
        v.key(Key::Left, false);
        assert_eq!(v.key(Key::Select, false), Step::Play(v.item.clone()));
        // another item's answer isn't this screen's; this one's is kept
        let info = Err(LibraryError::Probe(ProbeError::TimedOut));
        assert!(!v.file_answered(ItemId(999), info.clone()));
        assert!(v.file_answered(id, info.clone()));
        assert!(!v.file_answered(id, info));
        // too slow: asked again (the screen opened again); read: not again
        assert_eq!(v.ask_file(), Step::AskFileInfo(id));
        assert!(v.file_answered(id, Err(LibraryError::Probe(ProbeError::NotMedia))));
        assert_eq!(v.ask_file(), Step::Nothing);
        // Menu opens the details, then the menu over Options; Back closes it, the details,
        // then the screen
        v.key(Key::Menu, false);
        assert!(v.open && v.menu.is_none());
        v.key(Key::Menu, false);
        assert!(v.menu.is_some());
        v.key(Key::Back, false);
        v.key(Key::Back, false);
        assert_eq!(v.key(Key::Back, false), Step::Close);
    }
}
