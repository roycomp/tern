// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player over the video, on the 1080p frame: the overlay (a glass panel at the bottom
//! with the title and state, the chapter, the file's facts in two columns, the progress and
//! the controls), a list above its focused control in a layer of its own, and the thin bar a
//! skip brings up (a glass capsule with a white fill, the times over it). Glass over video is
//! the still translucent fallback for now (no tap: `Kind::Glass` with nothing sampled), dark
//! enough for white text over a bright picture, with a soft shadow under the bar's times.

use std::time::Duration;

use tern_api::playback::status::{PlayState, Progress};

use crate::home::Home;
use crate::player::{Control, Player, words};
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts, Icon, IconSize};
use crate::view::View;

use super::{MARGIN, WHITE, clock, grey, icon, scale, shadow, text};

/// The panel.
const PANEL_X: f32 = MARGIN;
const PANEL_W: f32 = VIEW_W - 2.0 * MARGIN;
const PANEL_H: f32 = 444.0;
pub const PANEL_Y: f32 = VIEW_H - 56.0 - PANEL_H;
const PAD: f32 = 40.0;
const R_PANEL: f32 = 52.0;
/// From the panel's top: the title's baseline, the chapter's, the facts' rows, the bar, the
/// times, the controls.
const TITLE_AT: f32 = 86.0;
const CHAPTER_AT: f32 = 128.0;
const FACTS_AT: f32 = 178.0;
const FACT_PITCH: f32 = 34.0;
const FACT_LABEL: f32 = 116.0;
const BAR_AT: f32 = 274.0;
const BAR_H: f32 = 10.0;
const TIMES_AT: f32 = 318.0;
const CONTROLS_AT: f32 = 344.0;
const CONTROL_H: f32 = 64.0;
const CONTROL_GAP: f32 = 22.0;
/// A list over the panel.
const POP_W: f32 = 660.0;
const POP_ITEM: f32 = 74.0;
pub const POP_MAX: usize = 6;
const POP_PAD: f32 = 10.0;
const POP_HEAD: f32 = 56.0;
/// The thin bar.
const THIN_W: f32 = 1400.0;
const THIN_H: f32 = 12.0;
const THIN_Y: f32 = VIEW_H - 92.0;

/// Glass over the video: dark and translucent (the fallback with no tap).
const OVER_VIDEO: [f32; 4] = [0.06, 0.07, 0.09, 0.62];
/// A list's glass: darker, it lies over the panel too.
const LIST_GLASS: [f32; 4] = [0.05, 0.06, 0.08, 0.92];
/// A focused control or item: light glass.
const LENS: [f32; 4] = [1.0, 1.0, 1.0, 0.26];

/// Glass with nothing sampled beneath (over video).
fn video_glass(x: f32, y: f32, w: f32, h: f32, r: f32, focus: f32, tint: [f32; 4]) -> Shape {
    Shape::new(Kind::Glass, x, y, w, h, r)
        .params(focus, 1.0)
        .color(tint)
}

/// Where a list's window starts, in items, to keep `focus` in it (the last start `current`).
pub fn popup_scroll(n: usize, focus: usize, current: f32) -> f32 {
    let max = n.saturating_sub(POP_MAX) as f32;
    let mut top = current.round().clamp(0.0, max);
    let f = focus as f32;
    if f < top {
        top = f;
    } else if f >= top + POP_MAX as f32 {
        top = f + 1.0 - POP_MAX as f32;
    }
    top.clamp(0.0, max)
}

/// How far a toast goes up over the video: to the top of the frame, clear of the overlay, its
/// lists and the bar at the bottom (a toast is 64 high, 72 above the bottom unlifted).
pub const TOAST_LIFT: f32 = VIEW_H - 72.0 - 64.0 - 56.0;

/// The player's layers: the overlay and a list over it, or the thin bar.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, now: Duration) -> Vec<Layer> {
    let Some(p) = &home.playing else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let o = view.play.overlay.value;
    if o > 0.01 {
        out.push(panel(fonts, p, view, now, o, home.wall));
        out.extend(popup(fonts, p, view, now, o));
    }
    let b = view.play.bar.value;
    if b > 0.01 {
        out.push(thin_bar(fonts, p, now, b));
    }
    out
}

/// Where the progress is: position, duration, the part done.
fn times(p: &Player, now: Duration) -> (Option<Duration>, Option<Duration>, Option<f32>) {
    let at = p.position(now);
    let d = p.duration().filter(|d| !d.is_zero());
    let done = match (at, d) {
        (Some(a), Some(d)) => Some((a.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0)),
        (Some(_) | None, _) => None,
    };
    (at, d, done)
}

/// A capsule track with a white fill for the part done.
fn progress(layer: &mut Layer, x: f32, y: f32, w: f32, h: f32, done: f32, a: f32) {
    layer.shapes.push(video_glass(
        x,
        y,
        w,
        h,
        h * 0.5,
        0.0,
        [0.55, 0.58, 0.64, 0.42],
    ));
    let fill = (w * done.clamp(0.0, 1.0)).max(h);
    layer.shapes.push(
        Shape::new(Kind::Fill, x, y, fill, h, h * 0.5).color(scale(WHITE, a.clamp(0.0, 1.0))),
    );
}

/// Text fitted to `max` at `x`.
#[allow(clippy::too_many_arguments)]
fn fitted(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    x: f32,
    y: f32,
    max: f32,
    color: [f32; 4],
) {
    let s = fonts.fit(face, s, max);
    text(layer, fonts, face, &s, x, y, color);
}

/// Text ending at `right`.
fn right_aligned(
    layer: &mut Layer,
    fonts: &Fonts,
    face: Face,
    s: &str,
    right: f32,
    y: f32,
    color: [f32; 4],
) -> f32 {
    let w = fonts.measure(face, s);
    text(layer, fonts, face, s, (right - w).round(), y, color);
    w
}

fn control_word(c: Control, p: &Player) -> &'static str {
    match c {
        Control::PlayPause if p.phase == PlayState::Playing => "Pause",
        Control::PlayPause => "Play",
        Control::Audio => "Audio",
        Control::Subtitles => "Subtitles",
        Control::Chapters => "Chapters",
        Control::Stop => "Stop",
    }
}

/// Each control's place on the row: its x and width, centred under the panel.
pub fn control_places(fonts: &Fonts, p: &Player) -> Vec<(Control, f32, f32)> {
    let widths: Vec<(Control, f32)> = p
        .controls()
        .into_iter()
        .map(|c| {
            let lead = if c == Control::PlayPause { 64.0 } else { 34.0 };
            (
                c,
                lead + fonts.measure(Face::Label, control_word(c, p)) + 34.0,
            )
        })
        .collect();
    let total: f32 = widths.iter().map(|(_, w)| w).sum::<f32>()
        + CONTROL_GAP * widths.len().saturating_sub(1) as f32;
    let mut x = (VIEW_W - total) * 0.5;
    widths
        .into_iter()
        .map(|(c, w)| {
            let place = (c, x.round(), w);
            x += w + CONTROL_GAP;
            place
        })
        .collect()
}

fn panel(
    fonts: &Fonts,
    p: &Player,
    view: &View,
    now: Duration,
    t: f32,
    wall: Option<u32>,
) -> Layer {
    let y = PANEL_Y + 18.0 * (1.0 - t);
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    l.shapes.push(shadow(
        [PANEL_X, y, PANEL_W, PANEL_H],
        R_PANEL,
        48.0,
        16.0,
        grey(0.0, 0.40),
    ));
    l.shapes.push(video_glass(
        PANEL_X, y, PANEL_W, PANEL_H, R_PANEL, 0.0, OVER_VIDEO,
    ));
    let left = PANEL_X + PAD;
    let right = PANEL_X + PANEL_W - PAD;
    // the title and the state
    let state = words::state(p.phase);
    let state_w = right_aligned(
        &mut l,
        fonts,
        Face::Body,
        state,
        right,
        y + TITLE_AT,
        grey(1.0, 0.8),
    );
    fitted(
        &mut l,
        fonts,
        Face::Title,
        &p.title,
        left,
        y + TITLE_AT,
        right - left - state_w - 40.0,
        WHITE,
    );
    let media = p.facts.media.as_deref();
    if let Some(c) = words::chapter_label(media, p.chapter(now)) {
        fitted(
            &mut l,
            fonts,
            Face::Body,
            &c,
            left,
            y + CHAPTER_AT,
            right - left,
            grey(1.0, 0.78),
        );
    }
    // the facts: the file's on the left, the TV's and the player's on the right
    let col_w = (right - left) * 0.5 - 20.0;
    let mut first = vec![
        ("Video", words::video(media)),
        ("Audio", words::audio_now(media, p.facts.audio.as_ref())),
    ];
    if let Some(s) = words::subtitles_now(media, p.facts.subtitles.as_ref()) {
        first.push(("Subtitles", s));
    }
    let frames = p.progress().map_or_else(
        || "\u{2014}".to_string(),
        |q: &Progress| words::frames(&q.counters, q.av_offset_micros),
    );
    let second = vec![
        ("TV", words::display(p.facts.output.as_deref())),
        ("Decoder", words::decoder(p.facts.decoding.as_ref())),
        ("Frames", frames),
    ];
    for (column, x) in [(first, left), (second, left + col_w + 40.0)] {
        for (i, (label, value)) in column.iter().enumerate() {
            let by = y + FACTS_AT + i as f32 * FACT_PITCH;
            text(&mut l, fonts, Face::Small, label, x, by, grey(1.0, 0.55));
            fitted(
                &mut l,
                fonts,
                Face::Small,
                value,
                x + FACT_LABEL,
                by,
                col_w - FACT_LABEL,
                grey(1.0, 0.92),
            );
        }
    }
    // the progress
    let (at, d, done) = times(p, now);
    if p.phase != PlayState::Opening {
        progress(
            &mut l,
            left,
            y + BAR_AT,
            right - left,
            BAR_H,
            done.unwrap_or(0.0),
            if done.is_some() { 1.0 } else { 0.0 },
        );
        if let Some(a) = at {
            text(
                &mut l,
                fonts,
                Face::Body,
                &clock(d.map_or(a, |d| a.min(d))),
                left,
                y + TIMES_AT,
                WHITE,
            );
        }
        if let Some(d) = d {
            let w = right_aligned(
                &mut l,
                fonts,
                Face::Body,
                &clock(d),
                right,
                y + TIMES_AT,
                grey(1.0, 0.8),
            );
            // when it ends, by the box's clock, at the speed it plays
            if let (Some(a), Some(wall)) = (at, wall) {
                let left_secs = u32::try_from(d.saturating_sub(a).as_secs()).unwrap_or(0);
                let ends = format!("Ends at {}", crate::clock::hh_mm(wall + left_secs));
                right_aligned(
                    &mut l,
                    fonts,
                    Face::Body,
                    &ends,
                    right - w - 36.0,
                    y + TIMES_AT,
                    grey(1.0, 0.8),
                );
            }
        }
    }
    // the controls
    for (c, x, w) in control_places(fonts, p) {
        let f = view.play.controls[c.index()].value.clamp(0.0, 1.0);
        let grow = 1.0 + 0.05 * f;
        let (gw, gh) = (w * grow, CONTROL_H * grow);
        let cy = y + CONTROLS_AT;
        let (gx, gy) = (x - (gw - w) * 0.5, cy - (gh - CONTROL_H) * 0.5);
        l.shapes.push(
            Shape::new(Kind::Fill, x, cy, w, CONTROL_H, CONTROL_H * 0.5)
                .color(grey(1.0, 0.07 * (1.0 - f))),
        );
        if f > 0.01 {
            l.shapes.push(shadow(
                [gx, gy, gw, gh],
                gh * 0.5,
                16.0,
                6.0,
                grey(0.0, 0.30 * f),
            ));
            l.shapes
                .push(video_glass(gx, gy, gw, gh, gh * 0.5, f, LENS).opacity(f));
        }
        let lead = if c == Control::PlayPause {
            let i = if p.phase == PlayState::Playing {
                Icon::Pause
            } else {
                Icon::Play
            };
            icon(
                &mut l,
                fonts,
                i,
                true,
                IconSize::Button,
                x + 36.0,
                cy + CONTROL_H * 0.5,
                WHITE,
            );
            64.0
        } else {
            34.0
        };
        text(
            &mut l,
            fonts,
            Face::Label,
            control_word(c, p),
            x + lead,
            cy + CONTROL_H * 0.5 + 9.0,
            grey(1.0, 0.82 + 0.18 * f),
        );
    }
    l
}

/// A list open above its control, in a layer of its own over the panel.
fn popup(fonts: &Fonts, p: &Player, view: &View, now: Duration, a: f32) -> Option<Layer> {
    let t = view.play.popup.value;
    let q = p.popup?;
    if t <= 0.01 {
        return None;
    }
    let items = p.items(q.kind, now);
    let shown = items.len().min(POP_MAX);
    let h = POP_HEAD + shown as f32 * POP_ITEM + 2.0 * POP_PAD;
    let (cx, _) = control_places(fonts, p)
        .into_iter()
        .find(|(c, _, _)| *c == q.kind.control())
        .map_or((VIEW_W * 0.5, 0.0), |(_, x, w)| (x + w * 0.5, w));
    let x = (cx - POP_W * 0.5).clamp(MARGIN, VIEW_W - MARGIN - POP_W);
    let bottom = PANEL_Y + CONTROLS_AT - 16.0;
    let y = bottom - h + 10.0 * (1.0 - t);
    let mut l = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, POP_W, h], 38.0, 36.0, 16.0, grey(0.0, 0.5)));
    // a dark body under the glass: what the panel says beneath doesn't show through
    l.shapes.push(
        Shape::new(Kind::Fill, x, y, POP_W, h, 38.0).color(scale([0.07, 0.08, 0.10, 1.0], 0.86)),
    );
    l.shapes
        .push(video_glass(x, y, POP_W, h, 38.0, 0.0, LIST_GLASS));
    text(
        &mut l,
        fonts,
        Face::Small,
        q.kind.title(),
        x + 30.0,
        y + 38.0,
        grey(1.0, 0.62),
    );
    let first = view.play.pop_scroll.value;
    let top = y + POP_HEAD + POP_PAD;
    let item_y = |i: f32| top + (i - first) * POP_ITEM;
    let ly = item_y(view.play.pop_lens.value);
    l.shapes.push(video_glass(
        x + POP_PAD,
        ly,
        POP_W - 2.0 * POP_PAD,
        POP_ITEM,
        POP_ITEM * 0.5,
        1.0,
        LENS,
    ));
    let mut dots = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let iy = item_y(i as f32);
        if iy < top - 0.5 || iy + POP_ITEM > top + shown as f32 * POP_ITEM + 0.5 {
            continue;
        }
        let ink = if item.enabled { 1.0 } else { 0.45 };
        if item.current {
            dots.push(
                Shape::new(Kind::Fill, x + 30.0, iy + 25.0, 12.0, 12.0, 6.0).color(grey(1.0, ink)),
            );
        }
        let tx = x + 58.0;
        let max = POP_W - 58.0 - 30.0;
        if item.detail.is_empty() {
            fitted(
                &mut l,
                fonts,
                Face::Body,
                &item.label,
                tx,
                iy + POP_ITEM * 0.5 + 9.0,
                max,
                grey(1.0, ink),
            );
        } else {
            fitted(
                &mut l,
                fonts,
                Face::Body,
                &item.label,
                tx,
                iy + 34.0,
                max,
                grey(1.0, ink),
            );
            fitted(
                &mut l,
                fonts,
                Face::Small,
                &item.detail,
                tx,
                iy + 62.0,
                max,
                grey(1.0, 0.6 * ink),
            );
        }
    }
    l.shapes.extend(dots);
    Some(l)
}

/// The thin bar a skip brings up: the times over a capsule, and the chapter after a chapter
/// step.
fn thin_bar(fonts: &Fonts, p: &Player, now: Duration, t: f32) -> Layer {
    let x = ((VIEW_W - THIN_W) * 0.5).round();
    let y = THIN_Y + 10.0 * (1.0 - t);
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    // a soft shade under the times and the bar, so they read over a bright picture
    l.shapes.push(shadow(
        [x - 20.0, y - 50.0, THIN_W + 40.0, 80.0],
        40.0,
        56.0,
        0.0,
        grey(0.0, 0.45),
    ));
    let (at, d, done) = times(p, now);
    progress(&mut l, x, y, THIN_W, THIN_H, done.unwrap_or(0.0), 1.0);
    if let Some(a) = at {
        text(
            &mut l,
            fonts,
            Face::Body,
            &clock(d.map_or(a, |d| a.min(d))),
            x,
            y - 18.0,
            WHITE,
        );
    }
    if let Some(d) = d {
        right_aligned(
            &mut l,
            fonts,
            Face::Body,
            &clock(d),
            x + THIN_W,
            y - 18.0,
            grey(1.0, 0.85),
        );
    }
    if p.bar_chapter
        && let Some(c) = words::chapter_label(p.facts.media.as_deref(), p.chapter(now))
    {
        let s = fonts.fit(Face::Body, &c, THIN_W - 400.0);
        let w = fonts.measure(Face::Body, &s);
        text(
            &mut l,
            fonts,
            Face::Body,
            &s,
            (VIEW_W * 0.5 - w * 0.5).round(),
            y - 18.0,
            WHITE,
        );
    }
    l
}
