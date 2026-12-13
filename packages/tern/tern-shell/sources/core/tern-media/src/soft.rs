// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Software video, the logic without FFmpeg (tested on any machine): which plane format a
//! decoder's pixel format goes to and whether it needs libswscale first, the copy into a
//! scanout buffer, the colour properties from the stream's tags, the field rate of
//! deinterlaced video, the catch-up levers of a decoder that falls behind, and the decode
//! times reported at the end of a file.
//!
//! What the Pi 5's planes take (docs/logs/2026-12-12-playback-gaps-recipe.md, 1.4;
//! `vc4_plane.c`, gen 6, all LINEAR): `YUV420` is FFmpeg's `yuv420p` byte for byte, `S010`
//! its `yuv420p10le`, `S012` `yuv420p12le`, `YUV422` `yuv422p`, `YUV444` `yuv444p`, `NV12`
//! `nv12`, `NV16` `nv16`, `P010` `p010le`. Everything else (10 and 12-bit 4:2:2 and 4:4:4,
//! 4:4:0, 4:1:1, grey, RGB) is converted: to `yuv420p10le` above 8 bits, else `yuv420p`.

use std::fmt;

use tern_core::mode::FrameRate;
use tern_display::formats::{self, Layout};
use tern_display::{ColorEncoding, ColorRange};

/// A software decoder's pixel format as Tern sorts it (csrc/ffshim.c `tern_ff_pix_kind`
/// gives the code).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixFmt {
    Yuv420p,
    Yuv422p,
    Yuv444p,
    Nv12,
    Nv16,
    P010,
    Yuv420p10,
    Yuv420p12,
    /// Anything else, with the largest component's bit depth, and whether it is RGB.
    Other {
        depth: u8,
        rgb: bool,
    },
}

impl PixFmt {
    /// From the shim's code (`TERN_PIX_*` in csrc/ffshim.c): 1 to 8 the formats above, 0
    /// anything else.
    pub fn from_code(code: i32, depth: i32, rgb: bool) -> PixFmt {
        match code {
            1 => PixFmt::Yuv420p,
            2 => PixFmt::Yuv422p,
            3 => PixFmt::Yuv444p,
            4 => PixFmt::Nv12,
            5 => PixFmt::Nv16,
            6 => PixFmt::P010,
            7 => PixFmt::Yuv420p10,
            8 => PixFmt::Yuv420p12,
            _ => PixFmt::Other {
                depth: depth.clamp(1, 16) as u8,
                rgb,
            },
        }
    }

    /// The plane format that holds this format's bytes unchanged.
    pub fn fourcc(&self) -> Option<u32> {
        Some(match self {
            PixFmt::Yuv420p => formats::YUV420,
            PixFmt::Yuv422p => formats::YUV422,
            PixFmt::Yuv444p => formats::YUV444,
            PixFmt::Nv12 => formats::NV12,
            PixFmt::Nv16 => formats::NV16,
            PixFmt::P010 => formats::P010,
            PixFmt::Yuv420p10 => formats::S010,
            PixFmt::Yuv420p12 => formats::S012,
            PixFmt::Other { .. } => return None,
        })
    }

    pub fn depth(&self) -> u8 {
        match self {
            PixFmt::P010 | PixFmt::Yuv420p10 => 10,
            PixFmt::Yuv420p12 => 12,
            PixFmt::Other { depth, .. } => *depth,
            _ => 8,
        }
    }
}

/// What libswscale converts into (csrc/ffshim.c maps it to FFmpeg's format).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// `yuv420p`, shown as `YUV420`.
    Yuv420p,
    /// `yuv420p10le`, shown as `S010`.
    Yuv420p10,
}

impl Target {
    pub fn code(&self) -> i32 {
        match self {
            Target::Yuv420p => 1,
            Target::Yuv420p10 => 7,
        }
    }

    /// The plane format libswscale's output is shown as.
    pub fn fourcc(&self) -> u32 {
        match self {
            Target::Yuv420p => formats::YUV420,
            Target::Yuv420p10 => formats::S010,
        }
    }

    /// Whether `layout` is exactly the buffer libswscale writes for a `width` x `height`
    /// picture of this target, and `dst_len` bytes hold it: three planes, the target's
    /// format, its pitches and rows (`formats::layout`'s). What `ff::Scaler::convert`
    /// requires before libswscale writes.
    pub fn takes(&self, width: u32, height: u32, layout: &Layout, dst_len: usize) -> bool {
        formats::layout(self.fourcc(), width, height).is_some_and(|l| {
            l == *layout && l.planes == 3 && u64::try_from(dst_len).is_ok_and(|n| n >= l.size)
        })
    }
}

/// How a software frame reaches the plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePath {
    /// Copied as it is, plane by plane, into a buffer of this format.
    Copy { fourcc: u32 },
    /// Converted by libswscale, written straight into a buffer of this format.
    Convert { target: Target, fourcc: u32 },
    /// The plane takes none of the formats (not on a Pi 5).
    Unsupported,
}

impl fmt::Display for FramePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FramePath::Copy { fourcc } => {
                write!(f, "copied as {}", formats::fourcc_name(*fourcc))
            }
            FramePath::Convert { fourcc, .. } => write!(
                f,
                "converted by libswscale to {}",
                formats::fourcc_name(*fourcc)
            ),
            FramePath::Unsupported => f.write_str("no plane format for it"),
        }
    }
}

/// The path for `fmt` on a plane that takes the formats `takes` says (LINEAR).
pub fn frame_path(fmt: PixFmt, takes: impl Fn(u32) -> bool) -> FramePath {
    if let Some(fourcc) = fmt.fourcc().filter(|&f| takes(f)) {
        return FramePath::Copy { fourcc };
    }
    if fmt.depth() > 8 && takes(formats::S010) {
        return FramePath::Convert {
            target: Target::Yuv420p10,
            fourcc: formats::S010,
        };
    }
    if takes(formats::YUV420) {
        return FramePath::Convert {
            target: Target::Yuv420p,
            fourcc: formats::YUV420,
        };
    }
    FramePath::Unsupported
}

/// A stream's matrix tag (`AVColorSpace`), as far as the plane cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
    /// Untagged, or a matrix the plane has no setting for.
    Unspecified,
}

/// What the frame says about its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorTags {
    pub matrix: Matrix,
    /// `color_range` is JPEG, or the format is one of the `yuvj` ones.
    pub full_range: bool,
    /// The transfer is PQ or HLG.
    pub hdr: bool,
}

/// The plane's `COLOR_ENCODING` and `COLOR_RANGE` for a `width` x `height` frame of
/// `depth` bits. An untagged matrix: BT.2020 for HDR, and for UHD (wider than 2560 or over
/// 1440 lines: 3840x1600 scope is UHD, 2560x1440 is not) above 8 bits; BT.709 for HD (1280
/// wide or more, or over 576 lines) and 8-bit UHD; BT.601 for SD (576 lines or fewer and
/// under 1280 wide: PAL, NTSC, anamorphic and half-width SD).
pub fn color(tags: ColorTags, width: u32, height: u32, depth: u8) -> (ColorEncoding, ColorRange) {
    let encoding = match tags.matrix {
        Matrix::Bt601 => ColorEncoding::Bt601,
        Matrix::Bt709 => ColorEncoding::Bt709,
        Matrix::Bt2020 => ColorEncoding::Bt2020,
        Matrix::Unspecified => {
            let uhd = width > 2560 || height > 1440;
            if tags.hdr || (uhd && depth > 8) {
                ColorEncoding::Bt2020
            } else if width >= 1280 || height > 576 {
                ColorEncoding::Bt709
            } else {
                ColorEncoding::Bt601
            }
        }
    };
    let range = if tags.full_range {
        ColorRange::Full
    } else {
        ColorRange::Limited
    };
    (encoding, range)
}

/// The colour of a frame libswscale converted from `fmt`: RGB comes out as BT.601 limited
/// (swscale's default matrix), a `yuvj` format's full range as limited (swscale scales it),
/// anything else keeps its tags.
pub fn converted_color(
    fmt: PixFmt,
    jpeg_format: bool,
    tags: ColorTags,
    width: u32,
    height: u32,
) -> (ColorEncoding, ColorRange) {
    if let PixFmt::Other { rgb: true, .. } = fmt {
        return (ColorEncoding::Bt601, ColorRange::Limited);
    }
    let tags = ColorTags {
        full_range: tags.full_range && !jpeg_format,
        ..tags
    };
    color(tags, width, height, fmt.depth())
}

/// One plane of a decoded frame: its bytes from the first row's start to the last row's
/// end, and the distance between rows.
#[derive(Clone, Copy, Debug)]
pub struct SrcPlane<'a> {
    pub data: &'a [u8],
    pub stride: usize,
}

/// Copies a frame's planes into a buffer of `layout`, row by row (the strides differ).
/// Checks every size first: a frame that doesn't match its layout is an error, not a
/// panic.
pub fn copy_frame(src: &[SrcPlane<'_>], layout: &Layout, dst: &mut [u8]) -> Result<(), String> {
    if src.len() < layout.planes {
        return Err(format!(
            "the frame has {} planes, {} wants {}",
            src.len(),
            formats::fourcc_name(layout.format.fourcc),
            layout.planes
        ));
    }
    for (i, s) in src.iter().take(layout.planes).enumerate() {
        let rows = layout.rows[i] as usize;
        let bytes = layout.row_bytes[i] as usize;
        let pitch = layout.pitch[i] as usize;
        let at = layout.offset[i] as usize;
        if rows == 0 {
            continue;
        }
        let need = (rows - 1) * s.stride + bytes;
        if s.stride < bytes || s.data.len() < need {
            return Err(format!(
                "plane {i}: {} bytes at stride {}, {rows} rows of {bytes} wanted",
                s.data.len(),
                s.stride
            ));
        }
        if dst.len() < at + (rows - 1) * pitch + bytes {
            return Err(format!("plane {i}: the buffer is too small"));
        }
        for r in 0..rows {
            let from = r * s.stride;
            let to = at + r * pitch;
            dst[to..to + bytes].copy_from_slice(&s.data[from..from + bytes]);
        }
    }
    Ok(())
}

/// The rate frames come at after `bwdif` in send-field mode: twice the frame rate (25i is
/// shown at 50, 29.97i at 59.94). A declared rate above 30.5 is taken as the field rate
/// already (a transport stream's `r_frame_rate` for 1080i), and kept.
pub fn field_rate(rate: FrameRate) -> FrameRate {
    if !rate.is_known() || rate.fps() > 30.5 {
        return rate;
    }
    if rate.num <= u32::MAX / 2 {
        FrameRate::new(rate.num * 2, rate.den)
    } else {
        FrameRate::new(rate.num, (rate.den / 2).max(1))
    }
}

/// How much work a software decoder skips to catch up with the clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum CatchUp {
    /// Everything decoded.
    #[default]
    Off,
    /// No loop filter on frames nothing refers to (`skip_loop_filter` `nonref`).
    LoopFilter,
    /// Frames nothing refers to not decoded (`skip_frame` `nonref`, the loop filter too).
    NonRef,
    /// Key frames only (`skip_frame` `nonkey`), until one is on time.
    KeyOnly,
}

impl fmt::Display for CatchUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CatchUp::Off => "off",
            CatchUp::LoopFilter => "loop filter skipped on non-reference frames",
            CatchUp::NonRef => "non-reference frames skipped",
            CatchUp::KeyOnly => "key frames only",
        })
    }
}

/// What to do with a decoded frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Behind the clock: drop it rather than queue it.
    pub drop: bool,
    /// Behind the clock but let through: nothing was queued for [`SHOW_LATE_US`].
    pub late: bool,
    /// The catch-up level changed to this.
    pub change: Option<CatchUp>,
}

/// Late frames are dropped by the decoder thread, so a CPU that can't keep up shows a
/// dropped-frame count instead of drifting behind the audio. While frames keep coming late
/// the decoder skips work, one step at a time and at most one step a second: the loop
/// filter of non-reference frames, then those frames, then everything but key frames (only
/// when half a second behind). It steps back when it is ahead again: from key frames only
/// at the first frame on time, otherwise after five seconds of frames ahead of the clock.
/// A late frame still goes through when none was queued for [`SHOW_LATE_US`]: some
/// decoders have no levers (libdav1d reads `skip_frame` only when it opens, vp9 has none),
/// and dropping every frame of a stream the CPU can't keep up with would freeze the
/// picture; this way it moves a few times a second, in sync, and the rest is counted.
#[derive(Clone, Debug, Default)]
pub struct Governor {
    level: CatchUp,
    /// When the level last changed (µs on the caller's clock).
    changed_us: Option<i64>,
    /// Since when frames have come ahead of the clock.
    ahead_since: Option<i64>,
    /// Frames dropped, and frames the decoder skipped (counted from gaps in the times).
    pub dropped: u64,
    pub skipped: u64,
    /// Late frames let through so the picture moves.
    pub shown_late: u64,
    /// How often each level was reached.
    pub raised: [u32; 4],
    last_pts: Option<i64>,
    /// When a frame was last let through (µs on the caller's clock).
    passed_us: Option<i64>,
}

/// The longest the picture stands still while frames come late: a late frame is let
/// through after this long without one queued.
pub const SHOW_LATE_US: i64 = 250_000;
const STEP_US: i64 = 1_000_000;
const RELAX_US: i64 = 5_000_000;
const FAR_BEHIND_US: i64 = 500_000;

impl Governor {
    pub fn level(&self) -> CatchUp {
        self.level
    }

    /// A frame of `pts_us` decoded when the clock said `clock_us`, at `now_us` (the
    /// caller's monotonic time); `frame_us` is the frame period.
    pub fn frame(&mut self, pts_us: i64, clock_us: i64, now_us: i64, frame_us: i64) -> Verdict {
        let frame_us = frame_us.max(1000);
        // frames the decoder skipped show as gaps in the times
        if let Some(last) = self.last_pts
            && self.level >= CatchUp::NonRef
        {
            let gap = pts_us - last;
            if gap > frame_us * 3 / 2 && gap < 10_000_000 {
                self.skipped += ((gap + frame_us / 2) / frame_us - 1).max(0) as u64;
            }
        }
        self.last_pts = Some(pts_us);
        let late = clock_us - pts_us;
        let behind = late > frame_us;
        let starved = self.passed_us.is_none_or(|t| now_us - t >= SHOW_LATE_US);
        let drop = behind && !starved;
        if drop {
            self.dropped += 1;
        } else {
            self.passed_us = Some(now_us);
            if behind {
                self.shown_late += 1;
            }
        }
        let since_change = self.changed_us.map_or(i64::MAX, |t| now_us - t);
        let mut next = self.level;
        if late < -frame_us {
            let since = *self.ahead_since.get_or_insert(now_us);
            if self.level == CatchUp::KeyOnly
                || (self.level > CatchUp::Off
                    && now_us - since >= RELAX_US
                    && since_change >= RELAX_US)
            {
                next = match self.level {
                    CatchUp::KeyOnly => CatchUp::NonRef,
                    CatchUp::NonRef => CatchUp::LoopFilter,
                    _ => CatchUp::Off,
                };
            }
        } else {
            if late > 0 {
                self.ahead_since = None;
            }
            if self.level == CatchUp::KeyOnly && late <= 0 {
                next = CatchUp::NonRef;
            } else if behind && since_change >= STEP_US {
                next = match self.level {
                    CatchUp::Off => CatchUp::LoopFilter,
                    CatchUp::LoopFilter => CatchUp::NonRef,
                    CatchUp::NonRef if late > FAR_BEHIND_US => CatchUp::KeyOnly,
                    l => l,
                };
            }
        }
        let change = (next != self.level).then(|| {
            self.level = next;
            self.changed_us = Some(now_us);
            self.ahead_since = None;
            if let Some(n) = self.raised.get_mut(next as usize) {
                *n += 1;
            }
            next
        });
        Verdict {
            drop,
            late: behind && !drop,
            change,
        }
    }

    /// After a seek: everything decoded again, times start afresh (the counts stay).
    pub fn reset(&mut self) -> Option<CatchUp> {
        self.last_pts = None;
        self.passed_us = None;
        self.ahead_since = None;
        self.changed_us = None;
        (self.level != CatchUp::Off).then(|| {
            self.level = CatchUp::Off;
            CatchUp::Off
        })
    }
}

/// How long the decoder thread spent in the decoder per frame: what the Pi's journal shows
/// at the end of a file, to read the headroom from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeTimes {
    pub frames: u64,
    pub total_us: u64,
    pub worst_us: u64,
}

impl DecodeTimes {
    pub fn add(&mut self, us: u64) {
        self.frames += 1;
        self.total_us += us;
        self.worst_us = self.worst_us.max(us);
    }

    pub fn average_us(&self) -> u64 {
        self.total_us.checked_div(self.frames).unwrap_or(0)
    }

    /// "1234 frames, 8.1 ms a frame on average, worst 31.2 ms (frame period 41.7 ms: 81 %
    /// headroom)".
    pub fn summary(&self, frame_us: i64) -> String {
        let ms = |us: u64| us as f64 / 1000.0;
        let avg = self.average_us();
        let headroom = if frame_us > 0 {
            format!(
                "{:.0} % headroom",
                100.0 * (1.0 - avg as f64 / frame_us as f64)
            )
        } else {
            "no frame period".into()
        };
        format!(
            "{} frames, {:.1} ms a frame on average, worst {:.1} ms (frame period {:.1} ms: {headroom})",
            self.frames,
            ms(avg),
            ms(self.worst_us),
            frame_us as f64 / 1000.0
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(_: u32) -> bool {
        true
    }

    /// What libswscale may write into: only the exact layout of the scaler's target and size,
    /// in a buffer that holds it.
    #[test]
    fn a_scaler_writes_only_into_its_own_target_s_layout() {
        let l10 = formats::layout(formats::S010, 1921, 1081).unwrap();
        let l8 = formats::layout(formats::YUV420, 1921, 1081).unwrap();
        let n10 = l10.size as usize;
        assert!(Target::Yuv420p10.takes(1921, 1081, &l10, n10));
        assert!(Target::Yuv420p.takes(1921, 1081, &l8, l8.size as usize));
        // an 8-bit buffer for a 10-bit scaler (half the bytes a row), and the reverse
        assert!(!Target::Yuv420p10.takes(1921, 1081, &l8, n10));
        assert!(!Target::Yuv420p.takes(1921, 1081, &l10, n10));
        // another size
        assert!(!Target::Yuv420p10.takes(1920, 1080, &l10, n10));
        // a hand-made layout with the right format and narrow pitches
        let mut narrow = l10;
        narrow.pitch = [1, 1, 1];
        assert!(!Target::Yuv420p10.takes(1921, 1081, &narrow, n10));
        let mut fewer_rows = l10;
        fewer_rows.rows[1] = 1;
        assert!(!Target::Yuv420p10.takes(1921, 1081, &fewer_rows, n10));
        // a buffer shorter than the layout
        assert!(!Target::Yuv420p10.takes(1921, 1081, &l10, n10 - 1));
        // a two-plane layout is never a target's
        let nv12 = formats::layout(formats::NV12, 1920, 1080).unwrap();
        assert!(!Target::Yuv420p.takes(1920, 1080, &nv12, nv12.size as usize));
        assert_eq!(Target::Yuv420p.fourcc(), formats::YUV420);
        assert_eq!(Target::Yuv420p10.fourcc(), formats::S010);
    }

    #[test]
    fn each_format_to_its_plane_format() {
        let copy = |fmt| frame_path(fmt, all);
        assert_eq!(
            copy(PixFmt::Yuv420p),
            FramePath::Copy {
                fourcc: formats::YUV420
            }
        );
        assert_eq!(
            copy(PixFmt::Yuv420p10),
            FramePath::Copy {
                fourcc: formats::S010
            }
        );
        assert_eq!(
            copy(PixFmt::Yuv420p12),
            FramePath::Copy {
                fourcc: formats::S012
            }
        );
        assert_eq!(
            copy(PixFmt::Yuv422p),
            FramePath::Copy {
                fourcc: formats::YUV422
            }
        );
        assert_eq!(
            copy(PixFmt::Yuv444p),
            FramePath::Copy {
                fourcc: formats::YUV444
            }
        );
        assert_eq!(
            copy(PixFmt::Nv12),
            FramePath::Copy {
                fourcc: formats::NV12
            }
        );
        assert_eq!(
            copy(PixFmt::P010),
            FramePath::Copy {
                fourcc: formats::P010
            }
        );
        // 10-bit 4:2:2 and 4:4:4 have no plane format: to S010
        assert_eq!(
            copy(PixFmt::Other {
                depth: 10,
                rgb: false
            }),
            FramePath::Convert {
                target: Target::Yuv420p10,
                fourcc: formats::S010
            }
        );
        // 8-bit odd ones (4:1:1, 4:4:0, grey, RGB) to YUV420
        assert_eq!(
            copy(PixFmt::Other {
                depth: 8,
                rgb: true
            }),
            FramePath::Convert {
                target: Target::Yuv420p,
                fourcc: formats::YUV420
            }
        );
        // a plane without S010 (an older HVS): 10-bit goes down to 8
        let no_s010 = |f: u32| f != formats::S010;
        assert_eq!(
            frame_path(PixFmt::Yuv420p10, no_s010),
            FramePath::Convert {
                target: Target::Yuv420p,
                fourcc: formats::YUV420
            }
        );
        assert_eq!(
            frame_path(PixFmt::Yuv420p, |_| false),
            FramePath::Unsupported
        );
        // the shim's codes
        assert_eq!(PixFmt::from_code(7, 10, false), PixFmt::Yuv420p10);
        assert_eq!(
            PixFmt::from_code(0, 12, false),
            PixFmt::Other {
                depth: 12,
                rgb: false
            }
        );
        assert_eq!(
            PixFmt::from_code(Target::Yuv420p10.code(), 10, false).fourcc(),
            Some(formats::S010)
        );
        assert_eq!(
            PixFmt::from_code(Target::Yuv420p.code(), 8, false).fourcc(),
            Some(formats::YUV420)
        );
    }

    fn tags(matrix: Matrix, full_range: bool, hdr: bool) -> ColorTags {
        ColorTags {
            matrix,
            full_range,
            hdr,
        }
    }

    /// What tern-core says it assumes for an untagged matrix (the API's "assumed") is what
    /// the plane gets.
    #[test]
    fn the_core_s_assumed_matrix_is_the_plane_s() {
        use tern_core::colour::{ColourTags, Matrix as Tag};
        for (w, h) in [
            (3840, 2160),
            (3840, 1600),
            (2560, 1440),
            (1920, 1080),
            (1280, 720),
            (960, 540),
            (720, 576),
            (720, 480),
            (480, 360),
        ] {
            for depth in [8, 10, 12] {
                for hdr in [false, true] {
                    let (encoding, range) =
                        color(tags(Matrix::Unspecified, false, hdr), w, h, depth);
                    let assumed = ColourTags::assumed(w, h, depth, hdr);
                    let theirs = match assumed.matrix {
                        Tag::Bt2020Ncl => ColorEncoding::Bt2020,
                        Tag::Bt709 => ColorEncoding::Bt709,
                        Tag::Bt470Bg | Tag::Smpte170M => ColorEncoding::Bt601,
                        other => panic!("{other:?} is never assumed"),
                    };
                    assert_eq!(theirs, encoding, "{w}x{h} {depth}-bit hdr {hdr}");
                    assert_eq!(range, ColorRange::Limited);
                    assert_eq!(assumed.range, tern_core::colour::Range::Limited);
                }
            }
        }
    }

    #[test]
    fn colour_from_the_tags_or_the_size() {
        use ColorEncoding::*;
        use ColorRange::*;
        let u = Matrix::Unspecified;
        // tagged: as tagged, whatever the size
        assert_eq!(
            color(tags(Matrix::Bt709, false, false), 720, 576, 8),
            (Bt709, Limited)
        );
        assert_eq!(
            color(tags(Matrix::Bt601, true, false), 1920, 1080, 8),
            (Bt601, Full)
        );
        assert_eq!(
            color(tags(Matrix::Bt2020, false, true), 3840, 2160, 10),
            (Bt2020, Limited)
        );
        // untagged, by size: SD (PAL, NTSC, 704 wide, anamorphic and half-width, CIF,
        // square-pixel 16:9) is BT.601; every HD size (720p, 1080p, HDV and DVCPRO HD's
        // anamorphic 1440 and 960, scope crops) BT.709; 8-bit UHD BT.709, deeper BT.2020
        for (w, h) in [
            (720, 576),
            (720, 480),
            (720, 486),
            (704, 576),
            (704, 480),
            (768, 576),
            (1024, 576),
            (544, 576),
            (480, 576),
            (480, 480),
            (352, 288),
            (352, 240),
            (640, 480),
            (854, 480),
            (960, 540),
            (1, 1),
        ] {
            for depth in [8, 10] {
                assert_eq!(
                    color(tags(u, false, false), w, h, depth),
                    (Bt601, Limited),
                    "{w}x{h} {depth}-bit"
                );
            }
        }
        for (w, h) in [
            (1280, 720),
            (1280, 536),
            (1280, 528),
            (960, 720),
            (1280, 1080),
            (1440, 1080),
            (1920, 1080),
            (1920, 1088),
            (1920, 800),
            (1920, 816),
            (1998, 1080),
            (2048, 1080),
            (2048, 858),
            (2560, 1440),
            (2560, 1080),
            (720, 1280),
        ] {
            for depth in [8, 10] {
                assert_eq!(
                    color(tags(u, false, false), w, h, depth),
                    (Bt709, Limited),
                    "{w}x{h} {depth}-bit"
                );
            }
        }
        for (w, h) in [
            (3840, 2160),
            (3840, 1600),
            (4096, 2160),
            (4096, 1716),
            (7680, 4320),
        ] {
            assert_eq!(color(tags(u, false, false), w, h, 8), (Bt709, Limited));
            assert_eq!(color(tags(u, false, false), w, h, 10), (Bt2020, Limited));
            assert_eq!(color(tags(u, false, false), w, h, 12), (Bt2020, Limited));
        }
        // full range follows the tag at every size
        assert_eq!(color(tags(u, true, false), 3840, 2160, 8), (Bt709, Full));
        assert_eq!(color(tags(u, true, false), 720, 576, 8), (Bt601, Full));
        assert_eq!(color(tags(u, false, false), 720, 576, 8), (Bt601, Limited));
        assert_eq!(color(tags(u, false, false), 720, 480, 8), (Bt601, Limited));
        assert_eq!(color(tags(u, false, false), 1280, 720, 8), (Bt709, Limited));
        assert_eq!(
            color(tags(u, false, false), 1440, 1080, 8),
            (Bt709, Limited)
        );
        assert_eq!(color(tags(u, false, false), 1024, 768, 8), (Bt709, Limited));
        assert_eq!(
            color(tags(u, false, false), 3840, 2160, 10),
            (Bt2020, Limited)
        );
        assert_eq!(
            color(tags(u, false, false), 3840, 2160, 8),
            (Bt709, Limited)
        );
        assert_eq!(
            color(tags(u, false, true), 1920, 1080, 10),
            (Bt2020, Limited)
        );
        // converted: RGB through swscale is BT.601 limited; yuvj's range is scaled
        let rgb = PixFmt::Other {
            depth: 8,
            rgb: true,
        };
        assert_eq!(
            converted_color(rgb, false, tags(u, true, false), 1920, 1080),
            (Bt601, Limited)
        );
        let j411 = PixFmt::Other {
            depth: 8,
            rgb: false,
        };
        assert_eq!(
            converted_color(j411, true, tags(u, true, false), 720, 480),
            (Bt601, Limited)
        );
        let p422_10 = PixFmt::Other {
            depth: 10,
            rgb: false,
        };
        assert_eq!(
            converted_color(p422_10, false, tags(Matrix::Bt709, true, false), 1920, 1080),
            (Bt709, Full)
        );
    }

    /// A frame of `w` x `h` in FFmpeg's planes at `stride`s wider than the rows, each byte
    /// telling its plane, row and column.
    fn frame(layout: &Layout, strides: [usize; 3]) -> Vec<Vec<u8>> {
        (0..layout.planes)
            .map(|i| {
                let rows = layout.rows[i] as usize;
                let bytes = layout.row_bytes[i] as usize;
                let mut v = vec![0xee; (rows - 1) * strides[i] + bytes];
                for r in 0..rows {
                    for c in 0..bytes {
                        v[r * strides[i] + c] = (i * 100 + r * 7 + c) as u8;
                    }
                }
                v
            })
            .collect()
    }

    fn check_copy(fourcc: u32, w: u32, h: u32, extra: usize) {
        let l = formats::layout(fourcc, w, h).unwrap();
        let strides = [0, 1, 2].map(|i| l.row_bytes[i] as usize + extra + i);
        let planes = frame(&l, strides);
        let src: Vec<SrcPlane> = planes
            .iter()
            .enumerate()
            .map(|(i, d)| SrcPlane {
                data: d,
                stride: strides[i],
            })
            .collect();
        let mut dst = vec![0u8; l.size as usize];
        copy_frame(&src, &l, &mut dst).unwrap();
        for i in 0..l.planes {
            for r in 0..l.rows[i] as usize {
                let row = &dst[l.offset[i] as usize + r * l.pitch[i] as usize..]
                    [..l.row_bytes[i] as usize];
                for (c, &b) in row.iter().enumerate() {
                    assert_eq!(
                        b,
                        (i * 100 + r * 7 + c) as u8,
                        "{fourcc:x} plane {i} row {r} col {c}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_copy_takes_each_row_whatever_the_strides() {
        // 8-bit, strides wider than the rows, odd sizes
        check_copy(formats::YUV420, 1920, 1080, 64);
        check_copy(formats::YUV420, 719, 405, 33);
        // 10-bit: two bytes a sample, the rows twice as long
        check_copy(formats::S010, 1280, 720, 128);
        check_copy(formats::S010, 853, 481, 7);
        check_copy(formats::NV12, 1279, 719, 1);
        check_copy(formats::P010, 640, 360, 0);
        check_copy(formats::YUV422, 721, 480, 16);
        check_copy(formats::YUV444, 3, 3, 5);
    }

    #[test]
    fn a_frame_that_doesnt_fit_its_layout_is_an_error() {
        let l = formats::layout(formats::YUV420, 64, 64).unwrap();
        let y = vec![0u8; 64 * 64];
        let c = vec![0u8; 32 * 32];
        let mut dst = vec![0u8; l.size as usize];
        let ok = [
            SrcPlane {
                data: &y,
                stride: 64,
            },
            SrcPlane {
                data: &c,
                stride: 32,
            },
            SrcPlane {
                data: &c,
                stride: 32,
            },
        ];
        assert!(copy_frame(&ok, &l, &mut dst).is_ok());
        // too few planes, a short plane, a stride narrower than a row, a small buffer
        assert!(copy_frame(&ok[..2], &l, &mut dst).is_err());
        let short = [
            ok[0],
            SrcPlane {
                data: &c[..100],
                stride: 32,
            },
            ok[2],
        ];
        assert!(copy_frame(&short, &l, &mut dst).is_err());
        let narrow = [
            SrcPlane {
                data: &y,
                stride: 32,
            },
            ok[1],
            ok[2],
        ];
        assert!(copy_frame(&narrow, &l, &mut dst).is_err());
        assert!(copy_frame(&ok, &l, &mut dst[..100]).is_err());
    }

    #[test]
    fn interlaced_video_is_shown_at_field_rate() {
        assert_eq!(field_rate(FrameRate::new(25, 1)), FrameRate::new(50, 1));
        assert_eq!(
            field_rate(FrameRate::new(30000, 1001)),
            FrameRate::new(60000, 1001)
        );
        // already the field rate (a transport stream's r_frame_rate)
        assert_eq!(field_rate(FrameRate::new(50, 1)), FrameRate::new(50, 1));
        assert_eq!(
            field_rate(FrameRate::new(60000, 1001)),
            FrameRate::new(60000, 1001)
        );
        assert_eq!(field_rate(FrameRate::new(0, 1)), FrameRate::new(0, 1));
    }

    /// Frames of `frame_us` decoded `late_us` behind the clock (negative: ahead) from
    /// `start_us` on, one each period; the levels reached.
    fn run(g: &mut Governor, start_us: i64, n: i64, late_us: i64) -> Vec<CatchUp> {
        let frame = 40_000;
        let mut changes = Vec::new();
        for i in 0..n {
            let now = start_us + i * frame;
            let pts = now;
            if let Some(c) = g.frame(pts, pts + late_us, now, frame).change {
                changes.push(c);
            }
        }
        changes
    }

    #[test]
    fn a_slow_decoder_drops_late_frames_and_steps_up_one_lever_a_second() {
        let mut g = Governor::default();
        // on time: nothing
        assert!(run(&mut g, 0, 50, -80_000).is_empty());
        assert_eq!(g.dropped, 0);
        // a frame late, but less than a period: shown
        let v = g.frame(2_000_000, 2_030_000, 2_000_000, 40_000);
        assert!(!v.drop);
        // behind by 100 ms for 2.5 s: dropped, one step at once, the next a second later;
        // one late frame let through every 280 ms (the first frame 250 ms after the last)
        let changes = run(&mut g, 3_000_000, 63, 100_000);
        assert_eq!(changes, [CatchUp::LoopFilter, CatchUp::NonRef]);
        assert_eq!((g.dropped, g.shown_late), (54, 9));
        // half a second behind: key frames only
        assert_eq!(run(&mut g, 6_000_000, 30, 600_000), [CatchUp::KeyOnly]);
        // a key frame on time: back to non-reference skipping at once
        assert_eq!(run(&mut g, 8_000_000, 1, -10_000), [CatchUp::NonRef]);
        // ahead for five seconds: one step down, five seconds later the next
        assert_eq!(
            run(&mut g, 9_000_000, 260, -100_000),
            [CatchUp::LoopFilter, CatchUp::Off]
        );
        assert_eq!(g.raised, [1, 2, 2, 1]);
    }

    /// A decoder with no levers (libdav1d, vp9) that stays behind: the picture still moves
    /// every 250 ms or so, never stands still longer, and the rest is counted as dropped.
    #[test]
    fn a_decoder_that_never_catches_up_still_moves_the_picture() {
        let mut g = Governor::default();
        let f = 40_000;
        let mut last_shown = 0;
        let mut longest = 0;
        for i in 0..250 {
            let now = i * f;
            // a second behind and falling further
            let v = g.frame(now, now + 1_000_000 + i * 10_000, now, f);
            if !v.drop {
                assert!(v.late);
                longest = longest.max(now - last_shown);
                last_shown = now;
            }
        }
        assert!(
            longest <= SHOW_LATE_US + f,
            "the picture stood still {longest} µs"
        );
        assert_eq!(g.dropped + g.shown_late, 250);
        assert!((30..=40).contains(&g.shown_late), "{}", g.shown_late);
        // frames on time between late ones: each one queued restarts the wait
        let mut g = Governor::default();
        assert!(!g.frame(0, 0, 0, f).drop);
        assert!(g.frame(40_000, 200_000, 40_000, f).drop);
        assert!(!g.frame(80_000, 80_000, 80_000, f).drop);
        assert!(g.frame(120_000, 300_000, 300_000, f).drop);
        let v = g.frame(160_000, 400_000, 340_000, f);
        assert!(!v.drop && v.late);
        // a seek: the first late frame after it goes through
        g.reset();
        assert!(!g.frame(9_000_000, 9_500_000, 350_000, f).drop);
    }

    #[test]
    fn skipped_frames_count_from_the_gaps_and_a_seek_resets_the_levers() {
        let mut g = Governor::default();
        let f = 40_000;
        // raise to non-reference skipping
        run(&mut g, 0, 40, 100_000);
        assert_eq!(g.level(), CatchUp::NonRef);
        // every other frame missing (B-frames not decoded): one skipped per gap (the run's
        // last frame was at 1.56 s)
        let mut pts = 1_560_000 + 2 * f;
        for _ in 0..10 {
            g.frame(pts, pts - 2 * f, pts, f);
            pts += 2 * f;
        }
        assert_eq!(g.skipped, 10);
        assert_eq!(g.reset(), Some(CatchUp::Off));
        assert_eq!(g.level(), CatchUp::Off);
        assert_eq!(g.reset(), None);
        // after the seek a jump in the times isn't a gap
        g.frame(50_000_000, 49_000_000, 50_000_000, f);
        assert_eq!(g.skipped, 10);
    }

    #[test]
    fn decode_times_add_up() {
        let mut t = DecodeTimes::default();
        assert_eq!(t.average_us(), 0);
        for us in [8_000, 10_000, 30_000] {
            t.add(us);
        }
        assert_eq!((t.frames, t.average_us(), t.worst_us), (3, 16_000, 30_000));
        let s = t.summary(40_000);
        assert!(
            s.contains("3 frames, 16.0 ms a frame on average, worst 30.0 ms"),
            "{s}"
        );
        assert!(s.contains("60 % headroom"), "{s}");
    }
}
