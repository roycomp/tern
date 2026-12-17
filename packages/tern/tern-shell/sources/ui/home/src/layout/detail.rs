// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`): what the hero shows of it, at the bottom
//! left, over Play and Options; the Options menu over its button.

use crate::detail::{ArtView, Button, Choice, Choices, DetailView};
use crate::home::Home;
use crate::library::words;
use crate::scene::{Fit, VIEW_H, VIEW_W};
use crate::scene::{Kind, Layer, Shape};
use crate::text::{Face, Fonts};

use super::{
    Art, BAR_PAD, HERO_BUTTONS, Icon, LENS, MARGIN, TINT, button, glass, grey, hero_words, picture,
    shadow, text, tick,
};

/// How far below the hero's place the words and buttons sit.
const DOWN: f32 = 392.0;
const ROW_H: f32 = 60.0;
const MENU_W: f32 = 400.0;

pub fn layers(fonts: &Fonts, home: &Home, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.detail else {
        return Vec::new();
    };
    if let Some(choose) = &v.art {
        return chooser(fonts, v, choose, art, a);
    }
    let mut l = Layer {
        alpha: a,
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
    let play = if v.item.state.resume.is_some() && !v.item.state.watched {
        "Resume"
    } else {
        "Play"
    };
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
    button(&mut l, fonts, None, "Options", ox, by, on(Button::Options));
    let mut out = vec![l];
    if let Some(row) = v.menu {
        out.push(menu(fonts, v, row, ox, by, a));
    }
    out
}

/// The Options menu, its foot just over the button at `ox`, `by`.
fn menu(fonts: &Fonts, v: &DetailView, row: usize, ox: f32, by: f32, a: f32) -> Layer {
    let h = ROW_H * Choice::ALL.len() as f32 + 2.0 * BAR_PAD;
    let (x, y) = (ox, by - 16.0 - h);
    let mut m = Layer {
        alpha: a,
        ..Layer::new()
    };
    m.shapes
        .push(shadow([x, y, MENU_W, h], 40.0, 30.0, 14.0, grey(0.0, 0.40)));
    // smoked: the words under the menu must not read through its rows
    m.shapes
        .push(Shape::new(Kind::Fill, x, y, MENU_W, h, 40.0).color(grey(0.0, 0.72)));
    m.shapes.push(glass(x, y, MENU_W, h, 40.0, 0.0, TINT));
    for (n, c) in Choice::ALL.iter().enumerate() {
        let iy = y + BAR_PAD + n as f32 * ROW_H;
        if n == row {
            m.shapes.push(glass(
                x + BAR_PAD,
                iy,
                MENU_W - 2.0 * BAR_PAD,
                ROW_H,
                ROW_H * 0.5,
                1.0,
                LENS,
            ));
        }
        let ink = if v.offered(*c) { 1.0 } else { 0.4 };
        text(
            &mut m,
            fonts,
            Face::Body,
            v.word(*c),
            x + 34.0,
            iy + ROW_H * 0.5 + 9.0,
            grey(1.0, ink),
        );
    }
    m
}

/// The chooser's rows: a title's baseline, its tiles' top, a tile's size.
const ROWS: [(&str, f32, f32, (f32, f32)); 2] = [
    ("Posters", 214.0, 238.0, (200.0, 300.0)),
    ("Fanart", 620.0, 644.0, (464.0, 261.0)),
];
const GAP: f32 = 26.0;
const GROW: f32 = 0.06;

/// The artwork to choose from, over the film's backdrop (darkened): a row of its posters
/// and a row of its backdrops, the focused one outlined, the title's own ticked.
fn chooser(fonts: &Fonts, v: &DetailView, c: &ArtView, art: Art, a: f32) -> Vec<Layer> {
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
    let own = v.item.artwork.as_deref();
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
