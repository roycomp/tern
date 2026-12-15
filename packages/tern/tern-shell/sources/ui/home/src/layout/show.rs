// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A show's seasons and episodes, on the 1080p frame, under the bar in place of the full
//! list, over the show's backdrop: the show's logo (else its name, large) and what the box
//! has of it; the season chooser, a glass capsule of the seasons (the one shown on a faint
//! fill, a lens of brighter glass while the chooser has the focus); under it the season's
//! episodes as a list, each its still (a wide tile, with its resume bar and watched mark) and
//! beside it its number and title, its length and air date, two lines of its overview; the
//! focused one on a capsule of brighter glass. The list scrolls to keep the focused episode
//! whole and fades out under the chooser.

use crate::all::Loading;
use crate::home::Home;
use crate::library::words;
use crate::scene::{Fit, Layer, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts};
use crate::view::{EPISODES, View};

use super::full::{capsule_layer, choices};
use super::{
    Art, HERO_TOP, LENS, MARGIN, TILE_GROW, WHITE, glass, grey, picture, plain_ground,
    plain_picture, shadow, text, tile_state,
};

/// The head: the logo's place (fitted inside, at its bottom left), the name's baseline
/// instead, the line under it.
const LOGO: [f32; 4] = [MARGIN, HERO_TOP + 6.0, 560.0, 110.0];
const NAME: f32 = HERO_TOP + 100.0;
const FACTS: f32 = HERO_TOP + 152.0;
/// The season chooser's middle.
const CHOOSER_Y: f32 = HERO_TOP + 214.0;
/// The list: its first row's top, a row's pitch and height; it fades out above its top.
const LIST_TOP: f32 = HERO_TOP + 276.0;
const PITCH: f32 = 186.0;
const ROW_H: f32 = 168.0;
const FADE: (f32, f32) = (LIST_TOP - 22.0, LIST_TOP + 4.0);
/// An episode's still (16:9) and where its words start.
const STILL_W: f32 = 256.0;
const STILL_H: f32 = 144.0;
const WORDS_X: f32 = MARGIN + STILL_W + 40.0;
const WORDS_W: f32 = VIEW_W - MARGIN - WORDS_X - 24.0;

/// The list's scroll for its focused episode: enough for its row to end above the frame's
/// bottom.
pub fn list_scroll(focus: usize) -> f32 {
    let bottom = LIST_TOP + focus as f32 * PITCH + ROW_H + 8.0;
    (bottom - (VIEW_H - 40.0)).max(0.0)
}

/// The show's episodes: the head's layer, the chooser's and the list's, at opacity `a`.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.show else {
        return Vec::new();
    };
    let mut head = Layer {
        alpha: a,
        ..Layer::new()
    };
    let logo = v.item.artwork.as_deref().and_then(|w| w.logo);
    let shown = match logo {
        Some(id) => picture(
            &mut head,
            art,
            id,
            (LOGO[2], LOGO[3]),
            Fit::Contain { x: 0.0, y: 1.0 },
            LOGO,
            0.0,
            1.0,
        ),
        None => 0.0,
    };
    if shown < 0.99 {
        let name = fonts.fit(
            Face::Title,
            &words::hero_title(&v.item),
            VIEW_W - 2.0 * MARGIN,
        );
        text(
            &mut head,
            fonts,
            Face::Title,
            &name,
            MARGIN,
            NAME,
            grey(1.0, 1.0 - shown),
        );
    }
    let facts = fonts.fit(
        Face::Body,
        &words::hero_facts(&v.item),
        VIEW_W - 2.0 * MARGIN,
    );
    text(
        &mut head,
        fonts,
        Face::Body,
        &facts,
        MARGIN,
        FACTS,
        grey(1.0, 0.78),
    );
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
    // the season chooser
    let names: Vec<String> = v.seasons.iter().map(words::season_name).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (spots, rect) = choices(fonts, &names, Some(MARGIN), CHOOSER_Y);
    let ink: Vec<f32> = (0..names.len())
        .map(|n| if n == v.season { 1.0 } else { 0.72 })
        .collect();
    let chooser = capsule_layer(
        fonts,
        &spots,
        rect,
        &names,
        &ink,
        v.season,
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
    let mut focused = None;
    for (i, item) in v.episodes().iter().enumerate() {
        let y = LIST_TOP + i as f32 * PITCH - scroll;
        if y + ROW_H < FADE.0 - 20.0 || y > VIEW_H + 20.0 {
            continue;
        }
        let f = view.tile((EPISODES, v.season, i));
        if i == v.focus && !v.chooser {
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
    vec![head, list, chooser]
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
    if f > 0.01 {
        let (x, w) = (MARGIN - 18.0, VIEW_W - 2.0 * MARGIN + 36.0);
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
    let grow = 1.0 + TILE_GROW * f;
    let sy = y + (ROW_H - 24.0 - STILL_H) * 0.5;
    let place = plain_ground(layer, item, [MARGIN, sy, STILL_W, STILL_H], f);
    let inner = place.0;
    let still = item.artwork.as_deref().and_then(|w| w.still.or(w.backdrop));
    if let Some(id) = still {
        let ask = (STILL_W * (1.0 + TILE_GROW), STILL_H * (1.0 + TILE_GROW));
        plain_picture(layer, art, id, ask, place, 0.0);
    }
    tile_state(layer, fonts, item, inner, grow);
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
