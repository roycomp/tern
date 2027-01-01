// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show's seasons and episodes, on the 1080p frame, under the bar in place of the full
//! list, over the show's backdrop: the show's logo (else its name, large) and what the box
//! has of it; the season chooser, a glass capsule of the seasons (the one shown on a faint
//! fill, a lens of brighter glass while the chooser has the focus); under it the season's
//! episodes as a list, each its still (a wide tile, with its resume bar and watched mark) and
//! beside it its number and title, its length and air date, two lines of its overview; the
//! focused one on a capsule of smoked glass. The list scrolls to keep the focused episode
//! whole and fades out under the chooser. At the bar's left, a bubble of its own: the
//! series' Options. A menu open (the film's, `super::detail::options_menu`) hangs under the
//! bubble (the series') or under the bar's lens (the season's); the artwork chooser is the
//! film's. An episode's own options lie at the left of its row, behind it, as a small arrow and
//! a cog in the margin beside the focused one say: the row slides to the right, and a bubble of
//! the same glass and height comes forward from behind it ([`options_behind`]).

use crate::all::Loading;
use crate::home::Home;
use crate::library::words;
use crate::scene::{Layer, VIEW_H, VIEW_W};
use crate::scrollbar::{Extent, ListId};
use crate::text::{Face, Fonts, Icon, IconSize};
use crate::view::{EPISODES, View};

use super::detail::{MENU_W, chooser, options_menu, options_size};
use super::full::{CHOICE_H, CHOICE_PAD, CHOOSER_H};
use super::scrollbar::{Place, bar};
use super::{
    Art, BAR_PAD, BUTTON_GAP, Growing, LENS, MARGIN, NOTICE_GAP, TILE_GROW, TINT, WHITE, dim_since,
    glass, grey, grown, icon, plain_ground, plain_picture, shadow, smooth, text, tile_state,
};
use crate::options::{Options, Scope};
use crate::scene::{Kind, Shape};

/// The bar of seasons: its middle (where Home's bars are), and the dark tint over its glass
/// and under each episode, for the words to read on any fanart.
const BAR_Y: f32 = 80.0;
const DARK: f32 = 0.34;
/// The series' Options bubble's word.
const OPTIONS: &str = "Options";
/// The bubble at the bar's right, for a show with seasons not all there.
const REQUEST_MORE: &str = super::explore::REQUEST_MORE;
/// A menu's gap under the bar.
const MENU_GAP: f32 = 16.0;
/// The list: its first row's top, a row's pitch and height; it fades out above its top.
const LIST_TOP: f32 = 166.0;
const PITCH: f32 = 186.0;
const ROW_H: f32 = 168.0;
const FADE: (f32, f32) = (LIST_TOP - 22.0, LIST_TOP + 4.0);
/// An episode's still (16:9) and where its words start.
const STILL_W: f32 = 256.0;
const STILL_H: f32 = 144.0;
const WORDS_X: f32 = MARGIN + STILL_W + 40.0;
const WORDS_W: f32 = VIEW_W - MARGIN - WORDS_X - 24.0;
/// An episode's panel: its left, its width, how far over the row's top it starts, its corners.
const PANEL_X: f32 = MARGIN - 18.0;
const PANEL_W: f32 = VIEW_W - 2.0 * MARGIN + 36.0;
const PANEL_UP: f32 = 12.0;
const PANEL_R: f32 = 44.0;
/// The mark of the focused episode's options, in the margin beside its panel: the cog's middle
/// and the arrow's, the arrow's point to the cog's teeth in little more than an icon's width.
const COG_X: f32 = 56.0;
const ARROW_X: f32 = 38.0;
/// The room between an episode's options and its row aside (the two glasses don't bend each
/// other), and how large the options are behind the row, before they come forward.
const ASIDE_GAP: f32 = NOTICE_GAP;
const BEHIND: f32 = 0.84;

/// Where the focused episode's row ends at the lowest.
const LIST_FOOT: f32 = VIEW_H - 40.0;
/// The list's scroll bar, in the right margin.
const BAR: Place = Place::margin(LIST_TOP, LIST_FOOT);

/// A season's `n` episodes as a list (`crate::scrollbar`).
pub fn extent(n: usize) -> Extent {
    Extent::even(
        n,
        PITCH,
        ROW_H - 12.0,
        VIEW_H - LIST_TOP,
        ROW_H + 8.0,
        LIST_FOOT - LIST_TOP,
    )
    .in_frame(LIST_TOP)
}

/// The show's episodes: the head's layer, the chooser's and the list's, at opacity `a`.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.show else {
        return Vec::new();
    };
    if let Some(choose) = &v.art {
        return chooser(fonts, &v.item, choose, art, a);
    }
    screen(fonts, home, view, art, v, a)
}

/// A show's screen `v` at opacity `a`: its bar of seasons, its bubbles and menus, its
/// episodes (or what stands for them).
fn screen(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    v: &crate::show::ShowView,
    a: f32,
) -> Vec<Layer> {
    let mut head = Layer {
        alpha: a,
        ..Layer::new()
    };
    let notice = match &v.loading {
        Loading::Pending => Some(("Loading\u{2026}".to_string(), String::new())),
        Loading::Failed(e) => Some((
            "The episodes can't be shown".to_string(),
            format!(
                "{}. OK tries again; Back returns.",
                super::capital(words::refusal(*e))
            ),
        )),
        Loading::Ready if v.seasons.is_empty() => Some((
            "No episodes".to_string(),
            "The library has no episodes of this show on the box.".to_string(),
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
            LIST_TOP + 40.0,
            WHITE,
        );
        text(
            &mut head,
            fonts,
            Face::Body,
            &body,
            MARGIN,
            LIST_TOP + 86.0,
            grey(1.0, 0.72),
        );
        return vec![head];
    }
    // the series' Options bubble and the bar of seasons beside it, where Home's bars were
    let names: Vec<String> = v.seasons.iter().map(words::season_name).collect();
    let options = bubble(fonts, OPTIONS, MARGIN, view.bubble_focus.value, a);
    let bar_x = MARGIN + bubble_w(fonts, OPTIONS) + BUTTON_GAP;
    // Request more at the bar's right while Sonarr has seasons of the show not all there:
    // the bar gives it room as it comes
    let shown = view.more_shown.value.clamp(0.0, 1.0);
    let more_w = bubble_w(fonts, REQUEST_MORE);
    let bar_end = VIEW_W - MARGIN - (more_w + BUTTON_GAP) * shown;
    let mut seasons = season_bar(
        fonts,
        &names,
        bar_x,
        bar_end,
        (view.season_lens.value, view.season_focus.value),
        a,
    );
    // the season's episodes
    let mut list = Layer {
        alpha: a,
        fade: Some(FADE),
        ..Layer::new()
    };
    let scroll = view.show_list.value;
    // an episode's row aside for its options, or on its way: in layers of its own, its
    // options' under it
    let t = view.aside.value.clamp(0.0, 1.0);
    let aside = view.aside_shown.as_ref().filter(|_| t > 0.0);
    let mut moved: Vec<Layer> = Vec::new();
    let mut focused = None;
    for (i, item) in v.episodes().iter().enumerate() {
        let y = LIST_TOP + i as f32 * PITCH - scroll;
        if y + ROW_H < FADE.0 - 20.0 || y > VIEW_H + 20.0 {
            continue;
        }
        let f = view.tile((EPISODES, v.season, i));
        if let Some((_, m)) = aside.filter(|(id, _)| *id == item.id) {
            let own = || Layer {
                alpha: a,
                fade: Some(FADE),
                ..Layer::new()
            };
            let (w, options) = options_behind(own(), fonts, m, y, t);
            let mut row = own();
            // the options have the focus: its row's light goes over to them
            let x = (w + ASIDE_GAP) * t;
            episode(&mut row, fonts, art, item, (x, y), f * (1.0 - t));
            mark(&mut row, fonts, y, f * (1.0 - 2.5 * t).max(0.0));
            moved.extend([options, row]);
            continue;
        }
        if i == v.focus && !v.chooser && !v.bubble && !v.more {
            focused = Some((i, y, f));
            continue;
        }
        episode(&mut list, fonts, art, item, (0.0, y), f);
        mark(&mut list, fonts, y, f);
    }
    if let Some((i, y, f)) = focused
        && let Some(item) = v.episodes().get(i)
    {
        episode(&mut list, fonts, art, item, (0.0, y), f);
        mark(&mut list, fonts, y, f);
    }
    // the list's bar, beside it
    // (gone while a row is aside: it goes out of the frame there)
    let e = extent(v.episodes().len());
    let (shapes, glyphs) = (seasons.shapes.len(), seasons.glyphs.len());
    bar(
        &mut seasons.shapes,
        BAR,
        &e,
        scroll,
        view.bar(ListId::Episodes),
    );
    dim_since(&mut seasons, shapes, glyphs, 1.0 - t);
    let mut out = vec![list];
    out.extend(moved);
    out.extend([options, seasons]);
    if shown > 0.01 {
        let more_x = VIEW_W - MARGIN - more_w;
        out.push(bubble(
            fonts,
            REQUEST_MORE,
            more_x,
            view.more_focus.value,
            a * shown,
        ));
        if let Some(p) = &home.requests.pick {
            // under the bubble, its right edge on the bubble's
            let (w, _) = super::detail::seasons_size(fonts, p);
            out.push(super::detail::seasons_menu(
                fonts,
                home,
                view,
                p,
                VIEW_W - MARGIN - w,
                BAR_Y + CHOOSER_H * 0.5 + MENU_GAP,
                a,
            ));
        }
    }
    if let Some(m) = v.menu.as_ref().filter(|m| m.scope != Scope::Episode) {
        let (w, _) = options_size(fonts, m);
        let under = BAR_Y + CHOOSER_H * 0.5 + MENU_GAP;
        let x = match m.scope {
            // under the lens, which stays at the bar's middle
            Scope::Season => (bar_x + VIEW_W - MARGIN) * 0.5 - w * 0.5,
            Scope::Series | Scope::Film | Scope::Episode => MARGIN,
        };
        out.push(options_menu(fonts, m, x, under, a));
    }
    out
}

/// The mark that the focused episode (`f`) has options at its left: an arrow and a cog, close
/// together in the margin beside its row at `y`, over a soft dark haze as the corner's carets
/// are.
fn mark(layer: &mut Layer, fonts: &Fonts, y: f32, f: f32) {
    if f <= 0.01 {
        return;
    }
    let cy = y - PANEL_UP + ROW_H * 0.5;
    layer.shapes.push(shadow(
        [ARROW_X - 6.0, cy - 10.0, COG_X - ARROW_X + 16.0, 20.0],
        10.0,
        12.0,
        0.0,
        grey(0.0, 0.45 * f),
    ));
    for (glyph, x) in [(Icon::CaretLeft, ARROW_X), (Icon::Settings, COG_X)] {
        icon(
            layer,
            fonts,
            glyph,
            false,
            IconSize::Hint,
            x,
            cy,
            grey(1.0, 0.85 * f),
        );
    }
}

/// An episode's options `m`, on `l`, at the left of its row at `y`: a bubble as its row's is,
/// as high and of the same glass, one line a choice, the focused one on a lens; `t` of the way
/// forward from behind the row, smaller and dark there. With its width.
fn options_behind(mut l: Layer, fonts: &Fonts, m: &Options, y: f32, t: f32) -> (f32, Layer) {
    let words = (m.rows.iter())
        .map(|c| fonts.measure(Face::Body, m.word(*c)))
        .fold(0.0, f32::max);
    let w = MENU_W.max(words + 2.0 * (BAR_PAD + 30.0));
    let (x, y, h) = (PANEL_X, y - PANEL_UP, ROW_H);
    let n = m.rows.len().max(1) as f32;
    // the lines fill the bubble, no higher than a menu's
    let line = ((h - 2.0 * BAR_PAD) / n).min(64.0);
    let top = y + (h - line * n) * 0.5;
    // out of the dark early on, while the row still covers most of it
    let there = smooth(0.0, 0.6, t);
    l.alpha *= there;
    l.shapes.push(shadow(
        [x, y, w, h],
        PANEL_R,
        18.0,
        6.0,
        grey(0.0, 0.25 * t),
    ));
    l.shapes.push(glass(x, y, w, h, PANEL_R, t, LENS));
    l.shapes
        .push(Shape::new(Kind::Fill, x, y, w, h, PANEL_R).color(grey(0.0, DARK + 0.3 * (1.0 - t))));
    for (i, c) in m.rows.iter().enumerate() {
        let ly = top + i as f32 * line;
        if i == m.row {
            l.shapes.push(
                glass(
                    x + BAR_PAD,
                    ly,
                    w - 2.0 * BAR_PAD,
                    line,
                    line * 0.5,
                    1.0,
                    LENS,
                )
                .opacity(t),
            );
        }
        let ink = if m.offered(*c) { 1.0 } else { 0.4 };
        text(
            &mut l,
            fonts,
            Face::Body,
            m.word(*c),
            x + BAR_PAD + 30.0,
            ly + line * 0.5 + 9.0,
            grey(1.0, ink * (0.4 + 0.6 * t)),
        );
    }
    from_behind(
        &mut l,
        (x + w * 0.5, y + h * 0.5),
        BEHIND + (1.0 - BEHIND) * t,
    );
    (w, l)
}

/// All of `l` at `size` of its own, about the point `at`: farther from the screen's face.
fn from_behind(l: &mut Layer, at: (f32, f32), size: f32) {
    if size == 1.0 {
        return;
    }
    let place = |v: f32, c: f32| c + (v - c) * size;
    for s in &mut l.shapes {
        (s.x, s.y) = (place(s.x, at.0), place(s.y, at.1));
        s.w *= size;
        s.h *= size;
        s.radius *= size;
    }
    for g in &mut l.glyphs {
        (g.x, g.y) = (place(g.x, at.0), place(g.y, at.1));
        g.w *= size;
        g.h *= size;
    }
}

/// A bubble's width for its word.
fn bubble_w(fonts: &Fonts, word: &str) -> f32 {
    fonts.measure(Face::Label, word) + 2.0 * CHOICE_PAD + (CHOOSER_H - CHOICE_H)
}

/// A bubble beside the bar (the series' Options at its left, Request more at its right) at
/// `x`: glass with the bar's dark tint, its word on a lens of brighter glass while it has the
/// focus (`f`), the whole grown as a button is ([`super::BUTTON_GROW`]).
fn bubble(fonts: &Fonts, word: &str, x: f32, f: f32, a: f32) -> Layer {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let (w, h) = (bubble_w(fonts, word), CHOOSER_H);
    let y = BAR_Y - h * 0.5;
    let on = Growing::of([x, y, w, h], f);
    let [gx, gy, gw, gh] = grown([x, y, w, h], f);
    l.shapes.push(shadow(
        [gx, gy, gw, gh],
        gh * 0.5,
        22.0,
        8.0,
        grey(0.0, 0.30),
    ));
    l.shapes.push(glass(gx, gy, gw, gh, gh * 0.5, 0.0, TINT));
    l.shapes
        .push(Shape::new(Kind::Fill, gx, gy, gw, gh, gh * 0.5).color(grey(0.0, DARK)));
    let inset = (CHOOSER_H - CHOICE_H) * 0.5;
    let (lx, ly) = (x + inset, y + inset);
    if f > 0.01 {
        let [gx, gy, gw, gh] = grown([lx, ly, w - 2.0 * inset, CHOICE_H], f);
        l.shapes.push(shadow(
            [gx, gy, gw, gh],
            gh * 0.5,
            14.0,
            4.0,
            grey(0.0, 0.25 * f),
        ));
        l.shapes
            .push(glass(gx, gy, gw, gh, gh * 0.5, f, LENS).opacity(f));
    }
    on.word(
        &mut l,
        fonts,
        word,
        (lx + CHOICE_PAD).round(),
        ly + CHOICE_H * 0.5 + 9.0,
        grey(1.0, 0.72 + 0.28 * f),
    );
    l
}

/// An episode's row at `at`, how far it is aside and its `y`: on a capsule of brighter glass as
/// far as it is focused (`f`), its still, its words.
fn episode(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    item: &tern_api::library::Item,
    (aside, y): (f32, f32),
    f: f32,
) {
    let (x, w) = (PANEL_X + aside, PANEL_W);
    let words_x = (WORDS_X + aside).round();
    if f > 0.01 {
        layer.shapes.push(shadow(
            [x, y - PANEL_UP, w, ROW_H],
            PANEL_R,
            18.0,
            6.0,
            grey(0.0, 0.25 * f),
        ));
        layer
            .shapes
            .push(glass(x, y - PANEL_UP, w, ROW_H, PANEL_R, f, LENS).opacity(f));
    }
    // a slight dark panel under every episode, for its words; the focused one's glass
    // stays dark under it too: smoked glass
    layer
        .shapes
        .push(Shape::new(Kind::Fill, x, y - PANEL_UP, w, ROW_H, PANEL_R).color(grey(0.0, DARK)));
    let grow = 1.0 + TILE_GROW * f;
    let sy = y + (ROW_H - 24.0 - STILL_H) * 0.5;
    let place = plain_ground(layer, item, [MARGIN + aside, sy, STILL_W, STILL_H], f);
    let inner = place.0;
    let still = item.artwork.as_deref().and_then(|w| w.still.or(w.backdrop));
    if let Some(id) = still {
        let ask = (STILL_W * (1.0 + TILE_GROW), STILL_H * (1.0 + TILE_GROW));
        plain_picture(layer, art, id, ask, place, 0.0);
    }
    tile_state(layer, item, inner, grow);
    let heading = fonts.fit(Face::Heading, &words::episode_heading(item), WORDS_W);
    text(
        layer,
        fonts,
        Face::Heading,
        &heading,
        words_x,
        y + 30.0,
        WHITE,
    );
    let facts = words::episode_facts(item);
    if !facts.is_empty() {
        let facts = fonts.fit(Face::Small, &facts, WORDS_W);
        text(
            layer,
            fonts,
            Face::Small,
            &facts,
            words_x,
            y + 64.0,
            grey(1.0, 0.70),
        );
    }
    let overview = item
        .details
        .as_deref()
        .and_then(|d| d.overview.as_deref())
        .unwrap_or("");
    for (n, l) in fonts
        .wrap(Face::Small, overview, WORDS_W, 2)
        .iter()
        .enumerate()
    {
        text(
            layer,
            fonts,
            Face::Small,
            l,
            words_x,
            y + 100.0 + n as f32 * 28.0,
            grey(1.0, 0.62),
        );
    }
}

/// The bar of seasons across the top from `x0`: glass with a dark tint; the season shown
/// stays at its middle (a faint fill, a lens of brighter glass while the bar has the focus, `lens.1`) and
/// the names scroll under it (`lens.0`: the season's index, between two as it glides),
/// fading out towards the bar's ends.
fn season_bar(
    fonts: &Fonts,
    names: &[String],
    x0: f32,
    x1: f32,
    lens: (f32, f32),
    a: f32,
) -> Layer {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let (w, h) = (x1 - x0, CHOOSER_H);
    let y = BAR_Y - h * 0.5;
    l.shapes
        .push(shadow([x0, y, w, h], h * 0.5, 22.0, 8.0, grey(0.0, 0.30)));
    l.shapes.push(glass(x0, y, w, h, h * 0.5, 0.0, TINT));
    l.shapes
        .push(Shape::new(Kind::Fill, x0, y, w, h, h * 0.5).color(grey(0.0, DARK)));
    if names.is_empty() {
        return l;
    }
    let widths: Vec<f32> = names
        .iter()
        .map(|n| fonts.measure(Face::Label, n) + 2.0 * CHOICE_PAD)
        .collect();
    let mut starts = Vec::with_capacity(widths.len());
    let mut x = 0.0;
    for cw in &widths {
        starts.push(x);
        x += cw;
    }
    let last = names.len() - 1;
    let (at, f) = lens;
    let t = at.clamp(0.0, last as f32);
    let i = t.floor() as usize;
    let j = (i + 1).min(last);
    let u = t - i as f32;
    let cur_x = starts[i] + (starts[j] - starts[i]) * u;
    let cur_w = widths[i] + (widths[j] - widths[i]) * u;
    let mid = x0 + w * 0.5;
    let shift = mid - (cur_x + cur_w * 0.5);
    let cy = y + (h - CHOICE_H) * 0.5;
    let lx = mid - cur_w * 0.5;
    l.shapes.push(
        Shape::new(Kind::Fill, lx, cy, cur_w, CHOICE_H, CHOICE_H * 0.5)
            .color(grey(1.0, 0.12 * (1.0 - f))),
    );
    if f > 0.01 {
        l.shapes.push(shadow(
            [lx, cy, cur_w, CHOICE_H],
            CHOICE_H * 0.5,
            14.0,
            4.0,
            grey(0.0, 0.25 * f),
        ));
        l.shapes
            .push(glass(lx, cy, cur_w, CHOICE_H, CHOICE_H * 0.5, f, LENS).opacity(f));
    }
    let now = t.round() as usize;
    for (n, name) in names.iter().enumerate() {
        let nx = shift + starts[n];
        // a name fades out as it nears an end of the bar
        let room = (nx - (x0 + 12.0)).min(x0 + w - 12.0 - (nx + widths[n]));
        let near = (room / 48.0).clamp(0.0, 1.0);
        if near <= 0.01 {
            continue;
        }
        let ink = if n == now { 1.0 } else { 0.72 };
        text(
            &mut l,
            fonts,
            Face::Label,
            name,
            (nx + CHOICE_PAD).round(),
            cy + CHOICE_H * 0.5 + 9.0,
            grey(1.0, ink * near),
        );
    }
    l
}
