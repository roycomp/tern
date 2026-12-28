// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The folder browser, on the 1080p frame. The browser shows under the bar
//! in place of the tab: the breadcrumb (where it began and the folders above, then the
//! folder's name, large), and under it the folder's entries as a grid of tiles, five a row,
//! scrolling to keep the focused one whole and fading out as it passes under the breadcrumb.
//! A folder's tile carries a small "Folder" capsule.

use crate::browser::{COLUMNS, Loading};
use crate::home::{Home, list_error_text, title_of};
use crate::scene::{Layer, VIEW_H, VIEW_W};
use crate::scrollbar::{Extent, ListId};
use crate::text::{Face, Fonts};
use crate::view::{BROWSER, View};

use super::scrollbar::{Place, bar};
use super::{
    BOTTOM_ROOM, HERO_TOP, MARGIN, PITCH, TILE_GROW, TILE_H, TILE_W, WHITE, grey, mark, text, tile,
};

/// The grid (a full list's too): its first row's top, the distance between rows; it fades
/// out above it.
pub(super) const GRID_TOP: f32 = 340.0;
pub(super) const GRID_PITCH: f32 = 232.0;
pub(super) const GRID_FADE: (f32, f32) = (300.0, 336.0);
/// Where the focused row ends at the lowest: its tiles (grown) whole.
const GRID_FOOT: f32 = VIEW_H - BOTTOM_ROOM;
/// The grid's scroll bar, in the right margin.
const BAR: Place = Place::margin(GRID_TOP, GRID_FOOT);

/// A folder's grid of `n` entries as a list (`crate::scrollbar`): its rows of tiles.
pub fn extent(n: usize) -> Extent {
    Extent::even(
        n.div_ceil(COLUMNS),
        GRID_PITCH,
        TILE_H,
        VIEW_H - GRID_TOP,
        TILE_H * (1.0 + TILE_GROW * 0.5),
        GRID_FOOT - GRID_TOP,
    )
    .in_frame(GRID_TOP)
}

/// A small capsule marking a folder's tile.
fn folder_mark(layer: &mut Layer, fonts: &Fonts, x: f32, y: f32) {
    mark(layer, fonts, "Folder", x, y);
}

/// The browser: the breadcrumb's layer and the grid's, at opacity `a`.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, a: f32) -> Vec<Layer> {
    let Some(b) = &home.browser else {
        return Vec::new();
    };
    let Some(level) = b.level() else {
        return Vec::new();
    };
    let crumbs = b.crumbs();
    let mut head = Layer {
        alpha: a,
        ..Layer::new()
    };
    let above = crumbs[..crumbs.len().saturating_sub(1)].join("  /  ");
    let w = VIEW_W - 2.0 * MARGIN;
    let above = fonts.fit(Face::Body, &above, w);
    text(
        &mut head,
        fonts,
        Face::Body,
        &above,
        MARGIN,
        HERO_TOP + 8.0,
        grey(1.0, 0.7),
    );
    let name = fonts.fit(Face::Title, &level.name, w - 420.0);
    text(
        &mut head,
        fonts,
        Face::Title,
        &name,
        MARGIN,
        HERO_TOP + 70.0,
        WHITE,
    );
    if level.truncated && level.loading == Loading::Ready {
        let note = format!("Only the first {} are shown", level.entries.len());
        let nw = fonts.measure(Face::Body, &note);
        text(
            &mut head,
            fonts,
            Face::Body,
            &note,
            VIEW_W - MARGIN - nw,
            HERO_TOP + 70.0,
            grey(1.0, 0.7),
        );
    }
    let notice = match &level.loading {
        Loading::Pending => Some(("Loading\u{2026}", "")),
        Loading::Failed(kind) => Some((list_error_text(*kind), "OK tries again; Back goes up.")),
        Loading::Ready if level.entries.is_empty() => {
            Some(("Nothing here", "This folder has no folders or videos."))
        }
        Loading::Ready => None,
    };
    if let Some((title, body)) = notice {
        text(
            &mut head,
            fonts,
            Face::Heading,
            title,
            MARGIN,
            GRID_TOP + 40.0,
            WHITE,
        );
        text(
            &mut head,
            fonts,
            Face::Body,
            body,
            MARGIN,
            GRID_TOP + 86.0,
            grey(1.0, 0.72),
        );
        return vec![head];
    }
    let mut grid = Layer {
        alpha: a,
        fade: Some(GRID_FADE),
        ..Layer::new()
    };
    let depth = b.levels.len();
    let scroll = view.grid.value;
    let mut focused = None;
    for (i, e) in level.entries.iter().enumerate() {
        let (r, c) = (i / COLUMNS, i % COLUMNS);
        let x = MARGIN + c as f32 * PITCH;
        let y = GRID_TOP + r as f32 * GRID_PITCH - scroll;
        if y + TILE_H < GRID_FADE.0 - 40.0 || y > VIEW_H + 40.0 {
            continue;
        }
        let f = view.tile((BROWSER, depth, i));
        // the focused tile (or one still glowing) last, over its neighbours
        if i == level.focus {
            focused = Some((i, x, y, f));
            continue;
        }
        tile(&mut grid, fonts, &title_of(e), x, y, f);
        if e.kind == tern_api::browse::EntryKind::Folder {
            folder_mark(&mut grid, fonts, x, y);
        }
    }
    if let Some((i, x, y, f)) = focused
        && let Some(e) = level.entries.get(i)
    {
        tile(&mut grid, fonts, &title_of(e), x, y, f);
        if e.kind == tern_api::browse::EntryKind::Folder {
            let grow = 1.0 + TILE_GROW * f;
            folder_mark(
                &mut grid,
                fonts,
                x - TILE_W * (grow - 1.0) * 0.5,
                y - TILE_H * (grow - 1.0) * 0.5,
            );
        }
    }
    let e = extent(level.entries.len());
    bar(&mut head.shapes, BAR, &e, scroll, view.bar(ListId::Browser));
    vec![head, grid]
}
