// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Explore tab on the 1080p frame (`crate::explore`), in the manner of the Movies tab:
//! over the focused film's backdrop its words (logo or title, facts and ratings, overview),
//! with no buttons; then two rows of plain posters, **Popular** and **Top rated**, the second
//! with its window chooser at its title (a small glass capsule, the window shown on a faint
//! fill, a lens of brighter glass while it has the focus) and a note of the score it is
//! ordered by; then the places as **Folders**; at the foot, in small type, TMDB's notice and
//! MDBList's. A list loading shows placeholders; one that can't be had a line saying what to
//! do. An Explore film not in the library has a screen of its own ([`detail_layers`]).

use tern_api::library::{self as lib, ExploreItem, MDBLIST_NOTICE, PictureId, TMDB_NOTICE};

use crate::explore::{self, Shelf, window_word};
use crate::home::{ExploreAt, Focus, Home, VISIBLE};
use crate::library::words;
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts};
use crate::view::{EXPLORE, PLACES, View};

use super::{
    Art, BOTTOM_ROOM, CAPTION, COL, HERO_BUTTONS, LENS, MARGIN, POSTER_ASK, POSTER_H, POSTER_W,
    ROW_GAP, TILE_GROW, TILE_H, TINT, WHITE, Words, backdrop_fade, glass, grey, hero_text,
    plain_ground_seeded, plain_picture, shadow, text, tile, tile_state,
};

/// The words sit this much lower than the Movies tab's hero's: there are no buttons under
/// them.
const DOWN: f32 = 76.0;
/// The rows: the first's top, a row's title band above its tiles (room for the window
/// chooser), a row's pitch; the Folders row's tiles' height.
const ROW_TOP: f32 = 620.0;
const TILE_TOP: f32 = 62.0;
const PITCH: f32 = TILE_TOP + POSTER_H + CAPTION + ROW_GAP;
/// A row with no films to show (a line saying why instead) is only this tall.
const SHORT: f32 = TILE_TOP + 64.0 + ROW_GAP;
/// The window chooser: its height, a choice's, the room round a choice's word, its left
/// after the row's title.
const CAP_H: f32 = 46.0;
const CHOICE_H: f32 = 36.0;
const CHOICE_PAD: f32 = 18.0;
const CAP_GAP: f32 = 26.0;
/// The notices at the foot: their first baseline below the Folders' tiles.
const NOTICE_AT: f32 = 58.0;
const NOTICE_LINE: f32 = 28.0;

/// Whether a row shows posters (or their stand-ins while it loads), not a line.
fn tall(home: &Home, row: usize) -> bool {
    match home.explore.shelf(row) {
        Shelf::Loading => true,
        Shelf::Ready(e) => !e.items.is_empty(),
        Shelf::Failed(_) => false,
    }
}

/// A row's top (Popular 0, Top rated 1, Folders 2), before the page's scroll and the peek.
fn row_top(home: &Home, row: usize) -> f32 {
    // with no film to show at all (both lists refused) there is no hero: the rows go up
    let first = if (0..explore::ROWS).any(|r| tall(home, r)) {
        ROW_TOP
    } else {
        super::HERO_TOP + 40.0
    };
    (0..row.min(explore::ROWS)).fold(first, |y, r| y + if tall(home, r) { PITCH } else { SHORT })
}

/// What a row that can't be had says: its why, unless the row above said the same.
fn refusal_line(home: &Home, row: usize) -> Option<String> {
    let Shelf::Failed(e) = home.explore.shelf(row) else {
        return None;
    };
    let above = row
        .checked_sub(1)
        .map(|r| home.explore.shelf(r))
        .is_some_and(|s| *s == Shelf::Failed(*e));
    (!above).then(|| words::explore_refusal(*e))
}

/// The page's scroll for the focus on Explore: enough for the focused row's tiles (the
/// focused one grown) and its caption to end above the frame's bottom; on Folders, the
/// notices under them too.
pub fn page_scroll(home: &Home) -> f32 {
    let bottom = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, .. }) => {
            row_top(home, row) + TILE_TOP + POSTER_H * (1.0 + TILE_GROW * 0.5) + CAPTION
        }
        Focus::Explore(ExploreAt::Window) => {
            row_top(home, explore::TOP)
                + if tall(home, explore::TOP) {
                    TILE_TOP + POSTER_H * (1.0 + TILE_GROW * 0.5) + CAPTION
                } else {
                    SHORT
                }
        }
        Focus::Place(_) => {
            row_top(home, explore::ROWS) + TILE_TOP + TILE_H + NOTICE_AT + NOTICE_LINE + 12.0
        }
        Focus::Bar(_) | Focus::Hero(_) | Focus::Row { .. } => return 0.0,
    };
    (bottom - BOTTOM_ROOM * 0.5 - (VIEW_H - BOTTOM_ROOM)).max(0.0)
}

/// What an Explore film's words say: the library item's when it is one (its state among its
/// facts), else what the list carried and its fuller details once they came.
fn film_words<'a>(
    home: &'a Home,
    e: &'a ExploreItem,
    details: Option<&'a lib::Details>,
) -> Words<'a> {
    if let Some(item) = home.explore.library_item(e) {
        let mut w = Words::of(item);
        if w.ratings.is_none_or(|r| r.is_empty()) {
            w.ratings = Some(&e.ratings);
        }
        return w;
    }
    let ratings = details
        .map(|d| &d.ratings)
        .filter(|r| !r.is_empty())
        .unwrap_or(&e.ratings);
    Words {
        logo: None,
        title: e.title.clone(),
        facts: words::explore_facts(e.year, details),
        ratings: Some(ratings),
        overview: details
            .and_then(|d| d.overview.as_deref())
            .or(e.overview.as_deref())
            .filter(|o| !o.trim().is_empty()),
    }
}

fn film_backdrop(home: &Home, tmdb: Option<u64>) -> Option<PictureId> {
    home.explore.find(tmdb?)?.backdrop
}

/// The hero's backdrop over Home's background, cross-fading from the film before it
/// (`view.explore_mix`) as the Movies tab's does; all at opacity `a`.
pub fn backdrop(home: &Home, view: &View, art: Art, a: f32) -> Vec<Shape> {
    let mix = view.explore_mix.value.clamp(0.0, 1.0);
    let now = film_backdrop(home, home.explore.hero);
    let was = film_backdrop(home, view.explore_was).filter(|w| Some(*w) != now);
    let fade = |id: PictureId| backdrop_fade(art, id);
    let f = now.map_or(0.0, fade);
    let mut out = Vec::new();
    if let Some(w) = was
        && mix < 0.999
    {
        out.push(super::backdrop(w, a * fade(w) * (1.0 - mix * (1.0 - f))));
    }
    if let Some(n) = now {
        let change = if was.is_some() { mix } else { 1.0 };
        out.push(super::backdrop(n, a * f * change));
    }
    out
}

/// The Explore tab drawn into `layer` (the content, which scrolls); the layers that scroll
/// with it (the window chooser's glass, over the content).
pub fn content(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View, art: Art) -> Vec<Layer> {
    let peek = view.peek.value;
    // the hero's words, cross-fading from the film before
    let mix = view.explore_mix.value.clamp(0.0, 1.0);
    let was = view
        .explore_was
        .filter(|w| Some(*w) != home.explore.hero)
        .and_then(|t| home.explore.find(t));
    let dy = peek + DOWN;
    let mono = home.ratings_mono;
    let words_of = |e| film_words(home, e, None);
    match (was.filter(|_| mix < 0.5), home.explore.hero_item()) {
        (Some(w), _) => hero_text(
            layer,
            fonts,
            art,
            &words_of(w),
            1.0 - 2.0 * mix,
            dy,
            mono,
            2,
        ),
        (None, Some(h)) => {
            let a = if was.is_some() {
                (2.0 * mix - 1.0).min(1.0)
            } else {
                1.0
            };
            hero_text(layer, fonts, art, &words_of(h), a, dy, mono, 2);
        }
        (None, None) => {}
    }
    let focused = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, col }) if home.overlay.is_none() => Some((row, col)),
        Focus::Explore(_)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Place(_) => None,
    };
    let mut riders = Vec::new();
    for row in 0..explore::ROWS {
        let ry = row_top(home, row) + peek;
        let tw = text(
            layer,
            fonts,
            Face::Heading,
            explore::row_title(row),
            MARGIN,
            ry + 32.0,
            WHITE,
        );
        let mut note_x = MARGIN + tw + 22.0;
        if row == explore::TOP {
            let (l, end) = chooser(fonts, home, view, MARGIN + tw + CAP_GAP, ry + 22.0);
            riders.push(l);
            note_x = end + 20.0;
            let by = match home.explore.by() {
                Some(s) => crate::ratings::source_word(s),
                None => "TMDB",
            };
            let note = format!("by {by}");
            note_x += text(
                layer,
                fonts,
                Face::Small,
                &note,
                note_x,
                ry + 30.0,
                grey(1.0, 0.62),
            );
            note_x += 18.0;
        }
        if home.explore.refreshing(row) {
            text(
                layer,
                fonts,
                Face::Small,
                "Updating\u{2026}",
                note_x,
                ry + 30.0,
                grey(1.0, 0.5),
            );
        }
        let ty = ry + TILE_TOP;
        match home.explore.shelf(row) {
            Shelf::Loading => placeholders(layer, ty),
            Shelf::Failed(_) => {
                if let Some(why) = refusal_line(home, row) {
                    text(
                        layer,
                        fonts,
                        Face::Body,
                        &why,
                        MARGIN,
                        ty + 30.0,
                        grey(1.0, 0.82),
                    );
                }
            }
            Shelf::Ready(list) if list.items.is_empty() => {
                text(
                    layer,
                    fonts,
                    Face::Body,
                    "No films here yet.",
                    MARGIN,
                    ty + 30.0,
                    grey(1.0, 0.82),
                );
            }
            Shelf::Ready(list) => {
                let scroll = view.explore_rows[row].value;
                let mut last = None;
                for (col, e) in list.items.iter().enumerate() {
                    let x = MARGIN + col as f32 * COL - scroll;
                    // only the tiles on screen: their pictures alone are asked for
                    if x + POSTER_W < 0.0 || x > VIEW_W {
                        continue;
                    }
                    let f = view.tile((EXPLORE, row, col));
                    // the focused tile (or the one fading) last, over its neighbours
                    if focused == Some((row, col)) || (f > 0.01 && last.is_none()) {
                        if let Some((lc, lx)) = last.replace((col, x)) {
                            poster(
                                layer,
                                fonts,
                                art,
                                home,
                                &list.items[lc],
                                lx,
                                ty,
                                row,
                                lc,
                                view,
                            );
                        }
                        continue;
                    }
                    poster(layer, fonts, art, home, e, x, ty, row, col, view);
                }
                if let Some((lc, lx)) = last {
                    poster(
                        layer,
                        fonts,
                        art,
                        home,
                        &list.items[lc],
                        lx,
                        ty,
                        row,
                        lc,
                        view,
                    );
                }
            }
        }
    }
    // the places, every file still reached folder by folder
    let fy = row_top(home, explore::ROWS) + peek;
    let mut foot = fy - ROW_GAP;
    if !home.places.is_empty() {
        text(
            layer,
            fonts,
            Face::Heading,
            "Folders",
            MARGIN,
            fy + 32.0,
            WHITE,
        );
        let focused = match home.focus {
            Focus::Place(i) if home.overlay.is_none() => Some(i),
            Focus::Place(_)
            | Focus::Explore(_)
            | Focus::Bar(_)
            | Focus::Hero(_)
            | Focus::Row { .. } => None,
        };
        let mut last = None;
        for (i, r) in home.places.iter().enumerate() {
            let x = MARGIN + i as f32 * super::PITCH;
            let word = Home::place_word(r.kind);
            if focused == Some(i) {
                last = Some((x, word, i));
                continue;
            }
            tile(
                layer,
                fonts,
                word,
                x,
                fy + TILE_TOP,
                view.tile((PLACES, 0, i)),
            );
        }
        if let Some((x, word, i)) = last {
            tile(
                layer,
                fonts,
                word,
                x,
                fy + TILE_TOP,
                view.tile((PLACES, 0, i)),
            );
        }
        foot = fy + TILE_TOP + TILE_H;
    }
    // where TMDB's and MDBList's data shows, their notices
    for (n, notice) in [TMDB_NOTICE, MDBLIST_NOTICE].into_iter().enumerate() {
        text(
            layer,
            fonts,
            Face::Small,
            notice,
            MARGIN,
            foot + NOTICE_AT + n as f32 * NOTICE_LINE,
            grey(1.0, 0.45),
        );
    }
    riders
}

/// A row's stand-ins while its list loads: plain dim posters.
fn placeholders(layer: &mut Layer, ty: f32) {
    for col in 0..VISIBLE {
        let x = MARGIN + col as f32 * COL;
        let a = 0.10 * (1.0 - col as f32 / (VISIBLE as f32 + 2.0));
        layer
            .shapes
            .push(Shape::new(Kind::Fill, x, ty, POSTER_W, POSTER_H, 0.0).color(grey(0.6, a)));
    }
}

/// An Explore film as a plain poster (as the rows' are: no ratings on it): its picture over
/// the generated pattern, its name on the pattern until the picture is there; a library
/// film's resume bar and watched mark; under it, while focused, its name and its year (and
/// that the library has it).
#[allow(clippy::too_many_arguments)]
fn poster(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    home: &Home,
    e: &ExploreItem,
    x: f32,
    y: f32,
    row: usize,
    col: usize,
    view: &View,
) {
    let focus = view.tile((EXPLORE, row, col));
    let grow = 1.0 + TILE_GROW * focus;
    let place = plain_ground_seeded(layer, e.tmdb_id, [x, y, POSTER_W, POSTER_H], focus);
    let inner = place.0;
    let shown = match e.poster {
        Some(id) => plain_picture(layer, art, id, POSTER_ASK, place, 0.0),
        None => 0.0,
    };
    let words_a = 1.0 - shown;
    if words_a > 0.01 {
        let pad = 16.0 * grow;
        let lines = fonts.wrap(Face::Small, &e.title, inner[2] - 2.0 * pad, 3);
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
    let item = home.explore.library_item(e);
    if let Some(item) = item {
        tile_state(layer, item, inner, grow);
    }
    if focus > 0.01 {
        let left = x - POSTER_W * (grow - 1.0) * 0.5;
        let below = y + POSTER_H * (1.0 + (grow - 1.0) * 0.5) + 32.0;
        let room = 2.0 * COL - (COL - POSTER_W);
        let t = fonts.fit(Face::Label, &e.title, room);
        text(
            layer,
            fonts,
            Face::Label,
            &t,
            left + 4.0,
            below,
            grey(1.0, focus),
        );
        let year = e.year.map(|y| y.to_string());
        let detail = match (year, e.in_library.is_some()) {
            (Some(y), true) => Some(format!("{y}  \u{b7}  In your library")),
            (None, true) => Some("In your library".to_string()),
            (y, false) => y,
        };
        if let Some(d) = detail {
            let d = fonts.fit(Face::Small, &d, room);
            text(
                layer,
                fonts,
                Face::Small,
                &d,
                left + 4.0,
                below + 27.0,
                grey(1.0, 0.68 * focus),
            );
        }
    }
}

/// The window chooser at (`x`, centred on `cy`): its own layer (glass over the content) and
/// where it ends.
fn chooser(fonts: &Fonts, home: &Home, view: &View, x: f32, cy: f32) -> (Layer, f32) {
    let mut l = Layer::new();
    let inset = (CAP_H - CHOICE_H) * 0.5;
    let mut choices = [(0.0f32, 0.0f32); 4];
    let mut cx = x + inset;
    for (c, w) in choices.iter_mut().zip(lib::Window::ALL) {
        let cw = fonts.measure(Face::Label, window_word(w)) + 2.0 * CHOICE_PAD;
        *c = (cx, cw);
        cx += cw;
    }
    let total = cx + inset - x;
    let y = cy - CAP_H * 0.5;
    l.shapes.push(shadow(
        [x, y, total, CAP_H],
        CAP_H * 0.5,
        18.0,
        6.0,
        grey(0.0, 0.28),
    ));
    l.shapes
        .push(glass(x, y, total, CAP_H, CAP_H * 0.5, 0.0, TINT));
    let shown = explore::window_index(home.explore.window);
    let f = view.window_focus.value.clamp(0.0, 1.0);
    let top = y + inset;
    if let Some((sx, sw)) = choices.get(shown) {
        l.shapes.push(
            Shape::new(Kind::Fill, *sx, top, *sw, CHOICE_H, CHOICE_H * 0.5)
                .color(grey(1.0, 0.14 * (1.0 - f))),
        );
    }
    if f > 0.01 {
        let t = view.window_lens.value.clamp(0.0, 3.0);
        let i = t.floor() as usize;
        let j = (i + 1).min(3);
        let u = t - i as f32;
        let (ax, aw) = choices[i];
        let (bx, bw) = choices[j];
        let (lx, lw) = (ax + (bx - ax) * u, aw + (bw - aw) * u);
        l.shapes.push(shadow(
            [lx, top, lw, CHOICE_H],
            CHOICE_H * 0.5,
            12.0,
            3.0,
            grey(0.0, 0.25 * f),
        ));
        l.shapes
            .push(glass(lx, top, lw, CHOICE_H, CHOICE_H * 0.5, f, LENS).opacity(f));
    }
    for (n, ((cx, cw), w)) in choices.iter().zip(lib::Window::ALL).enumerate() {
        let word = window_word(w);
        let ww = fonts.measure(Face::Label, word);
        let ink = if n == shown { 1.0 } else { 0.66 + 0.2 * f };
        text(
            &mut l,
            fonts,
            Face::Label,
            word,
            (cx + (cw - ww) * 0.5).round(),
            cy + 9.0,
            grey(1.0, ink),
        );
    }
    (l, x + total)
}

/// How far below the hero's place an Explore film's screen's words sit.
const DETAIL_DOWN: f32 = 330.0;
/// Its overview's lines (there are no buttons under it).
const DETAIL_LINES: usize = 3;

/// An Explore film not in the library, on its own screen (`crate::explore::ExploreDetail`):
/// the look of a film's screen (its backdrop, its title, facts and ratings, its overview)
/// with no Play and no Options, marked "Not in your library"; who it is by and with once its
/// details came; the notices of the data shown.
pub fn detail_layers(fonts: &Fonts, home: &Home, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.explore_detail else {
        return Vec::new();
    };
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let w = film_words(home, &v.item, v.details.as_deref());
    hero_text(
        &mut l,
        fonts,
        art,
        &w,
        1.0,
        DETAIL_DOWN,
        home.ratings_mono,
        DETAIL_LINES,
    );
    // under the overview's last line: who it is by and with, or why that can't be had
    let lines = w.overview.map_or(0, |o| {
        fonts
            .wrap(Face::Body, o, super::OVERVIEW_W, DETAIL_LINES)
            .len()
    });
    let base = super::HERO_OVERVIEW + DETAIL_DOWN + lines as f32 * super::OVERVIEW_LINE + 14.0;
    let people = v.details.as_deref().and_then(words::explore_people);
    let why = v.failed.map(words::explore_refusal);
    if let Some(p) = people.or(why) {
        let p = fonts.fit(Face::Body, &p, 1500.0);
        text(&mut l, fonts, Face::Body, &p, MARGIN, base, grey(1.0, 0.62));
    }
    let y = (base + 30.0).max(HERO_BUTTONS + DETAIL_DOWN);
    // where the buttons would be: what it is, in a small dark capsule
    let word = "Not in your library";
    let ww = fonts.measure(Face::Label, word) + 48.0;
    let h = 52.0;
    l.shapes
        .push(Shape::new(Kind::Fill, MARGIN, y, ww, h, h * 0.5).color(grey(0.0, 0.5)));
    text(
        &mut l,
        fonts,
        Face::Label,
        word,
        MARGIN + 24.0,
        y + h * 0.5 + 9.0,
        grey(1.0, 0.9),
    );
    // the notices of the data shown, at the foot
    let notice = format!("{TMDB_NOTICE}  {MDBLIST_NOTICE}.");
    let nw = fonts.measure(Face::Small, &notice);
    text(
        &mut l,
        fonts,
        Face::Small,
        &notice,
        (VIEW_W - MARGIN - nw).max(MARGIN),
        VIEW_H - 40.0,
        grey(1.0, 0.45),
    );
    vec![l]
}
