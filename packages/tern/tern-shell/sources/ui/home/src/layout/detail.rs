// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`), one page on the frame's full width: what the
//! hero shows of it (its logo or title and its facts line where the hero has them), its
//! whole overview ([`plot_lines`]), Play and Options under it, and under those its
//! information ([`panel`]): a glass pane of two columns, the film (its people, length, date,
//! certification and ratings) and its file (name, container and size, video, dynamic range,
//! audio tracks, subtitles). Opened by the hero's Details the overview opens from the hero's
//! two lines as Details becomes Options, the buttons going down with it, the pane fading in
//! once they are in place; a page whose buttons would run past the frame's foot goes up
//! as it grows, by as much. Down scrolls the page so the pane is in view. The Options menu
//! ([`options_menu`]) and the artwork chooser ([`chooser`]) are a show's too.

use tern_api::library::Item;

use crate::detail::words as info_words;
use crate::detail::{ArtView, Button, Choices, DetailView, FileState, Part};
use crate::home::Home;
use crate::library::words;
use crate::options::Options;
use crate::scene::{Fit, VIEW_H, VIEW_W};
use crate::scene::{Kind, Layer, Shape};
use crate::seasons::SeasonPicker;
use crate::text::{Face, Fonts};

use crate::view::{Morph, View};

use super::{
    Art, BAR_PAD, BUTTON_H, DETAILS, HERO_BUTTONS, HERO_HOLD, Icon, LENS, MARGIN, OPTIONS,
    OVERVIEW_LINE, OVERVIEW_W, ROWS_PEEK, TINT, WHITE, Words, button, glass, grey, grown_text,
    morph_button, picture, play_word, ratings, shadow, text, tick,
};

/// How far below the hero's place the words and buttons sit: where the hero's own are with
/// the focus on it (the rows dropped to peek), so that going from the hero's card to its
/// film's screen moves nothing the two share.
pub(super) const DOWN: f32 = ROWS_PEEK;
const ROW_H: f32 = 60.0;
const MENU_W: f32 = 400.0;

/// The page scrolled all the way to its information, in the view's spring's units (a
/// thousandth of the page's overflow each: the overflow is known only with the fonts).
pub(super) const SCROLLED: f32 = 1000.0;
/// The overview's lines at most (at the hero's width); the rest cut, with a fade.
pub(super) const PLOT_LINES: usize = 12;
/// Between the buttons' foot and the pane's top.
const PANEL_GAP: f32 = 48.0;
/// No word or pane below this with the page scrolled (inside the safe area).
pub(super) const PAGE_FOOT: f32 = VIEW_H - 64.0;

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
    // from the hero's Details: the overview opens from the hero's two lines as the button
    // becomes Options
    let p = if v.from_hero {
        view.morphing(Morph::ToDetail)
    } else {
        1.0
    };
    let words = Words::of(&v.item);
    let lower = grown_text(
        &mut l,
        fonts,
        art,
        &words,
        1.0,
        DOWN,
        home.ratings_mono,
        2,
        p,
    );
    let by = HERO_BUTTONS + DOWN + lower;
    let ox = buttons(&mut l, fonts, v, by, p);
    let top = by + BUTTON_H + PANEL_GAP;
    let (mut pane, ph) = panel(
        fonts,
        home,
        v,
        top,
        a * (1.0 - (1.0 - p) / 0.4).clamp(0.0, 1.0),
    );
    // at its top: up by as much as the buttons would run past the foot as the overview
    // opens (the buttons stay in view); scrolled: by as much as the whole page does
    let at_top = (by + BUTTON_H - PAGE_FOOT).max(0.0);
    let full = HERO_BUTTONS + DOWN + grown_lower(fonts, &words) + BUTTON_H + PANEL_GAP + ph;
    let over = (full - PAGE_FOOT).max(at_top);
    let s = view.detail_scroll.value.clamp(0.0, SCROLLED) / SCROLLED;
    let up = at_top + (over - at_top) * s;
    shift(&mut l, up);
    shift(&mut pane, up);
    let mut out = vec![l];
    if pane.alpha > 0.0 {
        out.push(pane);
    }
    if let Some(m) = &v.menu {
        let (_, h) = options_size(fonts, m);
        let mut menu = options_menu(fonts, m, ox, by - 16.0 - h, a);
        shift(&mut menu, up);
        out.push(menu);
    }
    out
}

/// A layer's shapes and words `up` pixels higher (words still on whole pixels).
fn shift(l: &mut Layer, up: f32) {
    if up <= 0.0 {
        return;
    }
    for s in &mut l.shapes {
        s.y -= up;
    }
    for g in &mut l.glyphs {
        g.y = (g.y - up).round();
    }
}

/// How much lower than the hero's the buttons are with the overview whole.
fn grown_lower(fonts: &Fonts, w: &Words) -> f32 {
    w.overview.map_or(0.0, |o| {
        (plot_lines(fonts, o).0.len() as f32 - 2.0).max(0.0) * OVERVIEW_LINE
    })
}

/// The screen's buttons, Play and Options, their top at `by`, in `l` (Options the hero's
/// Details `p` of the way through its morph); Options' left edge.
fn buttons(l: &mut Layer, fonts: &Fonts, v: &DetailView, by: f32, p: f32) -> f32 {
    let on = |b: Button| {
        if v.button == b && v.menu.is_none() {
            1.0
        } else {
            0.0
        }
    };
    let play = play_word(Some(&v.item));
    let w = button(
        l,
        fonts,
        Some(Icon::Play),
        play,
        MARGIN,
        by,
        on(Button::Play),
    );
    let ox = MARGIN + w + 22.0;
    morph_button(l, fonts, DETAILS, OPTIONS, ox, by, on(Button::Options), p);
    ox
}

/// How far a film's screen is scrolled (none at its top, [`SCROLLED`] at its information),
/// for `crate::view`.
pub(super) fn scroll(d: &DetailView) -> f32 {
    match d.part {
        Part::Buttons => 0.0,
        Part::Info => SCROLLED,
    }
}

/// A film's whole overview on its screen: wrapped as the hero wraps it, [`PLOT_LINES`] at
/// most (the last cut with an ellipsis); and whether it was cut.
pub(super) fn plot_lines(fonts: &Fonts, overview: &str) -> (Vec<String>, bool) {
    let whole = fonts.wrap(Face::Body, overview, OVERVIEW_W, usize::MAX);
    if whole.len() <= PLOT_LINES {
        return (whole, false);
    }
    (
        fonts.wrap(Face::Body, overview, OVERVIEW_W, PLOT_LINES),
        true,
    )
}

/// A fact's pitch, its label's width; a heading's baseline and the first fact's below the
/// pane's top; the room round the pane's words; between its two columns.
const FACT_PITCH: f32 = 36.0;
const LABEL_W: f32 = 150.0;
const HEAD_Y: f32 = 56.0;
const FACT_TOP: f32 = 104.0;
const PANE_PAD: f32 = 44.0;
const COL_GAP: f32 = 60.0;
/// The facts a column holds at most.
const FACT_LINES: usize = 11;
/// Audio tracks listed at most (the rest said in a count).
const AUDIO_LINES: usize = 3;

/// Facts in a column from `x`, the first's baseline at `y`, its values `w` wide at most
/// past their labels: a long name and the subtitles over two lines; at most `max` lines.
/// The lines used.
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

/// The film's information at opacity `a`, its top at `top`: one glass pane over the
/// content's width, the film on the left, its file on the right, as tall as the longer
/// column (four facts' room at least, so it doesn't jump as the file is read). The pane and
/// its height.
pub(super) fn panel(fonts: &Fonts, home: &Home, v: &DetailView, top: f32, a: f32) -> (Layer, f32) {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let (px, py, pw) = (MARGIN, top, VIEW_W - 2.0 * MARGIN);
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
    let film = v
        .item
        .details
        .as_deref()
        .map(|d| info_words::film_facts(d, file))
        .unwrap_or_default();
    let used = facts(&mut l, fonts, &film, x0, first, col_w, FACT_LINES - 1);
    let rated = v.item.ratings().filter(|r| !r.is_empty());
    let mut lines = used;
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
        lines += 1;
    }
    if film.is_empty() && rated.is_none() {
        let none = "TMDB hasn't told Tern about this film yet.";
        text(&mut l, fonts, Face::Body, none, x0, first, grey(1.0, 0.7));
    }
    let file_lines = match &v.file {
        Some(FileState::Ready(f)) => {
            let mut rows = info_words::file_facts(f);
            // the audio tracks past the third said in a count
            let tracks = f.audio.len();
            if tracks > AUDIO_LINES {
                let at = rows.iter().position(|(l, _)| *l == "Audio").unwrap_or(0);
                rows.drain(at + AUDIO_LINES - 1..at + tracks);
                rows.insert(
                    at + AUDIO_LINES - 1,
                    ("", format!("and {} more", tracks - (AUDIO_LINES - 1))),
                );
            }
            facts(&mut l, fonts, &rows, x1, first, col_w, FACT_LINES)
        }
        Some(FileState::Failed(e)) => {
            let why = info_words::file_failed(*e);
            let rows = fonts.wrap(Face::Body, &why, col_w, 3);
            for (n, line) in rows.iter().enumerate() {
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
            rows.len()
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
            1
        }
    };
    let lines = lines.max(file_lines).max(4);
    let ph = FACT_TOP + FACT_PITCH * (lines as f32 - 1.0) + PANE_PAD;
    l.shapes.splice(
        0..0,
        [
            shadow([px, py, pw, ph], 40.0, 30.0, 12.0, grey(0.0, 0.32)),
            glass(px, py, pw, ph, 40.0, 0.0, TINT),
        ],
    );
    (l, ph)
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

/// The gap between a season's name and its state, in the seasons' list.
const STATE_GAP: f32 = 48.0;

/// The seasons' list's width and height (its rows showing): as an Options menu, wider for
/// its names and states.
pub(super) fn seasons_size(fonts: &Fonts, p: &SeasonPicker) -> (f32, f32) {
    let words = p
        .rows
        .iter()
        .map(|r| {
            fonts.measure(Face::Body, &r.label) + STATE_GAP + fonts.measure(Face::Body, &r.state)
        })
        .fold(0.0, f32::max);
    let w = MENU_W.max(words + 2.0 * 34.0);
    (w, ROW_H * p.showing().len() as f32 + 2.0 * BAR_PAD)
}

/// A show's seasons to request, its top left at `x`, `y`: an Options menu's smoked glass
/// and lens, each season's name at the left and its state (dimmer) at the right; a list
/// longer than it shows fades at the edge that has more.
pub(super) fn seasons_menu(fonts: &Fonts, p: &SeasonPicker, x: f32, y: f32, a: f32) -> Layer {
    let (w, h) = seasons_size(fonts, p);
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, w, h], 40.0, 30.0, 14.0, grey(0.0, 0.40)));
    l.shapes
        .push(Shape::new(Kind::Fill, x, y, w, h, 40.0).color(grey(0.0, 0.72)));
    l.shapes.push(glass(x, y, w, h, 40.0, 0.0, TINT));
    let showing = p.showing();
    let (first, end) = (showing.start, showing.end);
    for (n, i) in showing.enumerate() {
        let Some(r) = p.rows.get(i) else {
            continue;
        };
        let iy = y + BAR_PAD + n as f32 * ROW_H;
        if i == p.row {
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
        // more above or below: the edge row dimmer
        let edge = (n == 0 && first > 0) || (i + 1 == end && end < p.rows.len());
        let ink = if edge { 0.45 } else { 1.0 };
        let base = iy + ROW_H * 0.5 + 9.0;
        text(
            &mut l,
            fonts,
            Face::Body,
            &r.label,
            x + 34.0,
            base,
            grey(1.0, ink),
        );
        let sw = fonts.measure(Face::Body, &r.state);
        text(
            &mut l,
            fonts,
            Face::Body,
            &r.state,
            x + w - 34.0 - sw,
            base,
            grey(1.0, 0.66 * ink),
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
