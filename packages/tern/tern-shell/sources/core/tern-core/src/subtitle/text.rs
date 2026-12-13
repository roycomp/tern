// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Text subtitles, the pure part: the seam the renderer (libass on the Pi) fills, where text
//! is laid out, Tern's own style for formats that carry none, libass's images blended into
//! one picture, which events move, and when to render.
//!
//! Every text decoder FFmpeg has gives ASS events; one renderer draws them all. ASS and SSA
//! streams keep their own header (styles, script resolution); every other format (SRT,
//! WebVTT, MP4 text, the rest) gets [`plain_header`]: Liberation Sans at 1/19 of the
//! picture's height, white with a black outline and a soft shadow, bottom-centred 5.5 % above
//! the picture's bottom (in the bar below it when there is one), lines wrapped at 80 % of its
//! width.
//!
//! Text is rendered at the output's resolution, laid out for the video's rectangle on it
//! ([`TextLayout`]: libass's frame size is the screen, its margins the bars around the
//! picture, its storage size the video's pixels), so it stays sharp at 2160p and anamorphic
//! video keeps round letters.
//!
//! When ([`TextSchedule`]): at each start and end of an event, and every frame while an
//! event that moves shows (karaoke, `\move`, fades, `\t`, banners); a render libass says
//! changed nothing makes no picture. A renderer that falls behind the picture skips to it
//! rather than showing changes late.

use std::sync::Arc;

use super::{Canvas, ColourMap, MAX_PICTURE, SubImage};
use crate::mode::{Rect, fit_rect};

/// One text subtitle event as the decoder gives it: an ASS "Dialogue" line without its
/// timing (`ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEvent {
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub ass: String,
}

/// How long an event without an end shows (a caption decoder may give none).
pub const NO_END_US: i64 = 5_000_000;

/// The largest event taken (a Dialogue line's text, bytes); a longer one is cut.
pub const MAX_EVENT_BYTES: usize = 16 << 10;

impl TextEvent {
    /// When it stops showing: its end, else [`NO_END_US`] after its start.
    pub fn end(&self) -> i64 {
        self.end_us
            .filter(|&e| e > self.start_us)
            .unwrap_or(self.start_us.saturating_add(NO_END_US))
    }

    /// The event with its text cut to [`MAX_EVENT_BYTES`] (at a character boundary).
    pub fn bounded(mut self) -> TextEvent {
        if self.ass.len() > MAX_EVENT_BYTES {
            let mut cut = MAX_EVENT_BYTES;
            while !self.ass.is_char_boundary(cut) {
                cut -= 1;
            }
            self.ass.truncate(cut);
        }
        self
    }

    /// Whether it changes while it shows (module comment): an `Effect` of `Banner` or
    /// `Scroll`, or a `\move`, `\fad`/`\fade`, `\t(`, `\k`, `\kf`, `\ko` or `\K` override.
    pub fn animated(&self) -> bool {
        let mut fields = self.ass.splitn(9, ',');
        let effect = fields.nth(7).unwrap_or("").trim();
        if effect.starts_with("Banner") || effect.starts_with("Scroll") {
            return true;
        }
        let text = fields.next().unwrap_or("");
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let close = after.find('}').unwrap_or(after.len());
            let block = &after[..close];
            for tag in block.split('\\').skip(1) {
                let t = tag.trim_start();
                if t.starts_with("move")
                    || t.starts_with("fad")
                    || t.starts_with("t(")
                    || t.starts_with('K')
                    || (t.starts_with('k')
                        && t[1..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_digit() || matches!(c, 'f' | 'o')))
                {
                    return true;
                }
            }
            rest = &after[close.min(after.len())..];
        }
        false
    }
}

/// A font the file carries (a Matroska attachment), for the renderer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFile {
    pub name: String,
    pub data: Arc<[u8]>,
}

/// The fonts of one file taken at most, in bytes (all together) and in number.
pub const MAX_FONT_BYTES: usize = 48 << 20;
pub const MAX_FONTS: usize = 64;

/// Whether an attachment is a font: a font's MIME type or file name, and a TrueType,
/// OpenType or collection header.
pub fn is_font(name: &str, mime: &str, data: &[u8]) -> bool {
    let mime = mime.to_ascii_lowercase();
    let name = name.to_ascii_lowercase();
    let typed = mime.starts_with("font/")
        || mime.contains("truetype")
        || mime.contains("opentype")
        || mime.contains("font-sfnt")
        || mime.contains("x-font")
        || [".ttf", ".otf", ".ttc", ".otc"]
            .iter()
            .any(|e| name.ends_with(e));
    let magic = data.get(..4).is_some_and(|m| {
        m == [0, 1, 0, 0] || m == b"OTTO" || m == b"true" || m == b"ttcf" || m == b"typ1"
    });
    typed && magic
}

/// Where text goes: the output's pixels, the video's rectangle on them, and the video's own
/// size (libass's frame size, margins and storage size).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextLayout {
    pub screen: (u32, u32),
    pub video: Rect,
    pub storage: (u32, u32),
}

impl TextLayout {
    /// For a `video` of that many pixels with sample aspect `sar`, letterboxed on `screen`.
    pub fn new(video: (u32, u32), sar: (u32, u32), screen: (u32, u32)) -> TextLayout {
        TextLayout {
            screen,
            video: fit_rect(video.0, video.1, sar, screen.0, screen.1),
            storage: video,
        }
    }

    /// The bars around the picture: top, bottom, left, right (libass's margins).
    pub fn margins(&self) -> (i32, i32, i32, i32) {
        let v = self.video;
        let clamp = |x: i64| x.clamp(0, i64::from(i32::MAX)) as i32;
        (
            clamp(i64::from(v.y)),
            clamp(i64::from(self.screen.1) - i64::from(v.y) - i64::from(v.h)),
            clamp(i64::from(v.x)),
            clamp(i64::from(self.screen.0) - i64::from(v.x) - i64::from(v.w)),
        )
    }

    /// The picture's display aspect (width over height), 16:9 when unknown.
    pub fn aspect(&self) -> f64 {
        if self.video.w == 0 || self.video.h == 0 {
            16.0 / 9.0
        } else {
            f64::from(self.video.w) / f64::from(self.video.h)
        }
    }
}

/// The script resolution of [`plain_header`]: 1080 lines, as wide as the picture's aspect.
pub const PLAIN_PLAY_RES_Y: u32 = 1080;

/// The text size of unstyled formats, in parts of the picture's height (1/19).
pub const PLAIN_SIZE_DIVISOR: u32 = 19;

/// Tern's header for formats without styles of their own (module comment), for a picture of
/// that `aspect`. The style is "Default", the name every FFmpeg text decoder gives its events.
pub fn plain_header(aspect: f64) -> String {
    let aspect = if aspect.is_finite() && aspect > 0.1 && aspect < 10.0 {
        aspect
    } else {
        16.0 / 9.0
    };
    let h = PLAIN_PLAY_RES_Y;
    let w = (f64::from(h) * aspect).round() as u32;
    let size = h / PLAIN_SIZE_DIVISOR;
    let outline = (f64::from(size) / 18.0 * 10.0).round() / 10.0;
    let shadow = (outline / 2.0 * 10.0).round() / 10.0;
    let margin_lr = w / 10;
    let margin_v = h * 55 / 1000;
    format!(
        "[Script Info]\n\
         ScriptType: v4.00+\n\
         PlayResX: {w}\n\
         PlayResY: {h}\n\
         ScaledBorderAndShadow: yes\n\
         WrapStyle: 0\n\
         YCbCr Matrix: None\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Liberation Sans,{size},&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,{outline},{shadow},2,{margin_lr},{margin_lr},{margin_v},1\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    )
}

/// The codecs whose header is kept (their own styles): ASS and SSA.
pub fn styled_codec(codec: &str) -> bool {
    matches!(codec, "ass" | "ssa")
}

/// What a render gave.
#[derive(Clone, Debug, PartialEq)]
pub enum Rendered {
    /// The renderer says nothing changed since its last render.
    Same,
    /// The picture now (screen pixels, premultiplied), or nothing showing.
    Picture(Option<SubImage>),
}

/// The text renderer (libass on the Pi): one per player, given one stream at a time.
pub trait TextRenderer: Send {
    /// A new track (a stream chosen): its ASS header (`styled`: the stream's own; else
    /// [`plain_header`] was given), the file's fonts. The previous track's events go.
    fn track(&mut self, header: &str, styled: bool, fonts: &[FontFile]);
    /// An event of the track.
    fn add(&mut self, ev: &TextEvent);
    /// Forgets the events over before `before_us`; all of them with `None` (a seek).
    fn forget(&mut self, before_us: Option<i64>);
    fn layout(&mut self, layout: &TextLayout);
    /// The picture at `at_us`, its colours through `map`; [`Rendered::Same`] when nothing
    /// changed since the last render, unless `force`.
    fn render(&mut self, at_us: i64, force: bool, map: &ColourMap) -> Rendered;
}

// --- blending libass's images ---

/// One of libass's images: an alpha mask (`stride` bytes a row, the last row `w` long) in
/// one colour, `0xRRGGBBTT` (TT: transparency, 0 opaque) as libass gives it, at `x`, `y` on
/// the screen.
#[derive(Clone, Copy, Debug)]
pub struct AssImage<'a> {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub stride: usize,
    pub mask: &'a [u8],
    pub colour: u32,
}

/// The images' bounding box on a `screen`, clipped to it; `None` when nothing is on it.
pub fn ass_bounds(images: &[AssImage], screen: (u32, u32)) -> Option<Rect> {
    let mut b: Option<(i64, i64, i64, i64)> = None;
    for i in images {
        let x0 = i64::from(i.x).max(0);
        let y0 = i64::from(i.y).max(0);
        let x1 = (i64::from(i.x) + i64::from(i.w)).min(i64::from(screen.0));
        let y1 = (i64::from(i.y) + i64::from(i.h)).min(i64::from(screen.1));
        if x1 <= x0 || y1 <= y0 || i.colour & 0xff == 0xff {
            continue;
        }
        b = Some(match b {
            None => (x0, y0, x1, y1),
            Some((a, c, d, e)) => (a.min(x0), c.min(y0), d.max(x1), e.max(y1)),
        });
    }
    let (x0, y0, x1, y1) = b?;
    Some(Rect {
        x: x0 as u32,
        y: y0 as u32,
        w: (x1 - x0) as u32,
        h: (y1 - y0) as u32,
    })
}

/// libass's images, in order (shadows, outlines, then the letters), blended into one
/// premultiplied picture of their bounding box on a `screen` ([`Canvas::Screen`]); each
/// image's colour goes through `map` once (an HDR output's encoding), and the masks blend in
/// that encoding. `None` when nothing shows, or the box is larger than [`MAX_PICTURE`].
pub fn blend_ass(images: &[AssImage], screen: (u32, u32), map: &ColourMap) -> Option<SubImage> {
    let b = ass_bounds(images, screen)?;
    if b.w > MAX_PICTURE.0 || b.h > MAX_PICTURE.1 {
        return None;
    }
    let (bw, bh) = (b.w as usize, b.h as usize);
    let mut pixels = vec![0u32; bw * bh];
    for img in images {
        let opacity = 255 - (img.colour & 0xff);
        if opacity == 0 || img.w == 0 || img.h == 0 {
            continue;
        }
        let rgb = map.map(0xff00_0000 | (img.colour >> 8));
        // the premultiplied colour for each mask value
        let mut lut = [0u32; 256];
        for (m, out) in lut.iter_mut().enumerate() {
            let a = (m as u32 * opacity + 127) / 255;
            let ch = |s: u32| ((((rgb >> s) & 0xff) * a + 127) / 255) << s;
            *out = (a << 24) | ch(16) | ch(8) | ch(0);
        }
        let x0 = i64::from(img.x).max(i64::from(b.x));
        let y0 = i64::from(img.y).max(i64::from(b.y));
        let x1 = (i64::from(img.x) + i64::from(img.w)).min(i64::from(b.x + b.w));
        let y1 = (i64::from(img.y) + i64::from(img.h)).min(i64::from(b.y + b.h));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        for y in y0..y1 {
            let src_row = (y - i64::from(img.y)) as usize * img.stride;
            let dst_row = (y - i64::from(b.y)) as usize * bw;
            for x in x0..x1 {
                let Some(&m) = img.mask.get(src_row + (x - i64::from(img.x)) as usize) else {
                    break;
                };
                if m == 0 {
                    continue;
                }
                let s = lut[m as usize];
                let d = &mut pixels[dst_row + (x - i64::from(b.x)) as usize];
                *d = if s >> 24 == 255 || *d == 0 {
                    s
                } else {
                    super::over(s, *d)
                };
            }
        }
    }
    Some(SubImage {
        canvas: Canvas::Screen,
        rect: b,
        pixels,
    })
}

// --- when to render ---

/// Events the schedule keeps at most (a whole external file's: about 2,000 for a film).
pub const MAX_TEXT_EVENTS: usize = 20_000;

/// How far ahead of the picture text is rendered: a second, so a render that takes a few
/// frames still lands before its time, while the pictures held stay few.
pub const RENDER_AHEAD_US: i64 = 1_000_000;

/// When the text renderer renders next (module comment).
#[derive(Clone, Debug)]
pub struct TextSchedule {
    /// The events: start, end, moves.
    spans: Vec<(i64, i64, bool)>,
    next: Option<i64>,
    /// Where the current generation began (a seek's target): nothing before it is rendered.
    from_us: i64,
    /// The latest render time of this generation.
    last: Option<i64>,
    frame_us: i64,
    /// Renders skipped to keep up with the picture.
    pub skipped: u64,
}

impl TextSchedule {
    /// Renders at most every `frame_us` (the output's frame period).
    pub fn new(frame_us: i64) -> TextSchedule {
        TextSchedule {
            spans: Vec::new(),
            next: None,
            from_us: i64::MIN,
            last: None,
            frame_us: frame_us.max(1000),
            skipped: 0,
        }
    }

    /// A seek, or a new track: the first render at `at_us`; `keep`: the events stay (a
    /// whole file in memory), else they go.
    pub fn reset(&mut self, at_us: i64, keep: bool) {
        if !keep {
            self.spans.clear();
        }
        self.from_us = at_us;
        self.next = Some(at_us);
        self.last = None;
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// An event arrived. One that starts before the next render (read late, or overlapping)
    /// brings it back to its start; `false` when it is past the cap (not kept).
    pub fn add(&mut self, ev: &TextEvent) -> bool {
        if self.spans.len() >= MAX_TEXT_EVENTS {
            return false;
        }
        let (start, end) = (ev.start_us, ev.end());
        self.spans.push((start, end, ev.animated()));
        if end <= self.from_us {
            return true;
        }
        let at = start.max(self.from_us);
        if self.next.is_none_or(|n| at < n) {
            self.next = Some(at);
        }
        true
    }

    /// Forgets the events over before `before_us`.
    pub fn forget(&mut self, before_us: i64) {
        self.spans.retain(|&(_, e, _)| e >= before_us);
    }

    /// The time to render at now, given the picture's position `pos` (none yet: the
    /// generation's start), the time up to which every event is known (`horizon`: the
    /// demuxer's read position) and how long a render is taking (`lead`). `None`: nothing to
    /// render yet. A render already behind the picture skips to `pos + lead`, counted.
    pub fn due(&mut self, pos: Option<i64>, horizon: i64, lead: i64) -> Option<i64> {
        let pos = pos.unwrap_or(self.from_us).max(self.from_us);
        let mut next = self.next?;
        if next < pos {
            // before the first render after a reset (a new track, a seek) it is a start
            if self.last.is_some() {
                self.skipped += 1;
            }
            next = pos.saturating_add(lead.max(0));
            self.next = Some(next);
        }
        (next < horizon && next <= pos.saturating_add(RENDER_AHEAD_US)).then_some(next)
    }

    /// Whether `at` renders before what was rendered last (an event read late): the cues
    /// from `at` on are stale.
    pub fn rewinds(&self, at: i64) -> bool {
        self.last.is_some_and(|l| at <= l)
    }

    /// After a render at `at`: the next time, a frame later while a moving event shows,
    /// else the next start or end.
    pub fn rendered(&mut self, at: i64) {
        self.last = Some(at);
        let mut boundary: Option<i64> = None;
        let mut moving = false;
        for &(s, e, anim) in &self.spans {
            for t in [s, e] {
                if t > at && boundary.is_none_or(|b| t < b) {
                    boundary = Some(t);
                }
            }
            moving |= anim && s <= at && at < e;
        }
        self.next = if moving {
            let step = at.saturating_add(self.frame_us);
            Some(boundary.map_or(step, |b| b.min(step)))
        } else {
            boundary
        };
    }

    /// The next render time, if any.
    pub fn next(&self) -> Option<i64> {
        self.next
    }
}
