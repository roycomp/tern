// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player over the video, on the 1080p frame (the user, 2026-12-17): while the overlay
//! is up, the title's logo at the top left (a film's, an episode's show's; else its name in
//! large type), over a soft shade; at the bottom a glass panel with, for an episode only, its
//! number and name, then "Ends at" over the progress's right end and the position and the
//! length in its middle, the progress, and the controls (Audio, Play/Pause in the middle,
//! Subtitles, and a small round Info at the row's right end); the file's facts in a glass
//! panel of their own above it while Info is on; a list above its control in a layer of its
//! own; and the thin bar a skip brings up (a glass capsule with a white fill, the times over
//! it). Glass over video is the still translucent fallback for now (no tap: `Kind::Glass`
//! with nothing sampled), dark enough for white text over a bright picture, with a soft
//! shadow under the bar's times. What an episode offers (the button that skips its title
//! sequence, the next one's card) shows alone at the bottom right, clear of the thin bar, drawn
//! focused. What the panels say, and where, is data ([`Word`]) the
//! tests read.

use std::time::Duration;

use tern_api::playback::status::{PlayState, Progress};

use crate::home::Home;
use crate::player::{Control, Player, Popup, words};
use crate::scene::{Fit, Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::scrollbar::{Extent, ListId};
use crate::text::{Face, Fonts, Icon, IconSize};
use crate::view::{UpNext, View};

use super::scrollbar::{Place, bar};
use super::{Art, MARGIN, WHITE, clock, grey, icon, picture, scale, shadow, text};

/// The bottom panel: its sides, its bottom, its padding, its corners.
const PANEL_X: f32 = MARGIN;
const PANEL_W: f32 = VIEW_W - 2.0 * MARGIN;
const PANEL_BOTTOM: f32 = VIEW_H - 56.0;
const PAD: f32 = 40.0;
const PAD_TOP: f32 = 22.0;
const PAD_BOTTOM: f32 = 20.0;
const R_PANEL: f32 = 44.0;
/// An episode's line's row, above the times.
const LINE_ROW: f32 = 50.0;
/// From the times' baseline down: the bar, the controls.
const TIMES_ASCENT: f32 = 22.0;
const BAR_UNDER_TIMES: f32 = 16.0;
const BAR_H: f32 = 10.0;
const CONTROLS_UNDER_BAR: f32 = 20.0;
const CONTROL_H: f32 = 64.0;
const CONTROL_GAP: f32 = 22.0;
/// The facts' panel, above the bottom one: its gap, the rows' pitch, a label's width.
const INFO_GAP: f32 = 16.0;
const FACT_PITCH: f32 = 34.0;
const FACT_LABEL: f32 = 116.0;
const CHAPTER_ROW: f32 = 42.0;
/// The title's logo at the top left: the box it is fitted in (at its top left).
pub const LOGO_BOX: [f32; 4] = [MARGIN, 56.0, 520.0, 150.0];
/// The logo's shadow: how dark at its darkest, and how far it lies right and down.
const LOGO_SHADOW: f32 = 0.55;
const LOGO_SHADOW_DROP: [f32; 2] = [0.0, 3.0];
/// A list over the panel.
const POP_W: f32 = 660.0;
const POP_ITEM: f32 = 74.0;
pub const POP_MAX: usize = 6;
const POP_PAD: f32 = 10.0;
const POP_HEAD: f32 = 56.0;
/// Where a list's words start, from its left; their room to its right end.
const POP_TEXT: f32 = 30.0;
/// What a list says over its items: its line's room, a line's of what is under it, the most
/// of those, and the gap before the items.
const SAID_HEAD: f32 = 40.0;
const SAID_LINE: f32 = 30.0;
pub const SAID_LINES: usize = 5;
const SAID_GAP: f32 = 12.0;
/// The thin bar.
const THIN_W: f32 = 1400.0;
const THIN_H: f32 = 12.0;
const THIN_Y: f32 = VIEW_H - 92.0;

/// Glass over the video: dark and translucent (the fallback with no tap).
const OVER_VIDEO: [f32; 4] = [0.06, 0.07, 0.09, 0.62];
/// A list's glass: darker, it lies over the panel too; and an offer's, which the focus's lens
/// lies on (the words must read over a bright picture through both).
const LIST_GLASS: [f32; 4] = [0.05, 0.06, 0.08, 0.92];
/// As a list's body shows, its glass over it: what an edge row fades into.
const LIST_BODY: [f32; 4] = [0.052, 0.062, 0.082, 1.0];
/// A focused control or item: light glass.
const LENS: [f32; 4] = [1.0, 1.0, 1.0, 0.26];

/// Glass with nothing sampled beneath (over video).
fn video_glass(x: f32, y: f32, w: f32, h: f32, r: f32, focus: f32, tint: [f32; 4]) -> Shape {
    Shape::new(Kind::Glass, x, y, w, h, r)
        .params(focus, 1.0)
        .color(tint)
}

/// An open list of `n` items as a list (`crate::scrollbar`): the focus is kept off the edge
/// rows while there is more past them: those fade ([`more`]).
pub fn extent(n: usize) -> Extent {
    Extent::items_off_edges(n, POP_MAX)
}

/// How much of an edge row fades, and in how many steps.
const MORE_H: f32 = 60.0;
const MORE_STEPS: usize = 12;

/// The quiet sign that a list goes on: its edge row fades into the list's body, toward the
/// bottom while there is more below, toward the top while there is more above. (The seasons'
/// menu dims the row; here a dim row is one that can't be shown.) `rows` is the window's
/// `[x, y, w, h]`.
pub fn more(rows: [f32; 4], above: bool, below: bool, a: f32) -> Option<Layer> {
    if !above && !below {
        return None;
    }
    let [x, y, w, h] = rows;
    let sh = MORE_H / MORE_STEPS as f32;
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    for n in 0..MORE_STEPS {
        let ink = scale(LIST_BODY, 0.9 * (n + 1) as f32 / MORE_STEPS as f32);
        let inner = MORE_H - n as f32 * sh;
        let tops = [
            below.then_some(y + h - inner),
            above.then_some(y + inner - sh),
        ];
        for top in tops.into_iter().flatten() {
            l.shapes
                .push(Shape::new(Kind::Fill, x, top, w, sh, 0.0).color(ink));
        }
    }
    Some(l)
}

/// What a list says over its items, laid out: a line, and more under it over as many lines as
/// it takes.
pub struct Said {
    pub head: String,
    pub lines: Vec<String>,
}

impl Said {
    fn of(fonts: &Fonts, words: (String, String)) -> Said {
        let room = POP_W - 2.0 * POP_TEXT;
        Said {
            head: fonts.fit(Face::Body, &words.0, room),
            lines: fonts.wrap(Face::Small, &words.1, room, SAID_LINES),
        }
    }

    fn height(&self) -> f32 {
        SAID_HEAD + self.lines.len() as f32 * SAID_LINE + SAID_GAP
    }
}

/// An open list's place: `[x, y, w, h]`, what it says over its items, and how many of them
/// show at once.
pub fn popup_place(fonts: &Fonts, p: &Player, q: Popup, items: usize) -> ([f32; 4], Option<Said>) {
    let said = p.list_words(q.kind).map(|w| Said::of(fonts, w));
    let shown = items.min(POP_MAX) as f32;
    let h = POP_HEAD + said.as_ref().map_or(0.0, Said::height) + shown * POP_ITEM + 2.0 * POP_PAD;
    let cx = control_places(fonts, p)
        .into_iter()
        .find(|(c, _, _)| *c == q.kind.control())
        .map_or(VIEW_W * 0.5, |(_, x, w)| x + w * 0.5);
    let x = (cx - POP_W * 0.5).clamp(MARGIN, VIEW_W - MARGIN - POP_W);
    let bottom = Panel::of(p.heading.line.is_some()).controls_y - 16.0;
    ([x, bottom - h, POP_W, h], said)
}

/// How far a toast goes up over the video: to the top of the frame, clear of the overlay, its
/// lists and the bar at the bottom (a toast is 64 high, 72 above the bottom unlifted).
pub const TOAST_LIFT: f32 = VIEW_H - 72.0 - 64.0 - 56.0;

/// The bottom panel's places, with an episode's line or without.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub y: f32,
    pub h: f32,
    /// The line's baseline (with one), the times', the bar's top, the controls' top.
    pub line_at: f32,
    pub times_at: f32,
    pub bar_y: f32,
    pub controls_y: f32,
    /// The bar's ends.
    pub left: f32,
    pub right: f32,
}

impl Panel {
    pub fn of(line: bool) -> Panel {
        let row = if line { LINE_ROW } else { 0.0 };
        let h = PAD_TOP
            + row
            + TIMES_ASCENT
            + BAR_UNDER_TIMES
            + BAR_H
            + CONTROLS_UNDER_BAR
            + CONTROL_H
            + PAD_BOTTOM;
        let y = PANEL_BOTTOM - h;
        let times_at = y + PAD_TOP + row + TIMES_ASCENT;
        let bar_y = times_at + BAR_UNDER_TIMES;
        Panel {
            y,
            h,
            line_at: y + PAD_TOP + 26.0,
            times_at,
            bar_y,
            controls_y: bar_y + BAR_H + CONTROLS_UNDER_BAR,
            left: PANEL_X + PAD,
            right: PANEL_X + PANEL_W - PAD,
        }
    }
}

/// What a word on the overlay is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The title's name at the top left (no logo).
    Name,
    /// An episode's number and name, in the bottom panel.
    Line,
    /// The position, and the length after it, over the bar's middle.
    Position,
    Length,
    /// "Opening…", in the position's place.
    Opening,
    /// When the file ends, over the bar's right end.
    EndsAt,
    /// The chapter, atop the facts.
    Chapter,
    /// A fact's label ("Video") and what it says.
    Label,
    Fact,
    /// "Skip intro", on its button.
    SkipIntro,
    /// The next episode's card: "Up next", its number and name, when it starts by itself.
    UpNext,
    NextName,
    StartsIn,
}

/// A word on the overlay: what it is, its text, where (`x` its left, `y` its baseline, `w`
/// its width), its face and ink.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub part: Part,
    pub text: String,
    pub face: Face,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub color: [f32; 4],
}

impl Word {
    fn draw(&self, layer: &mut Layer, fonts: &Fonts, dy: f32) {
        text(
            layer,
            fonts,
            self.face,
            &self.text,
            self.x,
            self.y + dy,
            self.color,
        );
    }
}

/// `s` in `face` fitted to `max`, at `x`.
fn word_at(fonts: &Fonts, part: Part, face: Face, s: &str, x: f32, y: f32, max: f32) -> Word {
    let text = fonts.fit(face, s, max);
    let w = fonts.measure(face, &text);
    Word {
        part,
        text,
        face,
        x: x.round(),
        y,
        w,
        color: WHITE,
    }
}

impl Word {
    fn ink(self, color: [f32; 4]) -> Word {
        Word { color, ..self }
    }
}

/// The player's layers: the title's logo, the overlay, the facts and a list over it, or the
/// thin bar.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, now: Duration) -> Vec<Layer> {
    let Some(p) = &home.playing else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let o = view.play.overlay.value;
    if o > 0.01 {
        out.push(top_left(fonts, art, p, o));
        let i = view.play.info.value;
        if i > 0.01 {
            out.push(info_panel(fonts, p, now, o * i));
        }
        out.push(panel(fonts, p, view, now, o, home.wall));
        out.extend(popup(fonts, p, view, o));
    }
    let b = view.play.bar.value;
    if b > 0.01 {
        out.push(thin_bar(fonts, p, now, b));
    }
    let s = view.play.skip_intro.value;
    if s > 0.01 {
        out.push(skip_button(fonts, s));
    }
    let n = view.play.up_next.value;
    if let Some(c) = view.play.card.as_deref().filter(|_| n > 0.01) {
        out.push(next_card(fonts, art, c, n));
    }
    out
}

/// What an episode offers, at the bottom right: its right end at the frame's margin, its foot
/// clear of the thin bar's times (their shade starts 50 px over the bar).
const OFFER_RIGHT: f32 = VIEW_W - MARGIN;
const OFFER_BOTTOM: f32 = THIN_Y - 50.0 - 24.0;
/// The next episode's card: the room round what it holds, its still (16:9), its words' room.
const CARD_PAD: f32 = 18.0;
pub const CARD_STILL: (f32, f32) = (256.0, 144.0);
const CARD_GAP: f32 = 26.0;
const CARD_WORDS: f32 = 400.0;
const CARD_END: f32 = 32.0;
const R_CARD: f32 = 36.0;
/// The next episode's name's lines, and their pitch.
const NAME_LINES: usize = 2;
const NAME_PITCH: f32 = 36.0;

/// The skip button's words.
pub const SKIP_INTRO: &str = "Skip intro";
/// The card's.
pub const UP_NEXT: &str = "Up next";

/// The skip button's place.
pub fn skip_place(fonts: &Fonts) -> [f32; 4] {
    let w = (fonts.measure(Face::Label, SKIP_INTRO) + 2.0 * WORD_PAD).round();
    [OFFER_RIGHT - w, OFFER_BOTTOM - CONTROL_H, w, CONTROL_H]
}

/// The card's place.
pub fn card_place() -> [f32; 4] {
    let w = CARD_PAD + CARD_STILL.0 + CARD_GAP + CARD_WORDS + CARD_END;
    let h = CARD_STILL.1 + 2.0 * CARD_PAD;
    [OFFER_RIGHT - w, OFFER_BOTTOM - h, w, h]
}

/// Glass that stands alone over the video with the focus on it: a shadow, dark glass, and the
/// lens a focused control has.
fn offered(l: &mut Layer, rect: [f32; 4], r: f32) {
    let [x, y, w, h] = rect;
    l.shapes.push(shadow(rect, r, 36.0, 12.0, grey(0.0, 0.42)));
    l.shapes.push(video_glass(x, y, w, h, r, 0.0, LIST_GLASS));
    l.shapes.push(video_glass(x, y, w, h, r, 1.0, LENS));
}

/// The button that skips the title sequence.
fn skip_button(fonts: &Fonts, t: f32) -> Layer {
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    let rect = skip_place(fonts);
    offered(&mut l, rect, CONTROL_H * 0.5);
    skip_word(fonts).draw(&mut l, fonts, 0.0);
    l
}

/// The skip button's word, and where.
pub fn skip_word(fonts: &Fonts) -> Word {
    let [x, y, _, h] = skip_place(fonts);
    word_at(
        fonts,
        Part::SkipIntro,
        Face::Label,
        SKIP_INTRO,
        x + WORD_PAD,
        y + h * 0.5 + 9.0,
        f32::MAX,
    )
}

/// What the card says, and where: "Up next" level with its still's head, the episode's number
/// and name over two lines at most, and when it starts by itself level with the still's foot.
pub fn card_words(fonts: &Fonts, c: &UpNext) -> Vec<Word> {
    let [x, y, _, h] = card_place();
    let left = x + CARD_PAD + CARD_STILL.0 + CARD_GAP;
    let at = |part, face, s: &str, y| word_at(fonts, part, face, s, left, y, CARD_WORDS);
    let mut out =
        vec![at(Part::UpNext, Face::Small, UP_NEXT, y + CARD_PAD + 20.0).ink(grey(1.0, 0.78))];
    let name = crate::library::words::episode_heading(&c.item);
    let lines = fonts.wrap(Face::Heading, &name, CARD_WORDS, NAME_LINES);
    for (i, line) in lines.iter().enumerate() {
        let base = y + CARD_PAD + 60.0 + i as f32 * NAME_PITCH;
        out.push(at(Part::NextName, Face::Heading, line, base));
    }
    let starts = match c.starts_in {
        Some(0) => Some("Starts now".to_string()),
        Some(n) => Some(format!("Starts in {}", clock(Duration::from_secs(n)))),
        None => None,
    };
    if let Some(s) = starts {
        let base = y + h - CARD_PAD - 6.0;
        out.push(at(Part::StartsIn, Face::Small, &s, base).ink(grey(1.0, 0.85)));
    }
    out
}

/// The next episode's picture as the card asks for it, as the lists choose it: its still,
/// else its show's backdrop.
pub fn card_still(item: &tern_api::library::Item) -> Option<tern_api::library::PictureId> {
    item.artwork.as_deref().and_then(|a| a.still.or(a.backdrop))
}

/// The next episode's card.
fn next_card(fonts: &Fonts, art: Art, c: &UpNext, t: f32) -> Layer {
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    let rect = card_place();
    offered(&mut l, rect, R_CARD);
    let (w, h) = CARD_STILL;
    let still = [rect[0] + CARD_PAD, rect[1] + CARD_PAD, w, h];
    let at = l.shapes.len();
    let shown = match card_still(&c.item) {
        Some(id) => picture(&mut l, art, id, CARD_STILL, Fit::Cover, still, 0.0, 1.0),
        None => 0.0,
    };
    if shown < 0.999 {
        // no picture (or not yet): a plain dark ground with a play mark, under it
        let ground = Shape::new(Kind::Fill, still[0], still[1], w, h, 0.0);
        l.shapes.insert(at, ground.color(grey(0.0, 0.45)));
        icon(
            &mut l,
            fonts,
            Icon::Play,
            true,
            IconSize::Pill,
            still[0] + w * 0.5,
            still[1] + h * 0.5,
            grey(1.0, 0.55 * (1.0 - shown)),
        );
    }
    for word in card_words(fonts, c) {
        word.draw(&mut l, fonts, 0.0);
    }
    l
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

/// A chapter's mark on a seek bar: how wide the line is, and how far apart two are at least
/// (so a bar holds some hundred at most, and never fills up with them).
pub const MARK_W: f32 = 2.0;
pub const MARK_GAP: f32 = 16.0;
/// Its ink: dark over the part done, light over the rest.
const MARK_DONE: [f32; 4] = [0.0, 0.0, 0.0, 0.62];
const MARK_LEFT: f32 = 0.80;

/// Where the chapters' marks are on a bar `w` wide whose ends are rounded by `r`, from its
/// left: a line of whole pixels at each chapter's start. None with fewer than two chapters or
/// without a duration; the start of the file, its end and what lies past it have none, nor do
/// the bar's round ends (a line there would stand out of them), and of chapters closer than
/// [`MARK_GAP`] the first keeps its mark.
pub fn chapter_marks(p: &Player, w: f32, r: f32) -> Vec<f32> {
    let chapters = p.chapters();
    let Some(d) = p.duration().filter(|d| !d.is_zero()) else {
        return Vec::new();
    };
    if chapters.len() < 2 {
        return Vec::new();
    }
    let mut marks: Vec<f32> = Vec::new();
    for c in chapters {
        if c.start.is_zero() || c.start >= d {
            continue;
        }
        let part = (c.start.as_secs_f64() / d.as_secs_f64()) as f32;
        let at = (w * part - MARK_W * 0.5).round();
        let clear = marks.last().is_none_or(|m| at - m >= MARK_GAP);
        if clear && at >= r && at + MARK_W <= w - r {
            marks.push(at);
        }
    }
    marks
}

/// A capsule track with a white fill for the part done, and the chapters' marks over both; one
/// where the fill ends is left out, so its end stays plain.
fn progress(layer: &mut Layer, rect: [f32; 4], done: f32, a: f32, marks: &[f32]) {
    let [x, y, w, h] = rect;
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
    // how far the fill reaches; not drawn, nowhere
    let end = if a > 0.0 { fill } else { f32::NEG_INFINITY };
    for m in marks {
        let ink = if m + MARK_W <= end - h * 0.5 {
            MARK_DONE
        } else if *m >= end + MARK_W {
            grey(1.0, MARK_LEFT)
        } else {
            continue;
        };
        layer
            .shapes
            .push(Shape::new(Kind::Fill, x + m, y, MARK_W, h, 0.0).color(ink));
    }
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
        Control::Info => "i",
    }
}

/// Play/Pause's lead (its icon's room) and a word's padding in a control.
const PLAY_LEAD: f32 = 64.0;
const WORD_PAD: f32 = 34.0;

/// Each control's place on the row, its x and width: Play/Pause in the frame's middle (as
/// wide for Play as for Pause), Audio and Subtitles as wide as each other on either side, the
/// round Info at the bar's right end. Those the file hasn't are left out; the others keep
/// their places.
pub fn control_places(fonts: &Fonts, p: &Player) -> Vec<(Control, f32, f32)> {
    let m = |s: &str| fonts.measure(Face::Label, s);
    let pp_w = (PLAY_LEAD + m("Pause").max(m("Play")) + WORD_PAD).round();
    let side_w = (2.0 * WORD_PAD + m("Audio").max(m("Subtitles"))).round();
    let pp_x = ((VIEW_W - pp_w) * 0.5).round();
    let right = Panel::of(false).right;
    p.controls()
        .into_iter()
        .map(|c| match c {
            Control::Audio => (c, pp_x - CONTROL_GAP - side_w, side_w),
            Control::PlayPause => (c, pp_x, pp_w),
            Control::Subtitles => (c, pp_x + pp_w + CONTROL_GAP, side_w),
            Control::Info => (c, right - CONTROL_H, CONTROL_H),
        })
        .collect()
}

/// What the bottom panel says, and where: an episode's line, the position and length over
/// the bar's middle (or "Opening…"), when it ends over the bar's right end.
pub fn panel_words(fonts: &Fonts, p: &Player, now: Duration, wall: Option<u32>) -> Vec<Word> {
    let at = Panel::of(p.heading.line.is_some());
    let mut out = Vec::new();
    if let Some(line) = &p.heading.line {
        out.push(word_at(
            fonts,
            Part::Line,
            Face::Heading,
            line,
            at.left,
            at.line_at,
            at.right - at.left,
        ));
    }
    let mid = (at.left + at.right) * 0.5;
    if p.phase == PlayState::Opening {
        let s = words::state(p.phase);
        let w = fonts.measure(Face::Body, s);
        out.push(
            word_at(
                fonts,
                Part::Opening,
                Face::Body,
                s,
                mid - w * 0.5,
                at.times_at,
                f32::MAX,
            )
            .ink(grey(1.0, 0.85)),
        );
        return out;
    }
    let (pos, d, _) = times(p, now);
    // the position, and " / " the length after it, the two centred together
    let a = pos.map(|a| clock(d.map_or(a, |d| a.min(d))));
    let l = d.map(|d| format!(" / {}", clock(d)));
    let aw = a.as_deref().map_or(0.0, |s| fonts.measure(Face::Body, s));
    let lw = l.as_deref().map_or(0.0, |s| fonts.measure(Face::Body, s));
    let x = (mid - (aw + lw) * 0.5).round();
    if let Some(a) = a {
        out.push(word_at(
            fonts,
            Part::Position,
            Face::Body,
            &a,
            x,
            at.times_at,
            f32::MAX,
        ));
    }
    if let Some(l) = l {
        out.push(
            word_at(
                fonts,
                Part::Length,
                Face::Body,
                &l,
                x + aw,
                at.times_at,
                f32::MAX,
            )
            .ink(grey(1.0, 0.7)),
        );
    }
    // when it ends, by the box's clock, at the speed it plays
    if let (Some(a), Some(d), Some(wall)) = (pos, d, wall) {
        let left_secs = u32::try_from(d.saturating_sub(a).as_secs()).unwrap_or(0);
        let s = format!("Ends at {}", crate::clock::hh_mm(wall + left_secs));
        let w = fonts.measure(Face::Body, &s);
        out.push(
            word_at(
                fonts,
                Part::EndsAt,
                Face::Body,
                &s,
                at.right - w,
                at.times_at,
                f32::MAX,
            )
            .ink(grey(1.0, 0.85)),
        );
    }
    out
}

/// The facts' panel's height, with a chapter's row or without.
fn info_height(chapter: bool) -> f32 {
    let row = if chapter { CHAPTER_ROW } else { 0.0 };
    PAD_TOP + row + 3.0 * FACT_PITCH + 6.0
}

/// What the facts' panel says, and where: the chapter, then the file's facts in two columns
/// (the file's on the left, the TV's and the player's on the right), as the overlay said them
/// before (the user, 2026-12-17: only while Info is on).
pub fn info_words(fonts: &Fonts, p: &Player, now: Duration) -> Vec<Word> {
    let media = p.facts.media.as_deref();
    let chapter = words::chapter_label(media, p.chapter(now));
    let bottom = Panel::of(p.heading.line.is_some()).y - INFO_GAP;
    let top = bottom - info_height(chapter.is_some());
    let left = PANEL_X + PAD;
    let right = PANEL_X + PANEL_W - PAD;
    let mut out = Vec::new();
    let mut y = top + PAD_TOP + 14.0;
    if let Some(c) = chapter {
        out.push(
            word_at(
                fonts,
                Part::Chapter,
                Face::Body,
                &c,
                left,
                y + 6.0,
                right - left,
            )
            .ink(grey(1.0, 0.85)),
        );
        y += CHAPTER_ROW;
    }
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
            let by = y + i as f32 * FACT_PITCH;
            out.push(
                word_at(fonts, Part::Label, Face::Small, label, x, by, f32::MAX)
                    .ink(grey(1.0, 0.55)),
            );
            out.push(
                word_at(
                    fonts,
                    Part::Fact,
                    Face::Small,
                    value,
                    x + FACT_LABEL,
                    by,
                    col_w - FACT_LABEL,
                )
                .ink(grey(1.0, 0.92)),
            );
        }
    }
    out
}

/// The facts' panel, over the bottom one.
fn info_panel(fonts: &Fonts, p: &Player, now: Duration, t: f32) -> Layer {
    let media = p.facts.media.as_deref();
    let chapter = words::chapter_label(media, p.chapter(now)).is_some();
    let h = info_height(chapter);
    let y = Panel::of(p.heading.line.is_some()).y - INFO_GAP - h;
    // over video only fades: it comes in its place (no slide at 24 Hz)
    let dy = 0.0;
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    l.shapes.push(shadow(
        [PANEL_X, y + dy, PANEL_W, h],
        R_PANEL,
        40.0,
        14.0,
        grey(0.0, 0.36),
    ));
    l.shapes.push(video_glass(
        PANEL_X,
        y + dy,
        PANEL_W,
        h,
        R_PANEL,
        0.0,
        OVER_VIDEO,
    ));
    for w in info_words(fonts, p, now) {
        w.draw(&mut l, fonts, dy);
    }
    l
}

/// The title at the top left while the overlay is up: its logo over a soft shade, else its
/// name in large type (the two cross-fading as the logo comes).
fn top_left(fonts: &Fonts, art: Art, p: &Player, t: f32) -> Layer {
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    let [x, y, w, h] = LOGO_BOX;
    // the logo's own shadow, following its letters (its alpha blurred, made once with the
    // picture), a little below it, so a light logo reads over a bright picture
    let shadow_at = l.shapes.len();
    if let Some(id) = p.heading.logo {
        let s = Shape::picture(
            id,
            (w, h),
            Fit::Shadow { x: 0.0, y: 0.0 },
            x + LOGO_SHADOW_DROP[0],
            y + LOGO_SHADOW_DROP[1],
            w,
            h,
            0.0,
        )
        .color(grey(0.0, LOGO_SHADOW));
        if let Some(key) = s.pic.map(|q| q.key) {
            l.shapes.push(s.opacity(art.fade(key)));
        }
    }
    let shown = match p.heading.logo {
        Some(id) => picture(
            &mut l,
            art,
            id,
            (w, h),
            Fit::Contain { x: 0.0, y: 0.0 },
            LOGO_BOX,
            0.0,
            1.0,
        ),
        None => 0.0,
    };
    if shown < 0.99 {
        // the name's shade: a soft band under its words, going as the logo comes
        l.shapes.insert(
            shadow_at,
            shadow(
                [x - 30.0, y - 20.0, w + 60.0, h + 30.0],
                90.0,
                80.0,
                0.0,
                grey(0.0, 0.34 * (1.0 - shown)),
            ),
        );
        let name = word_at(
            fonts,
            Part::Name,
            Face::Title,
            &p.heading.name,
            x,
            y + 56.0,
            VIEW_W - 2.0 * MARGIN - 400.0,
        );
        name.ink(scale(WHITE, 1.0 - shown)).draw(&mut l, fonts, 0.0);
    }
    l
}

fn panel(
    fonts: &Fonts,
    p: &Player,
    view: &View,
    now: Duration,
    t: f32,
    wall: Option<u32>,
) -> Layer {
    let at = Panel::of(p.heading.line.is_some());
    // over video only fades: it comes in its place (no slide at 24 Hz)
    let dy = 0.0;
    let y = at.y + dy;
    let mut l = Layer {
        alpha: t,
        ..Layer::new()
    };
    l.shapes.push(shadow(
        [PANEL_X, y, PANEL_W, at.h],
        R_PANEL,
        48.0,
        16.0,
        grey(0.0, 0.40),
    ));
    l.shapes.push(video_glass(
        PANEL_X, y, PANEL_W, at.h, R_PANEL, 0.0, OVER_VIDEO,
    ));
    for w in panel_words(fonts, p, now, wall) {
        w.draw(&mut l, fonts, dy);
    }
    // the progress
    if p.phase != PlayState::Opening {
        let (_, _, done) = times(p, now);
        let w = at.right - at.left;
        progress(
            &mut l,
            [at.left, at.bar_y + dy, w, BAR_H],
            done.unwrap_or(0.0),
            if done.is_some() { 1.0 } else { 0.0 },
            &chapter_marks(p, w, BAR_H * 0.5),
        );
    }
    // the controls
    for (c, x, w) in control_places(fonts, p) {
        let f = view.play.controls[c.index()].value.clamp(0.0, 1.0);
        // the focus fades in on the control, which keeps its size (no growing over video)
        let (gw, gh) = (w, CONTROL_H);
        let cy = at.controls_y + dy;
        let (gx, gy) = (x - (gw - w) * 0.5, cy - (gh - CONTROL_H) * 0.5);
        // the Info control is lit a little more while the facts show
        let on = if c == Control::Info {
            view.play.info.value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        l.shapes.push(
            Shape::new(Kind::Fill, x, cy, w, CONTROL_H, CONTROL_H * 0.5)
                .color(grey(1.0, (0.07 + 0.08 * on) * (1.0 - f))),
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
        let ink = grey(1.0, 0.82 + 0.18 * f);
        let word = control_word(c, p);
        match c {
            Control::PlayPause => {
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
                text(
                    &mut l,
                    fonts,
                    Face::Label,
                    word,
                    x + PLAY_LEAD,
                    cy + CONTROL_H * 0.5 + 9.0,
                    ink,
                );
            }
            Control::Info => {
                let ww = fonts.measure(Face::Heading, word);
                text(
                    &mut l,
                    fonts,
                    Face::Heading,
                    word,
                    (x + (w - ww) * 0.5).round(),
                    cy + CONTROL_H * 0.5 + 11.0,
                    ink,
                );
            }
            Control::Audio | Control::Subtitles => {
                let ww = fonts.measure(Face::Label, word);
                text(
                    &mut l,
                    fonts,
                    Face::Label,
                    word,
                    (x + (w - ww) * 0.5).round(),
                    cy + CONTROL_H * 0.5 + 9.0,
                    ink,
                );
            }
        }
    }
    l
}

/// A list open above its control, in a layer of its own over the panel, its edge rows' fade
/// in one over that.
fn popup(fonts: &Fonts, p: &Player, view: &View, a: f32) -> Vec<Layer> {
    let t = view.play.popup.value;
    let Some(q) = p.popup.filter(|_| t > 0.01) else {
        return Vec::new();
    };
    let items = p.items(q.kind);
    let shown = items.len().min(POP_MAX);
    let ([x, y, _, h], said) = popup_place(fonts, p, q, items.len());
    let mut l = Layer {
        alpha: a * t,
        ..Layer::new()
    };
    l.shapes
        .push(shadow([x, y, POP_W, h], 38.0, 36.0, 16.0, grey(0.0, 0.5)));
    // a dark body under the glass: what the panel says beneath doesn't show through (at 0.86
    // the times' white still did, beside a short row's words)
    l.shapes.push(
        Shape::new(Kind::Fill, x, y, POP_W, h, 38.0).color(scale([0.07, 0.08, 0.10, 1.0], 0.97)),
    );
    l.shapes
        .push(video_glass(x, y, POP_W, h, 38.0, 0.0, LIST_GLASS));
    fitted(
        &mut l,
        fonts,
        Face::Small,
        &p.list_title(q.kind),
        x + POP_TEXT,
        y + 38.0,
        POP_W - 2.0 * POP_TEXT,
        grey(1.0, 0.62),
    );
    let mut top = y + POP_HEAD + POP_PAD;
    if let Some(s) = &said {
        text(
            &mut l,
            fonts,
            Face::Body,
            &s.head,
            x + POP_TEXT,
            top + 24.0,
            WHITE,
        );
        for (i, line) in s.lines.iter().enumerate() {
            let at = top + SAID_HEAD + 22.0 + i as f32 * SAID_LINE;
            text(
                &mut l,
                fonts,
                Face::Small,
                line,
                x + POP_TEXT,
                at,
                grey(1.0, 0.72),
            );
        }
        top += s.height();
    }
    let first = view.play.pop_scroll.value;
    let item_y = |i: f32| top + (i - first) * POP_ITEM;
    // the focus's lens fades from the item it left to the one it is on (it doesn't glide)
    // and fades away while the list's scroll bar has the focus
    let lit = view.bar(ListId::Player(q.kind));
    let fade = view.play.pop_fade.value.clamp(0.0, 1.0);
    let lenses = [
        (view.play.pop_was, (1.0 - fade) * (1.0 - lit)),
        (view.play.pop_lens.value, fade * (1.0 - lit)),
    ];
    for (at, o) in lenses {
        let ly = item_y(at);
        let inside = ly >= top - 0.5 && ly + POP_ITEM <= top + shown as f32 * POP_ITEM + 0.5;
        if o > 0.01 && inside {
            l.shapes.push(
                video_glass(
                    x + POP_PAD,
                    ly,
                    POP_W - 2.0 * POP_PAD,
                    POP_ITEM,
                    POP_ITEM * 0.5,
                    1.0,
                    LENS,
                )
                .opacity(o),
            );
        }
    }
    let mut over = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let iy = item_y(i as f32);
        if iy < top - 0.5 || iy + POP_ITEM > top + shown as f32 * POP_ITEM + 0.5 {
            continue;
        }
        let ink = if item.enabled { 1.0 } else { 0.45 };
        if item.current {
            // beside the name: a row's middle, or its first line
            let dy = if item.detail.is_empty() { 31.0 } else { 25.0 };
            over.push(
                Shape::new(Kind::Fill, x + 30.0, iy + dy, 12.0, 12.0, 6.0).color(grey(1.0, ink)),
            );
        }
        let tx = x + 58.0;
        let mut max = POP_W - 58.0 - 30.0;
        if let Some(on) = item.switch {
            let right = x + POP_W - POP_PAD - 26.0;
            super::settings_pane::switch(&mut over, on, right, iy + POP_ITEM * 0.5, ink);
            max -= super::settings_pane::SWITCH_W + 20.0;
        }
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
    l.shapes.extend(over);
    let rows = [
        x + POP_PAD,
        top,
        POP_W - 2.0 * POP_PAD,
        shown as f32 * POP_ITEM,
    ];
    let below = first + (shown as f32) < items.len() as f32 - 0.5;
    let mut out = vec![l];
    // the bar with the focus says it goes on, and the row a page kept is at the edge: whole
    if lit < 0.99 {
        out.extend(more(rows, first > 0.5, below, a * t * (1.0 - lit)));
    }
    // the scroll bar, over the edge rows' fade; over video it fades from thin to lit in its
    // place, as the lens does
    let e = extent(items.len());
    if e.scrolls() {
        let place = Place::rim(x + POP_W, POP_PAD, top + 4.0, top + rows[3] - 26.0);
        let mut b = Layer {
            alpha: a * t,
            ..Layer::new()
        };
        for (look, o) in [(0.0, 1.0 - lit), (1.0, lit)] {
            if o > 0.01 {
                let from = b.shapes.len();
                bar(&mut b.shapes, place, &e, first, look);
                for s in &mut b.shapes[from..] {
                    s.opacity *= o;
                }
            }
        }
        out.push(b);
    }
    out
}

/// The thin bar a skip brings up: the times over a capsule, and the chapter after a chapter
/// step.
fn thin_bar(fonts: &Fonts, p: &Player, now: Duration, t: f32) -> Layer {
    let x = ((VIEW_W - THIN_W) * 0.5).round();
    let y = THIN_Y;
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
    let marks = chapter_marks(p, THIN_W, THIN_H * 0.5);
    let rect = [x, y, THIN_W, THIN_H];
    progress(&mut l, rect, done.unwrap_or(0.0), 1.0, &marks);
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
