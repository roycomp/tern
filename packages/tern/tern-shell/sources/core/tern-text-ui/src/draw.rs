// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Draws a [`View`] into a [`Canvas`]. Laid out in 1080p units and scaled to the buffer's
//! height (×2 at 2160p); text at whole-number scales of the 8×18 font (×2 at 1080p, ×4 at
//! 2160p; headings ×3 and ×6). Greys and alphas: background #0B0B0F, text #F5F5F7 at 100%,
//! 60% and 35%, the focused row a white pill with dark text.
//!
//! [`Renderer`] remembers what it drew last, so the caller draws a frame only when the view,
//! the output's transfer or the size changed (a UI on the Pi that redrew unchanged frames ran
//! at 10-20 fps).

use crate::canvas::{Canvas, Paint, Rect, SurfaceError};
use crate::font::{self, GLYPH_HEIGHT};
use crate::settings::Style;
use crate::transfer::Transfer;
use crate::view::{Bar, FilesView, Overlay, SettingsView, View};

const BG: u8 = 0x0b;
const TEXT: u8 = 0xf5;
const TEXT_ALPHA: u8 = 0xff;
const TEXT2_ALPHA: u8 = 0x99;
const TEXT3_ALPHA: u8 = 0x59;

fn text1() -> Paint {
    Paint::with_alpha(TEXT, TEXT_ALPHA)
}
fn text2() -> Paint {
    Paint::with_alpha(TEXT, TEXT2_ALPHA)
}
fn text3() -> Paint {
    Paint::with_alpha(TEXT, TEXT3_ALPHA)
}

/// The buffer's scale against 1080p.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    width: i32,
    height: i32,
    unit: f32,
    /// The body text's font scale; headings use 1.5 times it.
    font: u32,
}

impl Layout {
    pub fn new(width: u32, height: u32) -> Layout {
        let unit = height as f32 / 1080.0;
        let font = ((2.0 * unit).round() as u32).max(1);
        Layout {
            width: width as i32,
            height: height as i32,
            unit,
            font,
        }
    }

    /// A length in 1080p units, in pixels.
    pub fn px(&self, v: i32) -> i32 {
        (v as f32 * self.unit).round() as i32
    }

    pub fn body(&self) -> u32 {
        self.font
    }

    pub fn heading(&self) -> u32 {
        (self.font * 3).div_ceil(2)
    }

    /// The x of the right edge in 1080p units from the right (1920-wide at 16:9).
    fn right(&self, v: i32) -> i32 {
        self.width - self.px(v)
    }

    fn text_height(&self, scale: u32) -> i32 {
        (GLYPH_HEIGHT * scale) as i32
    }
}

/// Draws whole frames, and tells whether a new one is needed.
#[derive(Default)]
pub struct Renderer {
    last: Option<(View, Transfer, u32, u32)>,
}

impl Renderer {
    pub fn new() -> Renderer {
        Renderer::default()
    }

    /// Whether `view` differs from the last frame drawn (at this transfer and size).
    pub fn needs_frame(&self, view: &View, transfer: Transfer, width: u32, height: u32) -> bool {
        match &self.last {
            Some((v, t, w, h)) => v != view || *t != transfer || *w != width || *h != height,
            None => true,
        }
    }

    /// Draws `view` over the whole canvas and remembers it. The caller has a buffer the
    /// display isn't scanning out (the back buffer) and hands it to the display after.
    pub fn draw(&mut self, view: &View, canvas: &mut Canvas<'_>, transfer: Transfer) {
        draw(view, canvas);
        self.last = Some((view.clone(), transfer, canvas.width(), canvas.height()));
    }

    /// Records `view` as shown without drawing it: for an empty view the caller took the
    /// plane off instead.
    pub fn remember(&mut self, view: &View, transfer: Transfer, width: u32, height: u32) {
        self.last = Some((view.clone(), transfer, width, height));
    }

    /// Forget the last frame: the next view is drawn even if it is the same (after the
    /// display was set up again, for one).
    pub fn invalidate(&mut self) {
        self.last = None;
    }
}

/// A frame in ordinary (cached) memory, drawn into and then copied whole into the plane's
/// buffer. Drawing blends, so it reads what it writes; a DRM dumb buffer is usually mapped
/// write-combined, where reads are slow, while a straight copy into it is fast.
pub struct Shadow {
    px: Vec<u8>,
    width: u32,
    height: u32,
}

impl Shadow {
    pub fn new(width: u32, height: u32) -> Shadow {
        Shadow {
            px: vec![0; width as usize * height as usize * 4],
            width,
            height,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// A canvas over the shadow (stride = width × 4, so it can't be refused).
    pub fn canvas(&mut self, transfer: Transfer) -> Result<Canvas<'_>, SurfaceError> {
        let stride = self.width as usize * 4;
        Canvas::new(&mut self.px, self.width, self.height, stride, transfer)
    }

    pub fn pixels(&self) -> &[u8] {
        &self.px
    }

    /// Copies the frame into `dst` (the plane's back buffer, of the same size, `stride`
    /// bytes a row), row by row.
    pub fn copy_to(&self, dst: &mut [u8], stride: usize) -> Result<(), SurfaceError> {
        let row = self.width as usize * 4;
        if stride < row {
            return Err(SurfaceError::Stride {
                width: self.width,
                stride,
            });
        }
        let needed = stride * self.height as usize;
        if dst.len() < needed {
            return Err(SurfaceError::TooSmall {
                needed,
                len: dst.len(),
            });
        }
        for (y, src) in self.px.chunks_exact(row).enumerate() {
            dst[y * stride..y * stride + row].copy_from_slice(src);
        }
        Ok(())
    }
}

/// Draws `view` over the whole canvas.
pub fn draw(view: &View, canvas: &mut Canvas<'_>) {
    let layout = Layout::new(canvas.width(), canvas.height());
    match view {
        View::Files(files) => {
            let all = Rect::new(0, 0, layout.width, layout.height);
            canvas.fill_rect(all, Paint::grey(BG));
            draw_files(files, canvas, &layout);
        }
        View::Subtitles(list) => {
            canvas.clear();
            let all = Rect::new(0, 0, layout.width, layout.height);
            canvas.fill_rect(all, Paint::with_alpha(0, LIST_GLASS));
            draw_files(list, canvas, &layout);
        }
        View::Settings(settings) => draw_settings(settings, canvas, &layout),
        View::Playback(overlay) => {
            canvas.clear();
            if let Some(overlay) = overlay {
                draw_overlay(overlay, canvas, &layout);
            }
        }
        View::Bar(bar) => {
            canvas.clear();
            draw_bar(bar, canvas, &layout);
        }
    }
}

/// How dark the video is behind a list over it: what plays can still be followed.
const LIST_GLASS: u8 = 0xc0;
const ROW_HEIGHT: i32 = 56;
const LIST_TOP: i32 = 168;
const MARGIN: i32 = 96;

/// A list, over what the canvas has.
fn draw_files(v: &FilesView, c: &mut Canvas<'_>, l: &Layout) {
    let w = l.width;
    let body = l.body();
    let heading = l.heading();
    // the title
    let title_w = (l.right(MARGIN) - l.px(MARGIN)).max(0) as u32;
    let title = font::fit(&v.title, title_w, heading);
    c.text(l.px(MARGIN), l.px(64), &title, heading, text1(), true);
    // the rows
    let row_h = l.px(ROW_HEIGHT);
    let left = l.px(MARGIN - 24);
    let right = l.right(MARGIN - 24) - if v.scroll.is_some() { l.px(32) } else { 0 };
    let text_y = (row_h - l.text_height(body)) / 2;
    for (i, row) in v.rows.iter().enumerate() {
        let y = l.px(LIST_TOP) + i as i32 * row_h;
        let (label_paint, detail_paint) = if row.focused {
            c.fill_round_rect(
                Rect::new(left, y, right - left, row_h),
                row_h / 2,
                Paint::grey(TEXT),
            );
            (Paint::grey(BG), Paint::with_alpha(BG, 0xb0))
        } else {
            (text1(), text3())
        };
        let detail_w = font::text_width(&row.detail, body) as i32;
        let detail_x = right - l.px(24) - detail_w;
        let label_w = (detail_x - l.px(32) - (left + l.px(24))).max(0) as u32;
        let label = font::fit(&row.label, label_w, body);
        c.text(
            left + l.px(24),
            y + text_y,
            &label,
            body,
            label_paint,
            row.focused,
        );
        c.text(detail_x, y + text_y, &row.detail, body, detail_paint, false);
    }
    // the scroll bar
    if let Some((top, total)) = v.scroll {
        let track_x = l.right(MARGIN - 24) - l.px(8);
        let track_y = l.px(LIST_TOP);
        let track_h = row_h * crate::app::ROWS_VISIBLE as i32;
        let bar = Rect::new(track_x, track_y, l.px(6), track_h);
        c.fill_round_rect(bar, l.px(3), Paint::with_alpha(TEXT, 0x26));
        let total = total.max(1) as i64;
        let thumb_h = ((track_h as i64 * crate::app::ROWS_VISIBLE as i64) / total)
            .max(l.px(24) as i64) as i32;
        let max_top = (total - crate::app::ROWS_VISIBLE as i64).max(1);
        let thumb_y = track_y + ((track_h - thumb_h) as i64 * top as i64 / max_top) as i32;
        c.fill_round_rect(
            Rect::new(track_x, thumb_y, l.px(6), thumb_h),
            l.px(3),
            text2(),
        );
    }
    // loading, empty, an error
    if let Some(notice) = &v.notice {
        let max_w = (w - 2 * l.px(MARGIN)).max(0) as u32;
        let text = font::fit(notice, max_w, body);
        c.text(
            l.px(MARGIN),
            l.px(LIST_TOP) + text_y,
            &text,
            body,
            text2(),
            false,
        );
    }
    // a message: a pill above the hint
    if let Some(message) = &v.message {
        let max_w = (w - 2 * l.px(MARGIN) - 2 * l.px(32)).max(0) as u32;
        let text = font::fit(message, max_w, body);
        let tw = font::text_width(&text, body) as i32;
        let box_h = l.px(64);
        let y = l.px(1080 - 176);
        c.fill_round_rect(
            Rect::new(l.px(MARGIN - 24), y, tw + 2 * l.px(32), box_h),
            box_h / 2,
            Paint::grey(0x3a),
        );
        c.text(
            l.px(MARGIN - 24) + l.px(32),
            y + (box_h - l.text_height(body)) / 2,
            &text,
            body,
            text1(),
            false,
        );
    }
    // the keys
    c.text(l.px(MARGIN), l.px(1080 - 80), &v.hint, body, text3(), false);
}

/// The settings: the list as the file list draws it, with headings, greyed and dimmed rows,
/// members indented, and the focused row's note above the keys.
fn draw_settings(v: &SettingsView, c: &mut Canvas<'_>, l: &Layout) {
    let (w, h) = (l.width, l.height);
    c.fill_rect(Rect::new(0, 0, w, h), Paint::grey(BG));
    let body = l.body();
    let heading = l.heading();
    let title_w = (l.right(MARGIN) - l.px(MARGIN)).max(0) as u32;
    c.text(
        l.px(MARGIN),
        l.px(64),
        &font::fit(&v.title, title_w, heading),
        heading,
        text1(),
        true,
    );
    let row_h = l.px(ROW_HEIGHT);
    let left = l.px(MARGIN - 24);
    let right = l.right(MARGIN - 24) - if v.scroll.is_some() { l.px(32) } else { 0 };
    let text_y = (row_h - l.text_height(body)) / 2;
    for (i, row) in v.rows.iter().enumerate() {
        let y = l.px(LIST_TOP) + i as i32 * row_h;
        let indent = if row.indent { l.px(40) } else { 0 };
        let (label_paint, value_paint, bold) = match (row.style, row.focused) {
            (Style::Heading, _) => (text2(), text3(), true),
            (Style::Group, _) => (text2(), text3(), false),
            (Style::Normal, true) => {
                c.fill_round_rect(
                    Rect::new(left, y, right - left, row_h),
                    row_h / 2,
                    Paint::grey(TEXT),
                );
                (Paint::grey(BG), Paint::with_alpha(BG, 0xb0), true)
            }
            (Style::Normal, false) => (text1(), text2(), false),
            (Style::Greyed | Style::Inactive, true) => {
                // focused but not changeable: a faint pill, the text still dim
                c.fill_round_rect(
                    Rect::new(left, y, right - left, row_h),
                    row_h / 2,
                    Paint::with_alpha(TEXT, 0x33),
                );
                (text2(), text2(), false)
            }
            (Style::Greyed | Style::Inactive, false) => (text3(), text3(), false),
        };
        let (x, value_right) = match row.style {
            // headings sit at the margin, a group's a little in
            Style::Heading => (l.px(MARGIN), right - l.px(24)),
            Style::Group => (l.px(MARGIN + 16), right - l.px(24)),
            Style::Normal | Style::Greyed | Style::Inactive => {
                (left + l.px(24) + indent, right - l.px(24))
            }
        };
        let max_value = ((value_right - x) / 2).max(0) as u32;
        let value = font::fit(&row.value, max_value, body);
        let value_w = font::text_width(&value, body) as i32;
        let value_x = value_right - value_w;
        let label_w = (value_x - l.px(32) - x).max(0) as u32;
        c.text(
            x,
            y + text_y,
            &font::fit(&row.label, label_w, body),
            body,
            label_paint,
            bold,
        );
        c.text(value_x, y + text_y, &value, body, value_paint, false);
    }
    if let Some((top, total)) = v.scroll {
        let rows = crate::settings::SETTINGS_ROWS;
        let track_x = l.right(MARGIN - 24) - l.px(8);
        let track_y = l.px(LIST_TOP);
        let track_h = row_h * rows as i32;
        c.fill_round_rect(
            Rect::new(track_x, track_y, l.px(6), track_h),
            l.px(3),
            Paint::with_alpha(TEXT, 0x26),
        );
        let total = total.max(1) as i64;
        let thumb_h = ((track_h as i64 * rows as i64) / total).max(l.px(24) as i64) as i32;
        let max_top = (total - rows as i64).max(1);
        let thumb_y = track_y + ((track_h - thumb_h) as i64 * top as i64 / max_top) as i32;
        c.fill_round_rect(
            Rect::new(track_x, thumb_y, l.px(6), thumb_h),
            l.px(3),
            text2(),
        );
    }
    let max_w = (w - 2 * l.px(MARGIN)).max(0) as u32;
    if let Some(notice) = &v.notice {
        c.text(
            l.px(MARGIN),
            l.px(LIST_TOP) + text_y,
            &font::fit(notice, max_w, body),
            body,
            text2(),
            false,
        );
    }
    if !v.note.is_empty() {
        c.text(
            l.px(MARGIN),
            l.px(1080 - 136),
            &font::fit(&v.note, max_w, body),
            body,
            text2(),
            false,
        );
    }
    c.text(l.px(MARGIN), l.px(1080 - 80), &v.hint, body, text3(), false);
}

/// Where the overlay's scrim starts (in 1080p units from the top): clear there, 80 % black at
/// the bottom, eased.
const OVERLAY_SCRIM: i32 = 1080 - 440;
/// Where the thin bar's starts, lower: enough under its one line and the bar to read them
/// over a bright picture, the rest of the picture untouched.
const BAR_SCRIM: i32 = 1080 - 360;
/// The line of the times (and the state or the chapter), and the progress bar, in the
/// overlay and the thin bar alike: pausing after a skip adds the rest around them.
const TIMES_Y: i32 = 1080 - 228;
const PROGRESS_Y: i32 = 1080 - 172;

/// Dark glass at the bottom of the screen, from `top` (in pixels) down.
fn scrim(c: &mut Canvas<'_>, l: &Layout, top: i32) {
    let h = l.height - top;
    for row in 0..h {
        // from clear to 80% black, eased
        let t = row as f32 / h.max(1) as f32;
        let alpha = (t * (2.0 - t) * 204.0).round() as u8;
        c.fill_rect(
            Rect::new(0, top + row, l.width, 1),
            Paint::with_alpha(0, alpha),
        );
    }
}

/// The line of the times: `left` (the state, the chapter) in what the times leave, then
/// "position / duration" at the right.
fn times_line(c: &mut Canvas<'_>, l: &Layout, left: Option<&str>, times: &str) {
    let body = l.body();
    let x = l.px(MARGIN);
    let content_w = l.width - 2 * l.px(MARGIN);
    let y = l.px(TIMES_Y);
    let tw = font::text_width(times, body) as i32;
    if let Some(left) = left {
        let left_w = (content_w - tw - l.px(48)).max(0) as u32;
        c.text(x, y, &font::fit(left, left_w, body), body, text2(), false);
    }
    c.text(x + content_w - tw, y, times, body, text1(), false);
}

/// The progress bar: a faint track, filled to `progress` thousandths.
fn progress_bar(c: &mut Canvas<'_>, l: &Layout, progress: Option<u16>) {
    let x = l.px(MARGIN);
    let content_w = l.width - 2 * l.px(MARGIN);
    let bar = Rect::new(x, l.px(PROGRESS_Y), content_w, l.px(8));
    c.fill_round_rect(bar, bar.h / 2, Paint::with_alpha(TEXT, 0x40));
    if let Some(p) = progress {
        let fill = (bar.w as i64 * p as i64 / 1000) as i32;
        if fill > 0 {
            c.fill_round_rect(
                Rect::new(bar.x, bar.y, fill.max(bar.h), bar.h),
                bar.h / 2,
                Paint::grey(TEXT),
            );
        }
    }
}

/// The thin bar a skip brings up: a lighter scrim, the times (the chapter, after a chapter
/// step) and the progress bar where the overlay has them.
fn draw_bar(b: &Bar, c: &mut Canvas<'_>, l: &Layout) {
    scrim(c, l, l.px(BAR_SCRIM));
    let times = format!("{} / {}", b.position, b.duration);
    times_line(c, l, b.chapter.as_deref(), &times);
    progress_bar(c, l, b.progress);
}

fn draw_overlay(o: &Overlay, c: &mut Canvas<'_>, l: &Layout) {
    let w = l.width;
    let body = l.body();
    let heading = l.heading();
    // the details panel at the top, a scrim at the bottom: dark glass over the video
    let line_h = l.px(44);
    let label_w = font::text_width("Display  ", body) as i32;
    let panel = Rect::new(
        l.px(64),
        l.px(56),
        w - 2 * l.px(64),
        l.px(40) + line_h * o.details.len() as i32,
    );
    c.fill_round_rect(panel, l.px(24), Paint::with_alpha(0, 0xa6));
    for (i, (label, value)) in o.details.iter().enumerate() {
        let y = panel.y + l.px(20) + i as i32 * line_h + (line_h - l.text_height(body)) / 2;
        let x = panel.x + l.px(32);
        c.text(x, y, label, body, text2(), false);
        let max_w = (panel.x + panel.w - l.px(32) - (x + label_w)).max(0) as u32;
        c.text(
            x + label_w,
            y,
            &font::fit(value, max_w, body),
            body,
            text1(),
            false,
        );
    }
    scrim(c, l, l.px(OVERLAY_SCRIM));
    // title, state and times
    let x = l.px(MARGIN);
    let content_w = w - 2 * l.px(MARGIN);
    let title = font::fit(&o.title, content_w.max(0) as u32, heading);
    c.text(x, l.px(1080 - 300), &title, heading, text1(), true);
    let times = format!("{} / {}", o.position, o.duration);
    // the state, then the chapter, in what the times leave
    let left = match &o.chapter {
        Some(ch) => format!("{} · {ch}", o.state),
        None => o.state.clone(),
    };
    times_line(c, l, Some(&left), &times);
    progress_bar(c, l, o.progress);
    // the keys, centred: a legend (the overlay has no focus), each key bright, what it does
    // dimmer
    let pad = l.px(28);
    let gap = l.px(16);
    let inner = l.px(12);
    let chip_h = l.px(64);
    let widths: Vec<(i32, i32)> = o
        .keys
        .iter()
        .map(|(k, a)| {
            (
                font::text_width(k, body) as i32,
                font::text_width(a, body) as i32,
            )
        })
        .collect();
    let total: i32 = widths
        .iter()
        .map(|(k, a)| k + inner + a + 2 * pad)
        .sum::<i32>()
        + gap * (widths.len() as i32 - 1).max(0);
    let mut cx = (w - total) / 2;
    let cy = l.px(1080 - 128);
    let text_y = cy + (chip_h - l.text_height(body)) / 2;
    for ((key, action), (kw, aw)) in o.keys.iter().zip(widths) {
        let cw = kw + inner + aw + 2 * pad;
        c.fill_round_rect(
            Rect::new(cx, cy, cw, chip_h),
            chip_h / 2,
            Paint::with_alpha(TEXT, 0x26),
        );
        c.text(cx + pad, text_y, key, body, text1(), true);
        c.text(cx + pad + kw + inner, text_y, action, body, text2(), false);
        cx += cw + gap;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_is_copied_row_by_row() {
        let mut shadow = Shadow::new(2, 2);
        {
            let mut c = shadow.canvas(Transfer::Sdr).expect("canvas");
            c.fill_rect(Rect::new(0, 0, 2, 2), Paint::grey(0x20));
        }
        let mut dst = vec![0xeeu8; 12 * 2];
        shadow.copy_to(&mut dst, 12).expect("copy");
        assert_eq!(
            &dst[0..8],
            &[0x20, 0x20, 0x20, 0xff, 0x20, 0x20, 0x20, 0xff]
        );
        assert_eq!(
            &dst[8..12],
            &[0xee; 4],
            "the stride's padding is left alone"
        );
        assert_eq!(&dst[12..20], &dst[0..8]);
        assert!(shadow.copy_to(&mut dst, 4).is_err());
        assert!(shadow.copy_to(&mut dst[..20], 12).is_err());
    }

    #[test]
    fn layout_scales_with_the_height() {
        let hd = Layout::new(1920, 1080);
        let uhd = Layout::new(3840, 2160);
        assert_eq!((hd.body(), hd.heading()), (2, 3));
        assert_eq!((uhd.body(), uhd.heading()), (4, 6));
        assert_eq!(hd.px(56), 56);
        assert_eq!(uhd.px(56), 112);
        let small = Layout::new(1280, 720);
        assert_eq!(small.body(), 1);
        assert_eq!(small.px(1080), 720);
    }
}
