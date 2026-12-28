// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Search tab as decisions, no drawing (docs/ui/design.md, "Search"): a keyboard on the
//! left (`crate::keyboard`'s, laid out as [`keyboard::SEARCH`], unmasked), the results on the
//! right as a grid of posters, the library's first (in the core's order), then TMDB's under
//! their own heading on a row of their own. What is typed is searched as it is typed: each
//! key that changes the text asks the core again (`LibraryRequest::Search`, under a new id:
//! `crate::library` keeps only the last one's answers). Each answer is the whole list; while
//! TMDB is still asked another follows.
//!
//! Keys, remote first: on the keyboard the arrows move between the keys, OK presses one, a
//! digit key types its digit (wherever the focus is in the tab); Right from a row's last key
//! goes over to the results (where the focus was last in them), Up from the top row to the
//! quad-bar. In the results Left and Right move along a row (Left from its first back to the
//! keyboard, Right from its last onto the scroll bar, `crate::scrollbar`), Up and Down by a row
//! (the column kept as far as the row is long; Up from the first to the quad-bar). OK on a
//! result opens its screen, never plays it (the library's title its own screen, TMDB's its "Not
//! in your library" one); Play plays a title the library has. Back, from either, leaves the tab
//! with the query cleared.
//!
//! The text typed is the user's: it is never logged, and this type's `Debug` doesn't show it.

use std::time::Duration;

use tern_api::library::{
    LibraryError, SEARCH_TMDB_FROM, SearchEntry, SearchQuery, SearchResults, SearchTitle,
    TmdbSearch, TmdbUnavailable,
};

use crate::keyboard::{self, Keyboard, Press};

/// Posters a row of results shows.
pub const COLUMNS: usize = 4;

/// Where the focus is in the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum At {
    Keys,
    /// A result, by its place in the list.
    Result(usize),
}

/// Where the results stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing typed: nothing asked.
    Idle,
    /// Asked; the results shown are the last answer's (to the text as it was), until the
    /// first answer to the text as it is comes.
    Waiting,
    /// Answered (TMDB's half may still follow: [`SearchView::tmdb`]).
    Answered,
    /// The library couldn't search.
    Failed(LibraryError),
}

/// What a key in the tab asked of Home.
#[derive(Clone, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Search this (none: nothing typed, nothing to ask; an answer on its way is dropped).
    Ask(Option<SearchQuery>),
    /// Up from the top: the quad-bar.
    Up,
    /// Back: the tab left, the query cleared.
    Leave,
    /// OK on a result: its screen.
    Open(SearchEntry),
    /// Play on a result.
    Play(SearchEntry),
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Nothing => f.write_str("Nothing"),
            Step::Ask(q) => write!(f, "Ask({q:?})"),
            Step::Up => f.write_str("Up"),
            Step::Leave => f.write_str("Leave"),
            Step::Open(e) => write!(f, "Open({})", entry_title(e)),
            Step::Play(e) => write!(f, "Play({})", entry_title(e)),
        }
    }
}

/// The Search tab's state: the keyboard and what it typed, the results, the focus in them.
#[derive(Clone, PartialEq)]
pub struct SearchView {
    pub kb: Keyboard,
    pub at: At,
    /// The result the focus was on last (Right from the keyboard returns there).
    pub last: usize,
    pub entries: Vec<SearchEntry>,
    /// TMDB's half of the last answer; none before any.
    pub tmdb: Option<TmdbSearch>,
    pub state: State,
}

impl std::fmt::Debug for SearchView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchView")
            .field("kb", &self.kb)
            .field("at", &self.at)
            .field("entries", &self.entries.len())
            .field("tmdb", &self.tmdb)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Default for SearchView {
    fn default() -> SearchView {
        SearchView::new()
    }
}

/// A result's name, for a caption.
pub fn entry_title(e: &SearchEntry) -> String {
    match e {
        SearchEntry::Local(item) => crate::library::words::tile_lines(item).0,
        SearchEntry::Remote(t) => t.title.clone(),
    }
}

/// A result's line under its name: its year, and "In your library" for the library's, or
/// TMDB's users' score for TMDB's ("TMDB 7.4").
pub fn entry_detail(e: &SearchEntry) -> String {
    let (year, what) = match e {
        SearchEntry::Local(item) => (item.year, Some("In your library".to_string())),
        SearchEntry::Remote(t) => (
            t.year,
            t.tmdb_vote
                .map(|s| format!("TMDB {}.{}", s.value / 10, s.value % 10)),
        ),
    };
    match (year, what) {
        (Some(y), Some(w)) => format!("{y}  \u{b7}  {w}"),
        (Some(y), None) => y.to_string(),
        (None, Some(w)) => w,
        (None, None) => String::new(),
    }
}

/// An entry of TMDB's as an Explore title not in the library (its "Not in your library"
/// screen is Explore's).
pub fn as_explore(t: &SearchTitle) -> tern_api::library::ExploreItem {
    tern_api::library::ExploreItem {
        kind: t.kind,
        tmdb_id: t.tmdb_id,
        title: t.title.clone(),
        year: t.year,
        overview: t.overview.clone(),
        poster: t.poster,
        backdrop: t.backdrop,
        ratings: t.ratings,
        rank: 0,
        in_library: None,
    }
}

impl SearchView {
    pub fn new() -> SearchView {
        SearchView {
            kb: Keyboard::new(keyboard::SEARCH, false, ""),
            at: At::Keys,
            last: 0,
            entries: Vec::new(),
            tmdb: None,
            state: State::Idle,
        }
    }

    /// The text typed.
    pub fn text(&self) -> String {
        self.kb.text()
    }

    /// Where TMDB's titles begin in the list (its length when there are none).
    pub fn split(&self) -> usize {
        self.entries
            .iter()
            .position(|e| matches!(e, SearchEntry::Remote(_)))
            .unwrap_or(self.entries.len())
    }

    /// Each result's row and column: the library's from the first row, TMDB's from a row of
    /// their own after them.
    pub fn cells(&self) -> Vec<(usize, usize)> {
        let split = self.split();
        let local_rows = split.div_ceil(COLUMNS);
        (0..self.entries.len())
            .map(|i| {
                if i < split {
                    (i / COLUMNS, i % COLUMNS)
                } else {
                    let j = i - split;
                    (local_rows + j / COLUMNS, j % COLUMNS)
                }
            })
            .collect()
    }

    /// The row TMDB's titles begin on, if there are any.
    pub fn remote_row(&self) -> Option<usize> {
        let split = self.split();
        (split < self.entries.len()).then(|| split.div_ceil(COLUMNS))
    }

    /// The result at `row`, nearest `col` in it.
    fn at_cell(&self, row: usize, col: usize) -> Option<usize> {
        let cells = self.cells();
        let in_row: Vec<usize> = (0..cells.len()).filter(|i| cells[*i].0 == row).collect();
        let last = *in_row.last()?;
        Some(
            in_row
                .iter()
                .copied()
                .find(|i| cells[*i].1 == col)
                .unwrap_or(last),
        )
    }

    /// The focus on the result at `row`, nearest `col` in it.
    pub fn focus_cell(&mut self, row: usize, col: usize) {
        if let Some(i) = self.at_cell(row, col) {
            self.at = At::Result(i);
            self.last = i;
        }
    }

    /// The text changed: the results are of the text as it was until the answer comes;
    /// nothing typed, none. What to ask.
    fn typed(&mut self) -> Step {
        let text = self.text();
        self.last = 0;
        if text.trim().is_empty() {
            self.entries.clear();
            self.tmdb = None;
            self.state = State::Idle;
            if matches!(self.at, At::Result(_)) {
                self.at = At::Keys;
            }
            return Step::Ask(None);
        }
        self.state = State::Waiting;
        Step::Ask(Some(SearchQuery::from(text)))
    }

    /// A character from a key that carries one (a digit key), wherever the focus is.
    pub fn char(&mut self, ch: char, now: Duration) -> Step {
        let before = self.text();
        self.kb.press(Press::Char(ch), now);
        if self.text() == before {
            return Step::Nothing;
        }
        self.typed()
    }

    /// A key, at `now`.
    pub fn press(&mut self, p: Press, play: bool, now: Duration) -> Step {
        match self.at {
            At::Keys => self.press_keys(p, now),
            At::Result(i) => self.press_results(p, i, play),
        }
    }

    fn press_keys(&mut self, p: Press, now: Duration) -> Step {
        match p {
            Press::Back => return Step::Leave,
            Press::Up if self.kb.row == 0 => return Step::Up,
            Press::Right if self.kb.at_row_end() => {
                if !self.entries.is_empty() {
                    self.at = At::Result(self.last.min(self.entries.len() - 1));
                }
                return Step::Nothing;
            }
            // the keyboard's rows don't wrap round here: the results lie to the right
            Press::Left if self.kb.at == 0 => return Step::Nothing,
            Press::Up | Press::Down | Press::Left | Press::Right | Press::Ok | Press::Char(_) => {}
        }
        let before = self.text();
        self.kb.press(p, now);
        if self.text() == before {
            Step::Nothing
        } else {
            self.typed()
        }
    }

    fn press_results(&mut self, p: Press, i: usize, play: bool) -> Step {
        let cells = self.cells();
        let Some(&(row, col)) = cells.get(i) else {
            self.at = At::Keys;
            return Step::Nothing;
        };
        let to = match p {
            Press::Back => return Step::Leave,
            Press::Ok => {
                let e = self.entries[i].clone();
                return if play { Step::Play(e) } else { Step::Open(e) };
            }
            Press::Char(_) => return Step::Nothing,
            Press::Left if col == 0 => {
                self.at = At::Keys;
                return Step::Nothing;
            }
            Press::Left => Some(i - 1),
            Press::Right => Some(i + 1).filter(|j| cells.get(*j).is_some_and(|c| c.0 == row)),
            Press::Up if row == 0 => return Step::Up,
            Press::Up => self.at_cell(row - 1, col),
            Press::Down => self.at_cell(row + 1, col),
        };
        if let Some(j) = to {
            self.at = At::Result(j);
            self.last = j;
        }
        Step::Nothing
    }

    /// The core's answer to the last search asked (`crate::library` drops the others):
    /// whether what shows changed.
    pub fn answered(&mut self, results: Result<SearchResults, LibraryError>) -> bool {
        if self.state == State::Idle {
            // emptied since: nothing to show
            return false;
        }
        let before = (self.entries.clone(), self.tmdb, self.state);
        match results {
            Ok(r) => {
                self.entries = r.entries;
                self.tmdb = Some(r.tmdb);
                self.state = State::Answered;
            }
            Err(e) => {
                self.entries.clear();
                self.tmdb = None;
                self.state = State::Failed(e);
            }
        }
        self.keep_focus();
        before != (self.entries.clone(), self.tmdb, self.state)
    }

    /// The focus kept on a result that is there, else on the keyboard.
    fn keep_focus(&mut self) {
        let n = self.entries.len();
        self.last = self.last.min(n.saturating_sub(1));
        if let At::Result(i) = self.at {
            self.at = if n == 0 {
                At::Keys
            } else {
                At::Result(i.min(n - 1))
            };
        }
    }

    /// A library item as it is now: changed where it shows among the results.
    pub fn item_changed(&mut self, item: &tern_api::library::Item) -> bool {
        let mut changed = false;
        for e in &mut self.entries {
            if let SearchEntry::Local(i) = e
                && i.id == item.id
                && i != item
            {
                *i = item.clone();
                changed = true;
            }
        }
        changed
    }

    /// Back to nothing typed, the focus on the keyboard's first key.
    pub fn clear(&mut self) {
        *self = SearchView::new();
    }

    /// The line under the field: where TMDB's half stands, and whether it is said dimly.
    pub fn status(&self) -> Option<(String, bool)> {
        if self.state == State::Idle {
            return None;
        }
        match self.tmdb? {
            TmdbSearch::Pending => Some(("Searching TMDB\u{2026}".to_string(), false)),
            TmdbSearch::Done => None,
            TmdbSearch::TooShort => Some((
                format!("Type {SEARCH_TMDB_FROM} letters to search TMDB too"),
                true,
            )),
            TmdbSearch::Unavailable(why) => Some((
                match why {
                    TmdbUnavailable::NoKey => "Only your library: no TMDB key",
                    TmdbUnavailable::KeyRefused => "TMDB refused the key",
                    TmdbUnavailable::Unreachable => "TMDB not reachable",
                }
                .to_string(),
                false,
            )),
        }
    }

    /// What the results' place says instead of results: a title and a line under it.
    pub fn notice(&self) -> Option<(String, String)> {
        match self.state {
            State::Idle => Some((
                "Search".to_string(),
                "Type a title: your library and TMDB are searched as you type.".to_string(),
            )),
            State::Failed(e) => {
                let why = crate::library::words::refusal(e);
                let mut c = why.chars();
                let why: String = c
                    .next()
                    .map(|f| f.to_uppercase().chain(c).collect())
                    .unwrap_or_default();
                Some((
                    "Search failed".to_string(),
                    format!("{why}. Type again to try once more."),
                ))
            }
            State::Answered
                if self.entries.is_empty() && self.tmdb != Some(TmdbSearch::Pending) =>
            {
                Some(("Nothing found".to_string(), String::new()))
            }
            State::Answered | State::Waiting => None,
        }
    }
}

#[cfg(test)]
mod tests;
