// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`): what the hero shows of it, at the bottom
//! left, over Play and Options; the Options menu over its button. The menu
//! ([`options_menu`]) and the artwork chooser ([`chooser`]) are a show's too. With its
//! information in view the screen is two halves: on the left its words risen to the top
//! (the facts line wrapped to the half, [`info_line`]) over its whole overview; on the right
//! a glass pane faded in ([`panel`]): the film (its people, length, date, certification and
//! ratings) over its file (name, container and size, video, dynamic range, audio tracks,
//! subtitles).

use tern_api::library::Item;

use crate::detail::words as info_words;
use crate::detail::{ArtView, Button, Choices, DetailView, FileState, Part};
use crate::home::Home;
use crate::library::words;
use crate::options::Options;
use crate::ratings::Mark;
use crate::scene::{Fit, VIEW_H, VIEW_W};
use crate::scene::{Kind, Layer, Shape};
use crate::text::{Face, Fonts};

use crate::view::{Morph, View};

use super::{
    Art, BAR_PAD, BAR_TOP, DETAILS, FACTS_W, HERO_BUTTONS, HERO_FACTS, HERO_HOLD, HERO_OVERVIEW,
    HERO_TITLE, ITEM, Icon, LENS, LOGO, MARGIN, OPTIONS, OVERVIEW_LINE, OVERVIEW_W, RATING_SPACE,
    RATINGS_LEAD, ROWS_PEEK, TINT, WHITE, Words, button, glass, grey, haze, hero_words,
    morph_button, picture, play_word, rating_mark, rating_mark_width, ratings, ratings_width,
    scale, shadow, text, tick,
};

/// How far below the hero's place the words and buttons sit: where the hero's own are with
/// the focus on it (the rows dropped to peek), so that going from the hero's card to its
/// film's screen moves nothing the two share.
pub(super) const DOWN: f32 = ROWS_PEEK;
const ROW_H: f32 = 60.0;
const MENU_W: f32 = 400.0;

/// With the information in view: the top of the title's place (its logo's box), under the
/// top bars' band; the words rise this far to it (the view's spring runs over it).
pub(super) const INFO_TOP: f32 = BAR_TOP + ITEM;
pub(super) const RISE: f32 = LOGO[1] + DOWN - INFO_TOP;
/// The room between the two halves; the left half's right edge (the facts line, the title
/// and the overview end there: half the frame less half the gutter); the right half's left
/// edge (the pane's).
pub(super) const GUTTER: f32 = 64.0;
pub(super) const HALF_END: f32 = VIEW_W * 0.5 - GUTTER * 0.5;
pub(super) const PANEL_X: f32 = VIEW_W * 0.5 + GUTTER * 0.5;
/// The left half's room: from the margin to [`HALF_END`].
pub(super) const HALF_W: f32 = HALF_END - MARGIN;
/// A wrapped facts line's pitch: the overview's distance below the facts.
const LINE_PITCH: f32 = HERO_OVERVIEW - HERO_FACTS;
/// No word or pane below this (the frame's foot, inside the safe area).
pub(super) const INFO_FOOT: f32 = VIEW_H - 64.0;
/// The backdrop's darkening with the information in view.
const INFO_SCRIM: f32 = 0.62;
/// Between the facts' parts, as the hero writes them.
const SEP: &str = "  \u{b7}  ";

pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.detail else {
        return Vec::new();
    };
    if let Some(choose) = &v.art {
        return chooser(fonts, &v.item, choose, art, a);
    }
    let hold = if v.from_hero { HERO_HOLD } else { 0 };
    let mut l = Layer {
        alpha: a,
        hold,
        ..Layer::new()
    };
    // toward the information: the backdrop darkens, the words rise, the buttons fade
    let lift = view.detail_rise.value.clamp(0.0, RISE);
    let t = lift / RISE;
    let rising = lift > 0.5;
    let mut out = Vec::new();
    if rising {
        let mut scrim = Layer {
            alpha: a,
            ..Layer::new()
        };
        scrim.shapes.push(
            Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color(grey(0.0, INFO_SCRIM * t)),
        );
        out.push(scrim);
        rising_words(&mut l, fonts, art, &v.item, t, lift, home.ratings_mono);
    } else {
        hero_words(&mut l, fonts, art, &v.item, 1.0, DOWN, home.ratings_mono);
    }
    let mut b = Layer {
        alpha: a * (1.0 - 2.0 * t).max(0.0),
        hold,
        ..Layer::new()
    };
    // gone: not drawn (unless the menu over Options needs its place)
    let ox = if rising && b.alpha <= 0.0 && v.menu.is_none() {
        MARGIN
    } else {
        buttons(if rising { &mut b } else { &mut l }, fonts, v, view)
    };
    out.push(l);
    if rising && b.alpha > 0.0 {
        out.push(b);
    }
    if let Some(m) = &v.menu {
        let (_, h) = options_size(fonts, m);
        out.push(options_menu(
            fonts,
            m,
            ox,
            HERO_BUTTONS + DOWN - 16.0 - h,
            a,
        ));
    }
    // the pane fades in once the words are on their way
    let shown = ((t - 0.3) / 0.7).clamp(0.0, 1.0);
    if rising && shown > 0.0 {
        out.push(panel(fonts, home, v, a * shown));
    }
    out
}

/// The screen's buttons, Play and Options, in `l`; Options' left edge.
fn buttons(l: &mut Layer, fonts: &Fonts, v: &DetailView, view: &View) -> f32 {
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
        l,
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
    morph_button(l, fonts, DETAILS, OPTIONS, ox, by, on(Button::Options), p);
    ox
}

/// How far a film screen's words rise (none on its buttons, [`RISE`] on its information),
/// for `crate::view`.
pub(super) fn rise(d: &DetailView) -> f32 {
    match d.part {
        Part::Buttons => 0.0,
        Part::Info => RISE,
    }
}

/// A part of the facts line: one of the facts (`2016`, `PG-13`, `Mystery, Drama`, `Resumes
/// at …`) or one score with its icon; never split.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Piece {
    Fact(String),
    Score(Mark),
}

/// A [`Piece`] laid out: its width; its left edge on the buttons (one line, as the hero
/// draws it); its line (0 the first) and its left edge with the information in view; a
/// dot before it on the buttons.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    pub piece: Piece,
    pub w: f32,
    pub rest: f32,
    pub line: usize,
    pub x: f32,
    pub dot: bool,
}

/// Pieces of `widths` laid out in order on lines `room` wide, `gaps[i]` before the i-th
/// where it follows another on its line: each whole on the first line it fits whole on
/// (one wider than the room alone on its own); each one's line and its left edge from the
/// line's start.
pub(super) fn wrap_line(widths: &[f32], gaps: &[f32], room: f32) -> Vec<(usize, f32)> {
    let mut out = Vec::with_capacity(widths.len());
    let (mut line, mut pen) = (0, 0.0);
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            let at = pen + gaps.get(i).copied().unwrap_or(0.0);
            if at + w <= room + 0.01 {
                out.push((line, at));
                pen = at + w;
                continue;
            }
            line += 1;
        }
        out.push((line, 0.0));
        pen = *w;
    }
    out
}

/// The facts line of `item`, piece by piece: where each is on the buttons and where with the
/// information in view, wrapped to [`HALF_W`].
pub(super) fn info_line(fonts: &Fonts, item: &Item) -> Vec<Token> {
    let parts = words::hero_fact_parts(item);
    let rated = item.ratings().filter(|r| !r.is_empty());
    let marks: Vec<Mark> = rated
        .map(|r| crate::ratings::marks(r).collect())
        .unwrap_or_default();
    // on the buttons: the hero's line (its facts cut to its room, the scores after them)
    let rw = rated.map_or(0.0, |r| ratings_width(fonts, r, Face::Body));
    let room = FACTS_W - if rw > 0.0 { rw + RATINGS_LEAD } else { 0.0 };
    let all = parts.join(SEP);
    let fw = fonts.measure(Face::Body, &fonts.fit(Face::Body, &all, room.max(200.0)));
    let sep = fonts.measure(Face::Body, SEP);
    let mut tokens = Vec::with_capacity(parts.len() + marks.len());
    let mut before = String::new();
    for (i, p) in parts.into_iter().enumerate() {
        if i > 0 {
            before.push_str(SEP);
        }
        let rest = MARGIN + fonts.measure(Face::Body, &before);
        before.push_str(&p);
        tokens.push(Token {
            w: fonts.measure(Face::Body, &p),
            piece: Piece::Fact(p),
            rest,
            line: 0,
            x: 0.0,
            dot: i > 0,
        });
    }
    let facts = tokens.len();
    let mut pen = if fw > 0.0 {
        MARGIN + fw + RATINGS_LEAD
    } else {
        MARGIN
    };
    for m in marks {
        let w = rating_mark_width(fonts, &m, Face::Body);
        tokens.push(Token {
            piece: Piece::Score(m),
            w,
            rest: pen,
            line: 0,
            x: 0.0,
            dot: false,
        });
        pen += w + RATING_SPACE;
    }
    let widths: Vec<f32> = tokens.iter().map(|t| t.w).collect();
    let gaps: Vec<f32> = (0..tokens.len())
        .map(|i| match i {
            0 => 0.0,
            i if i < facts => sep,
            i if i == facts => RATINGS_LEAD,
            _ => RATING_SPACE,
        })
        .collect();
    for (t, (line, x)) in tokens.iter_mut().zip(wrap_line(&widths, &gaps, HALF_W)) {
        t.line = line;
        t.x = MARGIN + x;
    }
    tokens
}

/// The overview's lines with the information in view, under a facts line of `lines` lines:
/// wrapped to [`HALF_W`], as many as fit above [`INFO_FOOT`]; and whether it was cut there.
pub(super) fn plot_lines(fonts: &Fonts, overview: &str, lines: usize) -> (Vec<String>, bool) {
    let first = INFO_TOP + (HERO_OVERVIEW - LOGO[1]) + lines.saturating_sub(1) as f32 * LINE_PITCH;
    let room = INFO_FOOT - fonts.metrics(Face::Body).descent - first;
    let max = (room / OVERVIEW_LINE).floor().max(0.0) as usize + 1;
    let whole = fonts.wrap(Face::Body, overview, HALF_W, usize::MAX);
    if whole.len() <= max {
        return (whole, false);
    }
    (fonts.wrap(Face::Body, overview, HALF_W, max), true)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// How far along (left) and down a wrapping piece of the facts line is, `t` of the way to
/// the information: down at once (a quartic ease-out), along a little later (a smoothstep
/// from a tenth to four fifths of the way), so that it drops below the line before it
/// passes under the words that stay, and has left the right half before the pane shows.
pub(super) fn slide(t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0);
    let x = ((t - 0.1) / 0.7).clamp(0.0, 1.0);
    (x * x * (3.0 - 2.0 * x), 1.0 - (1.0 - t).powi(4))
}

/// The hero's words of `item` on their way to the top, `t` of the way there (`lift`
/// pixels up): the logo or title and the facts line rise together, the line's pieces that
/// don't fit the left half slide down and left under it, the overview opens to its whole on
/// the left half (the two lines it had fading out, the whole one coming line by line).
fn rising_words(
    l: &mut Layer,
    fonts: &Fonts,
    art: Art,
    item: &Item,
    t: f32,
    lift: f32,
    mono: bool,
) {
    let w = Words::of(item);
    let dy = DOWN - lift;
    let haze_at = l.shapes.len();
    let shown = match w.logo {
        Some(id) => picture(
            l,
            art,
            id,
            (LOGO[2], LOGO[3]),
            Fit::Contain { x: 0.0, y: 1.0 },
            [LOGO[0], LOGO[1] + dy, LOGO[2], LOGO[3]],
            0.0,
            1.0,
        ),
        None => 0.0,
    };
    let mut right = MARGIN + if w.logo.is_some() { LOGO[2] } else { 0.0 };
    if shown < 0.99 {
        let title = fonts.fit(Face::Title, &w.title, lerp(1300.0, HALF_W, t));
        let tw = text(
            l,
            fonts,
            Face::Title,
            &title,
            MARGIN,
            HERO_TITLE + dy,
            scale(WHITE, 1.0 - shown),
        );
        right = right.max(MARGIN + tw);
    }
    let line = info_line(fonts, item);
    let base = HERO_FACTS + dy;
    // a piece that wraps leaves the line downward first, then goes left: never through
    // the words that stay
    let (along, down) = slide(t);
    let mut prev_line = 0;
    for k in &line {
        let x = lerp(k.rest, k.x, along);
        let y = base + k.line as f32 * LINE_PITCH * down;
        // a piece the hero's line had cut off comes in as it goes
        let ink = if k.rest + k.w > MARGIN + FACTS_W {
            t
        } else {
            1.0
        };
        right = right.max(k.rest + k.w);
        match &k.piece {
            Piece::Fact(s) => {
                if k.dot && (k.line == prev_line || t < 1.0) {
                    // the dot before it goes with a piece that starts a line
                    let dot = if k.line == prev_line { 1.0 } else { 1.0 - t };
                    let sw = fonts.measure(Face::Body, SEP);
                    text(
                        l,
                        fonts,
                        Face::Body,
                        SEP,
                        x - sw,
                        y,
                        grey(1.0, 0.80 * dot * ink),
                    );
                }
                text(l, fonts, Face::Body, s, x, y, grey(1.0, 0.80 * ink));
            }
            Piece::Score(m) => {
                rating_mark(l, fonts, m, mono, Face::Body, x, y, ink);
            }
        }
        prev_line = k.line;
    }
    let lines = line.last().map_or(1, |k| k.line + 1);
    let mut foot = base;
    if let Some(o) = w.overview {
        let top = base + (lines - 1) as f32 * LINE_PITCH * down + LINE_PITCH;
        let was = fonts.wrap(Face::Body, o, OVERVIEW_W, 2);
        // the hero's two lines (wider than the half) cross-fade quickly into the half's
        let gone = (1.0 - t / 0.3).max(0.0);
        let come = ((t - 0.1) / 0.3).clamp(0.0, 1.0);
        for (n, s) in was.iter().enumerate().filter(|_| gone > 0.0) {
            let y = top + n as f32 * OVERVIEW_LINE;
            text(l, fonts, Face::Body, s, MARGIN, y, grey(1.0, 0.68 * gone));
        }
        let (whole, cut) = plot_lines(fonts, o, lines);
        let open = lerp(was.len() as f32, whole.len() as f32, t);
        let last = whole.len().saturating_sub(1);
        for (n, s) in whole.iter().enumerate() {
            let k = (open - n as f32).clamp(0.0, 1.0);
            // cut: its last two lines fading, to say there is more
            let fade = match (cut, last - n) {
                (true, 0) => 0.35,
                (true, 1) => 0.7,
                _ => 1.0,
            };
            if k * come > 0.0 {
                let y = top + n as f32 * OVERVIEW_LINE;
                text(
                    l,
                    fonts,
                    Face::Body,
                    s,
                    MARGIN,
                    y,
                    grey(1.0, 0.68 * come * k * fade),
                );
            }
        }
        foot = top + (was.len().max(1) - 1) as f32 * OVERVIEW_LINE;
    }
    // the hero's haze, going as the backdrop darkens under the information
    let top = LOGO[1] + dy;
    let foot = foot + fonts.metrics(Face::Body).descent;
    l.shapes.insert(
        haze_at,
        haze([MARGIN, top, right - MARGIN, foot - top], 1.0 - t),
    );
}

/// A fact's pitch, its label's width; a heading's baseline and the first fact's below the
/// pane's top (or the block's heading's); the room round the pane's words; between the
/// film's block and the file's.
const FACT_PITCH: f32 = 36.0;
const LABEL_W: f32 = 150.0;
const HEAD_Y: f32 = 56.0;
const FACT_TOP: f32 = 104.0;
const PANE_PAD: f32 = 44.0;
const BLOCK_GAP: f32 = 72.0;
/// The film's facts at most (its ratings besides).
const FILM_LINES: usize = 7;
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

/// The film's information on the right half at opacity `a`: one glass pane, its top on the
/// title's place's ([`INFO_TOP`]), the film's block over the file's, as tall as they are and
/// never past [`INFO_FOOT`] (the file's facts cut to the room left).
pub(super) fn panel(fonts: &Fonts, home: &Home, v: &DetailView, a: f32) -> Layer {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let (px, py, pw) = (PANEL_X, INFO_TOP, VIEW_W - MARGIN - PANEL_X);
    let x0 = px + PANE_PAD;
    let col_w = pw - 2.0 * PANE_PAD;
    let first = py + FACT_TOP;
    text(
        &mut l,
        fonts,
        Face::Heading,
        "The film",
        x0,
        py + HEAD_Y,
        WHITE,
    );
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
    let used = facts(&mut l, fonts, &film, x0, first, col_w, FILM_LINES);
    let rated = v.item.ratings().filter(|r| !r.is_empty());
    let mut film_lines = used;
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
        film_lines += 1;
    }
    if film.is_empty() && rated.is_none() {
        let none = "TMDB hasn't told Tern about this film yet.";
        text(&mut l, fonts, Face::Body, none, x0, first, grey(1.0, 0.7));
        film_lines = 1;
    }
    let head = first + (film_lines.max(1) - 1) as f32 * FACT_PITCH + BLOCK_GAP;
    text(&mut l, fonts, Face::Heading, "The file", x0, head, WHITE);
    let first = head + (FACT_TOP - HEAD_Y);
    let room = INFO_FOOT - PANE_PAD - first;
    let max = (room / FACT_PITCH).floor().max(0.0) as usize + 1;
    let file_lines = match &v.file {
        Some(FileState::Ready(f)) => {
            let mut lines = info_words::file_facts(f);
            // the audio tracks past the third said in a count
            let tracks = f.audio.len();
            if tracks > AUDIO_LINES {
                let at = lines.iter().position(|(l, _)| *l == "Audio").unwrap_or(0);
                lines.drain(at + AUDIO_LINES - 1..at + tracks);
                lines.insert(
                    at + AUDIO_LINES - 1,
                    ("", format!("and {} more", tracks - (AUDIO_LINES - 1))),
                );
            }
            facts(&mut l, fonts, &lines, x0, first, col_w, max)
        }
        Some(FileState::Failed(e)) => {
            let why = info_words::file_failed(*e);
            let lines = fonts.wrap(Face::Body, &why, col_w, 3.min(max));
            for (n, line) in lines.iter().enumerate() {
                text(
                    &mut l,
                    fonts,
                    Face::Body,
                    line,
                    x0,
                    first + n as f32 * FACT_PITCH,
                    grey(1.0, 0.82),
                );
            }
            lines.len()
        }
        Some(FileState::Reading) | None => {
            text(
                &mut l,
                fonts,
                Face::Body,
                "Reading the file\u{2026}",
                x0,
                first,
                grey(1.0, 0.7),
            );
            1
        }
    };
    let foot = first + (file_lines.max(1) - 1) as f32 * FACT_PITCH + PANE_PAD;
    let ph = foot.min(INFO_FOOT) - py;
    l.shapes.splice(
        0..0,
        [
            shadow([px, py, pw, ph], 40.0, 30.0, 12.0, grey(0.0, 0.32)),
            glass(px, py, pw, ph, 40.0, 0.0, TINT),
        ],
    );
    l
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
