// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The folder browser, as decisions: a folder's entries as a grid of tiles, its path as a
//! breadcrumb over them (its parts apart by a slash: the baked fonts carry no chevron), so
//! every file a media source holds can be reached, as in the text UI's file list. It opens
//! on a source's folder from its editor in Settings (Browse); OK on a folder opens it below,
//! OK (or
//! Play) on a video plays it, the page and channel keys move by three rows, Back goes up a
//! folder and, from the first, closes the browser where it was opened; Right from a row's last
//! tile goes onto the scroll bar (`crate::scrollbar`). The core lists
//! (ADR-0011, point 2: read-only, through the browse API); a listing that fails says why, and
//! OK asks again.

use std::path::{Path, PathBuf};

use tern_api::browse::{Entry, EntryKind, ListError, ListErrorKind, Listing};
use tern_api::input::Key;

/// Tiles a row of the grid holds.
pub const COLUMNS: usize = 5;
/// The page keys move by three rows.
const PAGE: usize = 3 * COLUMNS;

/// Where a folder's listing stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loading {
    Pending,
    Ready,
    Failed(ListErrorKind),
}

/// One opened folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub dir: PathBuf,
    /// Its name in the breadcrumb.
    pub name: String,
    pub entries: Vec<Entry>,
    /// The folder held more than the core's listing carries.
    pub truncated: bool,
    pub loading: Loading,
    pub focus: usize,
}

impl Level {
    fn new(dir: PathBuf, name: String) -> Level {
        Level {
            dir,
            name,
            entries: Vec::new(),
            truncated: false,
            loading: Loading::Pending,
            focus: 0,
        }
    }
}

/// What a key in the browser asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// List this folder (a new level, or one asked again).
    List(PathBuf),
    /// Play this video.
    Play(Entry),
    /// Back from the first folder: the browser closes.
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browser {
    /// The breadcrumb's first word: where the browser was opened (a tab, the places).
    pub from: String,
    /// The folders opened, the first where it began, the deepest last; never empty.
    pub levels: Vec<Level>,
}

impl Browser {
    /// Opens `dir` (named `name`) from `from`: its listing to ask ([`Step::List`]).
    pub fn open(from: &str, dir: PathBuf, name: String) -> (Browser, Step) {
        let b = Browser {
            from: from.to_string(),
            levels: vec![Level::new(dir.clone(), name)],
        };
        (b, Step::List(dir))
    }

    /// The folder shown.
    pub fn level(&self) -> Option<&Level> {
        self.levels.last()
    }

    fn level_mut(&mut self) -> Option<&mut Level> {
        self.levels.last_mut()
    }

    /// The breadcrumb: where it began, then each folder.
    pub fn crumbs(&self) -> Vec<&str> {
        std::iter::once(self.from.as_str())
            .chain(self.levels.iter().map(|l| l.name.as_str()))
            .collect()
    }

    /// An answer for `dir`: it fills the open folder waiting for it (a folder no longer
    /// open, or answered already, keeps what it has); whether it changed what shows.
    pub fn listed(&mut self, dir: &Path, listing: Result<Listing, ListError>) -> bool {
        let Some(level) = self
            .levels
            .iter_mut()
            .rev()
            .find(|l| l.dir == dir && l.loading == Loading::Pending)
        else {
            return false;
        };
        match listing {
            Ok(l) => {
                (level.entries, level.truncated) = l.into_parts();
                level.loading = Loading::Ready;
            }
            Err(e) => {
                level.entries.clear();
                level.truncated = false;
                level.loading = Loading::Failed(e.kind);
            }
        }
        level.focus = level.focus.min(level.entries.len().saturating_sub(1));
        true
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
        let Some(level) = self.level_mut() else {
            return Step::Close;
        };
        let n = level.entries.len();
        let at = level.focus;
        match key {
            Key::Left => {
                if at % COLUMNS > 0 {
                    level.focus = at - 1;
                }
            }
            Key::Right => {
                if at % COLUMNS + 1 < COLUMNS && at + 1 < n {
                    level.focus = at + 1;
                }
            }
            Key::Up => {
                if at >= COLUMNS {
                    level.focus = at - COLUMNS;
                }
            }
            Key::Down => {
                // into the next row, at its last tile when it is shorter
                if at / COLUMNS + 1 < n.div_ceil(COLUMNS) {
                    level.focus = (at + COLUMNS).min(n - 1);
                }
            }
            // a page: three rows, as the grid shows about that many at once
            Key::PageUp | Key::ChannelUp => level.focus = at.saturating_sub(PAGE),
            Key::PageDown | Key::ChannelDown => {
                if n > 0 {
                    level.focus = (at + PAGE).min(n - 1);
                }
            }
            Key::Back | Key::Exit => {
                self.levels.pop();
                if self.levels.is_empty() {
                    return Step::Close;
                }
            }
            Key::Select | Key::Play | Key::PlayPause => {
                if let Loading::Failed(_) = level.loading {
                    // asked again
                    if key == Key::Select {
                        level.loading = Loading::Pending;
                        return Step::List(level.dir.clone());
                    }
                    return Step::Nothing;
                }
                let Some(e) = level.entries.get(at).cloned() else {
                    return Step::Nothing;
                };
                return match e.kind {
                    EntryKind::Video => Step::Play(e),
                    EntryKind::Folder if key == Key::Select => {
                        let dir = e.path.clone();
                        self.levels.push(Level::new(dir.clone(), e.name));
                        Step::List(dir)
                    }
                    EntryKind::Folder => Step::Nothing,
                };
            }
            Key::Pause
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
    use std::ffi::OsStr;

    use tern_api::browse::{ListErrorKind, Place};

    use super::*;

    fn listing(dir: &str, names: &[(&str, EntryKind)]) -> Listing {
        let entries = names
            .iter()
            .map(|(n, k)| Entry::new(Path::new(dir), OsStr::new(n), *k))
            .collect();
        Listing::new(entries, false)
    }

    fn files(dir: &str, n: usize) -> Listing {
        let names: Vec<(String, EntryKind)> = (0..n)
            .map(|i| (format!("Film {i}.mkv"), EntryKind::Video))
            .collect();
        let refs: Vec<(&str, EntryKind)> = names.iter().map(|(s, k)| (s.as_str(), *k)).collect();
        listing(dir, &refs)
    }

    #[test]
    fn folders_open_below_and_back_goes_up_then_out() {
        let (mut b, step) = Browser::open("Movies", PathBuf::from("/m/Show"), "Show".into());
        assert_eq!(step, Step::List(PathBuf::from("/m/Show")));
        assert!(b.listed(
            Path::new("/m/Show"),
            Ok(listing(
                "/m/Show",
                &[
                    ("Season 1", EntryKind::Folder),
                    ("Trailer.mkv", EntryKind::Video)
                ]
            ))
        ));
        // a second answer for the same folder changes nothing
        assert!(!b.listed(Path::new("/m/Show"), Ok(files("/m/Show", 3))));
        assert_eq!(
            b.key(Key::Select, false),
            Step::List("/m/Show/Season 1".into())
        );
        assert_eq!(b.crumbs(), vec!["Movies", "Show", "Season 1"]);
        assert!(b.listed(
            Path::new("/m/Show/Season 1"),
            Ok(files("/m/Show/Season 1", 8))
        ));
        b.key(Key::Down, false);
        b.key(Key::Right, false);
        let Step::Play(e) = b.key(Key::Select, false) else {
            panic!("a video plays");
        };
        assert_eq!(e.name, "Film 6.mkv");
        assert_eq!(b.key(Key::Back, false), Step::Nothing);
        assert_eq!(b.crumbs(), vec!["Movies", "Show"]);
        // the focus kept where it was in the folder above
        assert_eq!(b.level().map(|l| l.focus), Some(0));
        assert_eq!(b.key(Key::Back, false), Step::Close);
    }

    #[test]
    fn the_grid_moves_by_rows_and_columns_and_stops_at_its_edges() {
        let (mut b, _) = Browser::open("Movies", PathBuf::from("/m"), "m".into());
        b.listed(Path::new("/m"), Ok(files("/m", 12)));
        let focus = |b: &Browser| b.level().map_or(99, |l| l.focus);
        b.key(Key::Left, false);
        b.key(Key::Up, false);
        assert_eq!(focus(&b), 0);
        for _ in 0..9 {
            b.key(Key::Right, true);
        }
        assert_eq!(focus(&b), 4, "a row's end");
        b.key(Key::Down, false);
        assert_eq!(focus(&b), 9);
        // the last row is shorter: its last tile
        b.key(Key::Down, false);
        assert_eq!(focus(&b), 11);
        b.key(Key::Down, false);
        assert_eq!(focus(&b), 11);
        b.key(Key::Up, false);
        assert_eq!(focus(&b), 6);
        // the page keys: three rows, within the folder
        b.key(Key::PageUp, false);
        assert_eq!(focus(&b), 0);
        b.key(Key::ChannelDown, true);
        assert_eq!(focus(&b), 11);
        // the keys that act once don't on a repeat
        assert_eq!(b.key(Key::Select, true), Step::Nothing);
    }

    #[test]
    fn a_failed_listing_says_why_and_ok_asks_again() {
        let (mut b, _) = Browser::open("Movies", PathBuf::from("/m"), "m".into());
        let e = ListError {
            place: Place::InShare,
            kind: ListErrorKind::NotMounted,
        };
        assert!(b.listed(Path::new("/m"), Err(e)));
        assert_eq!(
            b.level().map(|l| l.loading.clone()),
            Some(Loading::Failed(ListErrorKind::NotMounted))
        );
        assert_eq!(b.key(Key::Play, false), Step::Nothing);
        assert_eq!(b.key(Key::Select, false), Step::List("/m".into()));
        assert!(b.listed(Path::new("/m"), Ok(files("/m", 1))));
        assert!(matches!(b.key(Key::Play, false), Step::Play(_)));
    }
}
