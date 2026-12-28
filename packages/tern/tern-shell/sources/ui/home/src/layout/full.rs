// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A shelf's full list, on the 1080p frame, under the bar in place of the tab: the shelf's
//! name (large) and how many it holds; at the right, on the same line, the sort chooser, a
//! glass capsule of the orders (the one shown in full ink on a faint fill, those the core
//! can't sort by yet dimmed, a lens of brighter glass gliding to the one focused while the
//! chooser has the focus); under them the items as a grid of the rows' posters, seven a row
//! in the rows' columns, the focused one's caption under it, scrolling to keep the focused
//! one whole and fading out under the head.

use crate::all::{Loading, SORTS, offered};
use crate::home::Home;
use crate::library::words;
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::scrollbar::{Extent, ListId};
use crate::text::{Face, Fonts};
use crate::view::{FULL, View};

use super::browser::{GRID_FADE, GRID_TOP};
use super::scrollbar::{Place, bar};
use super::{
    Art, BOTTOM_ROOM, CAPTION, COL, HERO_TOP, LENS, MARGIN, POSTER_H, ROW_GAP, TILE_GROW, TINT,
    WHITE, glass, grey, poster_tile, shadow, text,
};

/// The grid's rows: a poster, its caption's room, the gap.
const GRID_PITCH: f32 = POSTER_H + CAPTION + ROW_GAP;

/// Where the focused row ends at the lowest: its posters (grown) and caption whole.
const GRID_FOOT: f32 = VIEW_H - BOTTOM_ROOM * 0.5;
/// The grid's scroll bar, in the right margin.
const BAR: Place = Place::margin(GRID_TOP, GRID_FOOT);

/// The grid of `n` titles as a list (`crate::scrollbar`): its rows of posters.
pub fn extent(n: usize) -> Extent {
    Extent::even(
        n.div_ceil(crate::all::COLUMNS),
        GRID_PITCH,
        POSTER_H,
        VIEW_H - GRID_TOP,
        POSTER_H * (1.0 + TILE_GROW * 0.5) + CAPTION,
        GRID_FOOT - GRID_TOP,
    )
    .in_frame(GRID_TOP)
}

/// The chooser: its height, a choice's height inside it, the room round a choice's word.
pub(super) const CHOOSER_H: f32 = 72.0;
pub(super) const CHOICE_H: f32 = 56.0;
pub(super) const CHOICE_PAD: f32 = 28.0;
/// The head's baseline (the shelf's name).
const HEAD_BASE: f32 = HERO_TOP + 70.0;

/// The chooser's choices: x and width each, and the capsule's x, y and width.
pub fn chooser(fonts: &Fonts) -> ([(f32, f32); SORTS.len()], [f32; 3]) {
    let words = SORTS.map(words::sort_word);
    let (choices, [x0, y, total]) = choices(fonts, &words, None, HEAD_BASE - 20.0);
    let mut out = [(0.0, 0.0); SORTS.len()];
    for (o, c) in out.iter_mut().zip(choices) {
        *o = c;
    }
    (out, [x0, y, total])
}

/// A capsule of choices, `words`, centred on `cy`: at the right margin, or from `left` when
/// given: each choice's x and width, and the capsule's x, y and width.
pub(super) fn choices(
    fonts: &Fonts,
    words: &[&str],
    left: Option<f32>,
    cy: f32,
) -> (Vec<(f32, f32)>, [f32; 3]) {
    let inset = (CHOOSER_H - CHOICE_H) * 0.5;
    let widths: Vec<f32> = words
        .iter()
        .map(|w| fonts.measure(Face::Label, w) + 2.0 * CHOICE_PAD)
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 2.0 * inset;
    let x0 = left.unwrap_or(VIEW_W - MARGIN - total);
    let y = cy - CHOOSER_H * 0.5;
    let mut out = Vec::with_capacity(widths.len());
    let mut x = x0 + inset;
    for w in widths {
        out.push((x, w));
        x += w;
    }
    (out, [x0, y, total])
}

/// The chooser's layer: its glass, the lens, the words.
fn chooser_layer(fonts: &Fonts, view: &View, sort: usize, up: bool, a: f32) -> Layer {
    let (choices, rect) = chooser(fonts);
    let words = SORTS.map(words::sort_word);
    let ink: Vec<f32> = SORTS
        .iter()
        .enumerate()
        .map(|(n, s)| {
            if !offered(*s) {
                0.35
            } else if n == sort {
                1.0
            } else {
                0.72
            }
        })
        .collect();
    let lens = (view.sort_lens.value, view.sort_focus.value);
    let mut l = capsule_layer(fonts, &choices, rect, &words, &ink, sort, lens, a);
    // which way the order shown runs: a small arrow after its word
    if let Some((x, w)) = choices.get(sort) {
        let cx = (x + w - CHOICE_PAD * 0.5).round();
        let cy = rect[1] + CHOOSER_H * 0.5;
        for n in 0..5 {
            let aw = 2.0 + 2.0 * n as f32;
            let y = if up {
                cy - 5.0 + 2.0 * n as f32
            } else {
                cy + 3.0 - 2.0 * n as f32
            };
            l.shapes
                .push(Shape::new(Kind::Fill, cx - aw * 0.5, y, aw, 2.0, 0.0).color(grey(1.0, 0.9)));
        }
    }
    l
}

/// A capsule of choices drawn: its glass; a faint fill under the choice `shown`; the lens of
/// brighter glass at `lens.0` (a choice's index, between two as it glides) while the capsule
/// has the focus (`lens.1`, 0 to 1); the words in their ink.
#[allow(clippy::too_many_arguments)]
pub(super) fn capsule_layer(
    fonts: &Fonts,
    choices: &[(f32, f32)],
    rect: [f32; 3],
    words: &[&str],
    ink: &[f32],
    shown: usize,
    lens: (f32, f32),
    a: f32,
) -> Layer {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let [x0, y, w] = rect;
    let h = CHOOSER_H;
    l.shapes
        .push(shadow([x0, y, w, h], h * 0.5, 22.0, 8.0, grey(0.0, 0.30)));
    l.shapes.push(glass(x0, y, w, h, h * 0.5, 0.0, TINT));
    let cy = y + (CHOOSER_H - CHOICE_H) * 0.5;
    let (at, f) = lens;
    // the choice shown: a faint fill under it
    if let Some((sx, sw)) = choices.get(shown) {
        l.shapes.push(
            Shape::new(Kind::Fill, *sx, cy, *sw, CHOICE_H, CHOICE_H * 0.5)
                .color(grey(1.0, 0.10 * (1.0 - f))),
        );
    }
    // the lens, between choices as it glides
    if f > 0.01 && !choices.is_empty() {
        let last = choices.len() - 1;
        let t = at.clamp(0.0, last as f32);
        let i = t.floor() as usize;
        let j = (i + 1).min(last);
        let u = t - i as f32;
        let (ax, aw) = choices[i];
        let (bx, bw) = choices[j];
        let (lx, lw) = (ax + (bx - ax) * u, aw + (bw - aw) * u);
        l.shapes.push(shadow(
            [lx, cy, lw, CHOICE_H],
            CHOICE_H * 0.5,
            14.0,
            4.0,
            grey(0.0, 0.25 * f),
        ));
        l.shapes
            .push(glass(lx, cy, lw, CHOICE_H, CHOICE_H * 0.5, f, LENS).opacity(f));
    }
    for ((word, (x, w)), ink) in words.iter().zip(choices).zip(ink) {
        let ww = fonts.measure(Face::Label, word);
        text(
            &mut l,
            fonts,
            Face::Label,
            word,
            (x + (w - ww) * 0.5).round(),
            cy + CHOICE_H * 0.5 + 9.0,
            grey(1.0, *ink),
        );
    }
    l
}

/// The full list: its head's layer, the chooser's and the grid's, at opacity `a`.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(all) = &home.all else {
        return Vec::new();
    };
    let mut head = Layer {
        alpha: a,
        ..Layer::new()
    };
    let name = match all.kind {
        tern_api::library::Kind::Films => "Movies",
        tern_api::library::Kind::Shows => "TV",
    };
    let nw = text(
        &mut head,
        fonts,
        Face::Title,
        name,
        MARGIN,
        HEAD_BASE,
        WHITE,
    );
    if all.loading == Loading::Ready {
        let mut count = words::items_word(all.kind, all.items.len());
        if all.truncated {
            count = format!("the first {count}");
        }
        text(
            &mut head,
            fonts,
            Face::Body,
            &count,
            MARGIN + nw + 28.0,
            HEAD_BASE,
            grey(1.0, 0.7),
        );
    }
    let sort = crate::all::sort_index(all.sort);
    let chooser = chooser_layer(fonts, view, sort, all.upwards(), a);
    let notice = match &all.loading {
        Loading::Pending => Some(("Loading\u{2026}".to_string(), String::new())),
        Loading::Failed(e) => Some((
            "The list can't be shown".to_string(),
            format!(
                "{}. OK tries again; Back returns.",
                super::capital(words::refusal(*e))
            ),
        )),
        Loading::Ready if all.items.is_empty() => Some((
            "Nothing here yet".to_string(),
            "The library has found nothing of this kind yet.".to_string(),
        )),
        Loading::Ready => None,
    };
    if let Some((title, body)) = notice {
        text(
            &mut head,
            fonts,
            Face::Heading,
            &title,
            MARGIN,
            GRID_TOP + 40.0,
            WHITE,
        );
        text(
            &mut head,
            fonts,
            Face::Body,
            &body,
            MARGIN,
            GRID_TOP + 86.0,
            grey(1.0, 0.72),
        );
        return vec![head, chooser];
    }
    let mut grid = Layer {
        alpha: a,
        fade: Some(GRID_FADE),
        ..Layer::new()
    };
    let scroll = view.full_grid.value;
    let columns = crate::all::COLUMNS;
    let mut focused = None;
    for (i, item) in all.items.iter().enumerate() {
        let (r, c) = (i / columns, i % columns);
        let x = MARGIN + c as f32 * COL;
        let y = GRID_TOP + r as f32 * GRID_PITCH - scroll;
        if y + POSTER_H < GRID_FADE.0 - 40.0 || y > VIEW_H + 40.0 {
            continue;
        }
        let f = view.tile((FULL, 0, i));
        // the focused tile last, over its neighbours
        if i == all.focus && all.chooser.is_none() {
            focused = Some((i, x, y, f));
            continue;
        }
        poster_tile(&mut grid, fonts, art, item, x, y, f);
    }
    if let Some((i, x, y, f)) = focused
        && let Some(item) = all.items.get(i)
    {
        poster_tile(&mut grid, fonts, art, item, x, y, f);
    }
    let e = extent(all.items.len());
    bar(&mut head.shapes, BAR, &e, scroll, view.bar(ListId::Full));
    vec![head, grid, chooser]
}
