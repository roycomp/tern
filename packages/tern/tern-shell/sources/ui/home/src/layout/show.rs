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
//! bubble (the series'), under the bar's lens (the season's) or beside the focused episode
//! (its own); the artwork chooser is the film's.

use crate::all::Loading;
use crate::home::Home;
use crate::library::words;
use crate::scene::{Layer, VIEW_H, VIEW_W};
use crate::scrollbar::{Extent, ListId};
use crate::text::{Face, Fonts};
use crate::view::{EPISODES, View};

use super::detail::{chooser, options_menu, options_size};
use super::full::{CHOICE_H, CHOICE_PAD, CHOOSER_H};
use super::scrollbar::{Place, bar};
use super::{
    Art, BUTTON_GAP, Growing, LENS, MARGIN, TILE_GROW, TINT, WHITE, glass, grey, grown,
    plain_ground, plain_picture, shadow, text, tile_state,
};
use crate::options::Scope;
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
    let p = view.openness(true);
    let mut out = screen(fonts, home, view, art, v, p, a, true);
    // opened by a hero's Details: the hero's cluster lifts away as the episodes come up
    if v.from_hero
        && p < 1.0
        && let Some(h) = super::hero_layer(fonts, home, view, art, Some((super::Held::Show, p)))
    {
        out.push(h);
    }
    out
}

/// How far below its place the show's list starts as its screen opens from a hero (below the
/// frame's foot, its shadow too), `p` of the way open.
fn list_drop(p: f32) -> f32 {
    (VIEW_H + 60.0 - LIST_TOP) * (1.0 - p.clamp(0.0, 1.0))
}

/// `l` moved down by `by` (its words on whole pixels).
fn drop_layer(l: &mut Layer, by: f32) {
    if by == 0.0 {
        return;
    }
    for x in &mut l.shapes {
        x.y += by;
    }
    for g in &mut l.glyphs {
        g.y = (g.y + by).round();
    }
}

/// A show's screen `v`, `p` of the way open (opened by a hero's Details: its episodes, or
/// what stands for them, come up from below the frame, [`Layer::rises`]; at rest 1), at
/// opacity `a`; with its bar of seasons, its bubbles and menus when `whole` (going back,
/// `crate::view::View::closing`, only what rises is drawn: the rest fades out with the frame
/// it was in).
#[allow(clippy::too_many_arguments)]
pub fn screen(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    v: &crate::show::ShowView,
    p: f32,
    a: f32,
    whole: bool,
) -> Vec<Layer> {
    let drop = list_drop(p);
    let mut head = Layer {
        alpha: a,
        rises: true,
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
        drop_layer(&mut head, drop);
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
        rises: true,
        ..Layer::new()
    };
    let scroll = view.show_list.value;
    let mut focused = None;
    for (i, item) in v.episodes().iter().enumerate() {
        let y = LIST_TOP + i as f32 * PITCH - scroll;
        if y + ROW_H < FADE.0 - 20.0 || y > VIEW_H + 20.0 {
            continue;
        }
        let f = view.tile((EPISODES, v.season, i));
        if i == v.focus && !v.chooser && !v.bubble && !v.more {
            focused = Some((i, y, f));
            continue;
        }
        episode(&mut list, fonts, art, item, y, f);
    }
    if let Some((i, y, f)) = focused
        && let Some(item) = v.episodes().get(i)
    {
        episode(&mut list, fonts, art, item, y, f);
    }
    drop_layer(&mut list, drop);
    if !whole {
        return vec![list];
    }
    // the list's bar, beside it (it stays where it is as the list comes up)
    let e = extent(v.episodes().len());
    bar(
        &mut seasons.shapes,
        BAR,
        &e,
        scroll,
        view.bar(ListId::Episodes),
    );
    let mut out = vec![list, options, seasons];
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
    if let Some(m) = &v.menu {
        let (w, h) = options_size(fonts, m);
        let under = BAR_Y + CHOOSER_H * 0.5 + MENU_GAP;
        let (x, y) = match m.scope {
            Scope::Series | Scope::Film => (MARGIN, under),
            // under the lens, which stays at the bar's middle
            Scope::Season => ((bar_x + VIEW_W - MARGIN) * 0.5 - w * 0.5, under),
            // at the right of the focused episode's row, over its words
            Scope::Episode => {
                let row = LIST_TOP + v.focus as f32 * PITCH - scroll - 12.0;
                let y = (row + (ROW_H - h) * 0.5).clamp(under, VIEW_H - 40.0 - h);
                (VIEW_W - MARGIN - w, y)
            }
        };
        out.push(options_menu(fonts, m, x, y, a));
    }
    out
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

/// An episode's row at `y`: on a capsule of brighter glass as far as it is focused (`f`),
/// its still, its words.
fn episode(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    item: &tern_api::library::Item,
    y: f32,
    f: f32,
) {
    let (x, w) = (MARGIN - 18.0, VIEW_W - 2.0 * MARGIN + 36.0);
    // a slight dark panel under every episode, for its words
    if f > 0.01 {
        layer.shapes.push(shadow(
            [x, y - 12.0, w, ROW_H],
            44.0,
            18.0,
            6.0,
            grey(0.0, 0.25 * f),
        ));
        layer
            .shapes
            .push(glass(x, y - 12.0, w, ROW_H, 44.0, f, LENS).opacity(f));
    }
    // a slight dark panel under every episode, for its words; the focused one's glass
    // stays dark under it too: smoked glass
    layer
        .shapes
        .push(Shape::new(Kind::Fill, x, y - 12.0, w, ROW_H, 44.0).color(grey(0.0, DARK)));
    let grow = 1.0 + TILE_GROW * f;
    let sy = y + (ROW_H - 24.0 - STILL_H) * 0.5;
    let place = plain_ground(layer, item, [MARGIN, sy, STILL_W, STILL_H], f);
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
        WORDS_X,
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
            WORDS_X,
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
            WORDS_X,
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
