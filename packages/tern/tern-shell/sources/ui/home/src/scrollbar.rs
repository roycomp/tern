// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The scroll bar of a list that doesn't fit (docs/ui/design.md, "Scroll bars"), as
//! decisions, one for every such list ([`ListId`]): how far a list goes and what of it is in
//! sight ([`Extent`], which the layout gives: `crate::layout::list_extent`), how long the
//! bar's thumb is and where, what a page on it is, where the focus goes back to; and what is
//! remembered of the lists between keys ([`Bars`], Home's). Which list has the keys and how
//! its focus is read and moved is `crate::home`'s (`home/bars.rs`), the drawing
//! `crate::layout::scrollbar`'s.
//!
//! A page (the user, 2026-12-28): Down makes the last row in sight the first, Up the first in
//! sight the last, so one row of what was in sight always still is. A row only just peeping
//! in at an edge ([`Extent::part`]) isn't in sight.
//!
//! A list the bar has moved stays where the bar left it: its focus is on a row in sight, and
//! the list moves only as far as the focused row needs to be whole, until that is where it
//! would be without the bar.

use crate::player::ListKind;

/// Less of a row than this, a part of its height, isn't in sight.
pub const SLIVER: f32 = 0.1;
/// The thumb's length at least.
pub const THUMB_MIN: f32 = 56.0;

/// A list that has a bar when it doesn't fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListId {
    /// A shelf's full list.
    Full,
    /// The folder browser's folder.
    Browser,
    /// Search's results.
    Search,
    /// A show's season's episodes.
    Episodes,
    /// Settings' rows (a wizard's part's on the TV too).
    SetRows,
    /// The list open over Settings' rows.
    SetPopup,
    /// The list open over the player's overlay.
    Player(ListKind),
    /// A show's seasons to request.
    Seasons,
    /// A film's versions.
    Versions,
}

impl ListId {
    pub const COUNT: usize = 9;

    pub fn index(self) -> usize {
        match self {
            ListId::Full => 0,
            ListId::Browser => 1,
            ListId::Search => 2,
            ListId::Episodes => 3,
            ListId::SetRows => 4,
            ListId::SetPopup => 5,
            ListId::Player(_) => 6,
            ListId::Seasons => 7,
            ListId::Versions => 8,
        }
    }

    /// Whether where the list is depends on where it was: it moves only once the focus
    /// reaches an edge. The others are where their focused row alone says, until the bar
    /// has moved them.
    pub fn remembers(self) -> bool {
        match self {
            ListId::Full | ListId::Browser | ListId::Search | ListId::Episodes => false,
            ListId::SetRows
            | ListId::SetPopup
            | ListId::Player(_)
            | ListId::Seasons
            | ListId::Versions => true,
        }
    }
}

/// A row of a list: its top and its height; the top of what comes into sight with it (a
/// heading just above it); whether the focus stops on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub top: f32,
    pub height: f32,
    pub lead: f32,
    pub stop: bool,
}

/// A list's rows, from its start: all alike, or each its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Rows {
    Even {
        n: usize,
        pitch: f32,
        height: f32,
        above: f32,
    },
    Each(Vec<Row>),
}

/// How far a list goes and what of it is in sight, in its own measure (pixels, or rows).
/// Scrolled by `s`, the first row's top is `s` above the top of what is in sight.
#[derive(Clone, Debug, PartialEq)]
pub struct Extent {
    pub rows: Rows,
    /// How much of it is in sight at once.
    pub window: f32,
    /// How far the focused row reaches below its top (grown, its caption under it), and the
    /// part of the window it ends in.
    pub reach: f32,
    pub room: f32,
    /// Where the first row is in the measure `room` is in: a grid's in the frame's pixels
    /// ([`Extent::in_frame`]), else 0.
    pub origin: f32,
    /// The part of a row that must show for it to be in sight ([`SLIVER`]; more where the
    /// list fades out at its edge).
    pub part: f32,
    /// The furthest it scrolls; 0: it fits.
    pub end: f32,
}

impl Extent {
    /// A list of `n` rows, `pitch` apart, `height` of each to be looked at, `window` in
    /// sight; the focused one reaches `reach` below its top, within `room`.
    pub fn even(n: usize, pitch: f32, height: f32, window: f32, reach: f32, room: f32) -> Extent {
        Extent {
            rows: Rows::Even {
                n,
                pitch,
                height,
                above: 0.0,
            },
            window,
            reach,
            room,
            origin: 0.0,
            part: SLIVER,
            end: (n.saturating_sub(1) as f32 * pitch + reach - room).max(0.0),
        }
    }

    /// A list of `n` items measured in items, `shown` at a time.
    pub fn items(n: usize, shown: usize) -> Extent {
        Extent::even(n, 1.0, 1.0, shown as f32, 1.0, shown as f32)
    }

    /// The same with its first row at `top` in the frame, its scroll summed there: the list
    /// then rests where its rows are drawn, to the last bit.
    pub fn in_frame(mut self, top: f32) -> Extent {
        self.origin = top;
        self.room += top;
        let last = self.len().checked_sub(1).and_then(|i| self.row(i));
        self.end = last.map_or(0.0, |r| (top + r.top + self.reach - self.room).max(0.0));
        self
    }

    /// The same, the focus kept an item off the edges that have more past them.
    pub fn items_off_edges(n: usize, shown: usize) -> Extent {
        let mut e = Extent::items(n, shown);
        e.reach = 2.0;
        if let Rows::Even { above, .. } = &mut e.rows {
            *above = 1.0;
        }
        e
    }

    pub fn len(&self) -> usize {
        match &self.rows {
            Rows::Even { n, .. } => *n,
            Rows::Each(rows) => rows.len(),
        }
    }

    pub fn row(&self, i: usize) -> Option<Row> {
        match &self.rows {
            Rows::Even {
                n,
                pitch,
                height,
                above,
            } => (i < *n).then(|| {
                let top = i as f32 * pitch;
                Row {
                    top,
                    height: *height,
                    lead: top - above,
                    stop: true,
                }
            }),
            Rows::Each(rows) => rows.get(i).copied(),
        }
    }

    /// Whether the list doesn't fit: it has a bar.
    pub fn scrolls(&self) -> bool {
        self.end > 0.0
    }

    /// Where the list is with the focus on row `at`, from `was`: moved only as far as that
    /// row needs to be whole.
    pub fn rest(&self, at: usize, was: f32) -> f32 {
        let Some(r) = self.row(at) else {
            return 0.0;
        };
        was.min(r.lead)
            .max(self.origin + r.top + self.reach - self.room)
            .clamp(0.0, self.end)
    }

    /// Whether row `i` is in sight with the list at `s`.
    pub fn in_sight(&self, i: usize, s: f32) -> bool {
        self.row(i).is_some_and(|r| {
            let seen = (r.top + r.height).min(s + self.window) - r.top.max(s);
            seen > self.part * r.height
        })
    }

    /// The rows in sight with the list at `s`: the first and the last.
    pub fn sight(&self, s: f32) -> Option<(usize, usize)> {
        let first = (0..self.len()).find(|i| self.in_sight(*i, s))?;
        let last = (first..self.len())
            .take_while(|i| self.in_sight(*i, s))
            .last()?;
        Some((first, last))
    }

    /// Where a page on the bar takes the list from `s`: down, the last row in sight becomes
    /// the first; up, the first in sight the last. Never past an end; at one, where it is.
    pub fn page(&self, s: f32, down: bool) -> f32 {
        let Some((first, last)) = self.sight(s) else {
            return s.clamp(0.0, self.end);
        };
        let tops = || (0..self.len()).filter_map(|i| self.row(i).map(|r| r.top));
        if down {
            // a row taller than what is in sight: on to the next
            let to = self.row(last).map_or(s, |r| r.top);
            let to = if to > s {
                to
            } else {
                tops().find(|t| *t > s).unwrap_or(self.end)
            };
            to.min(self.end)
        } else {
            let to = tops()
                .find(|t| self.in_sight(first, *t))
                .filter(|t| *t < s)
                .or_else(|| tops().take_while(|t| *t < s).last());
            to.unwrap_or(0.0).clamp(0.0, self.end)
        }
    }

    /// The row the focus goes on with the list at `s`: the nearest to `from` of those it can
    /// stop on without moving the list; where there is none, the one that moves it least.
    pub fn nearest(&self, s: f32, from: usize) -> Option<usize> {
        (0..self.len())
            .filter(|i| self.row(*i).is_some_and(|r| r.stop))
            .map(|i| {
                let moves = (self.rest(i, s) - s).abs();
                (i, if moves < 0.01 { 0.0 } else { moves })
            })
            .min_by(|(i, a), (j, b)| {
                a.total_cmp(b)
                    .then(i.abs_diff(from).cmp(&j.abs_diff(from)))
                    .then(i.cmp(j))
            })
            .map(|(i, _)| i)
    }

    /// The bar's thumb on a track `track` long with the list at `s`: how far down it, and how
    /// long (the share of the list in sight, [`THUMB_MIN`] at least).
    pub fn thumb(&self, track: f32, s: f32) -> (f32, f32) {
        if !self.scrolls() {
            return (0.0, track);
        }
        let share = self.window / (self.window + self.end);
        let len = (track * share).max(THUMB_MIN).min(track);
        ((track - len) * (s / self.end).clamp(0.0, 1.0), len)
    }
}

/// The bar with the focus: whose it is, and the row and column the list's focus was on when
/// it was reached (what the way back goes nearest to).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct On {
    list: ListId,
    row: usize,
    col: usize,
}

/// What Home remembers of its lists' scrolling: the bar with the focus, and where the lists
/// are that remember it ([`ListId::remembers`]) or that the bar has moved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bars {
    on: Option<On>,
    held: Vec<(ListId, f32)>,
}

impl Bars {
    /// The list whose bar has the focus.
    pub fn on(&self) -> Option<ListId> {
        self.on.map(|o| o.list)
    }

    /// The row and column its focus was on when the bar was reached.
    pub fn from(&self) -> (usize, usize) {
        self.on.map_or((0, 0), |o| (o.row, o.col))
    }

    pub fn enter(&mut self, list: ListId, row: usize, col: usize) {
        self.on = Some(On { list, row, col });
    }

    pub fn leave(&mut self) {
        self.on = None;
    }

    /// Where a list was left, if that is remembered.
    pub fn held(&self, list: ListId) -> Option<f32> {
        self.held.iter().find(|(l, _)| *l == list).map(|(_, s)| *s)
    }

    pub fn hold(&mut self, list: ListId, s: f32) {
        match self.held.iter_mut().find(|(l, _)| *l == list) {
            Some(h) => h.1 = s,
            None => self.held.push((list, s)),
        }
    }

    /// Only the lists `keep` says are remembered on.
    pub fn retain(&mut self, keep: impl Fn(ListId) -> bool) {
        self.held.retain(|(l, _)| keep(*l));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every scroll from `s` by pages one way, until nothing moves.
    fn pages(e: &Extent, mut s: f32, down: bool) -> Vec<f32> {
        let mut out = vec![s];
        for _ in 0..1000 {
            let to = e.page(s, down);
            if to == s {
                return out;
            }
            assert_eq!(to > s, down, "never the other way: {s} to {to}");
            s = to;
            out.push(s);
        }
        panic!("the pages never end");
    }

    /// Settings' kind of list: rows of their own heights, headings the focus skips.
    fn mixed(n: usize) -> Extent {
        let mut rows = Vec::new();
        let mut y = 0.0;
        let mut lead = 0.0;
        for i in 0..n {
            let heading = i % 7 == 0;
            let height = if heading { 46.0 } else { 64.0 };
            if i % 7 > 1 || heading {
                lead = y;
            }
            rows.push(Row {
                top: y,
                height,
                lead,
                stop: !heading,
            });
            y += height;
        }
        Extent {
            rows: Rows::Each(rows),
            window: 680.0,
            reach: 64.0,
            room: 656.0,
            origin: 0.0,
            part: 0.6,
            end: (y - 656.0).max(0.0),
        }
    }

    #[test]
    fn a_list_that_fits_has_no_bar_and_one_row_more_has() {
        for n in 0..=8 {
            let e = Extent::items(n, 8);
            assert!(!e.scrolls(), "{n}");
            assert_eq!((e.page(0.0, true), e.page(0.0, false)), (0.0, 0.0));
            assert_eq!(e.thumb(500.0, 0.0), (0.0, 500.0));
        }
        let e = Extent::items(9, 8);
        assert!(e.scrolls());
        assert_eq!(e.end, 1.0);
        // the page stops at the end; there a press moves nothing
        assert_eq!(pages(&e, 0.0, true), [0.0, 1.0]);
        assert_eq!(pages(&e, 1.0, false), [1.0, 0.0]);
        assert!(!mixed(5).scrolls());
        assert!(mixed(12).scrolls());
    }

    #[test]
    fn a_page_leaves_one_row_of_the_last_in_sight() {
        let e = Extent::items(100, 8);
        let down = pages(&e, 0.0, true);
        assert_eq!(down[..4], [0.0, 7.0, 14.0, 21.0]);
        assert_eq!(down.last(), Some(&92.0));
        for w in down.windows(2) {
            let (a, b) = (e.sight(w[0]), e.sight(w[1]));
            let (a, b) = (a.expect("rows"), b.expect("rows"));
            if w[1] < e.end {
                assert_eq!(a.1, b.0, "the last row in sight is the first");
            } else {
                assert!(b.0 <= a.1, "at the end more of them stay");
            }
        }
        for w in pages(&e, 92.0, false).windows(2) {
            let (a, b) = (e.sight(w[0]), e.sight(w[1]));
            let (a, b) = (a.expect("rows"), b.expect("rows"));
            if w[1] > 0.0 {
                assert_eq!(a.0, b.1, "the first row in sight is the last");
            } else {
                assert!(b.1 >= a.0);
            }
        }
    }

    #[test]
    fn a_page_counts_a_row_partly_in_sight_and_no_mere_sliver() {
        // three whole rows and a quarter of a fourth, as the folder browser's grid
        let e = Extent::even(20, 232.0, 180.0, 740.0, 187.0, 692.0);
        assert_eq!(e.sight(0.0), Some((0, 3)));
        assert_eq!(e.page(0.0, true), 3.0 * 232.0);
        assert_eq!(e.page(3.0 * 232.0, false), 0.0, "and back");
        // two rows of posters, a sliver of a third: only the two are in sight
        let e = Extent::even(20, 416.0, 336.0, 740.0, 411.0, 716.0);
        assert_eq!(e.sight(111.0), Some((0, 1)));
        assert_eq!(e.page(111.0, true), 416.0);
        assert_eq!(e.page(416.0, true), 832.0, "a row of posters a press");
        assert_eq!(e.page(832.0, false), 416.0);
    }

    #[test]
    fn hundreds_of_rows_are_paged_from_end_to_end_both_ways() {
        for e in [
            Extent::items(700, 6),
            Extent::items_off_edges(700, 6),
            Extent::even(300, 416.0, 336.0, 740.0, 411.0, 716.0),
            Extent::even(300, 186.0, 168.0, 914.0, 176.0, 874.0),
            mixed(400),
        ] {
            let down = pages(&e, 0.0, true);
            assert_eq!(down.last(), Some(&e.end));
            let up = pages(&e, e.end, false);
            assert_eq!(up.last(), Some(&0.0));
            // no row is passed over unseen
            for w in down.windows(2) {
                let (a, b) = (e.sight(w[0]), e.sight(w[1]));
                assert!(b.expect("rows").0 <= a.expect("rows").1);
            }
            // the focus always finds a row in sight that doesn't move the list
            for s in down.iter().chain(&up) {
                let at = e.nearest(*s, 0).expect("a row");
                assert!(e.in_sight(at, *s) && e.row(at).expect("it").stop);
                assert!((e.rest(at, *s) - s).abs() < 0.01, "{s}: row {at}");
            }
        }
    }

    #[test]
    fn a_row_taller_than_what_is_in_sight_doesn_t_stop_the_pages() {
        let e = Extent::even(5, 900.0, 880.0, 700.0, 100.0, 700.0);
        assert_eq!(pages(&e, 0.0, true).last(), Some(&e.end));
        assert_eq!(pages(&e, e.end, false).last(), Some(&0.0));
    }

    #[test]
    fn the_focus_goes_back_nearest_to_where_it_was() {
        let e = Extent::items(40, 8);
        assert_eq!(e.nearest(0.0, 3), Some(3), "still in sight: the same row");
        assert_eq!(e.nearest(7.0, 3), Some(7), "above: the first in sight");
        assert_eq!(e.nearest(7.0, 30), Some(14), "below: the last in sight");
        // off the edges that have more past them
        let e = Extent::items_off_edges(40, 6);
        assert_eq!(e.nearest(10.0, 0), Some(11));
        assert_eq!(e.nearest(10.0, 40), Some(14));
        assert_eq!(e.nearest(0.0, 0), Some(0), "the list's first");
        assert_eq!(e.nearest(e.end, 39), Some(39), "and last");
        // a heading takes no focus
        let e = mixed(40);
        let s = e.row(7).expect("a heading").top;
        assert_eq!(e.nearest(s, 0), Some(8));
        assert_eq!(Extent::items(0, 8).nearest(0.0, 0), None);
    }

    #[test]
    fn a_list_moves_only_as_far_as_the_focused_row_needs() {
        let e = Extent::items(40, 8);
        assert_eq!(e.rest(5, 0.0), 0.0);
        assert_eq!(e.rest(8, 0.0), 1.0);
        assert_eq!(e.rest(8, 5.0), 5.0, "in sight: it stays");
        assert_eq!(e.rest(3, 5.0), 3.0);
        assert_eq!(e.rest(39, 0.0), 32.0);
        assert_eq!(e.rest(40, 5.0), 0.0, "no such row");
    }

    #[test]
    fn the_thumb_is_the_share_in_sight_and_never_too_small() {
        let e = Extent::items(16, 8);
        assert_eq!(e.thumb(800.0, 0.0), (0.0, 400.0));
        assert_eq!(e.thumb(800.0, 4.0), (200.0, 400.0));
        assert_eq!(e.thumb(800.0, 8.0), (400.0, 400.0));
        let e = Extent::items(800, 8);
        assert_eq!(e.thumb(800.0, 0.0), (0.0, THUMB_MIN));
        assert_eq!(e.thumb(800.0, e.end), (800.0 - THUMB_MIN, THUMB_MIN));
        // past an end (a spring on its way): on the track still
        assert_eq!(e.thumb(800.0, -3.0).0, 0.0);
        assert_eq!(
            e.thumb(30.0, 0.0),
            (0.0, 30.0),
            "a track shorter than the least"
        );
    }

    #[test]
    fn what_is_held_is_kept_a_list_at_a_time() {
        let mut b = Bars::default();
        b.hold(ListId::Full, 416.0);
        b.hold(ListId::Player(ListKind::Audio), 2.0);
        b.hold(ListId::Full, 832.0);
        assert_eq!(b.held(ListId::Full), Some(832.0));
        assert_eq!(b.held(ListId::Player(ListKind::Subtitles)), None);
        b.enter(ListId::Full, 3, 2);
        assert_eq!((b.on(), b.from()), (Some(ListId::Full), (3, 2)));
        b.leave();
        assert_eq!(b.on(), None);
        b.retain(|l| l != ListId::Full);
        assert_eq!(b.held(ListId::Full), None);
        assert_eq!(b.held(ListId::Player(ListKind::Audio)), Some(2.0));
    }
}
