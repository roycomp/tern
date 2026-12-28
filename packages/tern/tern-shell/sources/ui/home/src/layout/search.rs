// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Search tab on the 1080p frame (`crate::search`): under the quad-bar, at the left, a
//! glass panel with the field (the text typed, a caret after it), a line under it saying
//! where TMDB's half stands, and the keyboard's keys (Settings' keys, a lens of brighter
//! glass gliding from key to key while they have the focus). At the right the results as a
//! grid of plain posters, four a row, each with its name and a line under it (its year, "In
//! your library" or TMDB's score); TMDB's titles start a row of their own under the heading
//! "More on TMDB". The grid scrolls to keep the focused poster whole and fades out under the
//! bar. With nothing to show, the results' place says why in words.

use tern_api::library::SearchEntry;

use crate::home::Home;
use crate::scene::{Kind, Layer, Shape, VIEW_H};
use crate::scrollbar::{Extent, ListId, Row, Rows, SLIVER};
use crate::search::{At, SearchView, entry_detail, entry_title};
use crate::text::{Face, Fonts};
use crate::view::{SEARCH, View};

use super::scrollbar::{Place, bar};
use super::settings_pane::{KB_CAP, KB_FIELD, KB_GAP, KB_PAD, KB_UNIT, keys, tail};
use super::{
    Art, BOTTOM_ROOM, CAPTION, COL, FADE, HERO_TOP, MARGIN, POSTER_ASK, POSTER_H, POSTER_W,
    ROW_GAP, TILE_GROW, WHITE, glass, grey, plain_ground, plain_ground_seeded, plain_picture,
    shadow, text, tile_state,
};

/// The keyboard's panel: its top left; the room under the field for the line about TMDB.
pub const PANEL_X: f32 = MARGIN;
pub const PANEL_Y: f32 = HERO_TOP;
const STATUS_ROOM: f32 = 56.0;
/// The results: their left, the first row's top, a row's pitch, the room a heading takes.
pub const RESULTS_X: f32 = 680.0;
pub const RESULTS_TOP: f32 = HERO_TOP + 4.0;
const PITCH: f32 = POSTER_H + CAPTION + ROW_GAP;
const HEADING: f32 = 60.0;

/// The keyboard's panel's size for `kb`.
pub fn panel_size(view: &SearchView) -> (f32, f32) {
    let columns = view.kb.layout.columns();
    let rows = view.kb.layout.rows.len();
    let w = f32::from(columns) * KB_UNIT - KB_GAP + 2.0 * KB_PAD;
    let h = KB_PAD + KB_FIELD + STATUS_ROOM + rows as f32 * (KB_CAP + KB_GAP) - KB_GAP + KB_PAD;
    (w, h)
}

/// A results row's top, before the scroll: TMDB's rows under their heading.
pub fn row_top(view: &SearchView, row: usize) -> f32 {
    let heading = view.remote_row().is_some_and(|r| row >= r);
    RESULTS_TOP + row as f32 * PITCH + if heading { HEADING } else { 0.0 }
}

/// Where the focused row ends at the lowest: its posters (grown) and captions whole.
const FOOT: f32 = VIEW_H - BOTTOM_ROOM * 0.5;
/// The results' scroll bar, beside them.
const BAR: Place = Place::beside(BAR_X, RESULTS_TOP, FOOT);
const BAR_X: f32 = RESULTS_X + 4.0 * COL + 14.0;

/// The results as a list (`crate::scrollbar`): their rows of posters, TMDB's under their
/// heading. While the keyboard has the focus they stay where they were left (the last
/// result's row).
pub fn extent(view: &SearchView) -> Extent {
    let rows = view.cells().last().map_or(0, |c| c.0 + 1);
    let rows: Vec<Row> = (0..rows)
        .map(|r| {
            let top = row_top(view, r) - RESULTS_TOP;
            Row {
                top,
                height: POSTER_H,
                lead: if view.remote_row() == Some(r) {
                    top - HEADING
                } else {
                    top
                },
                stop: true,
            }
        })
        .collect();
    let reach = POSTER_H * (1.0 + TILE_GROW * 0.5) + CAPTION;
    Extent {
        rows: Rows::Each(rows),
        window: VIEW_H - RESULTS_TOP,
        reach,
        room: FOOT - RESULTS_TOP,
        origin: 0.0,
        part: SLIVER,
        end: 0.0,
    }
    .in_frame(RESULTS_TOP)
}

/// The tab's content: its words in `layer`; the keyboard's panel and the grid as layers of
/// their own (they move with the content).
pub fn content(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View, art: Art) -> Vec<Layer> {
    let s = &home.search;
    let mut out = vec![panel(fonts, home, view)];
    if let Some((title, body)) = s.notice() {
        text(
            layer,
            fonts,
            Face::Heading,
            &title,
            RESULTS_X,
            RESULTS_TOP + 40.0,
            WHITE,
        );
        if !body.is_empty() {
            text(
                layer,
                fonts,
                Face::Body,
                &body,
                RESULTS_X,
                RESULTS_TOP + 86.0,
                grey(1.0, 0.72),
            );
        }
        return out;
    }
    let mut grid = Layer {
        fade: Some(FADE),
        ..Layer::new()
    };
    let scroll = view.search.scroll.value;
    if let Some(r) = s.remote_row() {
        let heading = if s.split() > 0 {
            "More on TMDB"
        } else {
            "On TMDB"
        };
        text(
            &mut grid,
            fonts,
            Face::Label,
            heading,
            RESULTS_X,
            row_top(s, r) - 24.0 - scroll,
            grey(1.0, 0.9),
        );
    }
    let mut focused = None;
    for (i, (e, (row, col))) in s.entries.iter().zip(s.cells()).enumerate() {
        let x = RESULTS_X + col as f32 * COL;
        let y = row_top(s, row) - scroll;
        if y + POSTER_H + CAPTION < FADE.0 - 40.0 || y > VIEW_H + 40.0 {
            continue;
        }
        let f = view.tile((SEARCH, 0, i));
        // the focused tile last, over its neighbours
        if f > 0.01 && s.at == At::Result(i) {
            focused = Some((e, x, y, f));
            continue;
        }
        tile(&mut grid, fonts, art, e, x, y, f);
    }
    if let Some((e, x, y, f)) = focused {
        tile(&mut grid, fonts, art, e, x, y, f);
    }
    bar(
        &mut layer.shapes,
        BAR,
        &extent(s),
        scroll,
        view.bar(ListId::Search),
    );
    out.push(grid);
    out
}

/// The keyboard's panel: its glass, the field, the line about TMDB, the keys.
fn panel(fonts: &Fonts, home: &Home, view: &View) -> Layer {
    let s = &home.search;
    let (w, h) = panel_size(s);
    let (x, y) = (PANEL_X, PANEL_Y);
    let mut l = Layer::new();
    l.shapes
        .push(shadow([x, y, w, h], 36.0, 34.0, 16.0, grey(0.0, 0.45)));
    l.shapes
        .push(glass(x, y, w, h, 36.0, 0.0, [0.10, 0.11, 0.14, 0.55]));
    // the field: the text typed, a caret after it while the keys have the focus
    let (fx, fy, fw) = (x + KB_PAD, y + KB_PAD, w - 2.0 * KB_PAD);
    l.shapes
        .push(Shape::new(Kind::Fill, fx, fy, fw, KB_FIELD, KB_FIELD * 0.5).color(grey(0.0, 0.28)));
    let base = fy + KB_FIELD * 0.5 + 9.0;
    let typed = s.text();
    let caret_x = if typed.is_empty() {
        text(
            &mut l,
            fonts,
            Face::Body,
            "Type a title",
            fx + 28.0,
            base,
            grey(1.0, 0.40),
        );
        fx + 26.0
    } else {
        let t = tail(fonts, Face::Body, &typed, fw - 56.0);
        fx + 28.0 + text(&mut l, fonts, Face::Body, &t, fx + 28.0, base, WHITE) + 2.0
    };
    let lit = view.search.kb_focus.value;
    if lit > 0.01 {
        l.shapes.push(
            Shape::new(Kind::Fill, caret_x, fy + 16.0, 2.0, KB_FIELD - 32.0, 1.0)
                .color(grey(1.0, 0.85 * lit)),
        );
    }
    if let Some((line, dim)) = s.status() {
        let line = fonts.fit(Face::Small, &line, fw - 8.0);
        text(
            &mut l,
            fonts,
            Face::Small,
            &line,
            fx + 4.0,
            fy + KB_FIELD + 38.0,
            grey(1.0, if dim { 0.45 } else { 0.78 }),
        );
    }
    let springs = &view.search;
    keys(
        &mut l,
        fonts,
        &s.kb,
        (fx, fy + KB_FIELD + STATUS_ROOM),
        (
            springs.kb_col.value,
            springs.kb_row.value,
            springs.kb_w.value,
        ),
        lit,
    );
    l
}

/// A result as a poster: its picture over the generated pattern, its name on the pattern
/// until the picture is there; a library title's resume bar and watched mark; under it its
/// name and its line (brighter while focused).
fn tile(layer: &mut Layer, fonts: &Fonts, art: Art, e: &SearchEntry, x: f32, y: f32, focus: f32) {
    let grow = 1.0 + TILE_GROW * focus;
    let rect = [x, y, POSTER_W, POSTER_H];
    let (place, poster) = match e {
        SearchEntry::Local(item) => (
            plain_ground(layer, item, rect, focus),
            item.artwork.as_deref().and_then(|a| a.poster),
        ),
        SearchEntry::Remote(t) => (plain_ground_seeded(layer, t.tmdb_id, rect, focus), t.poster),
    };
    let inner = place.0;
    let shown = poster.map_or(0.0, |id| {
        plain_picture(layer, art, id, POSTER_ASK, place, 0.0)
    });
    let title = entry_title(e);
    let words_a = 1.0 - shown;
    if words_a > 0.01 {
        let pad = 16.0 * grow;
        let lines = fonts.wrap(Face::Small, &title, inner[2] - 2.0 * pad, 3);
        let line_h = 27.0;
        let mut base =
            inner[1] + inner[3] - pad - 18.0 * grow - lines.len().saturating_sub(1) as f32 * line_h;
        for l in &lines {
            text(
                layer,
                fonts,
                Face::Small,
                l,
                inner[0] + pad,
                base,
                grey(1.0, 0.96 * words_a),
            );
            base += line_h;
        }
    }
    if let SearchEntry::Local(item) = e {
        tile_state(layer, item, inner, grow);
    }
    let left = x - POSTER_W * (grow - 1.0) * 0.5;
    let below = y + POSTER_H * (1.0 + (grow - 1.0) * 0.5) + 32.0;
    let room = COL - 12.0;
    let ink = 0.82 + 0.18 * focus;
    let t = fonts.fit(Face::Label, &title, room);
    text(
        layer,
        fonts,
        Face::Label,
        &t,
        left + 4.0,
        below,
        grey(1.0, ink),
    );
    let detail = entry_detail(e);
    if !detail.is_empty() {
        let d = fonts.fit(Face::Small, &detail, room);
        text(
            layer,
            fonts,
            Face::Small,
            &d,
            left + 4.0,
            below + 27.0,
            grey(1.0, 0.60 * ink),
        );
    }
}

/// The places on the 1080p frame, for the tests: the results' grid starts right of the panel
/// and its posters end inside the frame.
#[cfg(test)]
pub fn bounds(view: &SearchView) -> ([f32; 4], f32) {
    let (w, h) = panel_size(view);
    let right = RESULTS_X + (crate::search::COLUMNS - 1) as f32 * COL + POSTER_W;
    ([PANEL_X, PANEL_Y, w, h], right)
}
