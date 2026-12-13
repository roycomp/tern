// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Drawing into a caller's pixel buffer: ARGB8888 (DRM's `DRM_FORMAT_ARGB8888`, a
//! little-endian 32-bit word 0xAARRGGBB, so B, G, R, A in memory) with premultiplied alpha,
//! of a given size and stride. No GPU and nothing of `tern-display`: the display hands the
//! UI plane's back buffer over as a byte slice, the canvas fills it, the display shows it.
//!
//! Everything is grey (see `transfer`): a [`Paint`] is a grey level and an alpha, mapped
//! through the output's table and premultiplied when drawn. Shapes are clipped to the
//! buffer; nothing here can index out of it.

use crate::font::{self, GLYPH_HEIGHT, GLYPH_WIDTH};
use crate::transfer::{GreyLut, Transfer};

/// A grey with an alpha, both 0 to 255 (not premultiplied).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paint {
    pub grey: u8,
    pub alpha: u8,
}

impl Paint {
    pub const fn grey(grey: u8) -> Paint {
        Paint { grey, alpha: 255 }
    }

    pub const fn with_alpha(grey: u8, alpha: u8) -> Paint {
        Paint { grey, alpha }
    }
}

/// A rectangle in pixels; it may stick out of the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
}

/// Why a buffer can't be drawn into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceError {
    /// The stride is shorter than a row of pixels.
    Stride { width: u32, stride: usize },
    /// The buffer is shorter than `stride × height`.
    TooSmall { needed: usize, len: usize },
}

impl std::fmt::Display for SurfaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SurfaceError::Stride { width, stride } => {
                write!(f, "stride {stride} is too short for {width} pixels")
            }
            SurfaceError::TooSmall { needed, len } => {
                write!(f, "buffer of {len} bytes, {needed} needed")
            }
        }
    }
}

impl std::error::Error for SurfaceError {}

/// A buffer to draw into, with the output's transfer.
pub struct Canvas<'a> {
    px: &'a mut [u8],
    width: u32,
    height: u32,
    stride: usize,
    lut: GreyLut,
}

impl<'a> Canvas<'a> {
    pub fn new(
        px: &'a mut [u8],
        width: u32,
        height: u32,
        stride: usize,
        transfer: Transfer,
    ) -> Result<Canvas<'a>, SurfaceError> {
        if stride < width as usize * 4 {
            return Err(SurfaceError::Stride { width, stride });
        }
        let needed = stride * height as usize;
        if px.len() < needed {
            return Err(SurfaceError::TooSmall {
                needed,
                len: px.len(),
            });
        }
        Ok(Canvas {
            px,
            width,
            height,
            stride,
            lut: GreyLut::new(transfer),
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The premultiplied ARGB word for a paint on this output.
    pub fn argb(&self, paint: Paint) -> u32 {
        let c = self.lut.map(paint.grey) as u32;
        let a = paint.alpha as u32;
        let p = (c * a + 127) / 255;
        (a << 24) | (p << 16) | (p << 8) | p
    }

    /// The pixel at (x, y), for tests; 0 outside.
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let i = y as usize * self.stride + x as usize * 4;
        u32::from_le_bytes([self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3]])
    }

    /// Everything transparent: the video shows through.
    pub fn clear(&mut self) {
        let row = self.width as usize * 4;
        for y in 0..self.height as usize {
            let start = y * self.stride;
            self.px[start..start + row].fill(0);
        }
    }

    /// The part of `r` inside the buffer, as (x0, y0, x1, y1), or None.
    fn clip(&self, r: Rect) -> Option<(usize, usize, usize, usize)> {
        let x0 = r.x.max(0) as i64;
        let y0 = r.y.max(0) as i64;
        let x1 = (r.x as i64 + r.w.max(0) as i64).min(self.width as i64);
        let y1 = (r.y as i64 + r.h.max(0) as i64).min(self.height as i64);
        (x0 < x1 && y0 < y1).then_some((x0 as usize, y0 as usize, x1 as usize, y1 as usize))
    }

    /// Fills `r`: source over what is there (an opaque paint simply replaces it).
    pub fn fill_rect(&mut self, r: Rect, paint: Paint) {
        if paint.alpha == 0 {
            return;
        }
        let Some((x0, y0, x1, y1)) = self.clip(r) else {
            return;
        };
        let src = self.argb(paint);
        if paint.alpha == 255 {
            let bytes = src.to_le_bytes();
            for y in y0..y1 {
                let start = y * self.stride + x0 * 4;
                let end = y * self.stride + x1 * 4;
                for px in self.px[start..end].as_chunks_mut::<4>().0 {
                    *px = bytes;
                }
            }
        } else {
            for y in y0..y1 {
                let start = y * self.stride + x0 * 4;
                let end = y * self.stride + x1 * 4;
                for px in self.px[start..end].as_chunks_mut::<4>().0 {
                    blend(px, src, 255);
                }
            }
        }
    }

    /// Fills `r` with rounded corners of `radius` (cut to half the shorter side, so a
    /// radius of half the height makes a pill), the corners antialiased.
    pub fn fill_round_rect(&mut self, r: Rect, radius: i32, paint: Paint) {
        if paint.alpha == 0 || r.w <= 0 || r.h <= 0 {
            return;
        }
        let radius = radius.clamp(0, r.w.min(r.h) / 2);
        if radius == 0 {
            self.fill_rect(r, paint);
            return;
        }
        // the middle band and the two side bands between the corners
        self.fill_rect(Rect::new(r.x, r.y + radius, r.w, r.h - 2 * radius), paint);
        self.fill_rect(
            Rect::new(r.x + radius, r.y, r.w - 2 * radius, radius),
            paint,
        );
        self.fill_rect(
            Rect::new(r.x + radius, r.y + r.h - radius, r.w - 2 * radius, radius),
            paint,
        );
        let src = self.argb(paint);
        let rf = radius as f32;
        for dy in 0..radius {
            for dx in 0..radius {
                // distance of the pixel's centre from the corner circle's centre
                let fx = rf - (dx as f32 + 0.5);
                let fy = rf - (dy as f32 + 0.5);
                let d = (fx * fx + fy * fy).sqrt();
                let coverage = (rf - d + 0.5).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                let cov = (coverage * 255.0).round() as u32;
                let corners = [
                    (r.x + dx, r.y + dy),
                    (r.x + r.w - 1 - dx, r.y + dy),
                    (r.x + dx, r.y + r.h - 1 - dy),
                    (r.x + r.w - 1 - dx, r.y + r.h - 1 - dy),
                ];
                for (x, y) in corners {
                    self.blend_pixel(x, y, src, cov);
                }
            }
        }
    }

    fn blend_pixel(&mut self, x: i32, y: i32, src: u32, coverage: u32) {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return;
        }
        let i = y as usize * self.stride + x as usize * 4;
        blend(&mut self.px[i..i + 4], src, coverage);
    }

    /// Draws `text` with its top-left corner at (x, y), each font pixel a `scale`×`scale`
    /// block; bold doubles each stroke one font pixel to the right. Returns the width drawn.
    pub fn text(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        scale: u32,
        paint: Paint,
        bold: bool,
    ) -> i32 {
        let s = scale.max(1) as i32;
        let mut cx = x;
        for c in text.chars() {
            let rows = font::glyph(c);
            for (row, &bits) in rows.iter().enumerate() {
                let bits = if bold { bits | (bits >> 1) } else { bits };
                if bits == 0 {
                    continue;
                }
                let py = y + row as i32 * s;
                // runs of set pixels, drawn as one rectangle each
                let mut col = 0i32;
                while col < GLYPH_WIDTH as i32 {
                    if bits & (0x80 >> col) == 0 {
                        col += 1;
                        continue;
                    }
                    let start = col;
                    while col < GLYPH_WIDTH as i32 && bits & (0x80 >> col) != 0 {
                        col += 1;
                    }
                    self.fill_rect(Rect::new(cx + start * s, py, (col - start) * s, s), paint);
                }
            }
            cx += GLYPH_WIDTH as i32 * s;
        }
        cx - x
    }

    /// The height of a line of text at `scale`.
    pub fn line_height(scale: u32) -> i32 {
        (GLYPH_HEIGHT * scale.max(1)) as i32
    }
}

/// Source over destination, premultiplied, with the source scaled by `coverage` (0 to 255).
fn blend(dst: &mut [u8], src: u32, coverage: u32) {
    let s = src.to_le_bytes();
    let scale = |v: u8| (v as u32 * coverage + 127) / 255;
    let (sb, sg, sr, sa) = (scale(s[0]), scale(s[1]), scale(s[2]), scale(s[3]));
    let inv = 255 - sa;
    let mix = |src: u32, d: u8| (src + (d as u32 * inv + 127) / 255).min(255) as u8;
    dst[0] = mix(sb, dst[0]);
    dst[1] = mix(sg, dst[1]);
    dst[2] = mix(sr, dst[2]);
    dst[3] = mix(sa, dst[3]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(w: u32, h: u32) -> Vec<u8> {
        vec![0u8; (w * h * 4) as usize]
    }

    #[test]
    fn bad_surfaces_are_refused() {
        let mut px = buffer(4, 4);
        assert!(matches!(
            Canvas::new(&mut px, 4, 4, 8, Transfer::Sdr),
            Err(SurfaceError::Stride { .. })
        ));
        assert!(matches!(
            Canvas::new(&mut px, 4, 5, 16, Transfer::Sdr),
            Err(SurfaceError::TooSmall { .. })
        ));
        assert!(Canvas::new(&mut px, 4, 4, 16, Transfer::Sdr).is_ok());
    }

    #[test]
    fn premultiplied_argb_in_memory_order() {
        let mut px = buffer(2, 1);
        {
            let mut c = Canvas::new(&mut px, 2, 1, 8, Transfer::Sdr).expect("canvas");
            assert_eq!(c.argb(Paint::grey(255)), 0xffff_ffff);
            assert_eq!(c.argb(Paint::with_alpha(255, 128)), 0x8080_8080);
            assert_eq!(c.argb(Paint::with_alpha(200, 0)), 0);
            c.fill_rect(Rect::new(0, 0, 1, 1), Paint::grey(0x40));
        }
        // B, G, R, A
        assert_eq!(&px[0..4], &[0x40, 0x40, 0x40, 0xff]);
        assert_eq!(&px[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn translucent_paint_blends_over() {
        let mut px = buffer(1, 1);
        let mut c = Canvas::new(&mut px, 1, 1, 4, Transfer::Sdr).expect("canvas");
        c.fill_rect(Rect::new(0, 0, 1, 1), Paint::with_alpha(0, 128));
        assert_eq!(c.pixel(0, 0), 0x8000_0000, "half black over transparent");
        c.fill_rect(Rect::new(0, 0, 1, 1), Paint::with_alpha(255, 128));
        // white at 50% over 50% black: alpha 0.75, colour 0.5 (premultiplied)
        assert_eq!(c.pixel(0, 0), 0xc080_8080);
    }

    #[test]
    fn drawing_is_clipped_and_respects_the_stride() {
        // 3 pixels wide in a 16-byte stride: the padding must stay untouched
        let mut px = vec![0xaau8; 16 * 3];
        {
            let mut c = Canvas::new(&mut px, 3, 3, 16, Transfer::Sdr).expect("canvas");
            c.clear();
            c.fill_rect(Rect::new(-5, -5, 100, 100), Paint::grey(255));
            c.fill_round_rect(Rect::new(1, 1, 50, 50), 20, Paint::grey(10));
            c.text(-3, -3, "Wide text off the edge", 4, Paint::grey(128), true);
        }
        for row in 0..3 {
            assert_eq!(
                &px[row * 16 + 12..row * 16 + 16],
                &[0xaa; 4],
                "row {row} padding"
            );
        }
    }

    #[test]
    fn pq_output_maps_the_greys() {
        let mut px = buffer(1, 1);
        let mut c = Canvas::new(&mut px, 1, 1, 4, Transfer::Pq).expect("canvas");
        c.fill_rect(Rect::new(0, 0, 1, 1), Paint::grey(255));
        assert_eq!(c.pixel(0, 0), 0xff94_9494, "white at 203 cd/m²: code 148");
    }

    #[test]
    fn text_draws_the_glyphs() {
        let (w, h) = (16u32, 18u32);
        let mut px = buffer(w, h);
        let mut c = Canvas::new(&mut px, w, h, (w * 4) as usize, Transfer::Sdr).expect("canvas");
        let advance = c.text(0, 0, "Il", 1, Paint::grey(255), false);
        assert_eq!(advance, 16);
        // the pixels set are exactly the glyphs' bits
        for (i, ch) in ['I', 'l'].iter().enumerate() {
            let rows = font::glyph(*ch);
            for (y, bits) in rows.iter().enumerate() {
                for x in 0..8u32 {
                    let set = bits & (0x80 >> x) != 0;
                    let p = c.pixel(i as u32 * 8 + x, y as u32);
                    assert_eq!(p != 0, set, "{ch} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn a_pill_has_soft_round_ends() {
        let mut px = buffer(40, 20);
        let mut c = Canvas::new(&mut px, 40, 20, 160, Transfer::Sdr).expect("canvas");
        c.fill_round_rect(Rect::new(0, 0, 40, 20), 10, Paint::grey(255));
        assert_eq!(c.pixel(0, 0), 0, "outside the corner");
        assert_eq!(c.pixel(20, 10), 0xffff_ffff, "inside");
        assert!(
            c.pixel(0, 10) >> 24 >= 250,
            "the end's middle is (almost) covered"
        );
        let edge = c.pixel(2, 3) >> 24;
        assert!(edge > 0 && edge < 255, "antialiased edge, alpha {edge}");
    }
}
