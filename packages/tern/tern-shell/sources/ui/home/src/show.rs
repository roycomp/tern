// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show's seasons and episodes (docs/ui/design.md, "A show"), as decisions: opened by OK
//! on a show in the TV's full list, it asks the core for the show's seasons
//! (`LibraryRequest::Episodes`) and shows one season's episodes as a list, under the bar of
//! seasons (a capsule) and, at its left, a lone Options bubble for the whole series. It opens
//! on the season of the episode to watch next (the one in progress, else the first not
//! watched), that episode focused.
//!
//! Keys: in the list Up and Down move (the page and channel keys by three), Up from the first
//! episode reaches the bar of seasons; Left or Right (or Menu) open the episode's options.
//! On the bar Left and Right show the season before or after at once, Left from the first
//! reaches the Options bubble, Up opens the season's options, Down or OK return to its list.
//! On the bubble OK opens the series' options, Right returns to the bar, Down to the list.
//! Right off the last season reaches Request more (while Home says it shows: Sonarr has
//! seasons of the show not all there), whose OK opens Home's list of them; Left returns to
//! the bar, Down to the list.
//! OK or Play on an episode plays it. Back closes an open menu, else returns to the full
//! list, where the show is still focused.
//!
//! The menus are [`crate::options`]'s: the series' (mark every episode watched or not, its
//! artwork, remove every episode from the library), a season's (the same for its episodes,
//! one request for the season, all of them or none), an episode's (mark it, start it from the
//! beginning, remove it).

use tern_api::input::Key;
use tern_api::library::{Item, ItemId, LibraryError, MatchState, PictureId, Season, ShowId};

use crate::all::Loading;
use crate::detail::{ArtKey, ArtView, NO_ARTWORK};
use crate::library::words;
use crate::options::{Choice, Options, Picked, Scope};

/// The page keys move by this many episodes.
const PAGE: usize = 3;

/// What a key asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Ask the show's seasons (again).
    Ask(ShowId),
    Play(Item),
    /// Mark these watched or not, in order: the show's item (every episode of it), an
    /// episode.
    SetWatched(Vec<ItemId>, bool),
    /// Mark every episode of a season watched or not, in one request (`season` as the core
    /// numbers it: 0 the specials, none the episodes known by their date).
    SetSeasonWatched {
        show: ShowId,
        season: Option<u16>,
        watched: bool,
    },
    /// Take a season out of the library, in one request; `what` names it for the message.
    RemoveSeason {
        show: ShowId,
        season: Option<u16>,
        what: String,
    },
    /// The episode starts from the beginning next time.
    ClearResume(ItemId),
    /// Take these out of the library, in order (the show's item: every episode of it); `what`
    /// names them for the message; `whole`: the show is gone, its view closes.
    Remove {
        items: Vec<ItemId>,
        what: String,
        whole: bool,
    },
    /// The show's posters and backdrops are asked of the core.
    AskArtwork(ItemId),
    /// One chosen: the show's poster or its backdrop.
    SetArtwork {
        item: ItemId,
        poster: Option<PictureId>,
        backdrop: Option<PictureId>,
    },
    /// Something to say (why a row can't be chosen).
    Say(&'static str),
    /// OK on Request more: the seasons not all there open (Home's, with Sonarr's answer).
    RequestMore,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowView {
    /// The show's item, as the full list had it (its name, its pictures, its details).
    pub item: Item,
    pub show: ShowId,
    pub loading: Loading,
    pub seasons: Vec<Season>,
    /// The season shown.
    pub season: usize,
    /// The focused episode of it.
    pub focus: usize,
    /// The bar of seasons has the focus.
    pub chooser: bool,
    /// The series' Options bubble has the focus.
    pub bubble: bool,
    /// The Request more bubble (at the bar's right) has the focus.
    pub more: bool,
    /// Whether Request more shows (Sonarr has seasons of the show not all there): Home's to
    /// say, before each key.
    pub more_offered: bool,
    /// A menu open: the series' (from the bubble), the season's (from the bar), the focused
    /// episode's (from the list); [`Options::scope`] says which.
    pub menu: Option<Options>,
    /// The show's artwork to choose from, over the screen.
    pub art: Option<ArtView>,
    /// Opened by a hero's Details: the hero's cluster held as the screen comes
    /// (`crate::view::Morph`).
    pub from_hero: bool,
}

/// Where the episode to watch next is: the one in progress, else the first not watched,
/// else the first: (season, episode).
fn next_up(seasons: &[Season]) -> (usize, usize) {
    let all = || {
        seasons.iter().enumerate().flat_map(|(s, season)| {
            season
                .episodes
                .iter()
                .enumerate()
                .map(move |(e, i)| (s, e, i))
        })
    };
    all()
        .find(|(_, _, i)| i.state.resume.is_some() && !i.state.watched)
        .or_else(|| all().find(|(_, _, i)| !i.state.watched))
        .map_or((0, 0), |(s, e, _)| (s, e))
}

/// Whether every one of `items` is watched (and there is one).
fn all_watched<'a>(mut items: impl Iterator<Item = &'a Item>) -> bool {
    let mut any = false;
    let all = items.all(|i| {
        any = true;
        i.state.watched
    });
    any && all
}

impl ShowView {
    /// The show of `item` opened: its request ([`Step::Ask`]); none for an item that isn't a
    /// show's.
    pub fn open(item: Item) -> Option<(ShowView, Step)> {
        let show = item.show?;
        let v = ShowView {
            item,
            show,
            loading: Loading::Pending,
            seasons: Vec::new(),
            season: 0,
            focus: 0,
            chooser: false,
            bubble: false,
            more: false,
            more_offered: false,
            menu: None,
            art: None,
            from_hero: false,
        };
        Some((v, Step::Ask(show)))
    }

    /// The episodes of the season shown.
    pub fn episodes(&self) -> &[Item] {
        self.seasons
            .get(self.season)
            .map_or(&[], |s| s.episodes.as_slice())
    }

    /// The core's answer: kept if it is for this show; whether it was. Asked again (a scan,
    /// an episode played or removed), the focus stays on its episode if it is still there;
    /// the first answer focuses the episode to watch next. A menu open closes when what it
    /// is for may have gone.
    pub fn answered(&mut self, show: ShowId, seasons: Result<Vec<Season>, LibraryError>) -> bool {
        if show != self.show {
            return false;
        }
        let was = self.episodes().get(self.focus).map(|i| i.id);
        let first = self.loading == Loading::Pending && self.seasons.is_empty();
        match seasons {
            Ok(mut s) => {
                // the specials (season 0) after the seasons
                s.sort_by_key(|season| season.number == Some(0));
                self.seasons = s;
                self.loading = Loading::Ready;
            }
            Err(e) => {
                self.seasons.clear();
                self.loading = Loading::Failed(e);
            }
        }
        let found = was.and_then(|id| {
            self.seasons.iter().enumerate().find_map(|(s, season)| {
                season
                    .episodes
                    .iter()
                    .position(|i| i.id == id)
                    .map(|e| (s, e))
            })
        });
        let (s, e) = match found {
            Some(at) => at,
            None if first => next_up(&self.seasons),
            None => (self.season, self.focus),
        };
        if found.is_none() && self.menu.as_ref().is_some_and(|m| m.scope != Scope::Series) {
            self.menu = None;
        }
        self.season = s.min(self.seasons.len().saturating_sub(1));
        self.focus = e.min(self.episodes().len().saturating_sub(1));
        if self.seasons.is_empty() {
            // nothing to choose from: the focus back on the list
            self.chooser = false;
            self.bubble = false;
            self.more = false;
            if self.menu.as_ref().is_some_and(|m| m.scope != Scope::Series) {
                self.menu = None;
            }
        }
        true
    }

    /// An item as it is now (an episode played, marked; the show matched again), in place;
    /// an open menu's words follow.
    pub fn item_changed(&mut self, item: &Item) -> bool {
        let mut changed = false;
        if self.item.id == item.id && self.item != *item {
            self.item = item.clone();
            changed = true;
        }
        for i in self
            .seasons
            .iter_mut()
            .flat_map(|s| s.episodes.iter_mut())
            .filter(|i| i.id == item.id)
        {
            if i != item {
                *i = item.clone();
                changed = true;
            }
        }
        if changed && let Some(scope) = self.menu.as_ref().map(|m| m.scope) {
            let watched = self.watched(scope);
            if let Some(m) = self.menu.as_mut() {
                m.watched = watched;
            }
        }
        changed
    }

    /// The core's answer to the artwork asked for the show; whether it was this view's.
    pub fn artwork_answered(
        &mut self,
        item: ItemId,
        choices: Result<tern_api::library::ArtworkChoices, LibraryError>,
    ) -> bool {
        match self.art.as_mut() {
            Some(a) if item == self.item.id && a.choices == crate::detail::Choices::Loading => {
                a.answered(choices);
                true
            }
            Some(_) | None => false,
        }
    }

    /// Whether what a menu of `scope` is for is watched: the whole show, the season shown,
    /// the focused episode.
    fn watched(&self, scope: Scope) -> bool {
        match scope {
            Scope::Series | Scope::Film => {
                all_watched(self.seasons.iter().flat_map(|s| s.episodes.iter()))
            }
            Scope::Season => all_watched(self.episodes().iter()),
            Scope::Episode => self
                .episodes()
                .get(self.focus)
                .is_some_and(|i| i.state.watched),
        }
    }

    /// The menu of `scope` opened (none for an episode when there is none).
    fn open_menu(&mut self, scope: Scope) {
        let watched = self.watched(scope);
        let m = match scope {
            Scope::Episode => {
                let Some(e) = self.episodes().get(self.focus) else {
                    return;
                };
                Options::new(scope, watched, e.state.resume.is_some())
            }
            Scope::Series | Scope::Film => {
                let m = Options::new(Scope::Series, watched, false);
                if self.item.matched == MatchState::Matched {
                    m
                } else {
                    m.off(Choice::Artwork, NO_ARTWORK)
                }
            }
            Scope::Season => {
                if self.episodes().is_empty() {
                    return;
                }
                Options::new(scope, watched, false)
            }
        };
        self.menu = Some(m);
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
        if let Some(m) = self.menu.as_mut() {
            // a held Left or Right that opened an episode's menu doesn't close it
            if repeat && matches!(key, Key::Left | Key::Right) {
                return Step::Nothing;
            }
            let scope = m.scope;
            let picked = m.key(key);
            return self.picked(scope, picked);
        }
        if matches!(key, Key::Back | Key::Exit) {
            return Step::Close;
        }
        if self.more && !self.more_offered {
            // Request more went (asked, or all there now): the bar has the focus
            self.more = false;
            self.chooser = true;
        }
        if self.bubble {
            self.key_bubble(key);
            return Step::Nothing;
        }
        if self.more {
            return self.key_more(key);
        }
        if self.chooser {
            if !repeat || key != Key::Up {
                self.key_chooser(key);
            }
            return Step::Nothing;
        }
        self.key_list(key, repeat)
    }

    /// What a menu's key chose, carried out.
    fn picked(&mut self, scope: Scope, picked: Picked) -> Step {
        let c = match picked {
            Picked::Nothing => return Step::Nothing,
            Picked::Say(why) => return Step::Say(why),
            Picked::Close => {
                self.menu = None;
                return Step::Nothing;
            }
            Picked::Chose(c) => c,
        };
        let watched = self.menu.as_ref().is_some_and(|m| m.watched);
        self.menu = None;
        let show = words::full_title(&self.item);
        let season = self.seasons.get(self.season).map(|s| s.number);
        match (scope, c) {
            (Scope::Series | Scope::Film, Choice::Watched) => {
                Step::SetWatched(vec![self.item.id], !watched)
            }
            (Scope::Series | Scope::Film, Choice::Artwork) => {
                self.art = Some(ArtView::new());
                Step::AskArtwork(self.item.id)
            }
            (Scope::Series | Scope::Film, Choice::Remove) => Step::Remove {
                items: vec![self.item.id],
                what: show,
                whole: true,
            },
            (Scope::Season, Choice::Watched) => match season {
                Some(season) => Step::SetSeasonWatched {
                    show: self.show,
                    season,
                    watched: !watched,
                },
                None => Step::Nothing,
            },
            (Scope::Season, Choice::Remove) => {
                let Some(s) = self.seasons.get(self.season) else {
                    return Step::Nothing;
                };
                Step::RemoveSeason {
                    show: self.show,
                    season: s.number,
                    what: format!("{} of {show}", words::season_name(s)),
                }
            }
            (Scope::Episode, c) => {
                let Some(e) = self.episodes().get(self.focus) else {
                    return Step::Nothing;
                };
                match c {
                    Choice::Watched => Step::SetWatched(vec![e.id], !watched),
                    Choice::StartOver => Step::ClearResume(e.id),
                    Choice::Remove => Step::Remove {
                        items: vec![e.id],
                        what: words::full_title(e),
                        whole: false,
                    },
                    Choice::Artwork => Step::Nothing,
                }
            }
            (Scope::Season, Choice::StartOver | Choice::Artwork)
            | (Scope::Series | Scope::Film, Choice::StartOver) => Step::Nothing,
        }
    }

    fn key_bubble(&mut self, key: Key) {
        match key {
            Key::Select | Key::Menu | Key::Info => self.open_menu(Scope::Series),
            Key::Right => {
                // back to the bar, on its first season
                self.bubble = false;
                self.chooser = true;
            }
            Key::Down => self.bubble = false,
            Key::Up
            | Key::Left
            | Key::PageUp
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
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
    }

    fn key_more(&mut self, key: Key) -> Step {
        match key {
            Key::Select => return Step::RequestMore,
            Key::Left => {
                // back to the bar, on its season
                self.more = false;
                self.chooser = true;
            }
            Key::Down => self.more = false,
            Key::Up
            | Key::Right
            | Key::Menu
            | Key::Info
            | Key::PageUp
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
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
        Step::Nothing
    }

    fn key_chooser(&mut self, key: Key) {
        match key {
            Key::Left => {
                if self.season > 0 {
                    self.season -= 1;
                    self.focus = 0;
                } else {
                    self.chooser = false;
                    self.bubble = true;
                }
            }
            Key::Right => {
                if self.season + 1 < self.seasons.len() {
                    self.season += 1;
                    self.focus = 0;
                } else if self.more_offered {
                    self.chooser = false;
                    self.more = true;
                }
            }
            Key::Up | Key::Menu | Key::Info => self.open_menu(Scope::Season),
            Key::Down | Key::Select => self.chooser = false,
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
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
    }

    fn key_list(&mut self, key: Key, repeat: bool) -> Step {
        let n = self.episodes().len();
        let at = self.focus;
        match key {
            Key::Up => {
                if at > 0 {
                    self.focus = at - 1;
                } else if !self.seasons.is_empty() {
                    self.chooser = true;
                }
            }
            Key::Down => {
                if at + 1 < n {
                    self.focus = at + 1;
                }
            }
            // Left and Right (and Menu) on an episode open its options; the season changes
            // only on the bar
            Key::Left | Key::Right | Key::Menu | Key::Info => {
                if !repeat && self.loading == Loading::Ready {
                    self.open_menu(Scope::Episode);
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
                    if key == Key::Select {
                        self.loading = Loading::Pending;
                        return Step::Ask(self.show);
                    }
                    return Step::Nothing;
                }
                if let Some(i) = self.episodes().get(at) {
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
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
        Step::Nothing
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tern_api::library::fake::{FakeLibrary, SHOW};
    use tern_api::library::{ItemId, NotYet};

    use super::*;

    fn seasons() -> Vec<Season> {
        let lib = FakeLibrary::new();
        let eps: Vec<Item> = lib
            .items()
            .into_iter()
            .filter(|i| i.show == Some(SHOW))
            .collect();
        let mut later = eps.clone();
        for (n, i) in later.iter_mut().enumerate() {
            i.id = ItemId(500 + n as u64);
            i.state = tern_api::library::UserState::default();
        }
        vec![
            Season {
                number: Some(1),
                name: Some("Season 1".into()),
                poster: None,
                episodes: eps,
            },
            Season {
                number: Some(2),
                name: Some("Season 2".into()),
                poster: None,
                episodes: later,
            },
        ]
    }

    fn opened() -> ShowView {
        let lib = FakeLibrary::new();
        let (mut v, step) = ShowView::open(lib.show()).expect("a show");
        assert_eq!(step, Step::Ask(SHOW));
        assert!(v.answered(SHOW, Ok(seasons())));
        v
    }

    #[test]
    fn it_opens_on_the_episode_to_watch_next() {
        let v = opened();
        // the fake's second episode is in progress
        assert_eq!((v.season, v.focus), (0, 1));
        assert_eq!(v.episodes().len(), 3);
        let lib = FakeLibrary::new();
        let film = lib.items().into_iter().next().expect("a film");
        assert!(ShowView::open(film).is_none(), "a film has no show");
    }

    #[test]
    fn seasons_change_in_the_chooser_and_ok_plays_an_episode() {
        let mut v = opened();
        assert_eq!(v.key(Key::Up, false), Step::Nothing);
        assert_eq!(v.key(Key::Up, false), Step::Nothing);
        assert!(v.chooser, "Up from the first episode");
        v.key(Key::Right, false);
        assert_eq!((v.season, v.focus), (1, 0));
        v.key(Key::Right, false);
        assert_eq!(v.season, 1, "the last season");
        v.key(Key::Down, false);
        assert!(!v.chooser);
        v.key(Key::Down, true);
        v.key(Key::PageDown, false);
        assert_eq!(v.focus, 2);
        let Step::Play(i) = v.key(Key::Select, false) else {
            panic!("an episode plays");
        };
        assert_eq!(i.id, ItemId(502));
        assert_eq!(v.key(Key::Select, true), Step::Nothing, "OK once only");
        assert!(matches!(v.key(Key::Play, false), Step::Play(_)));
        assert_eq!(v.key(Key::Back, false), Step::Close);
        v.key(Key::Up, false);
        v.key(Key::Up, false);
        v.key(Key::Up, false);
        assert!(v.chooser);
        assert_eq!(
            v.key(Key::Back, false),
            Step::Close,
            "Back from the chooser"
        );
    }

    #[test]
    fn a_failed_answer_says_why_ok_asks_again_and_episodes_change_in_place() {
        let lib = FakeLibrary::new();
        let (mut v, _) = ShowView::open(lib.show()).expect("a show");
        assert!(!v.answered(tern_api::library::ShowId(9), Ok(Vec::new())));
        assert!(v.answered(SHOW, Err(LibraryError::NotYet(NotYet::Episodes))));
        assert!(matches!(v.loading, Loading::Failed(_)));
        assert_eq!(v.key(Key::Play, false), Step::Nothing);
        assert_eq!(v.key(Key::Select, false), Step::Ask(SHOW));
        assert!(v.answered(SHOW, Ok(seasons())));
        // asked again after a play: the focus stays on its episode
        v.key(Key::Down, false);
        let on = v.episodes()[v.focus].id;
        let mut again = seasons();
        again[0].episodes.reverse();
        v.answered(SHOW, Ok(again));
        assert_eq!(v.episodes()[v.focus].id, on);
        let mut e = v.episodes()[0].clone();
        e.state.resume = Some(Duration::from_secs(600));
        e.state.watched = false;
        assert!(v.item_changed(&e));
        assert!(!v.item_changed(&e));
        assert_eq!(v.episodes()[0].state.resume, Some(Duration::from_secs(600)));
    }

    #[test]
    fn left_and_right_on_an_episode_open_its_options_not_another_season() {
        let mut v = opened();
        // the fake's second episode, in progress
        let ep = v.episodes()[1].clone();
        for k in [Key::Left, Key::Right] {
            assert_eq!(v.key(k, false), Step::Nothing);
            assert_eq!(v.season, 0, "the season stays");
            let m = v.menu.as_ref().expect("the episode's options");
            assert_eq!(m.scope, Scope::Episode);
            assert_eq!(
                m.rows,
                [Choice::Watched, Choice::StartOver, Choice::Remove],
                "it has a resume point"
            );
            // Back closes the menu only
            assert_eq!(v.key(Key::Back, false), Step::Nothing);
            assert!(v.menu.is_none());
        }
        // a held Left or Right neither opens nor closes it
        v.key(Key::Left, true);
        assert!(v.menu.is_none());
        v.key(Key::Right, false);
        v.key(Key::Right, true);
        assert!(v.menu.is_some());
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetWatched(vec![ep.id], true)
        );
        assert!(v.menu.is_none());
        v.key(Key::Left, false);
        v.key(Key::Down, false);
        assert_eq!(v.key(Key::Select, false), Step::ClearResume(ep.id));
        v.key(Key::Left, false);
        v.key(Key::Down, false);
        v.key(Key::Down, false);
        assert_eq!(v.key(Key::Select, false), Step::Nothing, "asked twice");
        assert_eq!(
            v.key(Key::Select, false),
            Step::Remove {
                items: vec![ep.id],
                what: words::full_title(&ep),
                whole: false,
            }
        );
        // an episode without a resume point: no Start from the beginning
        v.key(Key::Up, false);
        v.key(Key::Right, false);
        assert_eq!(
            v.menu.as_ref().map(|m| m.rows.clone()),
            Some(vec![Choice::Watched, Choice::Remove])
        );
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert_eq!(v.key(Key::Back, false), Step::Close);
    }

    #[test]
    fn the_bar_changes_seasons_and_up_opens_the_seasons_options() {
        let mut v = opened();
        v.key(Key::Up, false);
        v.key(Key::Up, false);
        assert!(v.chooser);
        v.key(Key::Right, false);
        assert_eq!((v.season, v.focus), (1, 0));
        assert!(v.menu.is_none(), "Right on the bar is a season");
        v.key(Key::Left, false);
        assert_eq!(v.season, 0);
        assert!(v.chooser && !v.bubble);
        // Up: the season's options
        v.key(Key::Right, false);
        v.key(Key::Up, false);
        let m = v.menu.as_ref().expect("the season's options");
        assert_eq!(m.scope, Scope::Season);
        assert_eq!(m.word(Choice::Watched), "Mark season as watched");
        let (show, season) = (v.show, v.seasons[1].number);
        assert_eq!(v.episodes().len(), 3);
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetSeasonWatched {
                show,
                season,
                watched: true
            }
        );
        assert!(v.chooser, "the focus stays on the bar");
        v.key(Key::Up, false);
        v.key(Key::Down, false);
        v.key(Key::Select, false);
        assert_eq!(
            v.key(Key::Select, false),
            Step::RemoveSeason {
                show,
                season,
                what: "Season 2 of Harbour Lights (2015)".into(),
            }
        );
        // Back closes the menu, then the view
        v.key(Key::Up, false);
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert!(v.menu.is_none() && v.chooser);
        // a held Up reaching the bar doesn't open the menu
        v.key(Key::Down, false);
        v.key(Key::Up, true);
        v.key(Key::Up, true);
        assert!(v.chooser && v.menu.is_none());
        assert_eq!(v.key(Key::Back, false), Step::Close);
    }

    #[test]
    fn left_off_the_first_season_reaches_the_series_options() {
        let mut v = opened();
        v.key(Key::Up, false);
        v.key(Key::Up, false);
        v.key(Key::Left, false);
        assert!(v.bubble && !v.chooser, "Left from the first season");
        v.key(Key::Left, false);
        assert!(v.bubble, "nothing further left");
        v.key(Key::Right, false);
        assert!(v.chooser && !v.bubble);
        assert_eq!(v.season, 0);
        v.key(Key::Left, false);
        v.key(Key::Down, false);
        assert!(!v.bubble && !v.chooser, "Down: the list");
        assert_eq!(v.focus, 0, "on the first episode");
        v.key(Key::Up, false);
        v.key(Key::Left, false);
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        let m = v.menu.as_ref().expect("the series' options");
        assert_eq!(m.scope, Scope::Series);
        assert_eq!(m.rows, [Choice::Watched, Choice::Artwork, Choice::Remove]);
        assert_eq!(m.word(Choice::Watched), "Mark series as watched");
        let show = v.item.id;
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetWatched(vec![show], true)
        );
        // its artwork: the film's chooser, for the show's item
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        assert_eq!(v.key(Key::Select, false), Step::AskArtwork(show));
        let found = tern_api::library::ArtworkChoices {
            posters: vec![tern_api::library::ArtworkChoice {
                picture: PictureId(11),
                preview: PictureId(11),
            }],
            backdrops: Vec::new(),
        };
        assert!(!v.artwork_answered(ItemId(999), Ok(found.clone())));
        assert!(v.artwork_answered(show, Ok(found)));
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetArtwork {
                item: show,
                poster: Some(PictureId(11)),
                backdrop: None
            }
        );
        assert_eq!(v.key(Key::Back, false), Step::Nothing);
        assert!(v.art.is_none() && v.bubble);
        // remove: every episode, the view closes
        v.key(Key::Select, false);
        v.key(Key::Down, false);
        v.key(Key::Down, false);
        assert_eq!(v.key(Key::Select, false), Step::Nothing);
        assert_eq!(
            v.key(Key::Select, false),
            Step::Remove {
                items: vec![show],
                what: "Harbour Lights (2015)".into(),
                whole: true,
            }
        );
        // Back from the bubble closes the view
        assert_eq!(v.key(Key::Back, false), Step::Close);
    }

    #[test]
    fn a_long_season_is_changed_in_one_request_and_a_watched_one_says_unwatched() {
        let mut v = opened();
        let one = v.seasons[0].episodes[0].clone();
        v.seasons[1].episodes = (0..200u64)
            .map(|n| {
                let mut i = one.clone();
                i.id = ItemId(900 + n);
                i.state.watched = false;
                i
            })
            .collect();
        let (show, season) = (v.show, v.seasons[1].number);
        v.key(Key::Up, false);
        v.key(Key::Up, false);
        v.key(Key::Right, false);
        v.key(Key::Up, false);
        let m = v.menu.as_ref().expect("the season's options");
        assert!(m.offered(Choice::Watched) && m.offered(Choice::Remove));
        assert_eq!(
            v.key(Key::Select, false),
            Step::SetSeasonWatched {
                show,
                season,
                watched: true
            }
        );
        v.key(Key::Up, false);
        v.key(Key::Down, false);
        v.key(Key::Select, false);
        assert!(matches!(
            v.key(Key::Select, false),
            Step::RemoveSeason { season: s, .. } if s == season
        ));
        v.key(Key::Up, false);
        v.key(Key::Back, false);
        // the first season, every episode marked: its row says unwatched, and follows
        v.key(Key::Left, false);
        for i in v.seasons[0].episodes.clone() {
            let mut seen = i.clone();
            seen.state.watched = true;
            v.item_changed(&seen);
        }
        v.key(Key::Up, false);
        let m = v.menu.as_ref().expect("the season's options");
        assert_eq!(m.word(Choice::Watched), "Mark season as unwatched");
        let mut unseen = v.seasons[0].episodes[0].clone();
        unseen.state.watched = false;
        v.item_changed(&unseen);
        assert!(v.menu.as_ref().is_some_and(|m| !m.watched));
    }
}
