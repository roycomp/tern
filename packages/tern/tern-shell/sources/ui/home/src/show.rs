// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show's seasons and episodes (docs/ui/design.md, "A show"), as decisions: opened by OK
//! on a show in the TV's full list, it asks the core for the show's seasons
//! (`LibraryRequest::Episodes`) and shows one season's episodes as a list, under a season
//! chooser in a capsule. It opens on the season of the episode to watch next (the one in
//! progress, else the first not watched), that episode focused.
//!
//! Keys: in the list Up and Down move (the page and channel keys by three), Up from the first
//! episode reaches the chooser; there Left and Right show the season before or after at
//! once, and Down or OK return to its list. OK or Play on an episode plays it. Back, from
//! either, returns to the full list, where the show is still focused.

use tern_api::input::Key;
use tern_api::library::{Item, LibraryError, Season, ShowId};

use crate::all::Loading;

/// The page keys move by this many episodes.
const PAGE: usize = 3;

/// What a key asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Ask the show's seasons (again).
    Ask(ShowId),
    Play(Item),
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
    /// The chooser has the focus.
    pub chooser: bool,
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
    /// an episode played), the focus stays on its episode if it is still there; the first
    /// answer focuses the episode to watch next.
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
        self.season = s.min(self.seasons.len().saturating_sub(1));
        self.focus = e.min(self.episodes().len().saturating_sub(1));
        true
    }

    /// An item as it is now (an episode played, marked; the show matched again), in place.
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
        changed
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
        if matches!(key, Key::Back | Key::Exit) {
            return Step::Close;
        }
        if self.chooser {
            self.key_chooser(key);
            return Step::Nothing;
        }
        self.key_list(key)
    }

    fn key_chooser(&mut self, key: Key) {
        match key {
            Key::Left => {
                if self.season > 0 {
                    self.season -= 1;
                    self.focus = 0;
                }
            }
            Key::Right => {
                if self.season + 1 < self.seasons.len() {
                    self.season += 1;
                    self.focus = 0;
                }
            }
            Key::Down | Key::Select => self.chooser = false,
            Key::Up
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
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
    }

    fn key_list(&mut self, key: Key) -> Step {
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
            // Left and Right on an episode change the season, the focus staying in the list
            Key::Left => {
                if self.season > 0 {
                    self.season -= 1;
                    self.focus = 0;
                }
            }
            Key::Right => {
                if self.season + 1 < self.seasons.len() {
                    self.season += 1;
                    self.focus = 0;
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
            | Key::Menu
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
}
