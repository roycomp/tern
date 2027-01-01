// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Where everything goes: Home and its view made into a [`Scene`], on the 1080p frame
//! (docs/ui/design.md). Top to bottom: the bar (Search, Movies, TV, Explore at the left; Settings and
//! Power at the right), then the tab: on Movies and TV the hero (an item's title, its details,
//! Play and Details) and the library's rows of tiles, or what the shelf waits for; on Search
//! a pane, on Explore the places. A collection's view is a page as Movies', with one row and no
//! bars. A shelf's full list (`full`) or the folder browser
//! (`browser`) in place of the tab when open. Over them the Power menu, Settings, a message.
//! While a file plays only the player (`player`: its overlay, a list, the thin bar, what an
//! episode offers) and messages, over the video.
//!
//! The content scrolls under the bar's band, fading out before it reaches the bar, so the
//! glass of the bar only ever has the background beneath it (the background is blurred once,
//! ADR-0012's measured budget for glass over a still backdrop).

use std::time::Duration;

use tern_api::plane::Transfer;

use tern_api::library::{self as lib, Kind as Shelf, PictureId};

use crate::busy::Ring;
use crate::home::{
    COLLECTION, Content, ExploreAt, Focus, HeroButton, Home, Item, LEAD_WINDOW, Overlay, PowerItem,
    ROWS, ShelfState, Tab,
};
use crate::library::words;
use crate::pictures::Pictures;
use crate::scene::{Backdrop, Fit, GlyphQuad, Kind, Layer, PicKey, Scene, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts, Icon, IconSize};
use crate::versions::PickerAt;
use crate::view::{Morph, TitleScreen, View};

pub(crate) use overview::Overviews;
use overview::{Opened, Overview};

/// The frame's side margins (inside a TV's overscan-safe area).
pub const MARGIN: f32 = 96.0;
/// The bar: its band's top, its items' height.
const BAR_TOP: f32 = 40.0;
const ITEM: f32 = 64.0;
const BAR_PAD: f32 = 8.0;
const ITEM_GAP: f32 = 6.0;
/// An item's word after its icon, focused.
const WORD_AT: f32 = 56.0;
const WORD_END: f32 = 26.0;
/// The content fades out between these, under the bar.
const FADE: (f32, f32) = (132.0, 176.0);
/// The hero.
const HERO_TOP: f32 = 196.0;
const BUTTON_H: f32 = 64.0;
/// How much bigger a button's bubble is with the focus on it, its icon and word with it
/// (the user, 2026-12-28: "about 10% bigger than it is").
pub(crate) const BUTTON_GROW: f32 = 0.10;
/// Between two bubbles of a row at rest: with the longest word grown ("In Radarr, not
/// monitored") at least 8 pixels stay clear.
pub(crate) const BUTTON_GAP: f32 = 28.0;
/// The hero's place for its title's logo (fitted inside, at its bottom left), its text
/// title's baseline instead, its facts', its overview's two lines', its buttons' top.
const LOGO: [f32; 4] = [MARGIN, 214.0, 640.0, 160.0];
const HERO_TITLE: f32 = 356.0;
const HERO_FACTS: f32 = 420.0;
const HERO_OVERVIEW: f32 = 462.0;
const OVERVIEW_LINE: f32 = 34.0;
const OVERVIEW_W: f32 = 1040.0;
/// The facts line's room, ratings included.
const FACTS_W: f32 = 1500.0;
const HERO_BUTTONS: f32 = 522.0;
/// The hero's backdrop: darkened toward the bottom (the rows); for the words, by the shade
/// ([`shade`]).
const BACKDROP_FOOT: f32 = 0.55;
/// The library's rows: the first's top; a column (a poster and the gap after it), a
/// poster, a wide tile (two columns, 16:9: the TV's Resume); a row's title band above its
/// tiles, the room under a row of posters (for the focused one's caption, where it has one:
/// the full list's), and between rows.
const ROW_TOP: f32 = 620.0;
pub const COL: f32 = 250.0;
pub const POSTER_W: f32 = 224.0;
pub const POSTER_H: f32 = 336.0;
pub const WIDE_W: f32 = 2.0 * COL - (COL - POSTER_W);
pub const WIDE_H: f32 = 267.0;
const TILE_TOP: f32 = 50.0;
const CAPTION: f32 = 62.0;
const ROW_GAP: f32 = 18.0;
/// How much lower than their title's band the posters of Home's rows sit once their row is up
/// ([`tile_drop`]), for the focused one, grown, to be clear of the title: taken from the room
/// under them, which no caption uses there; nothing else moves (the user, 2026-12-30: "only
/// move the poster row down, keep everything else where it is").
const TILE_DROP: f32 = 18.0;
/// The folder browser's and Explore's tiles (16:9, no artwork) and their pitch.
const TILE_W: f32 = 320.0;
const TILE_H: f32 = 180.0;
pub const PITCH: f32 = TILE_W + 28.0;
/// The page scrolls so the focused row's tiles end this far above the frame's bottom; what is
/// written under a focused one may use half of it.
const BOTTOM_ROOM: f32 = 48.0;
/// The focused tile grows by this much.
pub(crate) const TILE_GROW: f32 = 0.08;
/// The tag under a poster of TV's Continue, its episode's number ([`tag_under`]): the room
/// between the two at rest, and its height.
const TAG_GAP: f32 = 8.0;
const TAG_H: f32 = 30.0;
/// How far below its foot at rest a focused poster reaches with its tag, both grown about the
/// poster's middle.
const TAG_FOOT: f32 = (POSTER_H * 0.5 + TAG_GAP + TAG_H) * (1.0 + TILE_GROW) - POSTER_H * 0.5;
// the tag moves nothing else: where `page_scroll` puts a row, a focused poster's tag, grown,
// ends at `VIEW_H - BOTTOM_ROOM * 0.5` at the lowest, the half room a caption has in the full
// list, Search and Explore; and above the next row's title
const _: () = assert!(TILE_DROP + TAG_FOOT <= CAPTION + POSTER_H * TILE_GROW * 0.5);
const _: () = assert!(TILE_DROP + TAG_FOOT < CAPTION + ROW_GAP);

/// Corner sizes: superellipse corners look smaller than circular ones of the same size.
const R_PILL: f32 = 1.0; // times half the height: a capsule
const R_TILE: f32 = 34.0;
const R_PANE: f32 = 56.0;

const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
/// The glass's own tint: a faint cool white.
const TINT: [f32; 4] = [0.86, 0.91, 1.0, 0.10];
/// A focused piece of glass: lighter.
const LENS: [f32; 4] = [1.0, 1.0, 1.0, 0.20];

fn scale(c: [f32; 4], a: f32) -> [f32; 4] {
    let a = a.clamp(0.0, 1.0);
    [c[0] * a, c[1] * a, c[2] * a, c[3] * a]
}

fn grey(v: f32, a: f32) -> [f32; 4] {
    scale([v, v, v, 1.0], a)
}

// Every text drawn, for the tests to read what a frame says (a password never among it).
#[cfg(test)]
thread_local! {
    pub(crate) static SAID: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Text at `x`, its baseline at `y`; its width. Glyphs land on whole pixels.
pub(crate) fn text(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    x: f32,
    y: f32,
    color: [f32; 4],
) -> f32 {
    text_until(layer, fonts, face, s, x, y, color, f32::MAX)
}

/// As [`text`], each glyph faded out as it nears `right` (a word in a widening pill).
#[allow(clippy::too_many_arguments)]
fn text_until(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    x: f32,
    y: f32,
    color: [f32; 4],
    right: f32,
) -> f32 {
    #[cfg(test)]
    SAID.with(|said| said.borrow_mut().push(s.to_string()));
    let near = |_, end: f32| ((right - end) / 10.0 + 1.0).clamp(0.0, 1.0);
    letters(layer, fonts, face, s, x, y, color, near)
}

/// As [`text`], each letter at its own part of the ink, by its place in `s`.
#[allow(clippy::too_many_arguments)]
fn text_inked(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    x: f32,
    y: f32,
    color: [f32; 4],
    ink: impl Fn(usize) -> f32,
) {
    let before = layer.glyphs.len();
    letters(layer, fonts, face, s, x, y, color, |k, _| ink(k));
    // (what nothing shows of isn't said)
    if cfg!(test) && layer.glyphs.len() > before {
        #[cfg(test)]
        SAID.with(|said| said.borrow_mut().push(s.to_string()));
    }
}

/// The letters of `s` from `x`, their baseline at `y`, each at `ink` of its place in `s` and of
/// where its glyph ends; their width.
#[allow(clippy::too_many_arguments)]
fn letters(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    x: f32,
    y: f32,
    color: [f32; 4],
    ink: impl Fn(usize, f32) -> f32,
) -> f32 {
    let mut pen = x;
    let base = y.round();
    let mut prev: Option<char> = None;
    for (k, c) in s.chars().enumerate() {
        let Some(g) = fonts.glyph(face, c) else {
            continue;
        };
        if let Some(p) = prev {
            pen += fonts.kern(face, p, c);
        }
        prev = Some(c);
        if g.atlas[2] > 0 {
            let gx = (pen + g.left as f32).round();
            let gr = gx + g.atlas[2] as f32;
            let a = ink(k, gr);
            if a > 0.0 {
                layer.glyphs.push(GlyphQuad {
                    x: gx,
                    y: base + g.top as f32,
                    w: g.atlas[2] as f32,
                    h: g.atlas[3] as f32,
                    atlas: g.atlas,
                    color: scale(color, a),
                });
            }
        }
        pen += g.advance;
    }
    pen - x
}

fn centred(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    cx: f32,
    y: f32,
    color: [f32; 4],
) {
    let w = fonts.measure(face, s);
    text(layer, fonts, face, s, (cx - w * 0.5).round(), y, color);
}

fn glass(x: f32, y: f32, w: f32, h: f32, r: f32, focus: f32, tint: [f32; 4]) -> Shape {
    Shape::new(Kind::Glass, x, y, w, h, r)
        .params(focus, 0.0)
        .color(tint)
}

/// A soft shadow under a shape (`[x, y, w, h]`, corner `r`): `spread` pixels of blur, `drop`
/// pixels down.
fn shadow(rect: [f32; 4], r: f32, spread: f32, drop: f32, color: [f32; 4]) -> Shape {
    let [x, y, w, h] = rect;
    Shape::new(
        Kind::Shadow,
        x - spread,
        y - spread + drop,
        w + 2.0 * spread,
        h + 2.0 * spread,
        r,
    )
    .params(spread, 0.0)
    .color(color)
}

/// An icon centred on (`cx`, `cy`), in its regular or fill weight; it lands on whole
/// pixels, as text does.
#[allow(clippy::too_many_arguments)]
pub(crate) fn icon(
    layer: &mut Layer,
    fonts: &Fonts,
    icon: Icon,
    fill: bool,
    size: IconSize,
    cx: f32,
    cy: f32,
    color: [f32; 4],
) {
    let Some(g) = fonts.icon(icon, fill, size) else {
        return;
    };
    if g.atlas[2] == 0 || color[3] <= 0.0 {
        return;
    }
    let half = size.px() * 0.5;
    layer.glyphs.push(GlyphQuad {
        x: (cx - half + g.left as f32).round(),
        y: (cy + half).round() + g.top as f32,
        w: g.atlas[2] as f32,
        h: g.atlas[3] as f32,
        atlas: g.atlas,
        color,
    });
}

fn item_icon(item: Item) -> Icon {
    match item {
        Item::Search => Icon::Search,
        Item::Movies => Icon::Movies,
        Item::Tv => Icon::Tv,
        Item::Explore => Icon::Explore,
        Item::Settings => Icon::Settings,
        Item::Power => Icon::Power,
    }
}

/// A library tile's size: a poster, or a wide tile of `span` columns.
pub fn tile_size(span: usize) -> (f32, f32) {
    if span > 1 {
        (WIDE_W, WIDE_H)
    } else {
        (POSTER_W, POSTER_H)
    }
}

/// The room under a row's tiles: a poster's caption (a wide tile has its words on it).
fn under(span: usize) -> f32 {
    if span > 1 { ROW_GAP } else { CAPTION }
}

/// Each row's top, the first at [`ROW_TOP`]: a row is as tall as its tiles.
pub fn row_tops(rows: &[crate::home::Row]) -> Vec<f32> {
    let mut y = ROW_TOP;
    rows.iter()
        .map(|r| {
            let top = y;
            y += TILE_TOP + tile_size(r.span).1 + under(r.span) + ROW_GAP;
            top
        })
        .collect()
}

/// The page's scroll for the focus: none on the bar and the hero; on a row, enough for its
/// tiles (the focused one grown) and the room under them to end [`BOTTOM_ROOM`] above the
/// bottom, half of it for what is written in that room (TV's Continue's tag).
pub fn page_scroll(home: &Home) -> f32 {
    // the window chooser at "Top rated"'s title: as its row
    let at = match home.focus {
        Focus::Window => home.top_row().map(|row| Focus::Row { row, col: 0 }),
        Focus::Row { .. } | Focus::Bar(_) | Focus::Hero(_) | Focus::Explore(_) | Focus::Search => {
            Some(home.focus)
        }
    };
    match at.unwrap_or(home.focus) {
        Focus::Row { row, .. } if home.tab.shelf().is_some() => {
            let Some(c) = home.shown() else {
                return 0.0;
            };
            let tops = row_tops(&c.rows);
            let (Some(top), Some(r)) = (tops.get(row), c.rows.get(row)) else {
                return 0.0;
            };
            let h = tile_size(r.span).1;
            let bottom =
                top + TILE_TOP + h * (1.0 + TILE_GROW * 0.5) + under(r.span) - BOTTOM_ROOM * 0.5;
            (bottom - (VIEW_H - BOTTOM_ROOM)).max(0.0)
        }
        Focus::Explore(_) => explore::page_scroll(home),
        Focus::Row { .. } | Focus::Window | Focus::Bar(_) | Focus::Hero(_) | Focus::Search => 0.0,
    }
}

/// A title's hero opened from the tile the tab's hero followed (a film of Movies' Recently
/// added, `crate::view::Morph::SlideIn`; a series of any of TV's rows; an Explore poster's
/// film, or its title not in the library) coming down to its place, or (Back, `SlideOut`) going back up into the tab: how
/// far it has come (0: the tab with the focus on the row, as it was; 1: the title's hero).
/// The hero's cluster (already the title's: the hero follows the tile the focus rests on)
/// moves as Up moves it, on Up's own springs (`View::peek`, `View::page`, which the view
/// holds where Up leaves them while the title's hero shows), the rows with it and on down
/// out of the frame ([`ROWS_AWAY`], at this pace), the bars and Explore's switch fading;
/// nothing comes in from out of the frame and nothing else cross-fades (the backdrop is the
/// title's all along). None while nothing slides.
pub(crate) fn film_slide(view: &View) -> Option<f32> {
    view.slide_way.map(|_| view.slid()).filter(|s| *s < 1.0)
}

/// How far below its place (the hero's, [`ROWS_PEEK`] down) the cluster of a title's hero
/// that slides is: where the tab's hero is, on its springs.
fn slide_drop(view: &View, slides: bool) -> f32 {
    if slides {
        view.peek.value - view.page.value - ROWS_PEEK
    } else {
        0.0
    }
}

/// How much of its overview the hero of a title's own screen shows: the two lines of the tab's
/// hero whose Details opened it, else the whole, coming with it as it slides.
fn summary(view: &View, from_hero: bool, slides: bool) -> f32 {
    match (from_hero, slides) {
        (true, _) => 0.0,
        (false, true) => view.slid(),
        (false, false) => 1.0,
    }
}

/// How much further than peeking the rows go as a title's hero that slides comes down: their
/// peeking fifth, and their title above it, out of the frame.
pub(crate) const ROWS_AWAY: f32 = (TILE_TOP + POSTER_H) * 0.2 + 60.0;

/// How far the rows sit below their place while the focus is above them: only their top
/// fifth shows at the bottom of the screen.
pub const ROWS_PEEK: f32 = VIEW_H - (TILE_TOP + POSTER_H) * 0.2 - ROW_TOP;

/// How much lower the rows' posters sit than their titles' band now: [`TILE_DROP`] on a row,
/// coming in as the rows rise, none of it while they peek (as much of the posters shows then
/// as their band leaves).
fn tile_drop(view: &View) -> f32 {
    TILE_DROP * (1.0 - view.peek.value / ROWS_PEEK).clamp(0.0, 1.0)
}

/// The rows' drop for the focus (`crate::view`): none on a row, [`ROWS_PEEK`] above them
/// (the bar, the hero, Explore's switch; not on an Explore page with no title to show).
pub fn rows_peek(home: &Home) -> f32 {
    match home.focus {
        Focus::Row { .. }
        | Focus::Window
        | Focus::Explore(ExploreAt::Tile { .. } | ExploreAt::Window)
        | Focus::Search => 0.0,
        // a bare Explore page (no title to show) doesn't peek
        Focus::Bar(_) | Focus::Explore(ExploreAt::Switch)
            if home.tab == Tab::Explore && explore::bare(home) =>
        {
            0.0
        }
        Focus::Bar(_) | Focus::Hero(_) | Focus::Explore(ExploreAt::Switch) => ROWS_PEEK,
    }
}

/// An episode's item as its series' tile: the series' name alone, no state of the episode.
fn series_face(item: &lib::Item) -> lib::Item {
    let mut face = item.clone();
    if let lib::Title::Episode { show, .. } = &item.title {
        face.title = lib::Title::Episode {
            show: show.clone(),
            season: None,
            episodes: Vec::new(),
            hint: None,
            aired: None,
        };
        face.details = None;
        face.state = lib::UserState::default();
    }
    face
}

/// A thin dark haze round a progress bar at `rect`, for it to read on a bright picture.
fn bar_haze(layer: &mut Layer, rect: [f32; 4]) {
    let [x, y, w, h] = rect;
    layer.shapes.push(shadow(
        [x - 1.0, y - 1.0, w + 2.0, h + 2.0],
        h * 0.5 + 1.0,
        5.0,
        0.0,
        grey(0.0, 0.75),
    ));
    layer.shapes.push(
        Shape::new(
            Kind::Fill,
            x - 1.5,
            y - 1.5,
            w + 3.0,
            h + 3.0,
            h * 0.5 + 1.5,
        )
        .color(grey(0.0, 0.55)),
    );
}

/// Watched: a green tick in the upper right corner of a picture whose top right is
/// (`right`, `top`), on a small dark haze.
pub(crate) fn tick(layer: &mut Layer, right: f32, top: f32) {
    const GREEN: [f32; 4] = [0.25, 0.86, 0.42, 1.0];
    let (x, y) = (right - 40.0, top + 12.0);
    layer.shapes.push(shadow(
        [x - 4.0, y - 4.0, 34.0, 30.0],
        15.0,
        8.0,
        0.0,
        grey(0.0, 0.7),
    ));
    // two strokes of round dots: down to the elbow, then up to the right
    let strokes = [((2.0, 12.0), (9.0, 19.0)), ((9.0, 19.0), (24.0, 3.0))];
    for ((ax, ay), (bx, by)) in strokes {
        let len = f32::hypot(bx - ax, by - ay);
        let steps = (len / 1.5).ceil() as usize;
        for n in 0..=steps {
            let u = n as f32 / steps as f32;
            let (px, py) = (ax + (bx - ax) * u, ay + (by - ay) * u);
            layer.shapes.push(
                Shape::new(Kind::Fill, x + px - 2.5, y + py - 2.5, 5.0, 5.0, 2.5).color(GREEN),
            );
        }
    }
}

/// The room between what is in progress and a row's own tiles.
const LEAD_GAP: f32 = 70.0;

/// A row's scroll (`crate::view`): through the window on what is in progress first, then
/// along the whole strip, its own tiles' first at the left margin.
pub fn row_scroll(row: &crate::home::Row) -> f32 {
    let pitch = COL * row.span as f32;
    if row.lead == 0 {
        return row.first as f32 * pitch;
    }
    let inner_max = row.lead.saturating_sub(LEAD_WINDOW) as f32 * pitch;
    if row.past_lead() {
        let own = row.lead.min(LEAD_WINDOW) as f32 * pitch + LEAD_GAP;
        inner_max + own + (row.first - row.lead) as f32 * pitch
    } else {
        (row.first as f32 * pitch).min(inner_max)
    }
}

/// How dark a tile that is dimmed towards its right edge is there.
const FADED: f32 = 0.75;

/// A tile dimmed towards its right edge: more lies that way.
fn fade(layer: &mut Layer, x: f32, y: f32, w: f32, h: f32) {
    let steps = 12;
    let sw = w / steps as f32;
    for n in 0..steps {
        let a = FADED * (n + 1) as f32 / steps as f32;
        layer.shapes.push(
            Shape::new(Kind::Fill, x + n as f32 * sw, y, sw + 0.5, h, 0.0).color(grey(0.0, a)),
        );
    }
}

/// A small arrow of bars pointing left, its tip at (`x`, `cy`).
fn arrow_left(layer: &mut Layer, x: f32, cy: f32, alpha: f32) {
    for n in 0..6 {
        let h = 2.0 + 3.0 * n as f32;
        layer.shapes.push(
            Shape::new(Kind::Fill, x + 2.0 * n as f32, cy - h * 0.5, 2.0, h, 0.0)
                .color(grey(1.0, 0.85 * alpha)),
        );
    }
}

/// The corner's carets (`more`): their middle's x, the lower one's middle's y (inside the
/// frame's safe area at the bottom left, in the gutter left of the rows' margin, where the
/// rows' arrows were), the room between the two.
const MORE_X: f32 = 52.0;
const MORE_Y: f32 = VIEW_H - 74.0;
const MORE_STEP: f32 = 30.0;

/// Whether there is more of the page above and below the focus, for the corner's carets: on
/// a row of Movies, TV or Explore (Top rated's window chooser is its row's), the rows above
/// it and below it; nothing elsewhere, nor under a menu.
pub fn more(home: &Home) -> (bool, bool) {
    if home.overlay.is_some() {
        return (false, false);
    }
    match home.focus {
        Focus::Row { row, .. } => match home.tab.shelf().and_then(|_| home.shown()) {
            Some(c) => (row > 0, row + 1 < c.rows.len().min(ROWS)),
            None => (false, false),
        },
        Focus::Window => match home.top_row() {
            Some(row) => (row > 0, row + 1 < home.shown().map_or(0, |c| c.rows.len())),
            None => (false, false),
        },
        Focus::Explore(ExploreAt::Tile { row, .. }) => (row > 0, row + 1 < crate::explore::ROWS),
        Focus::Explore(ExploreAt::Window) => (
            crate::explore::TOP > 0,
            crate::explore::TOP + 1 < crate::explore::ROWS,
        ),
        Focus::Explore(ExploreAt::Switch) | Focus::Bar(_) | Focus::Hero(_) | Focus::Search => {
            (false, false)
        }
    }
}

/// The corner's carets: Phosphor's caret-up over caret-down (the quad-bar's icons' set and
/// weight, at the playback pill's size), fixed at the bottom left whatever scrolls, each fading in and out on its own
/// (`View::more`) as there is more above or below; none when neither shows.
fn more_carets(fonts: &Fonts, view: &View) -> Option<Layer> {
    let [up, down] = view.more.map(|s| s.value.clamp(0.0, 1.0));
    if up <= 0.01 && down <= 0.01 {
        return None;
    }
    let mut l = Layer::new();
    for (shown, glyph, cy) in [
        (up, Icon::CaretUp, MORE_Y - MORE_STEP),
        (down, Icon::CaretDown, MORE_Y),
    ] {
        if shown <= 0.01 {
            continue;
        }
        // a soft dark haze under it, for it to read over a bright backdrop
        l.shapes.push(shadow(
            [MORE_X - 14.0, cy - 10.0, 28.0, 20.0],
            10.0,
            12.0,
            0.0,
            grey(0.0, 0.45 * shown),
        ));
        icon(
            &mut l,
            fonts,
            glyph,
            false,
            IconSize::Pill,
            MORE_X,
            cy,
            grey(1.0, 0.85 * shown),
        );
    }
    Some(l)
}

/// How much of a row waiting below the focused one shows, by where its tiles end on the
/// screen (`bottom`, the page's scroll and the peek taken in): nothing while more than
/// [`RISE_FADE`] of them is below the frame's foot (not a sliver of its title or tiles at
/// the bottom edge: the corner's caret says it is there), all once they end above it,
/// fading between as the row comes up.
pub(crate) fn below_alpha(bottom: f32) -> f32 {
    ((VIEW_H + RISE_FADE - bottom) / RISE_FADE).clamp(0.0, 1.0)
}

/// How far below the frame's foot a rising row's tiles end when it starts to show.
const RISE_FADE: f32 = 90.0;

/// Every shape and glyph of `layer` from `shapes` and `glyphs` on (a row's, just drawn) at
/// `a` of their opacity.
pub(crate) fn dim_since(layer: &mut Layer, shapes: usize, glyphs: usize, a: f32) {
    for s in layer.shapes.iter_mut().skip(shapes) {
        s.opacity *= a;
    }
    for g in layer.glyphs.iter_mut().skip(glyphs) {
        g.color = scale(g.color, a);
    }
}

/// A list as it is measured now: what is in sight of it, how far it goes (none while it
/// doesn't show). Home asks it for the scroll bars' keys and the lists' scroll
/// (`home/bars.rs`).
pub fn list_extent(
    home: &Home,
    list: crate::scrollbar::ListId,
) -> Option<crate::scrollbar::Extent> {
    scrollbar::extent(home, list)
}

/// An item's width now: the icon's, and its word's as it opens.
fn item_width(fonts: &Fonts, item: Item, open: f32) -> f32 {
    let word = fonts.measure(Face::Label, item.word());
    ITEM + (WORD_AT + word + WORD_END - ITEM) * open.clamp(0.0, 1.0)
}

/// The quad-bar's glass at rest (each of its items an icon only: none focused, no word
/// shown): its left and its width. Explore's switch is centred under it.
pub fn quad_rest() -> (f32, f32) {
    let n = Item::ALL.iter().filter(|i| !i.right()).count() as f32;
    (MARGIN, n * ITEM + (n - 1.0) * ITEM_GAP + 2.0 * BAR_PAD)
}

/// Where each bar item is now: x, width.
pub fn bar_items(fonts: &Fonts, view: &View) -> [(f32, f32); 6] {
    let mut out = [(0.0, 0.0); 6];
    let mut x = MARGIN + BAR_PAD;
    for item in Item::ALL.iter().filter(|i| !i.right()) {
        let w = item_width(fonts, *item, view.bar_open[item.index()].value);
        out[item.index()] = (x, w);
        x += w + ITEM_GAP;
    }
    let mut right = VIEW_W - MARGIN - BAR_PAD;
    for item in Item::ALL.iter().rev().filter(|i| i.right()) {
        let w = item_width(fonts, *item, view.bar_open[item.index()].value);
        right -= w;
        out[item.index()] = (right, w);
        right -= ITEM_GAP;
    }
    out
}

/// The clock bar's circles (`crate::busy`): their size, their line's width, and the room from
/// one to the next and to the time.
const RING: f32 = 24.0;
const RING_LINE: f32 = 3.5;
const RING_GAP: f32 = 12.0;

/// The room the clock bar makes for its circles now.
fn rings_room(view: &View) -> f32 {
    (view.busy.iter())
        .map(|s| (RING + RING_GAP) * s.value.clamp(0.0, 1.0))
        .sum()
}

/// The clock bar's circles, from the time at `x` to the left, on the bar's line: each comes up
/// from nothing as the bar opens for it.
fn rings(layer: &mut Layer, view: &View, x: f32) {
    let mut right = x - RING_GAP;
    let cy = BAR_TOP + BAR_PAD + ITEM * 0.5;
    for r in Ring::ALL {
        let there = view.busy[r.index()].value.clamp(0.0, 1.0);
        if there <= 0.01 {
            continue;
        }
        let size = RING * (0.5 + 0.5 * there);
        let cx = right - RING * 0.5 * there;
        layer.shapes.push(
            Shape::new(
                Kind::Ring,
                cx - size * 0.5,
                cy - size * 0.5,
                size,
                size,
                RING_LINE * size / RING,
            )
            .params(view.busy_done[r.index()].value.clamp(0.0, 1.0), 0.0)
            .color(grey(1.0, 0.85 * there)),
        );
        right -= (RING + RING_GAP) * there;
    }
}

fn bar(layer: &mut Layer, fonts: &Fonts, view: &View, wall: Option<u32>) {
    let time = wall.map(crate::clock::hh_mm);
    let items = bar_items(fonts, view);
    let y = BAR_TOP + BAR_PAD;
    // the two groups' glass
    for right in [false, true] {
        let group: Vec<(f32, f32)> = Item::ALL
            .iter()
            .filter(|i| i.right() == right)
            .map(|i| items[i.index()])
            .collect();
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        let mut x0 = first.0.min(last.0) - BAR_PAD;
        let x1 = (first.0 + first.1).max(last.0 + last.1) + BAR_PAD;
        let h = ITEM + 2.0 * BAR_PAD;
        // the right group starts with the time of day: words only, never a place for the
        // focus
        let clock = time.as_deref().filter(|_| right).map(|t| {
            let w = fonts.measure(Face::Label, t);
            x0 -= w + 30.0;
            (t, x0 + 26.0)
        });
        // the scan's and the downloads' circles before it, the glass opening for them
        let circles = right.then(|| {
            let at = clock.map_or(x0 + BAR_PAD, |(_, tx)| tx);
            x0 -= rings_room(view);
            at
        });
        layer.shapes.push(shadow(
            [x0, BAR_TOP, x1 - x0, h],
            h * 0.5 * R_PILL,
            22.0,
            8.0,
            grey(0.0, 0.30),
        ));
        layer
            .shapes
            .push(glass(x0, BAR_TOP, x1 - x0, h, h * 0.5 * R_PILL, 0.0, TINT));
        if let Some((t, tx)) = clock {
            text(
                layer,
                fonts,
                Face::Label,
                t,
                tx.round(),
                BAR_TOP + h * 0.5 + 9.0,
                grey(1.0, 0.9),
            );
        }
        if let Some(at) = circles {
            rings(layer, view, at);
        }
    }
    for item in Item::ALL {
        let i = item.index();
        let (x, w) = items[i];
        let lit = view.bar_lit[i].value;
        let active = view.bar_active[i].value;
        if active > 0.01 {
            layer.shapes.push(
                Shape::new(Kind::Fill, x, y, w, ITEM, ITEM * 0.5 * R_PILL)
                    .color(grey(1.0, 0.10 * active)),
            );
        }
        if lit > 0.01 {
            layer.shapes.push(shadow(
                [x, y, w, ITEM],
                ITEM * 0.5,
                14.0,
                4.0,
                grey(0.0, 0.25 * lit),
            ));
            layer
                .shapes
                .push(glass(x, y, w, ITEM, ITEM * 0.5 * R_PILL, lit, LENS).opacity(lit));
        }
        let open = view.bar_open[i].value;
        let cx = x + ITEM * 0.5 + (WORD_AT * 0.5 + 2.0 - ITEM * 0.5) * open.clamp(0.0, 1.0);
        // the regular weight, turning to the fill as the item is focused or its tab shown
        let fill = lit.max(active).clamp(0.0, 1.0);
        let colour = grey(1.0, 0.72 + 0.28 * fill);
        for (weight, a) in [(false, 1.0 - fill), (true, fill)] {
            if a > 0.01 {
                icon(
                    layer,
                    fonts,
                    item_icon(item),
                    weight,
                    IconSize::Bar,
                    cx,
                    y + ITEM * 0.5,
                    scale(colour, a),
                );
            }
        }
        if open > 0.02 {
            let base = y + ITEM * 0.5 + 9.0;
            text_until(
                layer,
                fonts,
                Face::Label,
                item.word(),
                x + WORD_AT,
                base,
                scale(WHITE, open),
                x + w - 12.0,
            );
        }
    }
}

/// A tile's generated pattern's colours from its seed (a name, an item's id): a hue, and a
/// second one near it for the shader; the same seed, the same pattern.
fn art_colours(seed: &[u8]) -> ([f32; 4], f32, f32) {
    let mut h: u32 = 0x811c_9dc5;
    for &b in seed {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    let hue = (h & 0xffff) as f32 / 65536.0;
    let hue2 = (hue + 0.08 + ((h >> 16) & 0xff) as f32 / 255.0 * 0.14).fract();
    let seed = ((h >> 24) & 0xff) as f32 / 255.0;
    let rgb = hsv(hue, 0.55, 0.50);
    ([rgb[0], rgb[1], rgb[2], 1.0], hue2, seed)
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// What a tile shows: its name (and a line under it), its pattern's seed, how far into it the
/// user is, whether it was watched.
pub(crate) struct TileFace<'a> {
    pub title: &'a str,
    pub detail: Option<&'a str>,
    pub seed: &'a [u8],
    pub progress: Option<f32>,
    pub watched: bool,
}

/// A small dark capsule with a word, at the top left of a tile at (`x`, `y`).
pub(crate) fn mark(layer: &mut Layer, fonts: &Fonts, word: &str, x: f32, y: f32) {
    let w = fonts.measure(Face::Small, word) + 28.0;
    layer
        .shapes
        .push(Shape::new(Kind::Fill, x + 16.0, y + 16.0, w, 34.0, 17.0).color(grey(0.0, 0.42)));
    let ink = grey(1.0, 0.92);
    text(layer, fonts, Face::Small, word, x + 30.0, y + 40.0, ink);
}

/// A tile named `name`, its pattern seeded by the name.
pub(crate) fn tile(layer: &mut Layer, fonts: &Fonts, name: &str, x: f32, y: f32, focus: f32) {
    let face = TileFace {
        title: name,
        detail: None,
        seed: name.as_bytes(),
        progress: None,
        watched: false,
    };
    tile_of(layer, fonts, &face, x, y, focus);
}

/// What a frame's pictures are drawn from: the store (`crate::pictures`) at the frame's
/// time, for how far each has faded in.
#[derive(Clone, Copy)]
pub struct Art<'a> {
    pub pics: &'a Pictures,
    pub now: Duration,
}

impl Art<'_> {
    /// How far `key` has faded in (0: not there yet; a picture shape is still put where it
    /// goes, so the store asks for it).
    pub fn fade(&self, key: PicKey) -> f32 {
        self.pics.fade(key, self.now)
    }
}

/// A library picture over `rect` (corner `r`), asked at `ask`, fitted as `fit` says, at
/// `opacity` times how far it has faded in; how far that is.
#[allow(clippy::too_many_arguments)]
fn picture(
    layer: &mut Layer,
    art: Art,
    id: PictureId,
    ask: (f32, f32),
    fit: Fit,
    rect: [f32; 4],
    r: f32,
    opacity: f32,
) -> f32 {
    let [x, y, w, h] = rect;
    let s = Shape::picture(id, ask, fit, x, y, w, h, r);
    let Some(key) = s.pic.map(|p| p.key) else {
        return 0.0;
    };
    let f = art.fade(key);
    layer.shapes.push(s.opacity(f * opacity));
    f
}

/// A poster's size asked of the core: the focused one's, so it stays sharp grown.
const POSTER_ASK: (f32, f32) = (POSTER_W * (1.0 + TILE_GROW), POSTER_H * (1.0 + TILE_GROW));
/// A wide tile's.
const WIDE_ASK: (f32, f32) = (WIDE_W * (1.0 + TILE_GROW), WIDE_H * (1.0 + TILE_GROW));
/// The thin white outline round a focused poster or still, pixels of the 1080p frame (grown
/// with it).
const OUTLINE: f32 = 3.0;

/// A library tile's ground, plain (posters and stills are no glass: docs/ui/design.md):
/// square, grown by `focus` about the tile's `[x, y, w, h]`, a thin white outline round it
/// while focused, and the generated pattern seeded by its item's id (the placeholder under
/// its picture). The picture's place, and where the pattern is among the layer's shapes (for
/// [`plain_picture`], which takes it away once the picture hides it).
fn plain_ground(
    layer: &mut Layer,
    item: &lib::Item,
    rect: [f32; 4],
    focus: f32,
) -> ([f32; 4], usize) {
    plain_ground_seeded(layer, item.id.0, rect, focus)
}

/// [`plain_ground`], its pattern seeded by `seed` (an item's id, an Explore film's TMDB id).
fn plain_ground_seeded(
    layer: &mut Layer,
    seed: u64,
    rect: [f32; 4],
    focus: f32,
) -> ([f32; 4], usize) {
    let [x, y, w, h] = rect;
    let grow = 1.0 + TILE_GROW * focus;
    let (gw, gh) = (w * grow, h * grow);
    let (gx, gy) = (x - (gw - w) * 0.5, y - (gh - h) * 0.5);
    if focus > 0.01 {
        let o = OUTLINE * grow;
        layer.shapes.push(
            Shape::new(Kind::Fill, gx - o, gy - o, gw + 2.0 * o, gh + 2.0 * o, 0.0)
                .color(grey(1.0, 0.92 * focus.min(1.0))),
        );
    }
    let (colour, hue2, seed) = art_colours(&seed.to_le_bytes());
    let at = layer.shapes.len();
    layer.shapes.push(
        Shape::new(Kind::Art, gx, gy, gw, gh, 0.0)
            .params(hue2, seed)
            .color(colour),
    );
    ([gx, gy, gw, gh], at)
}

/// A tile's picture over its plain ground (`plain_ground`'s place and pattern `art_at`),
/// darkened toward its foot by `foot`: square, opaque once faded in, when the pattern under
/// it is left out (nothing drawn twice). How far it has faded in.
fn plain_picture(
    layer: &mut Layer,
    art: Art,
    id: PictureId,
    ask: (f32, f32),
    place: ([f32; 4], usize),
    foot: f32,
) -> f32 {
    let (inner, art_at) = place;
    let at = layer.shapes.len();
    let shown = picture(layer, art, id, ask, Fit::Cover, inner, 0.0, 1.0);
    if let Some(s) = layer.shapes.get_mut(at) {
        *s = s.params(foot, 0.0);
    }
    if shown >= 0.999
        && layer
            .shapes
            .get(art_at)
            .is_some_and(|s| s.kind == Kind::Art)
    {
        layer.shapes.remove(art_at);
    }
    shown
}

/// A tile's resume bar and watched mark, over the picture's place `inner`.
fn tile_state(layer: &mut Layer, item: &lib::Item, inner: [f32; 4], grow: f32) {
    let [x, y, w, h] = inner;
    if let Some(done) = words::progress(&item.state) {
        let bh = BAR_H * grow;
        let pad = 14.0 * grow;
        bar_haze(
            layer,
            [x + pad, y + h - 10.0 * grow - bh, w - 2.0 * pad, bh],
        );
        layer.shapes.push(
            Shape::new(
                Kind::Progress,
                x + pad,
                y + h - 10.0 * grow - bh,
                w - 2.0 * pad,
                bh,
                bh * 0.5,
            )
            .params(done, 0.0)
            .color(grey(1.0, 0.95)),
        );
    }
    if item.state.watched {
        tick(layer, x + w, y);
    }
}

/// A poster's name and its line, on the generated pattern at `rect` (its padding `grow` times
/// what it is at rest) at opacity `ink`: they give way to the picture as it fades in. A
/// `tagged` one's name alone: the tag under it says the line's number.
#[allow(clippy::too_many_arguments)]
fn poster_name(
    layer: &mut Layer,
    fonts: &Fonts,
    item: &lib::Item,
    rect: [f32; 4],
    grow: f32,
    ink: f32,
    on: &Growing,
    tagged: bool,
) {
    if ink <= 0.01 {
        return;
    }
    let [x, y, w, h] = rect;
    let (title, detail) = words::caption(item);
    let detail = detail.filter(|_| !tagged);
    let pad = 16.0 * grow;
    let width = w - 2.0 * pad;
    let lines = fonts.wrap(Face::Small, &title, width, 3);
    let line_h = 27.0;
    let mut base = y + h - pad - 18.0 * grow - (lines.len().saturating_sub(1)) as f32 * line_h;
    if detail.is_some() {
        base -= line_h;
    }
    for l in &lines {
        on.word(layer, fonts, l, x + pad, base, grey(1.0, 0.96 * ink));
        base += line_h;
    }
    if let Some(d) = &detail {
        let d = fonts.fit(Face::Small, d, width);
        on.word(layer, fonts, &d, x + pad, base, grey(1.0, 0.70 * ink));
    }
}

/// A poster's picture over its ground at `place` ([`plain_ground`]'s); how far it has faded
/// in (0: none).
fn poster_picture(layer: &mut Layer, art: Art, item: &lib::Item, place: ([f32; 4], usize)) -> f32 {
    match item.artwork.as_deref().and_then(|a| a.poster) {
        Some(id) => plain_picture(layer, art, id, POSTER_ASK, place, 0.0),
        None => 0.0,
    }
}

/// A library item as a poster (2:3): its picture over the generated pattern (the poster's,
/// a show's for an episode), the name on the pattern until the picture is there (or when
/// there is none), its resume bar and watched mark; under it, while focused, its caption
/// (its name, and its year, an episode's number or a show's episodes). The full list's: Home's
/// rows' have no caption ([`row_tile`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn poster_tile(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    item: &lib::Item,
    x: f32,
    y: f32,
    focus: f32,
) {
    let grow = 1.0 + TILE_GROW * focus;
    let place = plain_ground(layer, item, [x, y, POSTER_W, POSTER_H], focus);
    let inner = place.0;
    let shown = poster_picture(layer, art, item, place);
    let still = Growing::still();
    poster_name(layer, fonts, item, inner, grow, 1.0 - shown, &still, false);
    tile_state(layer, item, inner, grow);
    if focus > 0.01 {
        let (title, detail) = words::caption(item);
        let left = x - POSTER_W * (grow - 1.0) * 0.5;
        let below = y + POSTER_H * (1.0 + (grow - 1.0) * 0.5) + 32.0;
        let room = 2.0 * COL - (COL - POSTER_W);
        let t = fonts.fit(Face::Label, &title, room);
        text(
            layer,
            fonts,
            Face::Label,
            &t,
            left + 4.0,
            below,
            grey(1.0, focus),
        );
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

/// An episode as a wide tile (16:9, two columns: the TV's Resume): its still, else its
/// show's backdrop, darkened at its foot under its show and its number and title; its resume
/// bar and watched mark.
pub(crate) fn wide_tile(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    item: &lib::Item,
    x: f32,
    y: f32,
    focus: f32,
) {
    let grow = 1.0 + TILE_GROW * focus;
    let place = plain_ground(layer, item, [x, y, WIDE_W, WIDE_H], focus);
    let inner = place.0;
    let still = item.artwork.as_deref().and_then(|a| a.still.or(a.backdrop));
    if let Some(id) = still {
        plain_picture(layer, art, id, WIDE_ASK, place, 0.85);
    }
    let (show, line) = words::caption(item);
    let pad = 20.0 * grow;
    let width = inner[2] - 2.0 * pad;
    let bar = words::progress(&item.state).is_some();
    let mut base = inner[1] + inner[3] - pad - if bar { 22.0 * grow } else { 4.0 };
    if let Some(l) = &line {
        let l = fonts.fit(Face::Small, l, width);
        text(
            layer,
            fonts,
            Face::Small,
            &l,
            inner[0] + pad,
            base,
            grey(1.0, 0.78),
        );
        base -= 30.0;
    }
    let show = fonts.fit(Face::Label, &show, width);
    text(
        layer,
        fonts,
        Face::Label,
        &show,
        inner[0] + pad,
        base,
        WHITE,
    );
    tile_state(layer, item, inner, grow);
}

/// A library item's tile in one of Home's rows, of `span` columns: a wide tile, or a poster as
/// [`poster_tile`] with nothing under it (the hero says what it is; the user, 2026-12-30),
/// `tag`ged under it with its episode's number on TV's Continue, `faded` where more follow it.
/// What stands on the poster, and its tag, are laid out at rest and grow with it, as one thing.
#[allow(clippy::too_many_arguments)]
fn row_tile(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    item: &lib::Item,
    span: usize,
    tag: bool,
    faded: bool,
    x: f32,
    y: f32,
    focus: f32,
) {
    if span > 1 {
        wide_tile(layer, fonts, art, item, x, y, focus);
        if faded {
            fade(layer, x, y, WIDE_W, WIDE_H);
        }
        return;
    }
    let rest = [x, y, POSTER_W, POSTER_H];
    let on = Growing::on_tile(rest, focus);
    let place = plain_ground(layer, item, rest, focus);
    let shown = poster_picture(layer, art, item, place);
    let from = layer.shapes.len();
    // TV's Continue: the series' poster with which episode plays
    let code = if let lib::Title::Episode {
        season, episodes, ..
    } = &item.title
        && tag
    {
        words::episode_code(*season, episodes)
    } else {
        None
    };
    let ink = 1.0 - shown;
    poster_name(layer, fonts, item, rest, 1.0, ink, &on, code.is_some());
    tile_state(layer, item, rest, 1.0);
    if let Some(code) = &code {
        tag_under(layer, fonts, code, x, y + POSTER_H, faded, &on);
    }
    if faded {
        fade(layer, x, y, POSTER_W, POSTER_H);
    }
    on.shapes(&mut layer.shapes[from..]);
}

/// A small dark capsule with an episode's number under the poster whose foot at rest is at
/// `foot`, flush with its left edge `x` as its row's title is; under a poster that is `faded`
/// towards its right, as dim as that is over its middle. Its capsule is left at rest
/// ([`Growing::shapes`]), its word grown as `on` says.
fn tag_under(
    layer: &mut Layer,
    fonts: &Fonts,
    code: &str,
    x: f32,
    foot: f32,
    faded: bool,
    on: &Growing,
) {
    const PAD: f32 = 13.0;
    let code = fonts.fit(Face::Small, code, POSTER_W - 2.0 * PAD);
    let w = fonts.measure(Face::Small, &code) + 2.0 * PAD;
    let ink = if faded {
        1.0 - FADED * 0.5 * w / POSTER_W
    } else {
        1.0
    };
    let y = foot + TAG_GAP;
    layer
        .shapes
        .push(Shape::new(Kind::Fill, x, y, w, TAG_H, TAG_H * 0.5).color(grey(0.0, 0.42 * ink)));
    on.word(
        layer,
        fonts,
        &code,
        x + PAD,
        y + 22.0,
        grey(1.0, 0.92 * ink),
    );
}

/// The height of a tile's progress bar, and its room above the tile's foot.
const BAR_H: f32 = 6.0;
const BAR_FOOT: f32 = 14.0;

pub(crate) fn tile_of(layer: &mut Layer, fonts: &Fonts, t: &TileFace, x: f32, y: f32, focus: f32) {
    let grow = 1.0 + TILE_GROW * focus;
    let (w, h) = (TILE_W * grow, TILE_H * grow);
    let (x, y) = (x - (w - TILE_W) * 0.5, y - (h - TILE_H) * 0.5);
    let r = R_TILE * grow;
    layer.shapes.push(shadow(
        [x, y, w, h],
        r,
        26.0,
        12.0,
        grey(0.0, 0.32 + 0.18 * focus),
    ));
    if focus > 0.01 {
        layer
            .shapes
            .push(shadow([x, y, w, h], r, 22.0, 0.0, grey(1.0, 0.16 * focus)));
    }
    layer.shapes.push(glass(x, y, w, h, r, focus, TINT));
    let inset = 7.0 * grow;
    let (colour, hue2, seed) = art_colours(t.seed);
    layer.shapes.push(
        Shape::new(
            Kind::Art,
            x + inset,
            y + inset,
            w - 2.0 * inset,
            h - 2.0 * inset,
            r - inset,
        )
        .params(hue2, seed)
        .color(colour),
    );
    let pad = 18.0 * grow;
    let mut foot = y + h - pad;
    if let Some(done) = t.progress {
        let bh = BAR_H * grow;
        let by = y + h - BAR_FOOT * grow - bh;
        bar_haze(layer, [x + pad, by, w - 2.0 * pad, bh]);
        layer.shapes.push(
            Shape::new(Kind::Progress, x + pad, by, w - 2.0 * pad, bh, bh * 0.5)
                .params(done, 0.0)
                .color(grey(1.0, 0.95)),
        );
        foot = by - 12.0 * grow;
    }
    let line_h = 27.0;
    let mut lines = match t.detail {
        Some(_) => vec![fonts.fit(Face::Small, t.title, w - 2.0 * pad)],
        None => fonts.wrap(Face::Small, t.title, w - 2.0 * pad, 2),
    };
    let detail = t.detail.map(|d| fonts.fit(Face::Small, d, w - 2.0 * pad));
    let n = lines.len() + usize::from(detail.is_some());
    let mut base = foot - (n.saturating_sub(1)) as f32 * line_h;
    for l in lines.drain(..) {
        text(
            layer,
            fonts,
            Face::Small,
            &l,
            x + pad,
            base,
            grey(1.0, 0.96),
        );
        base += line_h;
    }
    if let Some(d) = detail {
        text(
            layer,
            fonts,
            Face::Small,
            &d,
            x + pad,
            base,
            grey(1.0, 0.70),
        );
    }
    if t.watched {
        tick(layer, x + w, y);
    }
}

/// A glass button: an optional icon, a word; its width.
fn button(
    layer: &mut Layer,
    fonts: &Fonts,
    with: Option<Icon>,
    word: &str,
    x: f32,
    y: f32,
    focus: f32,
) -> f32 {
    button_ink(layer, fonts, with, word, x, y, focus, 1.0)
}

/// A button's width with no icon, at rest.
fn button_width(fonts: &Fonts, word: &str) -> f32 {
    30.0 + fonts.measure(Face::Label, word) + 30.0
}

/// How bright a button's icon and word are while it can't act (dimmed, as a player list's
/// item that can't be chosen).
const DIMMED: f32 = 0.45;

/// A glass button whose icon and word are drawn at `ink` (1: it acts; [`DIMMED`]: it
/// can't); its width.
#[allow(clippy::too_many_arguments)]
fn button_ink(
    layer: &mut Layer,
    fonts: &Fonts,
    with: Option<Icon>,
    word: &str,
    x: f32,
    y: f32,
    focus: f32,
    ink: f32,
) -> f32 {
    let lead = if with.is_some() { 60.0 } else { 30.0 };
    let w = lead - 30.0 + button_width(fonts, word);
    capsule(layer, x, y, w, focus);
    let ink = scale(WHITE, ink);
    let on = Growing::of([x, y, w, BUTTON_H], focus);
    if let Some(i) = with {
        on.icon(layer, fonts, i, x + 34.0, y + BUTTON_H * 0.5, ink);
    }
    on.word(layer, fonts, word, x + lead, y + BUTTON_H * 0.5 + 9.0, ink);
    w
}

/// A bubble's rectangle (`[x, y, w, h]`) grown about its middle as far as it has the focus.
pub(crate) fn grown(rect: [f32; 4], focus: f32) -> [f32; 4] {
    let [x, y, w, h] = rect;
    let grow = 1.0 + BUTTON_GROW * focus;
    let (gw, gh) = (w * grow, h * grow);
    [x - (gw - w) * 0.5, y - (gh - h) * 0.5, gw, gh]
}

/// What stands on a bubble or on a poster of Home's rows, growing with it about its middle:
/// its word and icon, given where they are at rest. Drawn there as any text at rest; from
/// then on from the bigger letters ([`Face::Grown`], [`IconSize::Grown`]; a poster's,
/// [`Face::SmallGrown`]), scaled down until the bubble is whole, so they are as sharp there
/// as at rest. At both ends they stand on whole pixels, and on the way between them move
/// evenly from the one to the other.
pub(crate) struct Growing {
    middle: (f32, f32),
    focus: f32,
    /// How much bigger it is with the focus on it.
    by: f32,
    /// Its words' face at rest, and grown.
    faces: (Face, Face),
}

impl Growing {
    /// On the bubble at rest at `rect`, as far as it has the focus.
    pub(crate) fn of(rect: [f32; 4], focus: f32) -> Growing {
        let [x, y, w, h] = rect;
        Growing {
            middle: (x + w * 0.5, y + h * 0.5),
            focus,
            by: BUTTON_GROW,
            faces: (Face::Label, Face::Grown),
        }
    }

    /// On the poster at rest at `rect`, as far as it has the focus: its small words.
    fn on_tile(rect: [f32; 4], focus: f32) -> Growing {
        Growing {
            by: TILE_GROW,
            faces: (Face::Small, Face::SmallGrown),
            ..Growing::of(rect, focus)
        }
    }

    /// A tile's small words at rest, wherever they are.
    fn still() -> Growing {
        Growing::on_tile([0.0; 4], 0.0)
    }

    /// `shapes`, given where they are at rest, as they are now: their places, sizes, corners
    /// and a shadow's blur, all by one factor about the middle.
    fn shapes(&self, shapes: &mut [Shape]) {
        let s = 1.0 + self.by * self.focus;
        let (cx, cy) = self.middle;
        for q in shapes {
            q.x = cx + (q.x - cx) * s;
            q.y = cy + (q.y - cy) * s;
            q.w *= s;
            q.h *= s;
            q.radius *= s;
            if q.kind == Kind::Shadow {
                q.a *= s;
            }
        }
    }

    /// Where a glyph's origin `at` at rest is now, one way (`middle`, the bubble's): on
    /// whole pixels at rest and grown.
    fn at(&self, at: f32, middle: f32) -> f32 {
        let f = self.focus;
        let big = middle + (at - middle) * (1.0 + self.by);
        at.round() + (big.round() - at.round()) * f
    }

    fn glyph(&self, g: &crate::text::Glyph, at: (f32, f32), color: [f32; 4]) -> GlyphQuad {
        let s = (1.0 + self.by * self.focus) / (1.0 + self.by);
        GlyphQuad {
            x: self.at(at.0, self.middle.0) + g.left as f32 * s,
            y: self.at(at.1, self.middle.1) + g.top as f32 * s,
            w: g.atlas[2] as f32 * s,
            h: g.atlas[3] as f32 * s,
            atlas: g.atlas,
            color,
        }
    }

    /// `word`, its pen at `x` and its baseline at `y` at rest.
    pub(crate) fn word(
        &self,
        layer: &mut Layer,
        fonts: &Fonts,
        word: &str,
        x: f32,
        y: f32,
        color: [f32; 4],
    ) {
        if self.focus <= 0.0 {
            text(layer, fonts, self.faces.0, word, x, y, color);
            return;
        }
        #[cfg(test)]
        SAID.with(|said| said.borrow_mut().push(word.to_string()));
        for (c, pen) in pens(fonts, self.faces.0, word) {
            if let Some(g) = fonts.glyph(self.faces.1, c).filter(|g| g.atlas[2] > 0) {
                layer.glyphs.push(self.glyph(g, (x + pen, y), color));
            }
        }
    }

    /// The icon `i` in its fill weight, centred on (`cx`, `cy`) at rest.
    pub(crate) fn icon(
        &self,
        layer: &mut Layer,
        fonts: &Fonts,
        i: Icon,
        cx: f32,
        cy: f32,
        color: [f32; 4],
    ) {
        if self.focus <= 0.0 {
            icon(layer, fonts, i, true, IconSize::Button, cx, cy, color);
            return;
        }
        let half = IconSize::Button.px() * 0.5;
        if let Some(g) = fonts.icon(i, true, IconSize::Grown)
            && g.atlas[2] > 0
            && color[3] > 0.0
        {
            layer
                .glyphs
                .push(self.glyph(g, (cx - half, cy + half), color));
        }
    }
}

/// A button's glass, `w` wide at `x`, `y`, grown and lit by `focus`, with its shadow.
fn capsule(layer: &mut Layer, x: f32, y: f32, w: f32, focus: f32) {
    let [gx, gy, gw, gh] = grown([x, y, w, BUTTON_H], focus);
    layer.shapes.push(shadow(
        [gx, gy, gw, gh],
        gh * 0.5,
        18.0,
        8.0,
        grey(0.0, 0.28 + 0.12 * focus),
    ));
    let tint = [
        TINT[0] + (LENS[0] - TINT[0]) * focus,
        TINT[1] + (LENS[1] - TINT[1]) * focus,
        TINT[2] + (LENS[2] - TINT[2]) * focus,
        TINT[3] + (LENS[3] - TINT[3]) * focus,
    ];
    layer
        .shapes
        .push(glass(gx, gy, gw, gh, gh * 0.5 * R_PILL, focus, tint));
}

/// Where each letter of `word` starts, from its pen's start (the text's own spacing).
fn pens(fonts: &Fonts, face: Face, word: &str) -> Vec<(char, f32)> {
    let mut pen = 0.0;
    let mut prev: Option<char> = None;
    let mut out = Vec::new();
    for c in word.chars() {
        let Some(g) = fonts.glyph(face, c) else {
            continue;
        };
        if let Some(p) = prev {
            pen += fonts.kern(face, p, c);
        }
        prev = Some(c);
        out.push((c, pen));
        pen += g.advance;
    }
    out
}

/// Which letters of `a` and `b` are the same letter kept (the longest common subsequence,
/// case aside): pairs of their indices, in order.
pub(crate) fn kept_letters(a: &[char], b: &[char]) -> Vec<(usize, usize)> {
    let same = |x: char, y: char| x.to_lowercase().eq(y.to_lowercase());
    let (n, m) = (a.len(), b.len());
    let mut t = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i][j] = if same(a[i], b[j]) {
                t[i + 1][j + 1] + 1
            } else {
                t[i + 1][j].max(t[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        if same(a[i], b[j]) {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if t[i + 1][j] >= t[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// A plain button (no icon) morphing from `from` to `to` as `p` goes from 0 to 1, its left
/// edge at `x`, `y`: one capsule whose width goes from one word's to the other's, and in it
/// the letters both words share sliding from their place in the one to their place in the
/// other while the rest fade out (the old word's, first) and in (the new one's, last),
/// carried along by the width's change. Its width.
#[allow(clippy::too_many_arguments)]
pub(crate) fn morph_button(
    layer: &mut Layer,
    fonts: &Fonts,
    from: &str,
    to: &str,
    x: f32,
    y: f32,
    focus: f32,
    p: f32,
) -> f32 {
    if p <= 0.0 || p >= 1.0 {
        let word = if p <= 0.0 { from } else { to };
        return button(layer, fonts, None, word, x, y, focus);
    }
    let (lead, tail) = (30.0, 30.0);
    let (wa, wb) = (
        fonts.measure(Face::Label, from),
        fonts.measure(Face::Label, to),
    );
    let w = lead + wa + (wb - wa) * p + tail;
    capsule(layer, x, y, w, focus);
    let on = Growing::of([x, y, w, BUTTON_H], focus);
    let a = pens(fonts, Face::Label, from);
    let b = pens(fonts, Face::Label, to);
    let ac: Vec<char> = a.iter().map(|(c, _)| *c).collect();
    let bc: Vec<char> = b.iter().map(|(c, _)| *c).collect();
    let kept = kept_letters(&ac, &bc);
    let base = y + BUTTON_H * 0.5 + 9.0;
    let left = x + lead;
    // a letter that goes or comes is carried by the word's stretch
    let stretch = |at: f32, ww: f32| if ww > 0.0 { at / ww } else { 0.0 };
    let gone = 1.0 - smooth(0.0, 0.6, p);
    let come = smooth(0.4, 1.0, p);
    let now_w = wa + (wb - wa) * p;
    for (i, (c, at)) in a.iter().enumerate() {
        let mut buf = [0u8; 4];
        let letter = c.encode_utf8(&mut buf);
        match kept.iter().find(|(ia, _)| *ia == i) {
            Some((_, j)) => {
                let (to_letter, to_at) = b[*j];
                let px = at + (to_at - at) * p;
                // the letter itself cross-blends where its case differs
                if to_letter == *c {
                    on.word(layer, fonts, letter, left + px, base, WHITE);
                } else {
                    let mut tb = [0u8; 4];
                    let tl = to_letter.encode_utf8(&mut tb);
                    on.word(layer, fonts, letter, left + px, base, scale(WHITE, 1.0 - p));
                    on.word(layer, fonts, tl, left + px, base, scale(WHITE, p));
                }
            }
            None if gone > 0.0 => {
                let px = stretch(*at, wa) * now_w;
                on.word(layer, fonts, letter, left + px, base, scale(WHITE, gone));
            }
            None => {}
        }
    }
    if come > 0.0 {
        for (j, (c, at)) in b.iter().enumerate() {
            if kept.iter().any(|(_, jb)| *jb == j) {
                continue;
            }
            let mut buf = [0u8; 4];
            let px = stretch(*at, wb) * now_w;
            on.word(
                layer,
                fonts,
                c.encode_utf8(&mut buf),
                left + px,
                base,
                scale(WHITE, come),
            );
        }
    }
    w
}

/// 0 below `a`, 1 above `b`, an S between.
fn smooth(a: f32, b: f32, t: f32) -> f32 {
    let x = ((t - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The words of a shelf with nothing to show (none: it has rows).
fn empty_words(kind: Shelf, state: ShelfState) -> Option<(String, String)> {
    let (what, where_) = match kind {
        Shelf::Films => ("No films yet", "films"),
        Shelf::Shows => ("No TV yet", "episodes"),
    };
    Some(match state {
        ShelfState::Rows => return None,
        ShelfState::Loading => ("Loading the library\u{2026}".to_string(), String::new()),
        ShelfState::Scanning(c) => ("Scanning\u{2026}".to_string(), words::scanning(c)),
        ShelfState::Empty => (
            what.to_string(),
            format!(
                "Tern finds {where_} in your network shares, the SD card's videos and USB \
                 drives. Settings, Media sources adds a share."
            ),
        ),
        ShelfState::Failed(e) => (
            "The library can't be shown".to_string(),
            format!(
                "{}. Settings, Media sources lists the shares.",
                capital(words::refusal(e))
            ),
        ),
    })
}

/// A clause as a sentence: its first letter a capital.
fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// A rating's icon: its side (about the facts line's capitals and a little more, so it reads
/// at ten feet), the room between it and its score, between two scores, and between the
/// facts and the first.
const RATING_ICON: f32 = 34.0;
const RATING_GAP: f32 = 9.0;
const RATING_SPACE: f32 = 30.0;
const RATINGS_LEAD: f32 = 40.0;

/// A title's ratings in a line from `x`, their scores' baseline at `baseline` in `face`, at
/// opacity `a`, the icons all white when `mono` (`crate::ratings`); their width. Nothing is
/// allocated: the scores' words are on the stack.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ratings(
    layer: &mut Layer,
    fonts: &Fonts,
    r: &lib::Ratings,
    mono: bool,
    face: Face,
    x: f32,
    baseline: f32,
    a: f32,
) -> f32 {
    let mut pen = x;
    for (n, m) in crate::ratings::marks(r).enumerate() {
        if n > 0 {
            pen += RATING_SPACE;
        }
        // the icon's middle on the figures' middle
        let top = (baseline - 9.5 - RATING_ICON * 0.5).round();
        layer.shapes.push(
            Shape::new(
                Kind::Rating,
                pen.round(),
                top,
                RATING_ICON,
                RATING_ICON,
                0.0,
            )
            .params(m.glyph.code(), if mono { 1.0 } else { 0.0 })
            .color(scale(WHITE, a)),
        );
        pen += RATING_ICON + RATING_GAP;
        pen += text(
            layer,
            fonts,
            face,
            m.text.as_str(),
            pen,
            baseline,
            grey(1.0, 0.92 * a),
        );
    }
    pen - x
}

/// The width [`ratings`] takes.
pub(crate) fn ratings_width(fonts: &Fonts, r: &lib::Ratings, face: Face) -> f32 {
    let mut w = 0.0;
    for (n, m) in crate::ratings::marks(r).enumerate() {
        if n > 0 {
            w += RATING_SPACE;
        }
        w += RATING_ICON + RATING_GAP + fonts.measure(face, m.text.as_str());
    }
    w
}

/// What a title's words say (the hero's, a film's screen's, an Explore film's): its logo,
/// its title, its facts, its ratings, its overview.
pub(crate) struct Words<'a> {
    pub logo: Option<PictureId>,
    pub title: String,
    pub facts: String,
    pub ratings: Option<&'a lib::Ratings>,
    pub overview: Option<&'a str>,
    /// The hero's facts and overview where they aren't its screen's (an episode's, its
    /// series' screen saying the show's): they give way as the words grow.
    pub card: Option<(String, Option<&'a str>)>,
    /// What was said before the title's fuller details came, while they come in.
    pub before: Option<Before<'a>>,
}

/// A title's words before its fuller details came (an Explore title's not in the library:
/// what the list carried), which those take the place of in a short fade.
pub(crate) struct Before<'a> {
    pub facts: String,
    pub ratings: Option<&'a lib::Ratings>,
    /// It had an overview then: the same as now, so it stays; else it comes in too.
    pub overview: bool,
    /// How far the details' have come in (0 to 1).
    pub told: f32,
}

impl<'a> Words<'a> {
    /// A library item's.
    pub fn of(item: &'a lib::Item) -> Words<'a> {
        Words {
            logo: item.artwork.as_deref().and_then(|w| w.logo),
            title: words::hero_title(item),
            facts: words::hero_facts(item),
            ratings: item.ratings(),
            overview: words::overview(item),
            card: None,
            before: None,
        }
    }

    /// What it says of the title's story: the hero, and the title's details.
    fn said(&self) -> overview::Said<'_> {
        let on_card = self.card.as_ref().map_or(self.overview, |c| c.1);
        (on_card, self.overview)
    }

    /// The whole series', of the show's own item or any episode of it: what the series'
    /// screen says (`words::show_face`), nothing of the episode's.
    fn of_series(item: &'a lib::Item) -> Words<'a> {
        let face = words::show_face(item);
        Words {
            title: words::hero_title(&face),
            facts: words::hero_facts(&face),
            overview: words::show_overview(item),
            ..Words::of(item)
        }
    }
}

/// What a shelf's hero says of `item`. A tile of TV's stands for its whole series, and the
/// hero says that ([`Words::of_series`]); on Continue it stands for the episode to go on with,
/// and the hero says that one: for a series that waits for its next one, that one's number
/// and name and the show's overview (nothing of the episode watched).
fn shelf_words<'a>(home: &Home, item: &'a lib::Item) -> Words<'a> {
    if home.says_series(item) {
        return Words::of_series(item);
    }
    let mut w = Words::of(item);
    if let Some(a) = home.awaited(item) {
        w.facts = words::hero_facts(&words::awaited_face(item, a));
        w.overview = shelf_overview(home, item);
    }
    w
}

/// The overview a shelf's hero says of `item` ([`shelf_words`]).
fn shelf_overview<'a>(home: &Home, item: &'a lib::Item) -> Option<&'a str> {
    if home.says_series(item) || home.awaited(item).is_some() {
        words::show_overview(item)
    } else {
        words::overview(item)
    }
}

/// What the title's screen `v` says of its story ([`Words::said`]): a film's, or a series',
/// whose hero says what the tile's it was opened from does ([`series_words`]).
fn film_said<'a>(home: &'a Home, v: &'a crate::detail::DetailView) -> overview::Said<'a> {
    let page = words::overview(&v.item);
    let on = v.series.as_ref().and_then(|_| opened_from(home, &v.item));
    (on.map_or(page, |h| shelf_overview(home, h)), page)
}

/// The tile the series' screen of `item` was opened from, a tile of that series.
fn opened_from<'a>(home: &'a Home, item: &lib::Item) -> Option<&'a lib::Item> {
    home.opened_on()
        .filter(|h| h.show.is_some() && h.show == item.show)
}

/// What a series' screen says of its show `item`, the hero's words for the tile it was opened
/// from (an episode's, from Continue) giving way to them as its details open (and coming back
/// as they go).
pub(crate) fn series_words<'a>(home: &'a Home, item: &'a lib::Item) -> Words<'a> {
    let mut w = explore::film_words(home, item);
    if let Some(h) = opened_from(home, item) {
        let hero = shelf_words(home, h);
        if hero.facts != w.facts || hero.overview != w.overview {
            w.card = Some((hero.facts, hero.overview));
        }
    }
    w
}

/// A title's words at opacity `a` over their buttons, whose place is `dy` below the hero's: its
/// logo (else its title in large type, the two cross-fading as the logo comes), its facts and
/// ratings on one line, its overview, as much of it as `o` says ([`overview`]): higher over the
/// buttons for its lines past the tab's hero's two. How much lower than `dy` the buttons are
/// (the details', whose words are at the frame's top). Everything of it is a function of `o`
/// with no step. The shade it lies in is the backdrop's ([`shade`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn hero_text(
    layer: &mut Layer,
    fonts: &Fonts,
    view: &View,
    art: Art,
    w: &Words,
    a: f32,
    dy: f32,
    mono: bool,
    o: Opened,
) -> f32 {
    if a <= 0.01 {
        return 0.0;
    }
    let grow = o.details.clamp(0.0, 1.0);
    let story = Overview::of(fonts, view, w.said(), o);
    let dy = dy - story.higher() * (1.0 - grow);
    let logo_at = [LOGO[0], LOGO[1] + dy, LOGO[2], LOGO[3]];
    let logo = w.logo;
    let shown = match logo {
        Some(id) => picture(
            layer,
            art,
            id,
            (LOGO[2], LOGO[3]),
            Fit::Contain { x: 0.0, y: 1.0 },
            logo_at,
            0.0,
            a,
        ),
        None => 0.0,
    };
    let title = fonts.fit(Face::Title, &w.title, 1300.0);
    if shown < 0.99 {
        let ink = scale(WHITE, a * (1.0 - shown));
        text(
            layer,
            fonts,
            Face::Title,
            &title,
            MARGIN,
            HERO_TITLE + dy,
            ink,
        );
    }
    // the facts, then the ratings on the same line
    // (on a film's screen the content's whole width: the hero's line, cut, cross-fading
    // into the whole one as it grows)
    let rated = w.ratings.filter(|r| !r.is_empty());
    let rw = rated.map_or(0.0, |r| ratings_width(fonts, r, Face::Body));
    let lead = if rw > 0.0 { rw + RATINGS_LEAD } else { 0.0 };
    let fit = |facts: &str, width: f32| fonts.fit(Face::Body, facts, (width - lead).max(200.0));
    let on_card = w.card.as_ref().map_or(w.facts.as_str(), |c| c.0.as_str());
    let (card, page) = (fit(on_card, FACTS_W), fit(&w.facts, VIEW_W - 2.0 * MARGIN));
    let before = w.before.as_ref().filter(|b| b.told < 1.0);
    let told = before.map_or(1.0, |b| b.told.clamp(0.0, 1.0));
    let was = before.map(|b| fit(&b.facts, FACTS_W));
    let mut lines_of = if card == page || grow <= 0.0 {
        vec![(&card, told)]
    } else if grow >= 1.0 {
        vec![(&page, told)]
    } else {
        vec![(&card, (1.0 - grow) * told), (&page, grow * told)]
    };
    if let Some(was) = &was {
        match lines_of.as_mut_slice() {
            // nothing more is known of it: the line stays
            [(only, ink)] if *only == was => *ink = 1.0,
            _ => lines_of.push((was, 1.0 - told)),
        }
    }
    let mut fw = 0.0;
    for (facts, ink) in lines_of {
        if ink <= 0.0 {
            continue;
        }
        let tw = text(
            layer,
            fonts,
            Face::Body,
            facts,
            MARGIN,
            HERO_FACTS + dy,
            grey(1.0, 0.80 * a * ink),
        );
        fw += tw * ink;
    }
    let x = if fw > 0.0 {
        MARGIN + fw + RATINGS_LEAD
    } else {
        MARGIN
    };
    // the list's scores give way to the details' where the two differ
    let rated_before = match before {
        Some(b) => b.ratings.filter(|r| !r.is_empty()),
        None => rated,
    };
    let changed = rated_before != rated;
    if let Some(r) = rated_before.filter(|_| changed) {
        let a = a * (1.0 - told);
        ratings(layer, fonts, r, mono, Face::Body, x, HERO_FACTS + dy, a);
    }
    if let Some(r) = rated {
        let a = if changed { a * told } else { a };
        ratings(layer, fonts, r, mono, Face::Body, x, HERO_FACTS + dy, a);
    }
    // an overview that came with the details fades in with them
    let a = if before.is_some_and(|b| !b.overview) {
        a * told
    } else {
        a
    };
    story.draw(layer, fonts, HERO_OVERVIEW + dy, a);
    story.lower()
}

/// What a hero shows (a page's, Explore's): the title's words, the one before it and how
/// far the change from it has come (0 to 1: the words cross-fade), the next one's logo
/// (asked ahead, unseen), Play's word and whether it can play.
pub(crate) struct HeroShows<'a> {
    pub now: Words<'a>,
    pub was: Option<Words<'a>>,
    pub mix: f32,
    pub upcoming_logo: Option<PictureId>,
    pub row: Row,
    /// The row of the title before, which cross-fades with its words into this one's where
    /// the two differ (Explore's: a title in the library, one that isn't).
    pub row_was: Option<Row>,
}

/// The bubbles under the hero's words.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Row {
    /// Play (its word) and Details.
    Play(&'static str),
    /// A series' waiting for its next episode: Play greyed (there is nothing to play),
    /// Details, and when the episode comes.
    Waits(String),
    /// A title's not in the library: where its request stands.
    Ask(explore::TitleRow),
}

/// A title's screen that holds the hero's cluster as it morphs (opened by the hero's
/// Details, or going back to it), by what it does with the cluster, which it carries to its
/// top half, its overview opening: a film's Details becomes Options; a series' too, Episodes
/// coming beside it; an Explore title's row is the hero's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    Film,
    Series,
    Title,
}

impl Held {
    /// What `t` does with the hero's cluster.
    pub(crate) fn of(t: &TitleScreen) -> Held {
        match t {
            TitleScreen::Film(d) if d.series.is_some() => Held::Series,
            TitleScreen::Film(_) => Held::Film,
            TitleScreen::Title(_) => Held::Title,
        }
    }
}

/// How much of the line under an Explore title's buttons shows as its details open, `p` of
/// the way: gone over the first third (the pane says it).
pub(crate) fn go_out(p: f32) -> f32 {
    1.0 - smooth(0.0, 0.35, p)
}

/// The hero (its words cross-fading from the one before as it changes; Play, or Resume, and
/// Details), `dy` below its place; `held`, the title's screen holding it and how far open
/// that is (0 to 1: the hero's own place at 0). A title's hero that slides going back into it
/// leaves it its whole overview, closing ([`Opened::summary`]).
#[allow(clippy::too_many_arguments)]
fn hero(
    layer: &mut Layer,
    fonts: &Fonts,
    view: &View,
    art: Art,
    shows: &HeroShows,
    dy: f32,
    mono: bool,
    held: Option<(Held, f32)>,
) {
    let held = held.filter(|(_, p)| *p > 0.0);
    // a title's screen carries the cluster to its top half, its overview opening
    let (grow, dy) = match held {
        Some((_, p)) => (p, dy + (detail::REST_DY - dy) * p),
        None => (0.0, dy),
    };
    let out = view.sliding_out().map(|(_, s)| s);
    let o = Opened {
        summary: out.unwrap_or(0.0),
        details: grow,
        own: held.is_some() || out.is_some() && shows.was.is_none(),
    };
    let mut lower = 0.0;
    match shows
        .was
        .as_ref()
        .filter(|_| shows.mix < 0.5 && held.is_none())
    {
        Some(w) => {
            let a = 1.0 - 2.0 * shows.mix;
            hero_text(layer, fonts, view, art, w, a, dy, mono, o);
        }
        None => {
            let a = if shows.was.is_some() && held.is_none() {
                (2.0 * shows.mix - 1.0).min(1.0)
            } else {
                1.0
            };
            lower = hero_text(layer, fonts, view, art, &shows.now, a, dy, mono, o);
        }
    }
    if let Some(id) = shows.upcoming_logo {
        picture(
            layer,
            art,
            id,
            (LOGO[2], LOGO[3]),
            Fit::Contain { x: 0.0, y: 1.0 },
            [LOGO[0], LOGO[1] + dy, LOGO[2], LOGO[3]],
            0.0,
            0.0,
        );
    }
    let (b0, c0) = (layer.shapes.len(), layer.glyphs.len());
    // the title before's row goes with its words, where it isn't the same row
    let (row, a) = match shows
        .row_was
        .as_ref()
        .filter(|w| **w != shows.row && held.is_none())
    {
        Some(w) if shows.mix < 0.5 => (w, 1.0 - 2.0 * shows.mix),
        Some(_) => (&shows.row, (2.0 * shows.mix - 1.0).min(1.0)),
        None => (&shows.row, 1.0),
    };
    let by = HERO_BUTTONS + dy + lower;
    let bubbles = match row {
        Row::Play(play) => Some((*play, None)),
        Row::Waits(line) => Some((crate::home::CONTINUE, Some(line.as_str()))),
        Row::Ask(r) => {
            explore::title_row(layer, fonts, view, r, by, grow);
            None
        }
    };
    if let Some((play, waits)) = bubbles {
        // Details: Options becoming Details again as a film's screen closes into the card
        let b = Bubbles {
            play,
            waits,
            series: matches!(held, Some((Held::Series, _))),
            unfolded: picker_on(view, PickerAt::Hero).is_some(),
        };
        hero_buttons(layer, fonts, view, &b, by, grow);
    }
    if a < 1.0 {
        dim_since(layer, b0, c0, a);
    }
}

/// The hero's cluster of the tab shown (a shelf's, Explore's), in a layer of its own: held
/// ([`HERO_HOLD`]), with the focus on it, through the change to the screen its Details
/// opens, which draws it in the same place. `held`: the title's screen holding it and how
/// far open (`View::held_closing` going back; a show's screen draws it as it comes). None
/// with no hero.
pub(crate) fn hero_layer(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    held: Option<(Held, f32)>,
) -> Option<Layer> {
    let (shows, fade) = match home.tab.shelf() {
        Some(k) => {
            let c = home.page(k)?;
            let item = home.hero()?;
            let was = row_item(c, view.hero_was[k]).filter(|w| w.id != item.id);
            let upcoming = row_item(c, home.upcoming_hero(k));
            // a series' screen going back into it: the show's words becoming these
            let page = view.held_closing().and_then(|(t, _)| match t {
                TitleScreen::Film(d) if d.series.is_some() => Some(&d.item),
                TitleScreen::Film(_) | TitleScreen::Title(_) => None,
            });
            let now = match page.filter(|p| p.show == item.show) {
                Some(p) => series_words(home, p),
                None => shelf_words(home, item),
            };
            let shows = HeroShows {
                now,
                was: was.map(|w| shelf_words(home, w)),
                mix: view.hero_mix[k].value.clamp(0.0, 1.0),
                upcoming_logo: upcoming
                    .and_then(|u| u.artwork.as_deref())
                    .and_then(|w| w.logo),
                row: library_row(home, item),
                // its bubbles change with it where the one before had others
                row_was: was
                    .map(|w| library_row(home, w))
                    .filter(|w| matches!(w, Row::Waits(_)) || home.awaited(item).is_some()),
            };
            (shows, FADE)
        }
        None if home.tab == Tab::Explore => (explore::hero_shows(home, view)?, explore::PAGE_FADE),
        None => return None,
    };
    let mut h = Layer {
        // nothing under the bar as the page rises; none while a title's screen carries the
        // cluster above it
        fade: if held.is_some_and(|(_, p)| p > 0.0) {
            None
        } else {
            Some(fade)
        },
        ..Layer::new()
    };
    if matches!(home.focus, Focus::Hero(_)) {
        h.hold = HERO_HOLD;
    }
    // it sits just above the rows, and moves up with them
    hero(
        &mut h,
        fonts,
        view,
        art,
        &shows,
        view.peek.value,
        home.ratings_mono,
        held,
    );
    Some(h)
}

/// The hero's cluster as the tab shown draws it: a title's screen going back into it holds
/// it ([`held_closing`]); none while a title's hero that slides comes down, which draws it
/// itself from where it was.
fn tab_hero(fonts: &Fonts, home: &Home, view: &View, art: Art) -> Option<Layer> {
    let coming = film_slide(view).is_some() && view.slide_way == Some(Morph::SlideIn);
    hero_layer(fonts, home, view, art, held_closing(view)).filter(|_| !coming)
}

/// How far below their place the rows are: peeking, and further, out of the frame, as a
/// title's hero that slides comes down.
fn rows_down(view: &View) -> f32 {
    view.peek.value + film_slide(view).map_or(0.0, |s| s * ROWS_AWAY)
}

/// Where the page of the tab shown fades out as it rises: under the bars, or Explore's
/// switch.
fn page_fade(home: &Home) -> (f32, f32) {
    if home.tab == Tab::Explore {
        explore::PAGE_FADE
    } else {
        FADE
    }
}

/// The title's screen going back into the hero's cluster, holding it, and how far open it
/// still is.
pub(crate) fn held_closing(view: &View) -> Option<(Held, f32)> {
    view.held_closing().map(|(t, p)| (Held::of(t), p))
}

/// The bubbles under the words of a title in the library on the hero: Play with its word,
/// or greyed for a series that waits for its next episode, and when that comes.
pub(crate) fn library_row(home: &Home, item: &lib::Item) -> Row {
    match home.waits(item) {
        Some(line) => Row::Waits(line),
        None => Row::Play(home.play_of(item).0),
    }
}

/// The hero's Play button's word: Resume for an item in progress.
pub(crate) fn play_word(item: Option<&lib::Item>) -> &'static str {
    match item {
        Some(i) if crate::home::in_progress(i) => crate::home::RESUME,
        Some(_) | None => crate::home::PLAY,
    }
}

/// How far the title's button `b` has the focus: the hero's, and the same bubble on a
/// title's screen.
fn lit(view: &View, b: HeroButton) -> f32 {
    view.hero[b.index()].value
}

/// The bubbles of a title in the library: Play and Details, a series' screen's Episodes.
pub(crate) struct Bubbles<'a> {
    /// Play's word.
    pub play: &'a str,
    /// A series waiting for its next episode: Play is greyed, and this says when that comes.
    pub waits: Option<&'a str>,
    /// A series' screen has Episodes too, there as far as the screen is open.
    pub series: bool,
    /// The film's versions draw Play, as they unfold from it: it is left out here.
    pub unfolded: bool,
}

/// The bubbles of a title in the library, their top at `by`: Play, Details, `p` of the way
/// to the Options it is on the title's screen, Episodes beside it on a series'; then, in a
/// dark capsule, when the next episode of a series that waits for it comes.
fn hero_buttons(layer: &mut Layer, fonts: &Fonts, view: &View, b: &Bubbles, by: f32, p: f32) {
    let w = if b.unfolded {
        versions::play_width(fonts, b.play)
    } else {
        let on = lit(view, HeroButton::Play);
        let ink = if b.waits.is_some() { DIMMED } else { 1.0 };
        button_ink(layer, fonts, Some(Icon::Play), b.play, MARGIN, by, on, ink)
    };
    let x = MARGIN + w + BUTTON_GAP;
    let on = lit(view, HeroButton::Details);
    let mut x = x + morph_button(layer, fonts, DETAILS, OPTIONS, x, by, on, p) + BUTTON_GAP;
    if b.series && p > 0.0 {
        let (s0, g0) = (layer.shapes.len(), layer.glyphs.len());
        let on = lit(view, HeroButton::More);
        let w = button(layer, fonts, None, EPISODES, x, by, on);
        dim_since(layer, s0, g0, p.min(1.0));
        x += (w + BUTTON_GAP) * p.min(1.0);
    }
    if let Some(line) = b.waits {
        said(layer, fonts, line, x, by);
    }
}

/// A dark capsule beside the bubbles, their top at `by`, saying something of the title: no
/// button, and it never has the focus.
pub(crate) fn said(layer: &mut Layer, fonts: &Fonts, words: &str, x: f32, by: f32) {
    let w = fonts.measure(Face::Label, words) + 48.0;
    let h = 52.0;
    let y = by + (BUTTON_H - h) * 0.5;
    layer
        .shapes
        .push(Shape::new(Kind::Fill, x, y, w, h, h * 0.5).color(grey(0.0, 0.5)));
    let base = y + h * 0.5 + 9.0;
    text(
        layer,
        fonts,
        Face::Label,
        words,
        x + 24.0,
        base,
        grey(1.0, 0.9),
    );
}

/// A film's versions unfolding from (or folding back into) the Play capsule at `at`: the
/// list, how far open it is, and where it is scrolled to and how far its scroll bar has the
/// focus; none while there are none.
pub(crate) fn picker_on(view: &View, at: PickerAt) -> Option<versions::Unfolded<'_>> {
    let p = view.picker_shown.as_ref().filter(|p| p.at == at)?;
    let t = view.picker.value.clamp(0.0, 1.0);
    (t > 0.0).then_some((p, t, view.versions_list()))
}

/// A film's versions unfolding from the hero's Play (a shelf's, Explore's), where the hero
/// has it as it rests with the focus on it: none while there are none.
pub(crate) fn hero_picker(fonts: &Fonts, view: &View) -> Vec<Layer> {
    let Some((p, t, list)) = picker_on(view, PickerAt::Hero) else {
        return Vec::new();
    };
    // the hero's word for a film: Resume while it is in progress
    let word = play_word(Some(&p.film));
    let by = HERO_BUTTONS + view.peek.value;
    versions::picker(fonts, p, word, MARGIN, by, view.hero[0].value, t, list, 1.0)
}

/// The hero's second button, and what it becomes on its film's screen.
pub(crate) const DETAILS: &str = "Details";
pub(crate) const OPTIONS: &str = "Options";
/// A series' screen's third: its seasons and episodes.
pub(crate) const EPISODES: &str = "Episodes";
/// The hero's cluster's layer, held through a change to its film's screen (`crate::view`):
/// the screen coming in draws it, the one going out doesn't.
pub(crate) const HERO_HOLD: u8 = 2;

/// An item of shelf `k`'s rows by its id.
fn row_item(c: &Content, id: Option<lib::ItemId>) -> Option<&lib::Item> {
    let id = id?;
    c.rows.iter().flat_map(|r| &r.items).find(|i| i.id == id)
}

/// The pictures of the titles the focus is likely to reach next (`Home::near`), as this
/// layout asks for them once they show, the likeliest first, into `out` (emptied first; while
/// an episode plays, only the next one's still): a
/// title's backdrop and logo at the hero's place, a tile's poster (a wide tile's still or
/// backdrop). Only a title's own artwork: never one of its alternatives, and nothing of a
/// title that is not the library's.
pub fn near_keys(home: &Home, travel: crate::home::Travel, out: &mut Vec<PicKey>) {
    out.clear();
    let key = |id: PictureId, ask: (f32, f32)| {
        Shape::picture(id, ask, Fit::Cover, 0.0, 0.0, 1.0, 1.0, 0.0)
            .pic
            .map(|p| p.key)
    };
    // while an episode plays, the next one's still, for its card
    let next = home.playing.as_ref().and_then(|p| p.up_next());
    if let Some(id) = next.and_then(player::card_still) {
        out.extend(key(id, player::CARD_STILL));
    }
    home.near(travel, &mut |item, shows| {
        let Some(art) = item.artwork.as_deref() else {
            return;
        };
        let tile = match shows {
            crate::home::NearAs::Focused => None,
            crate::home::NearAs::Tile(span) if span > 1 => {
                art.still.or(art.backdrop).and_then(|id| key(id, WIDE_ASK))
            }
            crate::home::NearAs::Tile(_) | crate::home::NearAs::Poster => {
                art.poster.and_then(|id| key(id, POSTER_ASK))
            }
        };
        if shows == crate::home::NearAs::Poster {
            out.extend(tile.filter(|k| !out.contains(k)));
            return;
        }
        let hero = [
            art.backdrop.and_then(|id| key(id, (VIEW_W, VIEW_H))),
            art.logo.and_then(|id| key(id, (LOGO[2], LOGO[3]))),
        ];
        for k in tile.into_iter().chain(hero.into_iter().flatten()) {
            if !out.contains(&k) {
                out.push(k);
            }
        }
    });
    out.truncate(crate::pictures::AHEAD_MOST);
}

/// A full-screen backdrop over the background: darkened at the foot (and by the shade of the
/// frame, [`shade`]).
fn backdrop(id: PictureId, opacity: f32) -> Shape {
    Shape::picture(
        id,
        (VIEW_W, VIEW_H),
        Fit::Cover,
        0.0,
        0.0,
        VIEW_W,
        VIEW_H,
        0.0,
    )
    .params(BACKDROP_FOOT, 0.0)
    .opacity(opacity)
}

/// How far a backdrop has faded in.
fn backdrop_fade(art: Art, id: PictureId) -> f32 {
    backdrop(id, 1.0).pic.map_or(0.0, |p| art.fade(p.key))
}

pub(crate) fn backdrop_of(item: Option<&lib::Item>) -> Option<PictureId> {
    item?.artwork.as_deref()?.backdrop
}

/// A backdrop that follows the focus, at opacity `a`: `now` (the focused title's; none
/// when it has none) over the one held on screen (`mem`), which stays whole until `now` is
/// there and has come in over it: its own fade-in as it arrives, or `mix` (the change's
/// spring) when it was there already. Nothing in between shows: a title focused and left
/// before its backdrop came is never drawn, a late one ignored. A title with no backdrop
/// (none at all, or none to be had) has the held one fade to the background over `mix`.
/// What is drawn is remembered for the next frame: `mem` is written.
pub(crate) fn follow_backdrop(
    mem: &crate::view::BackdropMemory,
    art: Art,
    now: Option<PictureId>,
    mix: f32,
    a: f32,
) -> Vec<Shape> {
    let key = |id: PictureId| backdrop(id, 1.0).pic.map(|p| p.key);
    // a backdrop that will never come is as none
    let now = now.filter(|id| !key(*id).is_some_and(|k| art.pics.missing(k)));
    if mem.now.get() != now {
        // the focus moved on: the one coming stays if it was mostly in already
        if mem.now.get().is_some() && mem.shown.get() >= 0.5 {
            mem.held.set(mem.now.get());
        }
        mem.now.set(now);
    }
    let held = mem.held.get().filter(|h| Some(*h) != now);
    let mut out = Vec::new();
    let shown = match now {
        Some(n) => {
            let change = if held.is_some() { mix } else { 1.0 };
            backdrop_fade(art, n) * change
        }
        None => 0.0,
    };
    if let Some(h) = held {
        let stays = if now.is_some() { 1.0 } else { 1.0 - mix };
        if stays > 0.0 {
            out.push(backdrop(h, a * stays * backdrop_fade(art, h)));
        }
    }
    if let Some(n) = now {
        out.push(backdrop(n, a * shown));
    }
    mem.shown.set(shown);
    if now.is_some() && shown >= 0.999 || now.is_none() && mix >= 0.999 {
        mem.held.set(now);
    }
    out
}

/// What lies over Home's background for page `k`: its hero's backdrop
/// ([`follow_backdrop`]: the one shown held until the new one has come over it), all at
/// opacity `a`; the next hero's asked ahead, unseen. A collection's view has the collection's
/// until its films came.
fn hero_backdrop(home: &Home, view: &View, art: Art, k: usize, a: f32) -> Vec<Shape> {
    let Some(c) = home.page(k) else {
        return Vec::new();
    };
    let mix = view.hero_mix[k].value.clamp(0.0, 1.0);
    let entry = home.collection.as_ref().map(|v| &v.entry);
    let now = backdrop_of(match c.hero {
        None if k == COLLECTION => entry,
        hero => row_item(c, hero),
    });
    let mut out = match view.backdrops.get(k) {
        Some(mem) => follow_backdrop(mem, art, now, mix, a),
        None => Vec::new(),
    };
    if let Some(id) = backdrop_of(home.upcoming_hero(k).and_then(|u| row_item(c, Some(u)))) {
        out.push(backdrop(id, 0.0));
    }
    out
}

fn shelf(
    layer: &mut Layer,
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    k: usize,
    c: &Content,
) -> Vec<Layer> {
    if let Some((title, detail)) = empty_words(c.kind, c.state(home.scan.as_ref())) {
        let top = HERO_TOP;
        text(layer, fonts, Face::Title, &title, MARGIN, top + 60.0, WHITE);
        for (n, l) in fonts
            .wrap(Face::Body, &detail, VIEW_W - 2.0 * MARGIN - 300.0, 3)
            .iter()
            .enumerate()
        {
            text(
                layer,
                fonts,
                Face::Body,
                l,
                MARGIN,
                top + 112.0 + n as f32 * 38.0,
                grey(1.0, 0.72),
            );
        }
        return Vec::new();
    }
    // the hero in a layer of its own: held, with the focus on it, through the change to
    // the screen its Details opens, which draws it in the same place
    let mut held: Vec<Layer> = tab_hero(fonts, home, view, art).into_iter().collect();
    held.extend(hero_picker(fonts, view));
    let focused = match home.focus {
        Focus::Row { row, col } if home.overlay.is_none() => Some((row, col)),
        Focus::Row { .. }
        | Focus::Window
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Explore(_)
        | Focus::Search => None,
    };
    let tops = row_tops(&c.rows);
    let peek = rows_down(view);
    let drop = tile_drop(view);
    // what scrolls with the rows in layers of their own ("Top rated"'s chooser)
    let mut riders = Vec::new();
    // the row the page is at: the focused one, else the first (peeking, or the focus above)
    let anchor = match home.focus {
        Focus::Row { row, .. } => row,
        Focus::Window => home.top_row().unwrap_or(0),
        Focus::Bar(_) | Focus::Hero(_) | Focus::Explore(_) | Focus::Search => 0,
    };
    for (r, (row, ry)) in c.rows.iter().zip(tops).enumerate().take(ROWS) {
        let ry = ry + peek;
        // a row below the focused one (below the first while the rows peek) shows only as it
        // comes up whole: nothing of it at the frame's foot before
        let a = if r > anchor {
            below_alpha(ry - view.page.value + TILE_TOP + tile_size(row.span).1)
        } else {
            1.0
        };
        if a <= 0.0 {
            continue;
        }
        let (shapes0, glyphs0) = (layer.shapes.len(), layer.glyphs.len());
        let scroll = view.rows[k][r].value;
        let pitch = COL * row.span as f32;
        let (tw, _) = tile_size(row.span);
        let ty = ry + TILE_TOP + drop;
        // what is in progress leads the row in a window of its own; the row's own tiles
        // start past it, and take the whole width once the row is scrolled that far
        let lead = row.lead;
        let window = lead.min(LEAD_WINDOW) as f32 * pitch;
        let inner_max = lead.saturating_sub(LEAD_WINDOW) as f32 * pitch;
        let inner = scroll.min(inner_max);
        let strip = (scroll - inner_max).max(0.0);
        let own_x = if lead > 0 { window + LEAD_GAP } else { 0.0 };
        let past = if lead > 0 {
            (strip / own_x).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if lead > 0 && past < 1.0 {
            text(
                layer,
                fonts,
                Face::Heading,
                "Continue",
                MARGIN - strip,
                ry + 32.0,
                grey(1.0, 1.0 - past),
            );
        }
        if crate::home::is_top(row.which) {
            // "Top rated": its window chooser at its title, the score it is ranked by, and a
            // line when nothing of its window is rated
            let tw = text(
                layer,
                fonts,
                Face::Heading,
                row.title,
                MARGIN,
                ry + 32.0,
                WHITE,
            );
            let (mut l, end) = explore::capsule(
                fonts,
                &lib::Window::ALL.map(crate::explore::window_word),
                crate::explore::window_index(home.top[k]),
                view.top_lens[k].value,
                view.top_focus.value,
                MARGIN + tw + explore::CAP_GAP,
                ry + 22.0,
            );
            l.fade = Some(FADE);
            l.alpha *= a;
            riders.push(l);
            {
                let s = home.explore.by_setting;
                let note = format!("by {}", crate::ratings::source_word(s));
                text(
                    layer,
                    fonts,
                    Face::Small,
                    &note,
                    end + 20.0,
                    ry + 30.0,
                    grey(1.0, 0.62),
                );
            }
            if row.items.is_empty() {
                text(
                    layer,
                    fonts,
                    Face::Body,
                    &words::top_empty(c.kind, home.top[k]),
                    MARGIN,
                    ry + TILE_TOP + 30.0,
                    grey(1.0, 0.82),
                );
            }
        } else if row.items.len() > lead || k == COLLECTION {
            // its title stays at the left once its tiles are there, an arrow before it:
            // more lies to the left
            let tx = (MARGIN + own_x - strip).max(MARGIN);
            if past > 0.0 {
                arrow_left(layer, MARGIN + 6.0, ry + 22.0, past);
            }
            // a collection's: its name, cut where it is too long for the frame
            let v = home.collection.as_ref().filter(|_| k == COLLECTION);
            let name = v.map(|v| fonts.fit(Face::Heading, v.name(), VIEW_W - 2.0 * MARGIN));
            text(
                layer,
                fonts,
                Face::Heading,
                name.as_deref().unwrap_or(row.title),
                tx + 26.0 * past,
                ry + 32.0,
                WHITE,
            );
            if let Some(line) = v.and_then(|v| v.line()) {
                let y = ry + TILE_TOP + 30.0;
                text(layer, fonts, Face::Body, line, MARGIN, y, grey(1.0, 0.82));
            }
        }
        let tag = c.kind == lib::Kind::Shows;
        let place = |col: usize| -> Option<(f32, bool)> {
            if col < lead {
                let u = col as f32 * pitch - inner;
                // past the window: not shown; its last place faded while more follow
                if u >= window - 1.0 {
                    return None;
                }
                let faded = lead >= LEAD_WINDOW
                    && u > window - pitch * 1.5
                    && row.items.len() > lead
                    && focused != Some((r, col));
                Some((MARGIN + u - strip, faded))
            } else {
                Some((MARGIN + own_x + (col - lead) as f32 * pitch - strip, false))
            }
        };
        let draw = |layer: &mut Layer, col: usize, x: f32, faded: bool| {
            let f = view.tile((k, r, col));
            let tagged = tag && col < lead;
            // a series' tile: its poster and name, not the episode it stands for; one that
            // waits for its next episode says that one, with no mark of the one watched
            let own = &row.items[col];
            let face = if tag && !tagged {
                Some(series_face(own))
            } else {
                home.awaited(own)
                    .filter(|_| tagged)
                    .map(|a| words::awaited_face(own, a))
            };
            let item = face.as_ref().unwrap_or(own);
            row_tile(layer, fonts, art, item, row.span, tagged, faded, x, ty, f);
        };
        let mut last: Option<(usize, f32, bool)> = None;
        for col in 0..row.items.len() {
            let Some((x, faded)) = place(col) else {
                continue;
            };
            if x + tw < -pitch || x > VIEW_W + pitch {
                continue;
            }
            // the focused tile (or the one fading) last, over its neighbours
            let f = view.tile((k, r, col));
            if focused == Some((r, col)) || (f > 0.01 && last.is_none()) {
                if let Some((lc, lx, lf)) = last.replace((col, x, faded)) {
                    draw(layer, lc, lx, lf);
                }
                continue;
            }
            draw(layer, col, x, faded);
        }
        if let Some((lc, lx, lf)) = last {
            draw(layer, lc, lx, lf);
        }
        if a < 1.0 {
            dim_since(layer, shapes0, glyphs0, a);
        }
    }
    riders.extend(held);
    riders
}

/// The targets of Settings' springs (`crate::view`): `col_scroll` its last.
pub fn settings_targets(home: &Home, col_scroll: f32) -> settings_pane::Targets {
    settings_pane::targets(home, col_scroll)
}

fn pane(layer: &mut Layer, fonts: &Fonts, title: &str, body: &str, y: f32, h: f32) {
    let w = VIEW_W - 2.0 * MARGIN;
    layer.shapes.push(shadow(
        [MARGIN, y, w, h],
        R_PANE,
        40.0,
        16.0,
        grey(0.0, 0.35),
    ));
    layer.shapes.push(glass(MARGIN, y, w, h, R_PANE, 0.0, TINT));
    centred(
        layer,
        fonts,
        Face::Title,
        title,
        VIEW_W * 0.5,
        y + h * 0.42,
        WHITE,
    );
    centred(
        layer,
        fonts,
        Face::Body,
        body,
        VIEW_W * 0.5,
        y + h * 0.42 + 64.0,
        grey(1.0, 0.75),
    );
}

fn power_menu(fonts: &Fonts, home: &Home, view: &View) -> Option<Layer> {
    let t = view.menu.value;
    if t <= 0.01 {
        return None;
    }
    let items = bar_items(fonts, view);
    let (px, pw) = items[Item::Power.index()];
    let w = 340.0;
    let row_h = 60.0;
    let h = row_h * PowerItem::ALL.len() as f32 + 2.0 * BAR_PAD;
    let x = (px + pw + BAR_PAD - w).min(VIEW_W - MARGIN - w);
    let y = BAR_TOP + ITEM + 2.0 * BAR_PAD + 14.0 - 10.0 * (1.0 - t);
    let focused = match home.overlay {
        Some(Overlay::Power(i)) => Some(i),
        Some(Overlay::Settings) | None => None,
    };
    let mut menu = Layer {
        alpha: t,
        ..Layer::new()
    };
    menu.shapes
        .push(shadow([x, y, w, h], 40.0, 30.0, 14.0, grey(0.0, 0.40)));
    menu.shapes.push(glass(x, y, w, h, 40.0, 0.0, TINT));
    for (n, item) in PowerItem::ALL.iter().enumerate() {
        let iy = y + BAR_PAD + n as f32 * row_h;
        if focused == Some(*item) {
            menu.shapes.push(glass(
                x + BAR_PAD,
                iy,
                w - 2.0 * BAR_PAD,
                row_h,
                row_h * 0.5,
                1.0,
                LENS,
            ));
        }
        let a = if item.enabled() { 1.0 } else { 0.4 };
        text(
            &mut menu,
            fonts,
            Face::Body,
            item.word(),
            x + 34.0,
            iy + row_h * 0.5 + 9.0,
            grey(1.0, a),
        );
    }
    Some(menu)
}

/// A position as h:mm:ss or m:ss.
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A message's words' widest, the most lines they take and a line's pitch.
const TOAST_WORDS: f32 = 1400.0;
const TOAST_LINES: usize = 4;
const TOAST_PITCH: f32 = 36.0;

fn toast(fonts: &Fonts, view: &View, over_video: bool, lift: f32) -> Option<Layer> {
    let t = view.toast.value;
    if t <= 0.01 || view.toast_text.is_empty() {
        return None;
    }
    let lines = fonts.wrap(Face::Body, &view.toast_text, TOAST_WORDS, TOAST_LINES);
    let widest = lines.iter().map(|s| fonts.measure(Face::Body, s));
    let w = widest.fold(0.0, f32::max) + 72.0;
    let more = lines.len().saturating_sub(1) as f32 * TOAST_PITCH;
    let h = 64.0 + more;
    let r = 32.0;
    let x = ((VIEW_W - w) * 0.5).round();
    // over video it only fades, in its place (no slide at 24 Hz), more lines under the first;
    // else they grow up from the bottom
    let rise = if over_video { more } else { 12.0 * (1.0 - t) };
    let y = VIEW_H - 72.0 - h - lift + rise;
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], r, 24.0, 10.0, grey(0.0, 0.35)));
    let g = if over_video {
        Shape::new(Kind::Glass, x, y, w, h, r)
            .params(0.0, 1.0)
            .color([0.06, 0.07, 0.09, 0.55])
    } else {
        glass(x, y, w, h, r, 0.0, TINT)
    };
    l.shapes.push(g);
    for (i, s) in lines.iter().enumerate() {
        text(
            &mut l,
            fonts,
            Face::Body,
            s,
            x + 36.0,
            y + 41.0 + i as f32 * TOAST_PITCH,
            WHITE,
        );
    }
    Some(l)
}

/// The arrival notice's capsule: its height, the room round its words, its words' widest.
const NOTICE_H: f32 = 52.0;
const NOTICE_PAD: f32 = 28.0;
const NOTICE_WORDS: f32 = 620.0;
/// Over the video its top, under the player's messages' line, its right end at the margin.
const NOTICE_TOP_OVER_VIDEO: f32 = 134.0;
/// The gap between the notice and the bars' glass (`crate::explore`'s switch's: wider than
/// the reach at which two glasses bend each other).
const NOTICE_GAP: f32 = 26.0;

/// Where the arrival notice is (`[x, y, w, h]`) for words `w` wide: in the bars' band, its
/// right end [`NOTICE_GAP`] left of the clock bar at its widest (Settings' or Power's word
/// open, any time of day, both circles there), centred on the bars' line, so it never moves as the bars open
/// and close; over the video (no bars there) at the top right, under the line the player's
/// messages take. It never moves while it shows: it only fades.
pub fn notice_rect(fonts: &Fonts, words_w: f32, over_video: bool) -> [f32; 4] {
    let w = words_w + 2.0 * NOTICE_PAD;
    if over_video {
        return [VIEW_W - MARGIN - w, NOTICE_TOP_OVER_VIDEO, w, NOTICE_H];
    }
    let widest = [Item::Settings, Item::Power]
        .iter()
        .map(|open| {
            Item::ALL
                .iter()
                .filter(|i| i.right())
                .map(|i| item_width(fonts, *i, if i == open { 1.0 } else { 0.0 }))
                .sum::<f32>()
        })
        .fold(0.0, f32::max)
        + ITEM_GAP;
    // the clock's at its widest time of day
    let clock = ["00:00", "18:48", "23:59"]
        .map(|t| fonts.measure(Face::Label, t))
        .into_iter()
        .fold(0.0, f32::max)
        + 30.0;
    let circles = Ring::ALL.len() as f32 * (RING + RING_GAP);
    let left = VIEW_W - MARGIN - 2.0 * BAR_PAD - widest - clock - circles;
    let h = ITEM + 2.0 * BAR_PAD;
    [
        left - NOTICE_GAP - w,
        BAR_TOP + (h - NOTICE_H) * 0.5,
        w,
        NOTICE_H,
    ]
}

/// The arrival notice (`crate::arrivals`): a small glass capsule, its lead dimmer than what
/// came; it only fades, in its place, everywhere (the player's rule over video, kept on Home
/// too so it reads as one thing). Never over the wizard (`hidden`, 0 to 1).
fn notice(fonts: &Fonts, view: &View, over_video: bool, hidden: f32) -> Option<Layer> {
    let t = view.notice.value * (1.0 - hidden);
    let n = &view.notice_text;
    if t <= 0.01 || n.text.is_empty() {
        return None;
    }
    let lead = if n.lead.is_empty() {
        String::new()
    } else {
        format!("{} ", n.lead)
    };
    let lead_w = fonts.measure(Face::Label, &lead);
    let text = fonts.fit(Face::Label, &n.text, NOTICE_WORDS - lead_w);
    let words_w = lead_w + fonts.measure(Face::Label, &text);
    let [x, y, w, h] = notice_rect(fonts, words_w, over_video);
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], h * 0.5, 18.0, 6.0, grey(0.0, 0.30)));
    let g = if over_video {
        Shape::new(Kind::Glass, x, y, w, h, h * 0.5)
            .params(0.0, 1.0)
            .color([0.06, 0.07, 0.09, 0.62])
    } else {
        glass(x, y, w, h, h * 0.5, 0.0, TINT)
    };
    l.shapes.push(g);
    let base = y + h * 0.5 + 9.0;
    if !lead.is_empty() {
        text_at(&mut l, fonts, &lead, x + NOTICE_PAD, base, grey(1.0, 0.72));
    }
    text_at(&mut l, fonts, &text, x + NOTICE_PAD + lead_w, base, WHITE);
    Some(l)
}

fn text_at(l: &mut Layer, fonts: &Fonts, s: &str, x: f32, y: f32, c: [f32; 4]) {
    text(l, fonts, Face::Label, s, x.round(), y, c);
}

/// The frame for Home and its view at `now`, on an output of `transfer`, with no library
/// picture on the GPU (the tests' frame).
#[cfg(test)]
pub fn scene(home: &Home, view: &View, fonts: &Fonts, now: Duration, transfer: Transfer) -> Scene {
    scene_with(home, view, fonts, &Pictures::new(), now, transfer)
}

/// The frame for Home and its view at `now`, on an output of `transfer`, its library
/// pictures as `pics` has them (`crate::pictures`: the scene names them; the store resolves
/// them to textures before it is drawn).
pub fn scene_with(
    home: &Home,
    view: &View,
    fonts: &Fonts,
    pics: &Pictures,
    now: Duration,
    transfer: Transfer,
) -> Scene {
    let art = Art { pics, now };
    if let Some(item) = home.going_down {
        // the core took a reboot or a shutdown: only that, over the background
        let mut l = Layer::new();
        pane(
            &mut l,
            fonts,
            item.going(),
            "Tern is closing; the screen goes dark in a moment.",
            360.0,
            340.0,
        );
        let mut scene = Scene::new(Backdrop::Background, vec![l], transfer, home.frost());
        scene.blur = home.blur;
        return scene;
    }
    if home.playing.is_some() {
        let mut layers = player::layers(fonts, home, view, art, now);
        layers.extend(toast(fonts, view, true, player::TOAST_LIFT));
        layers.extend(notice(fonts, view, true, 0.0));
        let mut scene = Scene::new(Backdrop::Clear, layers, transfer, home.frost());
        scene.blur = home.blur;
        return scene;
    }
    // the browser or a full list comes in over the tab, which fades out under it; a show's
    // episodes over the full list
    // (each there or not: the change from one screen to another is one cross-fade, the
    // view's turn, the same everywhere)
    let there = |on: bool| if on { 1.0 } else { 0.0 };
    let b = there(home.browser.is_some());
    let a = there(home.all.is_some());
    let e = there(home.show.is_some());
    // a film's own screen takes the whole frame (no bars, nothing of what it was opened
    // from), an Explore film's too
    let d = if home.detail.is_some() || home.explore_detail.is_some() {
        1.0
    } else {
        0.0
    };
    let mut content = Layer {
        alpha: (1.0 - b) * (1.0 - a) * (1.0 - e) * (1.0 - d),
        fade: Some(FADE),
        ..Layer::new()
    };
    // a title's hero that slides coming down to its place (and Back): the tab's page stays,
    // its rows going down out of the frame, its bars fading
    let slide = film_slide(view);
    let d = if slide.is_some() { 0.0 } else { d };
    content.alpha = (1.0 - b) * (1.0 - a) * (1.0 - e) * (1.0 - d);
    // the content moves with the page's scroll; Explore's half slides up a little as it
    // comes in too (not its switch, which stays under the quad-bar). A tab only fades
    let shift = -view.page.value;
    let half_shift = if home.tab == Tab::Explore {
        24.0 * (1.0 - view.half_in.value)
    } else {
        0.0
    };
    let mut background = Vec::new();
    // what scrolls with the content in layers of its own (Explore's window chooser)
    let mut riders: Vec<Layer> = Vec::new();
    // what stays put over it (Explore's switch, under the quad-bar)
    let mut fixed: Vec<Layer> = Vec::new();
    match home.tab.shelf() {
        Some(k) => {
            if let Some(c) = home.page(k) {
                riders.extend(shelf(&mut content, fonts, home, view, art, k, c));
                if c.state(home.scan.as_ref()) == ShelfState::Rows {
                    let over = (1.0 - b) * (1.0 - a) * (1.0 - d);
                    background = hero_backdrop(home, view, art, k, over);
                }
            }
        }
        None if home.tab == Tab::Explore => {
            riders = explore::content(&mut content, fonts, home, view, art);
            // the page fades out before it reaches the switch
            content.fade = Some(explore::PAGE_FADE);
            fixed.push(explore::switch(fonts, home, view));
            fixed.extend(explore::hero_seasons(fonts, home, view));
            let over = (1.0 - b) * (1.0 - a) * (1.0 - d);
            background = explore::backdrop(home, view, art, over);
        }
        None => riders = search::content(&mut content, fonts, home, view, art),
    }
    // more above or below the focused row: the carets at the bottom left, fixed
    fixed.extend(more_carets(fonts, view));
    let content_alpha = content.alpha;
    let shift = shift + half_shift;
    for l in std::iter::once(&mut content).chain(riders.iter_mut()) {
        for s in &mut l.shapes {
            s.y += shift;
        }
        for g in &mut l.glyphs {
            g.y += shift;
            // on whole pixels, but for a letter on its way to another size ([`Growing`]):
            // that one moves as evenly as what it stands on
            if g.h == g.atlas[3] as f32 {
                g.y = g.y.round();
            }
        }
        l.alpha = content_alpha.min(l.alpha);
    }
    for l in &mut fixed {
        l.alpha = content_alpha.min(l.alpha) * (1.0 - slide.unwrap_or(0.0));
    }
    if let Some(v) = home.show.as_ref().filter(|_| e > 0.0)
        && let Some(id) = backdrop_of(Some(&v.item))
    {
        background.push(backdrop(id, e * backdrop_fade(art, id)));
    }
    // (sliding, the title's over the tab's hero's, which is the same title's)
    let own = match (&home.detail, &home.explore_detail) {
        (Some(v), _) => backdrop_of(Some(&v.item)),
        (None, Some(v)) => v.item.backdrop,
        (None, None) => match view.sliding_out() {
            Some((TitleScreen::Film(v), _)) => backdrop_of(Some(&v.item)),
            Some((TitleScreen::Title(v), _)) => v.item.backdrop,
            None => None,
        },
    };
    if let Some(id) = own {
        background.push(backdrop(id, backdrop_fade(art, id) * slide.unwrap_or(1.0)));
    }
    // a show's bar of seasons takes the place of Home's bars; a collection's view has none
    let mut top = Layer {
        alpha: (1.0 - e) * (1.0 - d) * there(home.tab != Tab::Collection),
        steady: true,
        ..Layer::new()
    };
    bar(&mut top, fonts, view, home.wall);
    top.alpha *= 1.0 - slide.unwrap_or(0.0);
    // Settings is a view of its own: Home's page fades out beneath it, so nothing of the
    // page shows through the pane's glass (at a low frost its words would)
    let s = view.settings.value;
    let mut layers = vec![content];
    layers.extend(riders);
    layers.extend(fixed);
    if b > 0.0 {
        layers.extend(browser::layers(fonts, home, view, b));
    }
    if a > 0.0 {
        layers.extend(full::layers(
            fonts,
            home,
            view,
            art,
            a * (1.0 - e) * (1.0 - d),
        ));
    }
    if e > 0.0 {
        layers.extend(show::layers(fonts, home, view, art, e * (1.0 - d)));
    }
    // (sliding too, their cluster coming down; nothing of them on the way back)
    layers.extend(detail::layers(fonts, home, view, art, 1.0));
    layers.extend(explore::detail_layers(fonts, home, view, art, 1.0));
    // a title's screen going back (Back from it): its lower part going down out of the
    // frame, its cluster to the hero's place (the hero's own, held, draws it there)
    if let Some((t, p)) = view.closing() {
        let cluster = !view.morph_held;
        layers.extend(match t {
            TitleScreen::Film(v) => {
                detail::screen(fonts, home, view, art, v, p, 1.0, cluster, 0.0, None)
            }
            TitleScreen::Title(v) => {
                explore::title_screen(fonts, home, view, art, v, p, 1.0, cluster, 0.0)
            }
        });
    }
    // the wizard over everything, its parts on the TV too: Home fades out beneath it, its
    // bars as well, and stays out until it ends
    let wz = view.wiz.shown.value.clamp(0.0, 1.0);
    // what a turn is drawn from (`crate::once`): the page as it shows with the pane away,
    // and the bars over it, where Settings may turn over them next (it is open, or the focus
    // is on its entry in the bar; Home's own screen, no wizard). With the blur off nothing
    // is blurred, ahead or not: no turn is said, and each frame is drawn whole
    let may_turn = s > 0.0 || home.focus == crate::home::Focus::Bar(crate::home::Item::Settings);
    let turns = home.blur && may_turn && wz <= 0.0 && top.alpha > 0.99;
    let mut turn = turns.then(|| {
        Box::new(crate::scene::Turn {
            page: layers.iter().filter(|l| l.alpha > 0.01).cloned().collect(),
            over: vec![top.clone()],
            area: settings_pane::area(),
            now: None,
        })
    });
    for l in &mut layers {
        l.alpha *= (1.0 - s) * (1.0 - wz);
    }
    layers.retain(|l| l.alpha > 0.01);
    top.alpha *= 1.0 - wz;
    if top.alpha > 0.01 {
        layers.push(top);
    }
    if s > 0.01 {
        if let Some(t) = turn.as_mut() {
            t.now = Some(crate::scene::Turning {
                scrim: layers.len(),
                pane: layers.len() + 1,
                s,
            });
        }
        let mut scrim = Layer::new();
        scrim
            .shapes
            .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color(grey(0.0, 0.45 * s)));
        layers.push(scrim);
        layers.extend(settings_pane::layers(
            fonts,
            home,
            view,
            settings_pane::PANE_Y + settings_pane::RISE * (1.0 - s),
            s,
        ));
    }
    if wz > 0.01 {
        layers.extend(wizard::layers(fonts, home, view, now, wz));
    }
    layers.extend(power_menu(fonts, home, view));
    layers.extend(toast(fonts, view, false, 0.0));
    let hidden = if home.wizard.is_some() { 1.0 } else { wz };
    layers.extend(notice(fonts, view, false, hidden));
    Scene {
        backdrop: Backdrop::Background,
        background,
        shade: shade::shade(fonts, home, view),
        layers,
        transfer,
        frost: home.frost(),
        blur: home.blur,
        turn,
    }
}

mod browser;
mod detail;
mod explore;
mod full;
mod overview;
mod player;
mod scrollbar;
mod search;
mod settings_pane;
mod shade;
mod show;
#[cfg(test)]
mod tests;
mod versions;
mod wizard;
