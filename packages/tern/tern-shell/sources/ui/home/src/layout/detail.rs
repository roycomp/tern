// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`): what the hero shows of it, at the bottom
//! left, over Play and Options; the Options menu over its button.

use crate::detail::{Button, Choice, DetailView};
use crate::home::Home;
use crate::scene::{Kind, Layer, Shape};
use crate::text::{Face, Fonts};

use super::{
    Art, BAR_PAD, HERO_BUTTONS, Icon, LENS, MARGIN, TINT, button, glass, grey, hero_words, shadow,
    text,
};

/// How far below the hero's place the words and buttons sit.
const DOWN: f32 = 392.0;
const ROW_H: f32 = 60.0;
const MENU_W: f32 = 400.0;

pub fn layers(fonts: &Fonts, home: &Home, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.detail else {
        return Vec::new();
    };
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    hero_words(&mut l, fonts, art, &v.item, 1.0, DOWN);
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
        let ink = if DetailView::offered(*c) { 1.0 } else { 0.4 };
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
