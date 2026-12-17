// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A title's Options (docs/ui/design.md, "A film's own screen", "A series"), as decisions: a
//! short menu of what can be done to a film, a whole series, a season or an episode. Its rows
//! by what it is for: mark watched or unwatched, start from the beginning (an episode with a
//! resume point), choose the artwork (a film, a series), remove from the library (asked
//! twice: OK, then OK again). The menu only says which row was chosen; its owner (a film's
//! screen, a show's) turns that into the core's requests.
//!
//! Keys: Up and Down move; OK chooses; Back, Menu, Left or Right close it.

use tern_api::input::Key;

/// A menu's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Watched,
    StartOver,
    Artwork,
    Remove,
}

/// What the menu is for: its words follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Film,
    Series,
    Season,
    Episode,
}

/// What a key in the menu asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    Nothing,
    Close,
    Chose(Choice),
    /// A row that can't be chosen, and why.
    Say(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub scope: Scope,
    pub rows: Vec<Choice>,
    /// The focused row.
    pub row: usize,
    /// Remove was chosen once: OK again removes.
    pub sure: bool,
    /// What it is for is watched (a series, a season: every episode of it).
    pub watched: bool,
    /// Rows that can't be chosen, and why.
    off: Vec<(Choice, &'static str)>,
}

impl Options {
    /// The menu for `scope`, its first row focused: `resume`, an episode started partway
    /// (its "Start from the beginning" row).
    pub fn new(scope: Scope, watched: bool, resume: bool) -> Options {
        let rows = match scope {
            Scope::Film | Scope::Series => vec![Choice::Watched, Choice::Artwork, Choice::Remove],
            Scope::Season => vec![Choice::Watched, Choice::Remove],
            Scope::Episode if resume && !watched => {
                vec![Choice::Watched, Choice::StartOver, Choice::Remove]
            }
            Scope::Episode => vec![Choice::Watched, Choice::Remove],
        };
        Options {
            scope,
            rows,
            row: 0,
            sure: false,
            watched,
            off: Vec::new(),
        }
    }

    /// The row `c` can't be chosen, for `why`.
    #[must_use]
    pub fn off(mut self, c: Choice, why: &'static str) -> Options {
        self.off.push((c, why));
        self
    }

    /// Whether a row can be chosen.
    pub fn offered(&self, c: Choice) -> bool {
        !self.off.iter().any(|(o, _)| *o == c)
    }

    /// A row's words as it is now.
    pub fn word(&self, c: Choice) -> &'static str {
        match (c, self.scope) {
            (Choice::Watched, Scope::Series) if self.watched => "Mark series as unwatched",
            (Choice::Watched, Scope::Series) => "Mark series as watched",
            (Choice::Watched, Scope::Season) if self.watched => "Mark season as unwatched",
            (Choice::Watched, Scope::Season) => "Mark season as watched",
            (Choice::Watched, Scope::Film | Scope::Episode) if self.watched => "Mark as unwatched",
            (Choice::Watched, Scope::Film | Scope::Episode) => "Mark as watched",
            (Choice::StartOver, _) => "Start from the beginning",
            (Choice::Artwork, _) => "Choose artwork",
            (Choice::Remove, _) if self.sure => "Press OK again to remove",
            (Choice::Remove, Scope::Film) => "Remove from library",
            (Choice::Remove, Scope::Series) => "Remove series from library",
            (Choice::Remove, Scope::Season) => "Remove season from library",
            (Choice::Remove, Scope::Episode) => "Remove episode from library",
        }
    }

    pub fn key(&mut self, key: Key) -> Picked {
        let last = self.rows.len().saturating_sub(1);
        match key {
            Key::Up => {
                self.row = self.row.saturating_sub(1);
                self.sure = false;
            }
            Key::Down => {
                self.row = (self.row + 1).min(last);
                self.sure = false;
            }
            Key::Back | Key::Exit | Key::Menu | Key::Left | Key::Right => return Picked::Close,
            Key::Select => {
                let Some(&c) = self.rows.get(self.row) else {
                    return Picked::Close;
                };
                if let Some((_, why)) = self.off.iter().find(|(o, _)| *o == c) {
                    return Picked::Say(why);
                }
                if c == Choice::Remove && !self.sure {
                    self.sure = true;
                    return Picked::Nothing;
                }
                return Picked::Chose(c);
            }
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
        Picked::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_what_the_menu_is_for() {
        let rows = |o: Options| o.rows;
        use Choice::*;
        assert_eq!(
            rows(Options::new(Scope::Film, false, false)),
            [Watched, Artwork, Remove]
        );
        assert_eq!(
            rows(Options::new(Scope::Series, false, false)),
            [Watched, Artwork, Remove]
        );
        assert_eq!(
            rows(Options::new(Scope::Season, false, false)),
            [Watched, Remove]
        );
        assert_eq!(
            rows(Options::new(Scope::Episode, false, true)),
            [Watched, StartOver, Remove]
        );
        // a watched episode starts from the beginning anyway
        assert_eq!(
            rows(Options::new(Scope::Episode, true, true)),
            [Watched, Remove]
        );
        let o = Options::new(Scope::Season, true, false);
        assert_eq!(o.word(Watched), "Mark season as unwatched");
        assert_eq!(o.word(Remove), "Remove season from library");
    }

    #[test]
    fn remove_asks_twice_and_a_row_off_says_why() {
        let mut o = Options::new(Scope::Episode, false, false).off(Choice::Watched, "why");
        assert_eq!(o.key(Key::Select), Picked::Say("why"));
        assert!(!o.offered(Choice::Watched));
        o.key(Key::Down);
        o.key(Key::Down);
        assert_eq!(o.row, 1, "stops at the last");
        assert_eq!(o.key(Key::Select), Picked::Nothing);
        assert_eq!(o.word(Choice::Remove), "Press OK again to remove");
        o.key(Key::Up);
        o.key(Key::Down);
        assert!(!o.sure, "moving away forgets the first OK");
        o.key(Key::Select);
        assert_eq!(o.key(Key::Select), Picked::Chose(Choice::Remove));
        for k in [Key::Back, Key::Menu, Key::Left, Key::Right] {
            assert_eq!(o.key(k), Picked::Close);
        }
    }
}
