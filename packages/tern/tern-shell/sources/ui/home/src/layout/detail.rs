// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`): what the hero shows of it, at the bottom
//! left, over Play and Options; the Options menu over its button. The menu
//! ([`options_menu`]) and the artwork chooser ([`chooser`]) are a show's too. Scrolled down
//! a frame ([`INFO_SCROLL`]), its information ([`info`]): the title, a glass pane of two
//! columns (the film: its people, length, date, certification and ratings; its file: name,
//! container and size, video, dynamic range, audio tracks, subtitles), and the cast as a row
//! of portraits under it.

use tern_api::library::Item;

use crate::detail::words as info_words;
use crate::detail::{ArtView, Button, Choices, DetailView, FileState, Part};
use crate::home::Home;
use crate::library::words;
use crate::options::Options;
use crate::scene::{Fit, VIEW_H, VIEW_W};
use crate::scene::{Kind, Layer, Shape};
use crate::text::{Face, Fonts};

use crate::view::{CAST, Morph, View};

use super::{
    Art, BAR_PAD, DETAILS, HERO_BUTTONS, HERO_HOLD, Icon, LENS, MARGIN, OPTIONS, ROWS_PEEK,
    TILE_GROW, TINT, WHITE, button, glass, grey, hero_words, morph_button, picture,
    plain_ground_seeded, plain_picture, play_word, ratings, shadow, text, tick,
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
    // scrolled down to the information: the backdrop darkens, what was on it goes up
    let down = view.detail_scroll.value.clamp(0.0, INFO_SCROLL);
    let mut out = Vec::new();
    if down > 0.5 {
        let mut scrim = Layer {
            alpha: a,
            ..Layer::new()
        };
        scrim.shapes.push(
            Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0)
                .color(grey(0.0, INFO_SCRIM * down / INFO_SCROLL)),
        );
        out.push(scrim);
    }
    hero_words(&mut l, fonts, art, &v.item, 1.0, DOWN, home.ratings_mono);
    let by = HERO_BUTTONS + DOWN;
    let on = |b: Button| {
        if v.button == b && v.menu.is_none() && v.part == Part::Buttons {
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
    if down > 0.5 {
        for s in &mut l.shapes {
            s.y -= down;
        }
        for g in &mut l.glyphs {
            g.y = (g.y - down).round();
        }
    }
    out.push(l);
    if let Some(m) = &v.menu {
        let (_, h) = options_size(fonts, m);
        out.push(options_menu(fonts, m, ox, by - 16.0 - h, a));
    }
    if down > 0.5 {
        out.push(info(fonts, home, v, view, art, INFO_SCROLL - down, a));
    }
    out
}

/// How far the screen scrolls down to its information: a frame, so the title's words and
/// buttons are gone above it.
pub(super) const INFO_SCROLL: f32 = VIEW_H;
/// The backdrop's darkening with the information in view.
const INFO_SCRIM: f32 = 0.62;
/// The information's places (with it in view): the title's baseline; the pane's top and
/// height, the room inside it, its two columns' gap; a heading's baseline and the first
/// fact's below the pane's top, a fact's pitch, a label's width.
const INFO_TITLE: f32 = 126.0;
const PANE_TOP: f32 = 164.0;
const PANE_H: f32 = 524.0;
const PANE_PAD: f32 = 44.0;
const COL_GAP: f32 = 60.0;
const HEAD_Y: f32 = 56.0;
const FACT_TOP: f32 = 104.0;
const FACT_PITCH: f32 = 36.0;
const LABEL_W: f32 = 150.0;
/// The facts a column holds at most.
const FACT_LINES: usize = 11;
/// Audio tracks listed at most (the rest said in a count).
const AUDIO_LINES: usize = 3;
/// The cast: its title's baseline, its portraits' top, a portrait's size, their pitch.
const CAST_HEAD: f32 = 748.0;
const CAST_TOP: f32 = 772.0;
const CAST_W: f32 = 128.0;
const CAST_H: f32 = 192.0;
const CAST_PITCH: f32 = 150.0;

/// A film screen's scroll down (none on its buttons, [`INFO_SCROLL`] on its information) and
/// its cast's row along, for `crate::view`.
pub(super) fn scrolls(d: &DetailView) -> (f32, f32) {
    let down = match d.part {
        Part::Buttons => 0.0,
        Part::Info => INFO_SCROLL,
    };
    (down, d.cast_first as f32 * CAST_PITCH)
}

/// Facts in a column from `x`, the first's baseline at `y`, its values `w` wide at most
/// past their labels: a long name and the subtitles over two lines; at most `max` lines.
/// The lines used.
#[allow(clippy::too_many_arguments)]
fn facts(
    l: &mut Layer,
    fonts: &Fonts,
    facts: &[(&'static str, String)],
    x: f32,
    y: f32,
    w: f32,
    max: usize,
) -> usize {
    let mut n = 0;
    for (label, value) in facts {
        if n >= max {
            break;
        }
        let base = y + n as f32 * FACT_PITCH;
        if !label.is_empty() {
            text(l, fonts, Face::Small, label, x, base, grey(1.0, 0.6));
        }
        let room = w - LABEL_W;
        let wraps = matches!(*label, "File" | "Subtitles" | "Writers" | "Writer");
        let lines = if wraps {
            fonts.wrap(Face::Body, value, room, 2.min(max - n))
        } else {
            vec![fonts.fit(Face::Body, value, room)]
        };
        for (i, line) in lines.iter().enumerate() {
            text(
                l,
                fonts,
                Face::Body,
                line,
                x + LABEL_W,
                base + i as f32 * FACT_PITCH,
                grey(1.0, 0.94),
            );
        }
        n += lines.len().max(1);
    }
    n
}

/// The film's information, `dy` below its place in view (0 once scrolled down).
fn info(
    fonts: &Fonts,
    home: &Home,
    v: &DetailView,
    view: &View,
    art: Art,
    dy: f32,
    a: f32,
) -> Layer {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let title = fonts.fit(
        Face::Title,
        &words::hero_title(&v.item),
        VIEW_W - 2.0 * MARGIN,
    );
    text(
        &mut l,
        fonts,
        Face::Title,
        &title,
        MARGIN,
        INFO_TITLE + dy,
        WHITE,
    );
    // the pane: two columns
    let (px, py, pw) = (MARGIN, PANE_TOP + dy, VIEW_W - 2.0 * MARGIN);
    // as tall as its longer column, the cast where it is whatever
    let at_pane = l.shapes.len();
    let col_w = (pw - 2.0 * PANE_PAD - COL_GAP) * 0.5;
    let (x0, x1) = (px + PANE_PAD, px + PANE_PAD + col_w + COL_GAP);
    let head = py + HEAD_Y;
    let first = py + FACT_TOP;
    text(&mut l, fonts, Face::Heading, "The film", x0, head, WHITE);
    text(&mut l, fonts, Face::Heading, "The file", x1, head, WHITE);
    let file = match &v.file {
        Some(FileState::Ready(f)) => Some(f.as_ref()),
        Some(FileState::Reading | FileState::Failed(_)) | None => None,
    };
    let details = v.item.details.as_deref();
    let film = details
        .map(|d| info_words::film_facts(d, file))
        .unwrap_or_default();
    let used = facts(&mut l, fonts, &film, x0, first, col_w, FACT_LINES);
    let mut lines = used + usize::from(v.item.ratings().is_some_and(|r| !r.is_empty()));
    let rated = v.item.ratings().filter(|r| !r.is_empty());
    if let Some(r) = rated {
        let base = first + used as f32 * FACT_PITCH;
        text(
            &mut l,
            fonts,
            Face::Small,
            "Ratings",
            x0,
            base,
            grey(1.0, 0.6),
        );
        ratings(
            &mut l,
            fonts,
            r,
            home.ratings_mono,
            Face::Body,
            x0 + LABEL_W,
            base,
            1.0,
        );
    }
    if film.is_empty() && rated.is_none() {
        let none = "TMDB hasn't told Tern about this film yet.";
        text(&mut l, fonts, Face::Body, none, x0, first, grey(1.0, 0.7));
    }
    match &v.file {
        Some(FileState::Ready(f)) => {
            let mut file_lines = info_words::file_facts(f);
            // the audio tracks past the third said in a count
            let tracks = f.audio.len();
            if tracks > AUDIO_LINES {
                let at = file_lines
                    .iter()
                    .position(|(l, _)| *l == "Audio")
                    .unwrap_or(0);
                file_lines.drain(at + AUDIO_LINES - 1..at + tracks);
                file_lines.insert(
                    at + AUDIO_LINES - 1,
                    ("", format!("and {} more", tracks - (AUDIO_LINES - 1))),
                );
            }
            let n = facts(&mut l, fonts, &file_lines, x1, first, col_w, FACT_LINES);
            lines = lines.max(n);
        }
        Some(FileState::Failed(e)) => {
            let why = info_words::file_failed(*e);
            for (n, line) in fonts.wrap(Face::Body, &why, col_w, 3).iter().enumerate() {
                text(
                    &mut l,
                    fonts,
                    Face::Body,
                    line,
                    x1,
                    first + n as f32 * FACT_PITCH,
                    grey(1.0, 0.82),
                );
            }
        }
        Some(FileState::Reading) | None => {
            text(
                &mut l,
                fonts,
                Face::Body,
                "Reading the file\u{2026}",
                x1,
                first,
                grey(1.0, 0.7),
            );
        }
    }
    let ph = (FACT_TOP + FACT_PITCH * (lines.max(4) as f32 - 1.0) + PANE_PAD).min(PANE_H);
    l.shapes.splice(
        at_pane..at_pane,
        [
            shadow([px, py, pw, ph], 40.0, 30.0, 12.0, grey(0.0, 0.32)),
            glass(px, py, pw, ph, 40.0, 0.0, TINT),
        ],
    );
    cast(&mut l, fonts, v, view, art, dy);
    l
}

/// The cast: portraits in a row (the focused one grown and outlined, as a poster), each
/// with its name and part under it; the pictures only asked once the row is near view.
fn cast(l: &mut Layer, fonts: &Fonts, v: &DetailView, view: &View, art: Art, dy: f32) {
    let Some(people) = v.item.details.as_deref().map(|d| &d.cast) else {
        return;
    };
    if people.is_empty() {
        return;
    }
    text(
        l,
        fonts,
        Face::Heading,
        "Cast",
        MARGIN,
        CAST_HEAD + dy,
        WHITE,
    );
    // near view: a third of the way down
    let near = dy < INFO_SCROLL * 0.66;
    let scroll = view.cast_scroll.value;
    let y = CAST_TOP + dy;
    let ask = (CAST_W * (1.0 + TILE_GROW), CAST_H * (1.0 + TILE_GROW));
    let mut order: Vec<usize> = (0..people.len()).collect();
    // the focused one last, over its neighbours
    order.sort_by(|a, b| {
        view.tile((CAST, 0, *a))
            .partial_cmp(&view.tile((CAST, 0, *b)))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for i in order {
        let p = &people[i];
        let x = MARGIN + i as f32 * CAST_PITCH - scroll;
        if x + CAST_W < -CAST_PITCH || x > VIEW_W + CAST_PITCH {
            continue;
        }
        let focus = view.tile((CAST, 0, i));
        let seed = p.name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
        let place = plain_ground_seeded(l, seed, [x, y, CAST_W, CAST_H], focus);
        let shown = match p.profile.filter(|_| near) {
            Some(id) => plain_picture(l, art, id, ask, place, 0.0),
            None => 0.0,
        };
        if shown < 0.99 {
            // no portrait (yet): their initials on the pattern
            let initials: String = p
                .name
                .split_whitespace()
                .filter_map(|w| w.chars().next())
                .take(2)
                .collect();
            let iw = fonts.measure(Face::Title, &initials);
            let [gx, gy, gw, gh] = place.0;
            text(
                l,
                fonts,
                Face::Title,
                &initials,
                (gx + (gw - iw) * 0.5).round(),
                gy + gh * 0.5 + 20.0,
                grey(1.0, 0.85 * (1.0 - shown)),
            );
        }
        let grow = 1.0 + TILE_GROW * focus;
        let below = y + CAST_H * (1.0 + (grow - 1.0) * 0.5) + 30.0;
        let room = CAST_PITCH - 10.0;
        let name = fonts.fit(Face::Small, &p.name, room);
        text(
            l,
            fonts,
            Face::Small,
            &name,
            x,
            below,
            grey(1.0, 0.8 + 0.2 * focus),
        );
        if let Some(part) = &p.character {
            let part = fonts.fit(Face::Small, part, room);
            text(
                l,
                fonts,
                Face::Small,
                &part,
                x,
                below + 26.0,
                grey(1.0, 0.55),
            );
        }
    }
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
