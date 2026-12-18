// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`): what the hero shows of it, at the bottom
//! left, over Play and Options; the Options menu over its button. The menu
//! ([`options_menu`]) and the artwork chooser ([`chooser`]) are a show's too.

use tern_api::library::Item;

use crate::detail::{ArtView, Button, Choices};
use crate::home::Home;
use crate::library::words;
use crate::options::Options;
use crate::scene::{Fit, VIEW_H, VIEW_W};
use crate::scene::{Kind, Layer, Shape};
use crate::text::{Face, Fonts};

use crate::view::{Morph, View};

use super::{
    Art, BAR_PAD, DETAILS, HERO_BUTTONS, HERO_HOLD, Icon, LENS, MARGIN, OPTIONS, ROWS_PEEK, TINT,
    button, glass, grey, hero_words, morph_button, picture, play_word, shadow, text, tick,
};

/// How far below the hero's place the words and buttons sit: where the hero's own are with
/// the focus on it (the rows dropped to peek), so that going from the hero's card to its
/// film's screen moves nothing the two share.
pub(super) const DOWN: f32 = ROWS_PEEK;
const ROW_H: f32 = 60.0;
const MENU_W: f32 = 400.0;

pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.detail else {
        return Vec::new();
    };
    if let Some(choose) = &v.art {
        return chooser(fonts, &v.item, choose, art, a);
    }
    let mut l = Layer {
        alpha: a,
        hold: if v.from_hero { HERO_HOLD } else { 0 },
        ..Layer::new()
    };
    hero_words(&mut l, fonts, art, &v.item, 1.0, DOWN, home.ratings_mono);
    let by = HERO_BUTTONS + DOWN;
    let on = |b: Button| {
        if v.button == b && v.menu.is_none() {
            1.0
        } else {
            0.0
        }
    };
    let play = play_word(Some(&v.item));
    let w = button(
        &mut l,
        fonts,
        Some(Icon::Play),
        play,
        MARGIN,
        by,
        on(Button::Play),
    );
    let ox = MARGIN + w + 22.0;
    // from the hero's Details: that button becomes this one
    let p = if v.from_hero {
        view.morphing(Morph::ToDetail)
    } else {
        1.0
    };
    morph_button(
        &mut l,
        fonts,
        DETAILS,
        OPTIONS,
        ox,
        by,
        on(Button::Options),
        p,
    );
    let mut out = vec![l];
    if let Some(m) = &v.menu {
        let (_, h) = options_size(fonts, m);
        out.push(options_menu(fonts, m, ox, by - 16.0 - h, a));
    }
    out
}

/// An Options menu's width and height: [`MENU_W`] at least, wider for longer words.
pub(super) fn options_size(fonts: &Fonts, m: &Options) -> (f32, f32) {
    let words = m
        .rows
        .iter()
        .map(|c| fonts.measure(Face::Body, m.word(*c)))
        .fold(0.0, f32::max);
    let w = MENU_W.max(words + 2.0 * 34.0);
    (w, ROW_H * m.rows.len() as f32 + 2.0 * BAR_PAD)
}

/// An Options menu (a film's, a series', a season's, an episode's), its top left at `x`,
/// `y`: smoked glass, its focused row on a lens of brighter glass, a row that can't be chosen
/// dimmed.
pub(super) fn options_menu(fonts: &Fonts, m: &Options, x: f32, y: f32, a: f32) -> Layer {
    let (w, h) = options_size(fonts, m);
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], 40.0, 30.0, 14.0, grey(0.0, 0.40)));
    // smoked: the words under the menu must not read through its rows
    l.shapes
        .push(Shape::new(Kind::Fill, x, y, w, h, 40.0).color(grey(0.0, 0.72)));
    l.shapes.push(glass(x, y, w, h, 40.0, 0.0, TINT));
    for (n, c) in m.rows.iter().enumerate() {
        let iy = y + BAR_PAD + n as f32 * ROW_H;
        if n == m.row {
            l.shapes.push(glass(
                x + BAR_PAD,
                iy,
                w - 2.0 * BAR_PAD,
                ROW_H,
                ROW_H * 0.5,
                1.0,
                LENS,
            ));
        }
        let ink = if m.offered(*c) { 1.0 } else { 0.4 };
        text(
            &mut l,
            fonts,
            Face::Body,
            m.word(*c),
            x + 34.0,
            iy + ROW_H * 0.5 + 9.0,
            grey(1.0, ink),
        );
    }
    l
}

/// The chooser's rows: a title's baseline, its tiles' top, a tile's size.
const ROWS: [(&str, f32, f32, (f32, f32)); 2] = [
    ("Posters", 214.0, 238.0, (200.0, 300.0)),
    ("Fanart", 620.0, 644.0, (464.0, 261.0)),
];
const GAP: f32 = 26.0;
const GROW: f32 = 0.06;

/// The artwork to choose from, over the title's backdrop (darkened): a row of its posters
/// and a row of its backdrops, the focused one outlined, the title's own ticked.
pub(super) fn chooser(fonts: &Fonts, item: &Item, c: &ArtView, art: Art, a: f32) -> Vec<Layer> {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    l.shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color(grey(0.0, 0.66)));
    text(
        &mut l,
        fonts,
        Face::Title,
        "Choose artwork",
        MARGIN,
        130.0,
        grey(1.0, 1.0),
    );
    let notice = match &c.choices {
        Choices::Loading => Some("Asking TMDB\u{2026}".to_string()),
        Choices::Failed(e) => Some(format!(
            "The artwork can't be listed: {}",
            words::refusal(*e)
        )),
        Choices::Ready(r) if r.posters.is_empty() && r.backdrops.is_empty() => {
            Some("TMDB has no other artwork of this title".to_string())
        }
        Choices::Ready(_) => None,
    };
    if let Some(n) = notice {
        text(&mut l, fonts, Face::Body, &n, MARGIN, 214.0, grey(1.0, 0.8));
        return vec![l];
    }
    let own = item.artwork.as_deref();
    let chosen = [own.and_then(|w| w.poster), own.and_then(|w| w.backdrop)];
    for (row, (title, title_y, top, (w, h))) in ROWS.into_iter().enumerate() {
        let pics = c.pictures(row);
        let words = format!("{title} \u{00b7} {}", pics.len());
        text(
            &mut l,
            fonts,
            Face::Label,
            &words,
            MARGIN,
            title_y,
            grey(1.0, 0.8),
        );
        // as many whole tiles as fit; the focused one is always among them
        let fit = (((VIEW_W - 2.0 * MARGIN + GAP) / (w + GAP)).floor() as usize).max(1);
        let first = (c.col[row] + 1).saturating_sub(fit);
        for (n, pic) in pics.iter().enumerate().skip(first).take(fit + 1) {
            let focused = c.row == row && c.col[row] == n;
            let x = MARGIN + (n - first) as f32 * (w + GAP);
            let grow = if focused { 1.0 + GROW } else { 1.0 };
            let (gw, gh) = (w * grow, h * grow);
            let (gx, gy) = (x - (gw - w) * 0.5, top - (gh - h) * 0.5);
            if focused {
                l.shapes.push(
                    Shape::new(Kind::Fill, gx - 3.0, gy - 3.0, gw + 6.0, gh + 6.0, 0.0)
                        .color(grey(1.0, 0.92)),
                );
            }
            // the ground a picture not fetched yet leaves
            l.shapes
                .push(Shape::new(Kind::Fill, gx, gy, gw, gh, 0.0).color([0.10, 0.11, 0.13, 1.0]));
            let ask = (w * (1.0 + GROW), h * (1.0 + GROW));
            picture(
                &mut l,
                art,
                pic.preview,
                ask,
                Fit::Cover,
                [gx, gy, gw, gh],
                0.0,
                1.0,
            );
            if chosen[row] == Some(pic.picture) {
                tick(&mut l, gx + gw, gy);
            }
        }
    }
    text(
        &mut l,
        fonts,
        Face::Body,
        "OK chooses \u{00b7} Back returns",
        MARGIN,
        1000.0,
        grey(1.0, 0.6),
    );
    vec![l]
}
