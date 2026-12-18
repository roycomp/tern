// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show's seasons to ask Sonarr for (docs/ui/design.md, "Radarr and Sonarr"), as
//! decisions: the short list a show's Request opens (every season the show has, as Sonarr or
//! TMDB counts them), or its Request more (only the seasons not all there, each with its
//! state). "All seasons" first, then each season in order, the specials last. OK on a row
//! asks for it; Back, Left, Right or Menu close the list. Up and Down move, [`VISIBLE`] rows
//! showing at a time.

use tern_api::input::Key;
use tern_api::library::{ArrSeason, SeasonPick};

/// The rows shown at once (a longer list scrolls).
pub const VISIBLE: usize = 7;

/// "All seasons", the first row.
pub const ALL: &str = "All seasons";

/// A row: its words, what it says of the season on the right, what OK asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeasonRow {
    pub label: String,
    pub state: String,
    pub pick: SeasonPick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeasonPicker {
    pub rows: Vec<SeasonRow>,
    /// The focused row.
    pub row: usize,
    /// The first row showing.
    pub first: usize,
    /// Opened by Request more: only the seasons not all there.
    pub more: bool,
}

/// What a key on the list asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerOut {
    Nothing,
    Close,
    Chose(SeasonPick),
}

/// A count of episodes in words ("8 episodes").
fn episodes(n: u32) -> String {
    if n == 1 {
        "1 episode".to_string()
    } else {
        format!("{n} episodes")
    }
}

/// A season's name.
fn name(s: &ArrSeason) -> String {
    if s.special {
        "Specials".to_string()
    } else {
        format!("Season {}", s.number)
    }
}

/// What a season not all there has, in words: "Not requested", "Downloading · 4 of 8",
/// "4 of 8".
pub fn state(s: &ArrSeason) -> String {
    if !s.monitored {
        if s.files == 0 {
            "Not requested".to_string()
        } else {
            format!("{} of {}, not requested", s.files, s.total)
        }
    } else if s.downloading > 0 {
        format!(
            "Downloading \u{b7} {} of {}",
            s.files,
            s.episodes.max(s.files)
        )
    } else {
        format!("{} of {}", s.files, s.episodes.max(s.files))
    }
}

impl SeasonPicker {
    /// The list for `seasons` (`more`: only those not complete); none when there is no
    /// season to offer.
    pub fn new(seasons: &[ArrSeason], more: bool) -> Option<SeasonPicker> {
        let offered = |s: &&ArrSeason| !more || !s.complete;
        let ordered = seasons
            .iter()
            .filter(|s| !s.special)
            .filter(offered)
            .chain(seasons.iter().filter(|s| s.special).filter(offered));
        let rows: Vec<SeasonRow> = ordered
            .map(|s| SeasonRow {
                label: name(s),
                state: if more {
                    state(s)
                } else {
                    episodes(s.total.max(s.episodes))
                },
                pick: SeasonPick::Only(vec![s.number]),
            })
            .collect();
        if rows.is_empty() {
            return None;
        }
        let all = SeasonRow {
            label: ALL.to_string(),
            state: "And those to come".to_string(),
            pick: SeasonPick::All,
        };
        Some(SeasonPicker {
            rows: std::iter::once(all).chain(rows).collect(),
            row: 0,
            first: 0,
            more,
        })
    }

    /// The rows showing, by their index.
    pub fn showing(&self) -> std::ops::Range<usize> {
        self.first..(self.first + VISIBLE).min(self.rows.len())
    }

    pub fn key(&mut self, key: Key) -> PickerOut {
        let last = self.rows.len().saturating_sub(1);
        match key {
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(last),
            Key::PageUp | Key::ChannelUp => self.row = self.row.saturating_sub(VISIBLE),
            Key::PageDown | Key::ChannelDown => self.row = (self.row + VISIBLE).min(last),
            Key::Back | Key::Exit | Key::Menu | Key::Left | Key::Right => {
                return PickerOut::Close;
            }
            Key::Select => {
                return self
                    .rows
                    .get(self.row)
                    .map_or(PickerOut::Close, |r| PickerOut::Chose(r.pick.clone()));
            }
            Key::Play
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
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => return PickerOut::Nothing,
        }
        // the focused row in sight
        if self.row < self.first {
            self.first = self.row;
        } else if self.row >= self.first + VISIBLE {
            self.first = self.row + 1 - VISIBLE;
        }
        PickerOut::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn season(number: u16, total: u32, files: u32, monitored: bool, down: u32) -> ArrSeason {
        ArrSeason {
            number,
            special: number == 0,
            episodes: if monitored { total } else { 0 },
            total,
            files,
            monitored,
            downloading: down,
            complete: files >= total,
        }
    }

    fn labels(p: &SeasonPicker) -> Vec<(&str, &str)> {
        p.rows
            .iter()
            .map(|r| (r.label.as_str(), r.state.as_str()))
            .collect()
    }

    #[test]
    fn a_new_show_offers_all_then_each_season_with_the_specials_last() {
        let s = [season(0, 2, 0, false, 0), season(1, 8, 0, false, 0)];
        let p = SeasonPicker::new(&s, false).expect("seasons");
        assert_eq!(
            labels(&p),
            [
                (ALL, "And those to come"),
                ("Season 1", "8 episodes"),
                ("Specials", "2 episodes")
            ]
        );
        assert_eq!(p.rows[0].pick, SeasonPick::All);
        assert_eq!(p.rows[1].pick, SeasonPick::Only(vec![1]));
        assert_eq!(p.rows[2].pick, SeasonPick::Only(vec![0]));
        assert!(
            SeasonPicker::new(&[], false).is_none(),
            "no seasons, no list"
        );
    }

    #[test]
    fn request_more_lists_only_the_seasons_not_all_there_with_their_state() {
        let s = [
            season(0, 3, 0, false, 0),
            season(1, 10, 10, true, 0),
            season(2, 8, 4, true, 2),
            season(3, 10, 0, false, 0),
            season(4, 10, 3, true, 0),
        ];
        let p = SeasonPicker::new(&s, true).expect("seasons");
        assert_eq!(
            labels(&p),
            [
                (ALL, "And those to come"),
                ("Season 2", "Downloading \u{b7} 4 of 8"),
                ("Season 3", "Not requested"),
                ("Season 4", "3 of 10"),
                ("Specials", "Not requested"),
            ]
        );
        let all_there = [season(1, 10, 10, true, 0)];
        assert!(SeasonPicker::new(&all_there, true).is_none());
    }

    #[test]
    fn the_keys_move_choose_and_close_and_a_long_list_scrolls() {
        let s: Vec<ArrSeason> = (1..=12).map(|n| season(n, 10, 0, false, 0)).collect();
        let mut p = SeasonPicker::new(&s, false).expect("seasons");
        assert_eq!(p.showing(), 0..VISIBLE);
        for _ in 0..9 {
            assert_eq!(p.key(Key::Down), PickerOut::Nothing);
        }
        assert_eq!(p.row, 9);
        assert!(p.showing().contains(&9) && p.showing().len() == VISIBLE);
        assert_eq!(
            p.key(Key::Select),
            PickerOut::Chose(SeasonPick::Only(vec![9]))
        );
        p.key(Key::PageUp);
        p.key(Key::PageUp);
        assert_eq!((p.row, p.first), (0, 0));
        assert_eq!(p.key(Key::Select), PickerOut::Chose(SeasonPick::All));
        assert_eq!(p.key(Key::Play), PickerOut::Nothing);
        for k in [Key::Back, Key::Left, Key::Right, Key::Menu] {
            assert_eq!(p.key(k), PickerOut::Close);
        }
    }
}
