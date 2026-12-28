// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The scroll bars' keys (`crate::scrollbar`), for every list that has one: which list the
//! keys are in, where its focus is and how it is moved. One bar at most has the focus, always
//! that of the list the keys are in.
//!
//! Right from the list's right edge (a grid's row's last tile) goes onto its bar, a fresh
//! press only: a held Right stops at the edge. On the bar Up and Down move the list by a
//! page and the list's focus follows to a row in sight; Left, Back and OK go back to it; the
//! page keys too, and do there what they always do. While a file plays its transport keys
//! keep their meaning; every other key does nothing there.
//!
//! What a page is depends on what is in sight, which the layout knows
//! (`crate::layout::list_extent`): the one place where the decisions ask it.

use std::time::Duration;

use tern_api::input::Key;

use super::{Focus, Home, Overlay, Tab};
use crate::scrollbar::{Extent, ListId};
use crate::settings::Pane;

impl Home {
    /// The list the keys are in now, its focus on its rows (none on what is above or beside
    /// them: a chooser, a menu, a keyboard).
    pub fn list_with_keys(&self) -> Option<ListId> {
        if self.going_down.is_some() || self.wizard.as_ref().is_some_and(|w| !w.on_tv()) {
            return None;
        }
        if let Some(p) = &self.playing {
            return p.popup.map(|q| ListId::Player(q.kind));
        }
        if self.versions.is_some() {
            return Some(ListId::Versions);
        }
        if self.browser.is_some() {
            return Some(ListId::Browser);
        }
        if self.detail.is_some() {
            return None;
        }
        if self.requests.pick.is_some() && self.arr_shown().is_some() {
            return Some(ListId::Seasons);
        }
        if self.explore_detail.is_some() {
            return None;
        }
        if let Some(v) = &self.show {
            let elsewhere = v.art.is_some() || v.menu.is_some() || v.chooser || v.bubble || v.more;
            return (!elsewhere).then_some(ListId::Episodes);
        }
        if self.collection.is_some() {
            return None;
        }
        if let Some(a) = &self.all {
            return a.chooser.is_none().then_some(ListId::Full);
        }
        match self.overlay {
            Some(Overlay::Power(_)) => return None,
            Some(Overlay::Settings) => {
                let s = &self.settings;
                if s.typing().is_some() || s.hook.is_some() || s.sources.editor.is_some() {
                    return None;
                }
                if s.popup.is_some() {
                    return Some(ListId::SetPopup);
                }
                return (s.pane == Pane::Rows && !s.adjust).then_some(ListId::SetRows);
            }
            None => {}
        }
        let on_result = matches!(self.search.at, crate::search::At::Result(_));
        (self.tab == Tab::Search && self.focus == Focus::Search && on_result)
            .then_some(ListId::Search)
    }

    /// The lists open now, the ones beneath another too.
    fn lists_open(&self) -> [Option<ListId>; ListId::COUNT] {
        let settings = self.overlay == Some(Overlay::Settings);
        [
            self.all.as_ref().map(|_| ListId::Full),
            self.browser.as_ref().map(|_| ListId::Browser),
            Some(ListId::Search),
            self.show.as_ref().map(|_| ListId::Episodes),
            settings.then_some(ListId::SetRows),
            (settings && self.settings.popup.is_some()).then_some(ListId::SetPopup),
            self.playing
                .as_ref()
                .and_then(|p| p.popup)
                .map(|q| ListId::Player(q.kind)),
            self.requests.pick.as_ref().map(|_| ListId::Seasons),
            self.versions.as_ref().map(|_| ListId::Versions),
        ]
    }

    /// The list's focused item.
    pub(super) fn list_item(&self, list: ListId) -> usize {
        match list {
            ListId::Full => self.all.as_ref().map_or(0, |a| a.focus),
            ListId::Browser => self
                .browser
                .as_ref()
                .and_then(|b| b.level())
                .map_or(0, |l| l.focus),
            ListId::Search => match self.search.at {
                crate::search::At::Result(i) => i,
                crate::search::At::Keys => self.search.last,
            },
            ListId::Episodes => self.show.as_ref().map_or(0, |v| v.focus),
            ListId::SetRows => self.settings.row,
            ListId::SetPopup => self.settings.popup.as_ref().map_or(0, |p| p.focus),
            ListId::Player(_) => self
                .playing
                .as_ref()
                .and_then(|p| p.popup)
                .map_or(0, |q| q.focus),
            ListId::Seasons => self.requests.pick.as_ref().map_or(0, |p| p.row),
            ListId::Versions => self.versions.as_ref().map_or(0, |p| p.row),
        }
    }

    /// The columns of a grid and how many items it has; none for a list of rows. (Search's
    /// rows are its own: `crate::search::SearchView::cells`.)
    fn grid(&self, list: ListId) -> Option<(usize, usize)> {
        match list {
            ListId::Full => self
                .all
                .as_ref()
                .map(|a| (crate::all::COLUMNS, a.items.len())),
            ListId::Browser => self
                .browser
                .as_ref()
                .and_then(|b| b.level())
                .map(|l| (crate::browser::COLUMNS, l.entries.len())),
            ListId::Search
            | ListId::Episodes
            | ListId::SetRows
            | ListId::SetPopup
            | ListId::Player(_)
            | ListId::Seasons
            | ListId::Versions => None,
        }
    }

    /// The row and column the list's focus is on.
    pub(super) fn list_at(&self, list: ListId) -> (usize, usize) {
        let i = self.list_item(list);
        if list == ListId::Search {
            return self.search.cells().get(i).copied().unwrap_or((0, 0));
        }
        self.grid(list)
            .map_or((i, 0), |(columns, _)| (i / columns, i % columns))
    }

    /// Whether Right leads nowhere further in the list: it is on its row's last item.
    pub(super) fn at_right_edge(&self, list: ListId) -> bool {
        let i = self.list_item(list);
        if list == ListId::Search {
            let cells = self.search.cells();
            let row = |i: usize| cells.get(i).map(|c| c.0);
            return row(i) != row(i + 1);
        }
        self.grid(list)
            .is_none_or(|(columns, n)| (i + 1).is_multiple_of(columns) || i + 1 >= n)
    }

    /// Whether Right would go onto the bar of the list the keys are in, if it has one.
    #[cfg(test)]
    pub fn at_right_edge_of_its_list(&self) -> bool {
        self.list_with_keys().is_some_and(|l| self.at_right_edge(l))
    }

    /// The list's focus on `row`, at `col` or that row's last item.
    pub(super) fn list_to(&mut self, list: ListId, row: usize, col: usize) {
        let grid = self.grid(list);
        let i = grid.map_or(row, |(columns, n)| {
            (row * columns + col.min(columns - 1)).min(n.saturating_sub(1))
        });
        match list {
            ListId::Full => {
                if let Some(a) = self.all.as_mut() {
                    a.focus = i;
                }
            }
            ListId::Browser => {
                if let Some(l) = self.browser.as_mut().and_then(|b| b.levels.last_mut()) {
                    l.focus = i;
                }
            }
            ListId::Search => self.search.focus_cell(row, col),
            ListId::Episodes => {
                if let Some(v) = self.show.as_mut() {
                    v.focus = i;
                }
            }
            ListId::SetRows => self.settings.row = i,
            ListId::SetPopup => {
                if let Some(p) = self.settings.popup.as_mut() {
                    p.focus = i;
                }
            }
            ListId::Player(_) => {
                if let Some(q) = self.playing.as_mut().and_then(|p| p.popup.as_mut()) {
                    q.focus = i;
                }
            }
            ListId::Seasons => {
                if let Some(p) = self.requests.pick.as_mut() {
                    p.row = i;
                }
            }
            ListId::Versions => {
                if let Some(p) = self.versions.as_mut() {
                    p.row = i;
                }
            }
        }
    }

    /// The list whose bar has the focus.
    pub fn bar_on(&self) -> Option<ListId> {
        self.bars.on()
    }

    /// Whether the list's bar has the focus.
    pub fn on_bar(&self, list: ListId) -> bool {
        self.bars.on() == Some(list)
    }

    /// Where the list is, in its own measure (`e`: it, as it is now): on its bar where the
    /// bar has taken it, else where its focused row needs it.
    pub fn list_scroll_of(&self, list: ListId, e: &Extent) -> f32 {
        let held = self.bars.held(list).unwrap_or(0.0);
        if self.on_bar(list) {
            held.clamp(0.0, e.end)
        } else {
            e.rest(self.list_at(list).0, held)
        }
    }

    /// The same, the list measured first; 0 for one that isn't there.
    pub fn list_scroll(&self, list: ListId) -> f32 {
        crate::layout::list_extent(self, list).map_or(0.0, |e| self.list_scroll_of(list, &e))
    }

    /// The lists as they are now followed: after a key, and after anything else changed them
    /// (`crate::front`). A bar whose list went, fits now or has lost the keys gives the focus
    /// back to it; what is remembered of a list is brought up to date, or forgotten.
    pub fn settle_lists(&mut self) {
        if let Some(list) = self.bars.on() {
            let there = self.list_with_keys() == Some(list)
                && crate::layout::list_extent(self, list).is_some_and(|e| e.scrolls());
            if !there {
                self.bars.leave();
            }
        }
        let open = self.lists_open();
        // Settings' rows are found again where they were
        self.bars
            .retain(|l| l == ListId::SetRows || open.contains(&Some(l)));
        for list in open.into_iter().flatten() {
            let kept = list.remembers() || self.on_bar(list);
            if !kept && self.bars.held(list).is_none() {
                continue;
            }
            let Some(e) = crate::layout::list_extent(self, list) else {
                self.bars.retain(|l| l != list);
                continue;
            };
            let s = self.list_scroll_of(list, &e);
            if kept || (s - e.rest(self.list_at(list).0, 0.0)).abs() > 0.01 {
                self.bars.hold(list, s);
            } else {
                self.bars.retain(|l| l != list);
            }
        }
    }

    /// A key, before the list it would go to has it: whether a bar took it.
    pub(super) fn bar_key(&mut self, key: Key, repeat: bool, now: Duration) -> bool {
        self.settle_lists();
        let on = self.bars.on();
        if on.is_none() && key != Key::Right {
            return false;
        }
        let Some(list) = self.list_with_keys() else {
            return false;
        };
        let Some(e) = crate::layout::list_extent(self, list).filter(Extent::scrolls) else {
            return false;
        };
        if on.is_none() {
            if !self.at_right_edge(list) {
                return false;
            }
            // held, it stops at the edge: nor does it close or open what a Right would
            if repeat {
                self.list_touched(now);
                return true;
            }
            let (row, col) = self.list_at(list);
            let s = self.list_scroll_of(list, &e);
            self.bars.hold(list, s);
            self.bars.enter(list, row, col);
            if list == ListId::SetRows {
                self.settings.let_be();
            }
            self.list_touched(now);
            return true;
        }
        let digit = matches!(key, Key::Number(_));
        match key {
            Key::Up | Key::Down => {
                let to = e.page(self.list_scroll_of(list, &e), key == Key::Down);
                self.bars.hold(list, to);
                let (row, col) = self.bars.from();
                if let Some(row) = e.nearest(to, row) {
                    self.list_to(list, row, col);
                }
            }
            Key::Left | Key::Back | Key::Exit | Key::Select => {
                if !repeat {
                    self.bars.leave();
                }
            }
            Key::Right => {}
            Key::PageUp | Key::PageDown | Key::ChannelUp | Key::ChannelDown => {
                self.bars.leave();
                return false;
            }
            // a digit types itself on the Search tab, wherever the focus is
            Key::Number(_)
            | Key::Play
            | Key::PlayPause
            | Key::Pause
            | Key::Stop
            | Key::FastForward
            | Key::Rewind
            | Key::SkipForward
            | Key::SkipBackward
            | Key::Red
            | Key::Green
            | Key::Yellow
            | Key::Blue
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {
                if digit && list == ListId::Search {
                    self.bars.leave();
                    return false;
                }
                // a file's transport keys keep their meaning over it
                return !matches!(list, ListId::Player(_));
            }
        }
        self.list_touched(now);
        true
    }

    /// A key on a bar is one on its list, for what counts the time since the last (the
    /// player's overlay).
    fn list_touched(&mut self, now: Duration) {
        if let Some(p) = self.playing.as_mut() {
            p.list_key(now);
        }
    }
}
