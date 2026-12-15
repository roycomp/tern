// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The folder browser and the places, on the 1080p frame. The browser shows under the bar
//! in place of the tab: the breadcrumb (where it began and the folders above, then the
//! folder's name, large), and under it the folder's entries as a grid of tiles, five a row,
//! scrolling to keep the focused one whole and fading out as it passes under the breadcrumb.
//! A folder's tile carries a small "Folder" capsule. The Explore tab shows the places as a
//! row of tiles.

use crate::browser::{COLUMNS, Loading};
use crate::home::{Focus, Home, list_error_text, title_of};
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts};
use crate::view::{BROWSER, PLACES, View};

use super::{
    BOTTOM_ROOM, HERO_TOP, MARGIN, PITCH, TILE_GROW, TILE_H, TILE_W, WHITE, grey, text, tile,
};

/// The grid: its first row's top, the distance between rows; it fades out above it.
const GRID_TOP: f32 = 340.0;
const GRID_PITCH: f32 = 232.0;
const GRID_FADE: (f32, f32) = (300.0, 336.0);
/// The places' row on Explore.
const PLACES_TOP: f32 = HERO_TOP + 176.0;

/// The grid's scroll for the browser's focus: enough for the focused row's tiles (grown) to
/// end above the frame's bottom.
pub fn grid_scroll(home: &Home) -> f32 {
    let Some(l) = home.browser.as_ref().and_then(|b| b.level()) else {
        return 0.0;
    };
    let row = (l.focus / COLUMNS) as f32;
    let bottom = GRID_TOP + row * GRID_PITCH + TILE_H * (1.0 + TILE_GROW * 0.5);
    (bottom - (VIEW_H - BOTTOM_ROOM)).max(0.0)
}

/// A small capsule marking a folder's tile.
fn folder_mark(layer: &mut Layer, fonts: &Fonts, x: f32, y: f32) {
    let w = fonts.measure(Face::Small, "Folder") + 28.0;
    layer
        .shapes
        .push(Shape::new(Kind::Fill, x + 16.0, y + 16.0, w, 34.0, 17.0).color(grey(0.0, 0.42)));
    text(
        layer,
        fonts,
        Face::Small,
        "Folder",
        x + 30.0,
        y + 40.0,
        grey(1.0, 0.92),
    );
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
    vec![head, grid]
}

/// The Explore tab with the places: their row of tiles under a heading.
pub fn places(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View) {
    text(
        layer,
        fonts,
        Face::Title,
        "Folders",
        MARGIN,
        HERO_TOP + 60.0,
        WHITE,
    );
    text(
        layer,
        fonts,
        Face::Body,
        "Every place Tern reads, folder by folder, until there is more to explore.",
        MARGIN,
        HERO_TOP + 112.0,
        grey(1.0, 0.72),
    );
    let focused = match home.focus {
        Focus::Place(i) => Some(i),
        Focus::Bar(_) | Focus::Hero(_) | Focus::Row { .. } => None,
    };
    let mut last = None;
    for (i, r) in home.places.iter().enumerate() {
        let x = MARGIN + i as f32 * PITCH;
        let word = Home::place_word(r.kind);
        if focused == Some(i) {
            last = Some((x, word, i));
            continue;
        }
        tile(layer, fonts, word, x, PLACES_TOP, view.tile((PLACES, 0, i)));
    }
    if let Some((x, word, i)) = last {
        tile(layer, fonts, word, x, PLACES_TOP, view.tile((PLACES, 0, i)));
    }
}
