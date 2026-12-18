// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Explore tab on the 1080p frame (`crate::explore`), laid out as the Movies and TV tabs
//! are: just under the quad-bar (the top-left bar: Search, Movies, TV, Explore), at a fixed
//! place, the switch between its halves, **Movies** and **TV** (a small glass capsule, the
//! half shown on a faint fill, a lens of brighter glass while it has the focus); the page
//! under it fades out before reaching it as it rises; over the hero title's backdrop its words (logo or title, facts and ratings,
//! overview) and the hero's Play and Details (Play dimmed for a title the library hasn't),
//! the cluster low while the rows peek and up with them as the Movies tab's; then two rows
//! of plain posters, **Popular** and **Top rated**, the second with its window chooser at
//! its title (a capsule as the switch) and a note of the score it is ordered by. A list
//! loading shows placeholders; one that can't be had a line saying what to do. A title not
//! in the library has a screen of its own ([`detail_layers`]).

use tern_api::library::{self as lib, ExploreItem, Kind as Of, PictureId};

use crate::explore::{self, HALVES, Shelf, half_word, window_word};
use crate::home::{ExploreAt, Focus, Home, VISIBLE};
use crate::library::words;
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts};
use crate::view::{EXPLORE, View};

use super::{
    Art, BOTTOM_ROOM, BUTTON_H, CAPTION, COL, DIMMED, HERO_BUTTONS, LENS, MARGIN, POSTER_ASK,
    POSTER_H, POSTER_W, ROW_GAP, TILE_GROW, TINT, WHITE, Words, below_alpha, button_ink, dim_since,
    glass, grey, hero_buttons, hero_text, plain_ground_seeded, plain_picture, play_word, shadow,
    text, tile_state,
};

/// The switch's top: a small gap under the quad-bar (whose glass ends at 120), just wider
/// than the reach at which two glasses bend each other (`crate::levels::TOUCH`), so it costs
/// no capture of its own. It stays there, whatever has the focus.
const SWITCH_TOP: f32 = 146.0;
/// Where the page fades out as it rises (`crate::scene::Layer::fade`): fully hidden at the
/// switch's foot, so nothing of it runs under the switch.
pub const PAGE_FADE: (f32, f32) = (SWITCH_TOP + CAP_H, SWITCH_TOP + CAP_H + 44.0);
/// The key the switch's layer holds while the half changes (`crate::scene::Layer::hold`).
const SWITCH_HOLD: u8 = 1;
/// The rows: the first's top, a row's title band above its tiles (room for the window
/// chooser), a row's pitch.
const ROW_TOP: f32 = 620.0;
const TILE_TOP: f32 = 62.0;
const PITCH: f32 = TILE_TOP + POSTER_H + CAPTION + ROW_GAP;
/// A row with no titles to show (a line saying why instead) is only this tall.
const SHORT: f32 = TILE_TOP + 64.0 + ROW_GAP;
/// A capsule (the switch, the window chooser): its height, a choice's, the room round a
/// choice's word; the chooser's left after the row's title.
const CAP_H: f32 = 46.0;
const CHOICE_H: f32 = 36.0;
const CHOICE_PAD: f32 = 18.0;
pub(super) const CAP_GAP: f32 = 26.0;

/// Whether no row shows posters (both lists refused or empty): no hero, the rows go up,
/// nothing peeks.
pub fn bare(home: &Home) -> bool {
    !(0..explore::ROWS).any(|r| tall(home, r))
}

/// Whether a row shows posters (or their stand-ins while it loads), not a line.
fn tall(home: &Home, row: usize) -> bool {
    match home.explore.shelf(row) {
        Shelf::Loading => true,
        Shelf::Ready(e) => !e.items.is_empty(),
        Shelf::Failed(_) => false,
    }
}

/// A row's top (Popular 0, Top rated 1), before the page's scroll and the peek.
fn row_top(home: &Home, row: usize) -> f32 {
    // with no title to show at all (both lists refused) there is no hero: the rows go up
    let first = if bare(home) {
        super::HERO_TOP + 40.0
    } else {
        ROW_TOP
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
    (!above).then(|| words::explore_refusal(home.explore.kind(), *e))
}

/// The page's scroll for the focus on Explore: none on the switch and the hero; on a row,
/// enough for its tiles (the focused one grown) and its caption to end above the frame's
/// bottom.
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
        Focus::Explore(ExploreAt::Switch)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Window
        | Focus::Search => {
            return 0.0;
        }
    };
    (bottom - BOTTOM_ROOM * 0.5 - (VIEW_H - BOTTOM_ROOM)).max(0.0)
}

/// What an Explore title's words say: the library item's when it is one (its state among its
/// facts), else what the list carried and its fuller details once they came.
fn title_words<'a>(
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
        facts: words::explore_facts(e.kind, e.year, details),
        ratings: Some(ratings),
        overview: details
            .and_then(|d| d.overview.as_deref())
            .or(e.overview.as_deref())
            .filter(|o| !o.trim().is_empty()),
    }
}

/// A hero title's backdrop: its half's and TMDB id's.
fn title_backdrop(home: &Home, hero: Option<(usize, u64)>) -> Option<PictureId> {
    let (half, tmdb) = hero?;
    home.explore.find_in(half, tmdb)?.backdrop
}

/// The hero's backdrop over Home's background, cross-fading from the title before it
/// (`view.explore_mix`) as the Movies tab's does; all at opacity `a`; the next hero's asked
/// ahead, unseen.
pub fn backdrop(home: &Home, view: &View, art: Art, a: f32) -> Vec<Shape> {
    let mix = view.explore_mix.value.clamp(0.0, 1.0);
    let hero = home
        .explore
        .shown_half()
        .hero
        .map(|t| (home.explore.half, t));
    let now = title_backdrop(home, hero);
    let mem = &view.backdrops[crate::view::EXPLORE_BACKDROP];
    let mut out = super::follow_backdrop(mem, art, now, mix, a);
    // the next hero's asked ahead, unseen
    let h = home.explore.half;
    if let Some(id) = title_backdrop(home, home.upcoming_explore_hero(h).map(|t| (h, t))) {
        out.push(super::backdrop(id, 0.0));
    }
    out
}

/// The hero: the shown title's words, cross-fading from the one before (of the same half),
/// and its buttons, Play dimmed for a title the library hasn't; `dy` below its place.
fn hero(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View, art: Art, dy: f32) {
    let Some(h) = home.explore.hero_item() else {
        return;
    };
    let mix = view.explore_mix.value.clamp(0.0, 1.0);
    let was = view
        .explore_was
        .filter(|(half, t)| *half == home.explore.half && Some(*t) != Some(h.tmdb_id))
        .and_then(|(_, t)| home.explore.find(t));
    let mono = home.ratings_mono;
    let words_of = |e| title_words(home, e, None);
    match was.filter(|_| mix < 0.5) {
        Some(w) => hero_text(
            layer,
            fonts,
            art,
            &words_of(w),
            1.0 - 2.0 * mix,
            dy,
            mono,
            2,
        ),
        None => {
            let a = if was.is_some() {
                (2.0 * mix - 1.0).min(1.0)
            } else {
                1.0
            };
            hero_text(layer, fonts, art, &words_of(h), a, dy, mono, 2);
        }
    }
    let play = play_word(home.explore.library_item(h));
    hero_buttons(layer, fonts, view, play, h.in_library.is_some(), dy);
}

/// The switch between the halves, just under the quad-bar at a fixed place: its own layer
/// (glass over the page, held while the half changes, so it stays as it is).
pub fn switch(fonts: &Fonts, home: &Home, view: &View) -> Layer {
    let words = HALVES.map(half_word);
    let mut l = capsule(
        fonts,
        &words,
        home.explore.half,
        view.switch_lens.value,
        view.switch_focus.value,
        switch_left(fonts),
        SWITCH_TOP + CAP_H * 0.5,
    )
    .0;
    l.hold = SWITCH_HOLD;
    l
}

/// The switch's left: its middle under the quad-bar's resting glass's middle (the bar as it
/// is with nothing in it focused), so it stays put as the bar's items open and close.
pub fn switch_left(fonts: &Fonts) -> f32 {
    let (x, w) = super::quad_rest();
    x + w * 0.5 - capsule_width(fonts, &HALVES.map(half_word)) * 0.5
}

/// A capsule's width for its `words`.
fn capsule_width(fonts: &Fonts, words: &[&str]) -> f32 {
    let choices: f32 = words
        .iter()
        .map(|w| fonts.measure(Face::Label, w) + 2.0 * CHOICE_PAD)
        .sum();
    choices + (CAP_H - CHOICE_H)
}

/// The Explore tab drawn into `layer` (the content, which scrolls); the layers that scroll
/// with it (the window chooser: glass over the content). The switch is apart ([`switch`]).
pub fn content(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View, art: Art) -> Vec<Layer> {
    let peek = view.peek.value;
    let half = home.explore.half.min(1);
    let mut riders = Vec::new();
    // the hero sits just above the rows, and moves up with them
    hero(layer, fonts, home, view, art, peek);
    let focused = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, col }) if home.overlay.is_none() => Some((row, col)),
        Focus::Explore(_)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Window
        | Focus::Search => None,
    };
    // the row the page is at: the focused one (Top rated's with its chooser), else the first
    let anchor = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, .. }) => row,
        Focus::Explore(ExploreAt::Window) => explore::TOP,
        Focus::Explore(ExploreAt::Switch)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Window
        | Focus::Search => 0,
    };
    for row in 0..explore::ROWS {
        let ry = row_top(home, row) + peek;
        // a row below it shows only as it comes up whole, as on Movies
        let a = if row > anchor {
            let h = if tall(home, row) {
                TILE_TOP + POSTER_H
            } else {
                SHORT
            };
            below_alpha(ry - view.page.value + h)
        } else {
            1.0
        };
        if a <= 0.0 {
            continue;
        }
        let (shapes0, glyphs0) = (layer.shapes.len(), layer.glyphs.len());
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
            let (mut l, end) = chooser(fonts, home, view, MARGIN + tw + CAP_GAP, ry + 22.0);
            l.fade = Some(PAGE_FADE);
            l.alpha *= a;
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
                let none = match home.explore.kind() {
                    Of::Films => "No films here yet.",
                    Of::Shows => "No shows here yet.",
                };
                text(
                    layer,
                    fonts,
                    Face::Body,
                    none,
                    MARGIN,
                    ty + 30.0,
                    grey(1.0, 0.82),
                );
            }
            Shelf::Ready(list) => {
                let scroll = view.explore_rows[half][row].value;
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
        if a < 1.0 {
            dim_since(layer, shapes0, glyphs0, a);
        }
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

/// The window chooser of the half shown at (`x`, centred on `cy`): its own layer (glass
/// over the content) and where it ends.
fn chooser(fonts: &Fonts, home: &Home, view: &View, x: f32, cy: f32) -> (Layer, f32) {
    let half = home.explore.half.min(1);
    let words = lib::Window::ALL.map(window_word);
    capsule(
        fonts,
        &words,
        explore::window_index(home.explore.window()),
        view.window_lens[half].value,
        view.window_focus.value,
        x,
        cy,
    )
}

/// A capsule of choices at (`x`, centred on `cy`), `words` left to right, the one `shown`
/// on a faint fill; while it has the focus (`focus`, 0 to 1) a lens of brighter glass at
/// `lens` (a choice's index, gliding between them). Its own layer and where it ends.
pub(super) fn capsule(
    fonts: &Fonts,
    words: &[&str],
    shown: usize,
    lens: f32,
    focus: f32,
    x: f32,
    cy: f32,
) -> (Layer, f32) {
    let mut l = Layer::new();
    let inset = (CAP_H - CHOICE_H) * 0.5;
    let mut choices = Vec::with_capacity(words.len());
    let mut cx = x + inset;
    for w in words {
        let cw = fonts.measure(Face::Label, w) + 2.0 * CHOICE_PAD;
        choices.push((cx, cw));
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
    let f = focus.clamp(0.0, 1.0);
    let top = y + inset;
    if let Some((sx, sw)) = choices.get(shown) {
        l.shapes.push(
            Shape::new(Kind::Fill, *sx, top, *sw, CHOICE_H, CHOICE_H * 0.5)
                .color(grey(1.0, 0.14 * (1.0 - f))),
        );
    }
    let last = choices.len().saturating_sub(1);
    if f > 0.01 && !choices.is_empty() {
        let t = lens.clamp(0.0, last as f32);
        let i = t.floor() as usize;
        let j = (i + 1).min(last);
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
    for (n, ((cx, cw), word)) in choices.iter().zip(words).enumerate() {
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

/// How far below the hero's place an Explore title's screen's words sit.
const DETAIL_DOWN: f32 = 330.0;
/// Its overview's lines (Request and the line under it below them).
const DETAIL_LINES: usize = 3;

/// An Explore title not in the library, on its own screen (`crate::explore::ExploreDetail`):
/// the look of a film's screen (its backdrop, its title, facts and ratings, its overview)
/// with Request where Play would be (`crate::requests`: the line under it says how the
/// request stands) and no Options, marked "Not in your library"; who it is by and with once its
/// details came (a show's creators). A show's facts: its
/// seasons, its years ("2019–2023", "2019–" while it runs), its genres.
pub fn detail_layers(fonts: &Fonts, home: &Home, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.explore_detail else {
        return Vec::new();
    };
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let w = title_words(home, &v.item, v.details.as_deref());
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
    let people = v
        .details
        .as_deref()
        .and_then(|d| words::explore_people(v.item.kind, d));
    let why = v.failed.map(|e| words::explore_refusal(v.item.kind, e));
    if let Some(p) = people.or(why) {
        let p = fonts.fit(Face::Body, &p, 1500.0);
        text(&mut l, fonts, Face::Body, &p, MARGIN, base, grey(1.0, 0.62));
    }
    let y = (base + 30.0).max(HERO_BUTTONS + DETAIL_DOWN);
    // where Play would be: Request, the screen's one button (focused), what it is beside it,
    // the request's state on the line under them
    let b = home.requests.button(v.item.kind, v.item.tmdb_id);
    let ink = if b.active { 1.0 } else { DIMMED };
    // a show Sonarr has, some seasons of it not all there: Request more beside its state,
    // the focused one
    let more = home.requests.more(v.item.kind, v.item.tmdb_id);
    let bw = button_ink(
        &mut l,
        fonts,
        None,
        &b.label,
        MARGIN,
        y,
        if more { 0.0 } else { 1.0 },
        ink,
    );
    let mut chip_x = MARGIN + bw + 22.0;
    let mut menu_x = MARGIN;
    if more {
        menu_x = chip_x;
        let mw = button_ink(&mut l, fonts, None, REQUEST_MORE, chip_x, y, 1.0, 1.0);
        chip_x += mw + 22.0;
    }
    let word = "Not in your library";
    let ww = fonts.measure(Face::Label, word) + 48.0;
    let h = 52.0;
    let (cx, cy) = (chip_x, y + (BUTTON_H - h) * 0.5);
    l.shapes
        .push(Shape::new(Kind::Fill, cx, cy, ww, h, h * 0.5).color(grey(0.0, 0.5)));
    text(
        &mut l,
        fonts,
        Face::Label,
        word,
        cx + 24.0,
        cy + h * 0.5 + 9.0,
        grey(1.0, 0.9),
    );
    let hint = fonts.fit(Face::Body, &b.hint, 1500.0);
    text(
        &mut l,
        fonts,
        Face::Body,
        &hint,
        MARGIN,
        y + BUTTON_H + 40.0,
        grey(1.0, 0.72),
    );
    let mut out = vec![l];
    // the seasons to request, over the words above the buttons
    if let Some(p) = &home.requests.pick {
        let (_, h) = super::detail::seasons_size(fonts, p);
        out.push(super::detail::seasons_menu(
            fonts,
            p,
            menu_x,
            y - 16.0 - h,
            a,
        ));
    }
    out
}

/// The button of a show with seasons not all there.
pub(super) const REQUEST_MORE: &str = "Request more";
