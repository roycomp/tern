// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's own screen drawn (`crate::detail`), on the frame's full width in two halves,
//! all of it at once (nothing scrolls). The top half: what the hero shows of it (its logo
//! or title, its facts line on the content's whole width), its whole overview
//! ([`plot_lines`]: as many lines as the half holds, the rest cut with a fade), Play and
//! Options under it. The bottom half: its information ([`panel`]), a glass pane of two
//! columns, the film (its people, length, date, certification and ratings) and its file
//! (name, container and size, video, dynamic range, audio tracks, subtitles). Opened by
//! the hero's Details the cluster rises from the hero's place to the top half on the
//! hero's morph spring, its overview opening from the hero's lines (`super::overview`) as Details becomes
//! Options, while the pane comes up from below the frame into the bottom half; Back runs
//! it backwards (`crate::view` sinks the pane). The Options menu ([`options_menu`]) and the
//! artwork chooser ([`chooser`]) are a show's too.
//!
//! A series' screen is laid out the same: Episodes at Options' right, and in its pane
//! ([`series_panel`]) the show and what of it is on the box, season by season.

use tern_api::library::{FileInfo, Item};

use crate::all::Loading;
use crate::detail::words::{self as info_words, Fact};
use crate::detail::{ArtView, Choices, DetailView, FileState};
use crate::home::{HeroButton, Home};
use crate::library::words;
use crate::options::Options;
use crate::scene::{Fit, VIEW_H, VIEW_W};
use crate::scene::{Kind, Layer, Shape};
use crate::scrollbar::{Extent, ListId};
use crate::seasons::{SeasonPicker, VISIBLE};
use crate::text::{Face, Fonts};

use crate::versions::PickerAt;
use crate::view::View;

use super::scrollbar::{Place, bar};
use super::versions::Unfolded;
use super::{
    Art, BAR_PAD, BUTTON_GAP, BUTTON_H, HERO_BUTTONS, HERO_HOLD, LENS, LOGO, MARGIN, OVERVIEW_LINE,
    Opened, ROWS_PEEK, TINT, WHITE, glass, grey, hero_text, picture, ratings, shadow, text, tick,
};

/// How far below the hero's place its cluster sits as the screen comes: where the hero's
/// own is with the focus on it (the rows dropped to peek), so that going from the hero's
/// card to its film's screen starts with nothing the two share moved.
pub(super) const DOWN: f32 = ROWS_PEEK;
/// The top of the screen's top half (the logo's box) inside the frame's safe area.
pub(super) const TOP: f32 = 64.0;
/// How far below the hero's place (above it) the cluster sits at rest: its logo's box at
/// [`TOP`].
pub(crate) const REST_DY: f32 = TOP - LOGO[1];
/// The halves' line: the pane's top at rest.
pub(super) const HALF: f32 = VIEW_H * 0.5;
/// The pane's foot, inside the frame's safe area.
pub(super) const PANEL_FOOT: f32 = VIEW_H - 64.0;
/// Between the buttons' foot and the halves' line, at least.
const PANEL_GAP: f32 = 24.0;
/// The overview's width on the screen: the content's.
pub(super) const PLOT_W: f32 = VIEW_W - 2.0 * MARGIN;
/// The overview's lines at most: as many as the top half holds over the buttons (the
/// hero's two lines' room, plus one line's for each past them); the rest cut, with a fade.
pub(super) const PLOT_LINES: usize =
    2 + ((HALF - PANEL_GAP - (HERO_BUTTONS + REST_DY + BUTTON_H)) / OVERVIEW_LINE) as usize;
const ROW_H: f32 = 60.0;
pub(super) const MENU_W: f32 = 400.0;

pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.detail else {
        return Vec::new();
    };
    if let Some(choose) = &v.art {
        return chooser(fonts, &v.item, choose, art, a);
    }
    // one that slides: the cluster is where the tab's hero is as Up brings it to its place
    // (`super::film_slide`), under the same fade
    let drop = super::slide_drop(view, v.slides);
    let picker = super::picker_on(view, PickerAt::Detail);
    let mut out = screen(
        fonts,
        home,
        view,
        art,
        v,
        view.openness(v.open),
        a,
        true,
        drop,
        picker,
    );
    if super::film_slide(view).is_some()
        && let Some(cluster) = out.first_mut()
    {
        cluster.fade = Some(super::page_fade(home));
    }
    out
}

/// A film's screen `v`, `p` of the way open, at opacity `a`. At 0 the title's hero: its
/// cluster at the hero's place (where Home's is with the rows peeking), Play and Details,
/// the pane below the frame; at 1 its details: the cluster in the top half, its overview
/// whole, Details become Options, the pane in the bottom half. Between, everything slides
/// on the hero's spring (`crate::view::View::openness`). Opened by a hero's Details the
/// cluster is the hero's, held; going back into it (`crate::view::View::closing`) the
/// hero draws it, so only the pane is drawn here (without its `cluster`). The cluster sits
/// `drop` below its place (above it, negative: the tab's hero coming down to it). `picker`:
/// the film's versions unfolding from its Play, and how far (they draw the capsule).
#[allow(clippy::too_many_arguments)]
pub(super) fn screen(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    v: &DetailView,
    p: f32,
    a: f32,
    cluster: bool,
    drop: f32,
    picker: Option<Unfolded<'_>>,
) -> Vec<Layer> {
    let mut l = Layer {
        alpha: a,
        hold: if v.from_hero { HERO_HOLD } else { 0 },
        rises: true,
        ..Layer::new()
    };
    let dy = DOWN + (REST_DY - DOWN) * p + drop;
    let words = match &v.series {
        Some(_) => super::series_words(home, &v.item),
        None => super::explore::film_words(home, &v.item),
    };
    let o = Opened {
        summary: super::summary(view, v.from_hero, v.slides),
        details: p,
        own: true,
    };
    let mono = home.ratings_mono;
    let lower = hero_text(&mut l, fonts, view, art, &words, 1.0, dy, mono, o);
    let by = HERO_BUTTONS + dy + lower;
    let picker = picker.filter(|_| cluster);
    let play = home.play_of(&v.item).0;
    let waits = home.waits(&v.item);
    let bubbles = super::Bubbles {
        play,
        waits: waits.as_deref(),
        series: v.series.is_some(),
        unfolded: picker.is_some(),
    };
    super::hero_buttons(&mut l, fonts, view, &bubbles, by, p);
    // Options' left edge, for its menu
    let ox = MARGIN + super::versions::play_width(fonts, play) + BUTTON_GAP;
    let mut out = Vec::new();
    if cluster {
        out.push(l);
    }
    if let Some((pk, t, list)) = picker {
        let focus = super::lit(view, HeroButton::Play);
        out.extend(super::versions::picker(
            fonts, pk, play, MARGIN, by, focus, t, list, a,
        ));
    }
    // the pane only once something of it is in the frame
    if p > 0.0 {
        out.push(match &v.series {
            Some(s) => series_panel(fonts, home, &v.item, s, panel_top(p), a),
            None => panel(fonts, home, v, panel_top(p), a),
        });
    }
    if let Some(m) = v.menu.as_ref().filter(|_| cluster) {
        let (_, h) = options_size(fonts, m);
        out.push(options_menu(fonts, m, ox, by - 16.0 - h, a));
    }
    out
}

/// The top of a title's screen's lower part (a film's pane, an Explore title's), its screen
/// `p` of the way open: below the frame's foot (its shadow too) at 0, the halves' line at 1.
pub(super) fn panel_top(p: f32) -> f32 {
    HALF + (VIEW_H + SHADOW_ROOM - HALF) * (1.0 - p.clamp(0.0, 1.0))
}

/// How far above the pane its shadow reaches (it starts below the frame's foot by this).
const SHADOW_ROOM: f32 = 60.0;

/// A film's whole overview on its screen: wrapped to the content's width ([`PLOT_W`]),
/// [`PLOT_LINES`] at most (the last cut with an ellipsis); and whether it was cut.
pub(super) fn plot_lines(fonts: &Fonts, overview: &str) -> (Vec<String>, bool) {
    let whole = fonts.wrap(Face::Body, overview, PLOT_W, usize::MAX);
    if whole.len() <= PLOT_LINES {
        return (whole, false);
    }
    (fonts.wrap(Face::Body, overview, PLOT_W, PLOT_LINES), true)
}

/// A fact's pitch, its label's width; a heading's baseline and the first fact's below the
/// pane's top; the room round the pane's words; between its two columns.
pub(super) const FACT_PITCH: f32 = 34.0;
pub(super) const LABEL_W: f32 = 150.0;
const HEAD_Y: f32 = 50.0;
const FACT_TOP: f32 = 92.0;
const PANE_PAD: f32 = 36.0;
const COL_GAP: f32 = 60.0;
/// The pane's height: the bottom half, inside the safe area.
pub(super) const PANEL_H: f32 = PANEL_FOOT - HALF;
/// The facts a column holds at most: as many as the pane's height has room for.
pub(super) const FACT_LINES: usize = 1 + ((PANEL_H - FACT_TOP - PANE_PAD) / FACT_PITCH) as usize;
/// Audio tracks listed at most (the rest said in a count).
pub(super) const AUDIO_LINES: usize = 3;
/// The lines a file's name takes at most: past them its middle is left out ("…").
pub(super) const FILE_LINES: usize = 4;

/// Facts in a column from `x`, the first's baseline at `y`, its values `w` wide at most
/// past their labels: a file's name whole ([`FILE_LINES`] at most), a long list of names
/// and the subtitles over two lines; at most `max` lines. The lines used.
pub(super) fn facts(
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
        let wraps = matches!(
            *label,
            "Subtitles" | "Writers" | "Writer" | "With" | "Created by"
        );
        let lines = if *label == "File" {
            fonts.wrap_name(Face::Body, value, room, FILE_LINES.min(max - n))
        } else if wraps {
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

/// The file's facts as its column shows them, values `room` wide, in `max` lines: its name
/// whole, so a name over three or four lines takes its room from the audio tracks (one and
/// a count rather than two and a count) and then from the subtitles (one line rather than
/// two), the column never past `max` ([`FACT_LINES`], less a film's versions' line).
pub(super) fn file_rows(fonts: &Fonts, f: &FileInfo, room: f32, max: usize) -> Vec<Fact> {
    let mut rows = info_words::file_facts(f);
    let name = fonts.wrap_name(Face::Body, &f.name, room, FILE_LINES).len();
    let subtitles = rows
        .iter()
        .find(|(l, _)| *l == "Subtitles")
        .map_or(0, |(_, s)| fonts.wrap(Face::Body, s, room, 2).len());
    let tracks = f.audio.len();
    // the lines the audio may take: the rest are the name's, one each for the container
    // and the video's, the subtitles'
    let others = rows
        .iter()
        .filter(|(l, _)| !matches!(*l, "File" | "Audio" | "" | "Subtitles"))
        .count();
    let left = max.saturating_sub(name + others);
    let mut audio = tracks.clamp(1, AUDIO_LINES);
    if audio + subtitles > left {
        audio = left.saturating_sub(subtitles).max(2.min(tracks));
    }
    if audio + 1 > left {
        audio = left.saturating_sub(1).max(1);
    }
    if tracks > audio {
        let at = rows.iter().position(|(l, _)| *l == "Audio").unwrap_or(0);
        if audio >= 2 {
            // the first tracks, the rest in a count
            rows.drain(at + audio - 1..at + tracks);
            rows.insert(
                at + audio - 1,
                ("", format!("and {} more", tracks - (audio - 1))),
            );
        } else {
            // the first, and a count on its line
            let first = format!("{}, and {} more", rows[at].1, tracks - 1);
            rows.drain(at..at + tracks);
            rows.insert(at, ("Audio", first));
        }
    }
    rows
}

/// A title's screen's pane, its top at `top` ([`HALF`] at rest), in `l`: one glass pane
/// over the content's width and [`PANEL_H`] tall, its two columns headed by `heads`.
pub(super) struct Pane {
    /// Each column's left edge.
    pub x: [f32; 2],
    pub col_w: f32,
    /// The first fact's baseline.
    pub first: f32,
}

pub(super) fn pane(l: &mut Layer, fonts: &Fonts, top: f32, heads: [&str; 2]) -> Pane {
    let (px, py, pw, ph) = (MARGIN, top, VIEW_W - 2.0 * MARGIN, PANEL_H);
    l.shapes
        .push(shadow([px, py, pw, ph], 40.0, 30.0, 12.0, grey(0.0, 0.32)));
    l.shapes.push(glass(px, py, pw, ph, 40.0, 0.0, TINT));
    let col_w = (pw - 2.0 * PANE_PAD - COL_GAP) * 0.5;
    let x = [px + PANE_PAD, px + PANE_PAD + col_w + COL_GAP];
    for (x, head) in x.iter().zip(heads) {
        text(l, fonts, Face::Heading, head, *x, py + HEAD_Y, WHITE);
    }
    Pane {
        x,
        col_w,
        first: py + FACT_TOP,
    }
}

/// The film's information at opacity `a`, its top at `top` ([`HALF`] at rest): the
/// [`pane`], the film on the left, its file on the right, each column held to the pane's
/// room.
pub(super) fn panel(fonts: &Fonts, home: &Home, v: &DetailView, top: f32, a: f32) -> Layer {
    let mut l = Layer {
        alpha: a,
        rises: true,
        ..Layer::new()
    };
    let Pane {
        x: [x0, x1],
        col_w,
        first,
    } = pane(&mut l, fonts, top, ["The film", "The file"]);
    let file = match &v.file {
        Some(FileState::Ready(f)) => Some(f.as_ref()),
        Some(FileState::Reading | FileState::Failed(_)) | None => None,
    };
    let mut film = v
        .item
        .details
        .as_deref()
        .map(|d| info_words::film_facts(d, file))
        .unwrap_or_default();
    // the collection it is of, once the core named it
    if let Some(name) = &v.collection {
        film.push(("Collection", name.clone()));
    }
    let used = facts(&mut l, fonts, &film, x0, first, col_w, FACT_LINES - 1);
    let y = first + used as f32 * FACT_PITCH;
    let rated = ratings_row(&mut l, fonts, home, &v.item, x0, y);
    if film.is_empty() && !rated {
        let none = "TMDB hasn't told Tern about this film yet.";
        text(&mut l, fonts, Face::Body, none, x0, first, grey(1.0, 0.7));
    }
    // a film of several versions: they are named first, the one whose file this is
    // brighter than the rest
    let (first, room) = if v.item.versions().len() >= 2 {
        versions_line(&mut l, fonts, &v.item, x1, first, col_w);
        (first + FACT_PITCH, FACT_LINES - 1)
    } else {
        (first, FACT_LINES)
    };
    match &v.file {
        Some(FileState::Ready(f)) => {
            let rows = file_rows(fonts, f, col_w - LABEL_W, room);
            facts(&mut l, fonts, &rows, x1, first, col_w, room);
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
    l
}

/// A title's ratings as a row of its facts, its baseline at `y`; whether it has any.
fn ratings_row(l: &mut Layer, fonts: &Fonts, home: &Home, item: &Item, x: f32, y: f32) -> bool {
    let Some(r) = item.ratings().filter(|r| !r.is_empty()) else {
        return false;
    };
    text(l, fonts, Face::Small, "Ratings", x, y, grey(1.0, 0.6));
    let mono = home.ratings_mono;
    ratings(l, fonts, r, mono, Face::Body, x + LABEL_W, y, 1.0);
    true
}

/// A series' information, as a film's ([`panel`]): the show on the left (who made it, when
/// it first aired, an episode's length, its certification, who is in it, its ratings), what
/// of it is on the box on the right, season by season. No episode's own words.
fn series_panel(
    fonts: &Fonts,
    home: &Home,
    item: &Item,
    v: &crate::show::ShowView,
    top: f32,
    a: f32,
) -> Layer {
    let mut l = Layer {
        alpha: a,
        rises: true,
        ..Layer::new()
    };
    let Pane {
        x: [x0, x1],
        col_w,
        first,
    } = pane(&mut l, fonts, top, ["The show", "In your library"]);
    let show = item
        .details
        .as_deref()
        .map(info_words::show_facts)
        .unwrap_or_default();
    let used = facts(&mut l, fonts, &show, x0, first, col_w, FACT_LINES - 1);
    let y = first + used as f32 * FACT_PITCH;
    let rated = ratings_row(&mut l, fonts, home, item, x0, y);
    if show.is_empty() && !rated {
        let none = "TMDB hasn't told Tern about this show yet.";
        text(&mut l, fonts, Face::Body, none, x0, first, grey(1.0, 0.7));
    }
    let why = match &v.loading {
        Loading::Ready if v.seasons.is_empty() => {
            "The library has no episodes of this show on the box.".to_string()
        }
        Loading::Ready => {
            let rows = info_words::season_facts(&v.seasons, FACT_LINES);
            facts(&mut l, fonts, &rows, x1, first, col_w, FACT_LINES);
            return l;
        }
        Loading::Pending => "Reading the episodes\u{2026}".to_string(),
        Loading::Failed(e) => format!(
            "The episodes can't be shown: {}.",
            crate::library::words::refusal(*e)
        ),
    };
    for (n, line) in fonts.wrap(Face::Body, &why, col_w, 3).iter().enumerate() {
        let y = first + n as f32 * FACT_PITCH;
        text(&mut l, fonts, Face::Body, line, x1, y, grey(1.0, 0.72));
    }
    l
}

/// The "Versions" line of a film of several versions, from `x`, its baseline at `y`, its
/// value `w` wide at most past its label: the versions' labels in their order, the one
/// whose file the column shows (the film's item: its version played last) at full ink, the
/// others dimmer; what doesn't fit cut with an ellipsis.
pub(super) fn versions_line(l: &mut Layer, fonts: &Fonts, film: &Item, x: f32, y: f32, w: f32) {
    text(l, fonts, Face::Small, "Versions", x, y, grey(1.0, 0.6));
    let room = w - LABEL_W;
    let sep = "  \u{b7}  ";
    let sep_w = fonts.measure(Face::Body, sep);
    let mut pen = x + LABEL_W;
    let end = x + w;
    for (n, v) in film.versions().iter().enumerate() {
        if n > 0 {
            if pen + sep_w >= end {
                break;
            }
            pen += text(l, fonts, Face::Body, sep, pen, y, grey(1.0, 0.5));
        }
        let ink = if v.item == film.id { 0.94 } else { 0.55 };
        let label = fonts.fit(Face::Body, &v.label, (end - pen).max(0.0).min(room));
        if label.is_empty() {
            break;
        }
        pen += text(l, fonts, Face::Body, &label, pen, y, grey(1.0, ink));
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
    (w, ROW_H * p.rows.len().min(VISIBLE) as f32 + 2.0 * BAR_PAD)
}

/// The seasons' list, `n` rows, as a list (`crate::scrollbar`).
pub(super) fn seasons_extent(n: usize) -> Extent {
    Extent::items(n, VISIBLE)
}

/// A show's seasons to request, its top left at `x`, `y`: an Options menu's smoked glass
/// and lens, each season's name at the left and its state (dimmer) at the right; a list
/// longer than it shows fades at the edge that has more, its scroll bar in its right rim.
#[allow(clippy::too_many_arguments)]
pub(super) fn seasons_menu(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    p: &SeasonPicker,
    x: f32,
    y: f32,
    a: f32,
) -> Layer {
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
    let e = seasons_extent(p.rows.len());
    let scroll = home.list_scroll_of(ListId::Seasons, &e);
    let lit = view.bar(ListId::Seasons);
    let first = scroll.round().max(0.0) as usize;
    let end = (first + VISIBLE).min(p.rows.len());
    for (n, i) in (first..end).enumerate() {
        let Some(r) = p.rows.get(i) else {
            continue;
        };
        let iy = y + BAR_PAD + n as f32 * ROW_H;
        if i == p.row && lit < 0.99 {
            l.shapes.push(
                glass(
                    x + BAR_PAD,
                    iy,
                    w - 2.0 * BAR_PAD,
                    ROW_H,
                    ROW_H * 0.5,
                    1.0 - lit,
                    LENS,
                )
                .opacity(1.0 - lit),
            );
        }
        // more above or below: the edge row dimmer, but not with the focus on the bar, which
        // says so itself (and the row a page kept is there)
        let edge = (n == 0 && first > 0) || (i + 1 == end && end < p.rows.len());
        let ink = if edge { 0.45 + 0.55 * lit } else { 1.0 };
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
    let place = Place::rim(x + w, BAR_PAD, y + CORNER, y + h - CORNER);
    bar(&mut l.shapes, place, &e, scroll, lit);
    l
}

/// The room a menu's corners take of its rim.
const CORNER: f32 = 34.0;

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
