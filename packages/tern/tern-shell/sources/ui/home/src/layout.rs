// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Where everything goes: Home and its view made into a [`Scene`], on the 1080p frame
//! (docs/ui/design.md; the look in docs/logs/2026-12-15-home-v1.md until docs/ui/design.md
//! takes it). Top to bottom: the bar (Search, Movies, TV, Explore at the left; Settings and
//! Power at the right), then the tab: on Movies and TV the hero (a title, its details, Play
//! and Details) and three rows of tiles; on Search and Explore a pane. Over them the Power
//! menu, Settings, a message. While a file plays only the playback pill, over the video.
//!
//! The content scrolls under the bar's band, fading out before it reaches the bar, so the
//! glass of the bar only ever has the background beneath it (the background is blurred once,
//! ADR-0012's measured budget for glass over a still backdrop).

use std::time::Duration;

use tern_api::plane::Transfer;
use tern_api::playback::status::PlayState;

use crate::home::{
    Content, Focus, Home, Item, Overlay, PowerItem, ROWS, Tab, list_error_text, title_of,
};
use crate::library::Shelf;
use crate::scene::{Backdrop, GlyphQuad, Kind, Layer, Scene, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts, Icon, IconSize};
use crate::view::View;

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
/// The rows: the first's top, the distance between rows; a tile and the distance between
/// tiles.
const ROW_TOP: f32 = 472.0;
const ROW_STEP: f32 = 272.0;
const TILE_W: f32 = 320.0;
const TILE_H: f32 = 180.0;
pub const PITCH: f32 = TILE_W + 28.0;
const TILE_TOP: f32 = 50.0;
/// The page scrolls so the focused row's tiles end this far above the frame's bottom.
const BOTTOM_ROOM: f32 = 48.0;
/// The focused tile grows by this much.
const TILE_GROW: f32 = 0.08;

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

/// Text at `x`, its baseline at `y`; its width. Glyphs land on whole pixels.
fn text(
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
    let mut pen = x;
    let base = y.round();
    let mut prev: Option<char> = None;
    for c in s.chars() {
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
            let a = ((right - gr) / 10.0 + 1.0).clamp(0.0, 1.0);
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
fn icon(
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

/// The page's scroll for the focus: none on the bar and the hero; on a row, enough for its
/// tiles (the focused one grown) to end [`BOTTOM_ROOM`] above the bottom.
pub fn page_scroll(home: &Home) -> f32 {
    match home.focus {
        Focus::Row { row, .. } if home.tab.shelf().is_some() => {
            let bottom =
                ROW_TOP + row as f32 * ROW_STEP + TILE_TOP + TILE_H * (1.0 + TILE_GROW * 0.5);
            (bottom - (VIEW_H - BOTTOM_ROOM)).max(0.0)
        }
        Focus::Row { .. } | Focus::Bar(_) | Focus::Hero(_) => 0.0,
    }
}

/// An item's width now: the icon's, and its word's as it opens.
fn item_width(fonts: &Fonts, item: Item, open: f32) -> f32 {
    let word = fonts.measure(Face::Label, item.word());
    ITEM + (WORD_AT + word + WORD_END - ITEM) * open.clamp(0.0, 1.0)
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

fn bar(layer: &mut Layer, fonts: &Fonts, view: &View) {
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
        let x0 = first.0.min(last.0) - BAR_PAD;
        let x1 = (first.0 + first.1).max(last.0 + last.1) + BAR_PAD;
        let h = ITEM + 2.0 * BAR_PAD;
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

/// A stand-in's colour from its name: a hue, and a second one near it for the shader.
fn art_colours(name: &str) -> ([f32; 4], f32, f32) {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.bytes() {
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

fn tile(layer: &mut Layer, fonts: &Fonts, name: &str, x: f32, y: f32, focus: f32) {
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
    let (colour, hue2, seed) = art_colours(name);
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
    let lines = fonts.wrap(Face::Small, name, w - 2.0 * pad, 2);
    let line_h = 27.0;
    let mut base = y + h - pad - (lines.len().saturating_sub(1)) as f32 * line_h;
    for l in &lines {
        text(layer, fonts, Face::Small, l, x + pad, base, grey(1.0, 0.96));
        base += line_h;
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
    let word_w = fonts.measure(Face::Label, word);
    let lead = if with.is_some() { 60.0 } else { 30.0 };
    let w = lead + word_w + 30.0;
    let grow = 1.0 + 0.05 * focus;
    let (gw, gh) = (w * grow, BUTTON_H * grow);
    let (gx, gy) = (x - (gw - w) * 0.5, y - (gh - BUTTON_H) * 0.5);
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
    if let Some(i) = with {
        icon(
            layer,
            fonts,
            i,
            true,
            IconSize::Button,
            x + 34.0,
            y + BUTTON_H * 0.5,
            WHITE,
        );
    }
    text(
        layer,
        fonts,
        Face::Label,
        word,
        x + lead,
        y + BUTTON_H * 0.5 + 9.0,
        WHITE,
    );
    w
}

/// The words of a shelf with nothing to show.
fn empty_words(shelf: &Shelf) -> (&'static str, &'static str) {
    match shelf {
        Shelf::Looking => (
            "Looking for your media\u{2026}",
            "The places are being listed.",
        ),
        Shelf::Empty => (
            "Nothing here yet",
            "Add a network share or plug in a USB drive to see it here.",
        ),
        Shelf::Failed(kind) => (
            list_error_text(*kind),
            "Tern will look again at the next start.",
        ),
        Shelf::Ready(_) => ("", ""),
    }
}

fn shelf(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View, k: usize, c: &Content) {
    let top = HERO_TOP;
    let Some(hero) = c.rows.first().and_then(|r| r.entries.first()) else {
        let (title, detail) = empty_words(&c.shelf);
        text(layer, fonts, Face::Title, title, MARGIN, top + 60.0, WHITE);
        text(
            layer,
            fonts,
            Face::Body,
            detail,
            MARGIN,
            top + 112.0,
            grey(1.0, 0.72),
        );
        return;
    };
    let title = fonts.fit(Face::Title, &title_of(hero), 1300.0);
    text(layer, fonts, Face::Title, &title, MARGIN, top + 60.0, WHITE);
    text(
        layer,
        fonts,
        Face::Body,
        "A stand-in: posters, years and plots come with the library.",
        MARGIN,
        top + 112.0,
        grey(1.0, 0.72),
    );
    let by = top + 164.0;
    let w = button(
        layer,
        fonts,
        Some(Icon::Play),
        "Play",
        MARGIN,
        by,
        view.hero[0].value,
    );
    button(
        layer,
        fonts,
        None,
        "Details",
        MARGIN + w + 22.0,
        by,
        view.hero[1].value,
    );
    let focused = match home.focus {
        Focus::Row { row, col } if home.overlay.is_none() => Some((row, col)),
        Focus::Row { .. } | Focus::Bar(_) | Focus::Hero(_) => None,
    };
    for (r, row) in c.rows.iter().enumerate().take(ROWS) {
        let ry = ROW_TOP + r as f32 * ROW_STEP;
        text(
            layer,
            fonts,
            Face::Heading,
            row.title,
            MARGIN,
            ry + 32.0,
            WHITE,
        );
        let scroll = view.rows[k][r].value;
        let ty = ry + TILE_TOP;
        let mut last: Option<(usize, f32)> = None;
        for (col, e) in row.entries.iter().enumerate() {
            let x = MARGIN + col as f32 * PITCH - scroll;
            if x + TILE_W < -PITCH || x > VIEW_W + PITCH {
                continue;
            }
            let f = view.tile((k, r, col));
            // the focused tile (or the one fading) last, over its neighbours
            if focused == Some((r, col)) || (f > 0.01 && last.is_none()) {
                if let Some((lc, lx)) = last.replace((col, x)) {
                    tile(
                        layer,
                        fonts,
                        &title_of(&row.entries[lc]),
                        lx,
                        ty,
                        view.tile((k, r, lc)),
                    );
                }
                continue;
            }
            tile(layer, fonts, &title_of(e), x, ty, f);
        }
        if let Some((lc, lx)) = last {
            tile(
                layer,
                fonts,
                &title_of(&row.entries[lc]),
                lx,
                ty,
                view.tile((k, r, lc)),
            );
        }
    }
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

/// Settings' pane, its top at `y`: one control for now, the glass's frost, focused; dimmed,
/// unfocused and saying why when the box's configuration fixes it.
fn settings(layer: &mut Layer, fonts: &Fonts, home: &Home, y: f32) {
    let w = VIEW_W - 2.0 * MARGIN;
    let h = 840.0;
    layer.shapes.push(shadow(
        [MARGIN, y, w, h],
        R_PANE,
        40.0,
        16.0,
        grey(0.0, 0.35),
    ));
    layer.shapes.push(glass(MARGIN, y, w, h, R_PANE, 0.0, TINT));
    text(
        layer,
        fonts,
        Face::Title,
        "Settings",
        MARGIN + 80.0,
        y + 120.0,
        WHITE,
    );
    // the control: its name, a track filled to the value with a knob on it, the value
    let (cx, cw, ch) = (MARGIN + 56.0, w - 112.0, 96.0);
    let cy = y + 180.0;
    layer.shapes.push(shadow(
        [cx, cy, cw, ch],
        ch * 0.5,
        14.0,
        4.0,
        grey(0.0, 0.25),
    ));
    let fixed = home.frost_fixed;
    let (lens, ink) = if fixed {
        (
            glass(cx, cy, cw, ch, ch * 0.5 * R_PILL, 0.0, TINT),
            grey(1.0, 0.5),
        )
    } else {
        (glass(cx, cy, cw, ch, ch * 0.5 * R_PILL, 1.0, LENS), WHITE)
    };
    layer.shapes.push(lens);
    let mid = cy + ch * 0.5;
    text(
        layer,
        fonts,
        Face::Label,
        "Glass frost",
        cx + 44.0,
        mid + 9.0,
        ink,
    );
    let p = home.frost_percent;
    let value = format!("{p}%");
    let vw = fonts.measure(Face::Label, &value);
    text(
        layer,
        fonts,
        Face::Label,
        &value,
        cx + cw - 44.0 - vw,
        mid + 9.0,
        ink,
    );
    let (tx, tw) = (cx + 360.0, cw - 360.0 - 180.0);
    let done = f32::from(p) / 100.0;
    layer.shapes.push(
        Shape::new(Kind::Progress, tx, mid - 4.0, tw, 8.0, 4.0)
            .params(done, 0.0)
            .color(ink),
    );
    let knob = 28.0;
    let kx = tx + tw * done - knob * 0.5;
    layer.shapes.push(shadow(
        [kx, mid - knob * 0.5, knob, knob],
        knob * 0.5,
        8.0,
        2.0,
        grey(0.0, 0.35),
    ));
    layer
        .shapes
        .push(Shape::new(Kind::Fill, kx, mid - knob * 0.5, knob, knob, knob * 0.5).color(ink));
    text(
        layer,
        fonts,
        Face::Body,
        if fixed {
            "This box's configuration sets the glass frost. Back returns to Home."
        } else {
            "Left and Right set how frosted the glass is. Back returns to Home."
        },
        cx + 44.0,
        cy + ch + 56.0,
        grey(1.0, 0.72),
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

/// The pill over the video: what plays, its state, its position.
fn pill(fonts: &Fonts, home: &Home, view: &View, now: Duration) -> Option<Layer> {
    let p = home.playing.as_ref()?;
    let t = view.pill.value;
    if t <= 0.01 {
        return None;
    }
    let (w, h) = (1120.0, 100.0);
    let x = (VIEW_W - w) * 0.5;
    let y = VIEW_H - 64.0 - h + 16.0 * (1.0 - t);
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    // over video: the still fallback (no tap sampled yet, docs/logs: where it plugs in)
    l.shapes.push(
        Shape::new(Kind::Glass, x, y, w, h, h * 0.5)
            .params(0.0, 1.0)
            .color([0.06, 0.07, 0.09, 0.55]),
    );
    let state = match p.state {
        PlayState::Paused => Icon::Play,
        PlayState::Playing | PlayState::Opening => Icon::Pause,
    };
    icon(
        &mut l,
        fonts,
        state,
        true,
        IconSize::Pill,
        x + 56.0,
        y + h * 0.5,
        WHITE,
    );
    let tx = x + 100.0;
    let time = match (p.state, home.position(now), p.duration) {
        (PlayState::Opening, _, _) => "Opening\u{2026}".to_string(),
        (_, Some(at), Some(d)) => format!("{} / {}", clock(at.min(d)), clock(d)),
        (_, Some(at), None) => clock(at),
        (_, None, _) => String::new(),
    };
    let time_w = fonts.measure(Face::Body, &time);
    let right = x + w - 44.0;
    let title = fonts.fit(Face::Label, &p.title, right - time_w - 32.0 - tx);
    text(&mut l, fonts, Face::Label, &title, tx, y + 44.0, WHITE);
    text(
        &mut l,
        fonts,
        Face::Body,
        &time,
        right - time_w,
        y + 44.0,
        grey(1.0, 0.8),
    );
    if let (Some(at), Some(d)) = (home.position(now), p.duration)
        && !d.is_zero()
        && p.state != PlayState::Opening
    {
        {
            let done = (at.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0);
            l.shapes.push(
                Shape::new(Kind::Progress, tx, y + 64.0, right - tx, 8.0, 4.0)
                    .params(done, 0.0)
                    .color(WHITE),
            );
        }
    }
    Some(l)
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

fn toast(fonts: &Fonts, view: &View, over_video: bool, lift: f32) -> Option<Layer> {
    let t = view.toast.value;
    if t <= 0.01 || view.toast_text.is_empty() {
        return None;
    }
    let s = fonts.fit(Face::Body, &view.toast_text, 1400.0);
    let w = fonts.measure(Face::Body, &s) + 72.0;
    let h = 64.0;
    let x = ((VIEW_W - w) * 0.5).round();
    let y = VIEW_H - 72.0 - h - lift + 12.0 * (1.0 - t);
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], h * 0.5, 24.0, 10.0, grey(0.0, 0.35)));
    let g = if over_video {
        Shape::new(Kind::Glass, x, y, w, h, h * 0.5)
            .params(0.0, 1.0)
            .color([0.06, 0.07, 0.09, 0.55])
    } else {
        glass(x, y, w, h, h * 0.5, 0.0, TINT)
    };
    l.shapes.push(g);
    text(
        &mut l,
        fonts,
        Face::Body,
        &s,
        x + 36.0,
        y + h * 0.5 + 9.0,
        WHITE,
    );
    Some(l)
}

/// The frame for Home and its view at `now`, on an output of `transfer`.
pub fn scene(home: &Home, view: &View, fonts: &Fonts, now: Duration, transfer: Transfer) -> Scene {
    if home.playing.is_some() {
        let lift = if view.pill.value > 0.01 { 130.0 } else { 0.0 };
        let layers = [pill(fonts, home, view, now), toast(fonts, view, true, lift)]
            .into_iter()
            .flatten()
            .collect();
        return Scene {
            backdrop: Backdrop::Clear,
            layers,
            transfer,
            frost: home.frost(),
        };
    }
    let mut content = Layer {
        alpha: view.content.value,
        fade: Some(FADE),
        ..Layer::new()
    };
    // the content slides up a little as it comes in, and with the page's scroll
    let shift = 24.0 * (1.0 - view.content.value) - view.page.value;
    match home.tab.shelf() {
        Some(k) => {
            if let Some(c) = home.content.get(k) {
                shelf(&mut content, fonts, home, view, k, c);
            }
        }
        None => {
            let (title, body) = match home.tab {
                Tab::Search => ("Search", "Searching your media comes in a later version."),
                Tab::Explore | Tab::Movies | Tab::Tv => {
                    ("Explore", "Something to explore comes in a later version.")
                }
            };
            pane(&mut content, fonts, title, body, HERO_TOP, 760.0);
        }
    }
    for s in &mut content.shapes {
        s.y += shift;
    }
    for g in &mut content.glyphs {
        g.y = (g.y + shift).round();
    }
    let mut top = Layer::new();
    bar(&mut top, fonts, view);
    let mut layers = vec![content, top];
    let s = view.settings.value;
    if s > 0.01 {
        let mut scrim = Layer::new();
        scrim
            .shapes
            .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color(grey(0.0, 0.45 * s)));
        let mut l = Layer {
            alpha: s,
            ..Layer::new()
        };
        settings(&mut l, fonts, home, 150.0 + 20.0 * (1.0 - s));
        layers.push(scrim);
        layers.push(l);
    }
    layers.extend(power_menu(fonts, home, view));
    layers.extend(toast(fonts, view, false, 0.0));
    Scene {
        backdrop: Backdrop::Background,
        layers,
        transfer,
        frost: home.frost(),
    }
}

#[cfg(test)]
mod tests;
