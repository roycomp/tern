// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Pixel formats and modifiers (kernel `include/uapi/drm/drm_fourcc.h`; the target build checks
//! these values against the header), and the plane's `IN_FORMATS` blob.

/// A DRM fourcc from its four characters.
pub const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
}

pub const NV12: u32 = fourcc(b'N', b'V', b'1', b'2');
/// 10-bit 4:2:0, three 10-bit values in 32 bits; the Pi's HEVC decoder gives it in SAND128.
pub const P030: u32 = fourcc(b'P', b'0', b'3', b'0');
pub const ARGB8888: u32 = fourcc(b'A', b'R', b'2', b'4');
/// 8-bit 4:2:0 in three planes (Y, Cb, Cr): FFmpeg's `yuv420p`, byte for byte.
pub const YUV420: u32 = fourcc(b'Y', b'U', b'1', b'2');
/// 8-bit 4:2:2 in three planes: `yuv422p`.
pub const YUV422: u32 = fourcc(b'Y', b'U', b'1', b'6');
/// 8-bit 4:4:4 in three planes: `yuv444p`.
pub const YUV444: u32 = fourcc(b'Y', b'U', b'2', b'4');
/// 8-bit 4:2:2, Y and interleaved CbCr: `nv16`.
pub const NV16: u32 = fourcc(b'N', b'V', b'1', b'6');
/// 10-bit 4:2:0, Y and interleaved CbCr, each value in the high bits of 16: `p010le`.
pub const P010: u32 = fourcc(b'P', b'0', b'1', b'0');
/// 10-bit 4:2:0 in three planes, each value in the low bits of 16: `yuv420p10le`.
pub const S010: u32 = fourcc(b'S', b'0', b'1', b'0');
/// 12-bit 4:2:0 in three planes, low bits of 16: `yuv420p12le`.
pub const S012: u32 = fourcc(b'S', b'0', b'1', b'2');
pub const XRGB8888: u32 = fourcc(b'X', b'R', b'2', b'4');

pub const MOD_LINEAR: u64 = 0;
pub const MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;
const VENDOR_BROADCOM: u64 = 0x07;
/// `DRM_FORMAT_MOD_BROADCOM_SAND128`, parameter (column height) 0.
pub const MOD_BROADCOM_SAND128: u64 = (VENDOR_BROADCOM << 56) | 4;

/// `DRM_FORMAT_MOD_BROADCOM_SAND128_COL_HEIGHT(h)`.
pub const fn sand128_col_height(h: u64) -> u64 {
    MOD_BROADCOM_SAND128 | ((h & ((1 << 48) - 1)) << 8)
}

/// The modifier without Broadcom's parameter bits (`fourcc_mod_broadcom_mod`): the plane lists
/// SAND128 with column height 0, the decoder's frames carry their real column height.
pub const fn base_modifier(m: u64) -> u64 {
    if m >> 56 == VENDOR_BROADCOM {
        m & !(((1u64 << 48) - 1) << 8)
    } else {
        m
    }
}

/// The shape of a linear YCbCr format: its planes, bytes per sample, and how the chroma is
/// subsampled (kernel `drm_fourcc.c`'s table for these formats).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct YuvFormat {
    pub fourcc: u32,
    /// 2 (Y, then CbCr interleaved) or 3 (Y, Cb, Cr).
    pub planes: usize,
    /// 1 for 8-bit formats, 2 for the 10, 12 and 16-bit ones.
    pub bytes_per_sample: u32,
    /// Chroma subsampling as shifts: (1, 1) is 4:2:0, (1, 0) 4:2:2, (0, 0) 4:4:4.
    pub chroma_shift: (u32, u32),
}

/// The linear YCbCr formats software frames are copied into, as the Pi 5's planes take them
/// (`vc4_plane.c`, gen 6: LINEAR for all of these).
pub const fn yuv_format(fourcc: u32) -> Option<YuvFormat> {
    let (planes, bytes, shift) = match fourcc {
        YUV420 => (3, 1, (1, 1)),
        YUV422 => (3, 1, (1, 0)),
        YUV444 => (3, 1, (0, 0)),
        NV12 => (2, 1, (1, 1)),
        NV16 => (2, 1, (1, 0)),
        P010 => (2, 2, (1, 1)),
        S010 | S012 => (3, 2, (1, 1)),
        _ => return None,
    };
    Some(YuvFormat {
        fourcc,
        planes,
        bytes_per_sample: bytes,
        chroma_shift: shift,
    })
}

/// Every row of every plane starts on this many bytes: the HVS fetches in 32-byte words
/// (`vc6_upm_size`), FFmpeg's SIMD writers want 32 or 64.
pub const PITCH_ALIGN: u32 = 64;

/// Where each plane of one linear YCbCr buffer is: one buffer object holds them all, one
/// after the other, each row `pitch` bytes apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub format: YuvFormat,
    /// The picture's size in pixels (any size, odd ones included).
    pub width: u32,
    pub height: u32,
    pub planes: usize,
    pub pitch: [u32; 3],
    pub offset: [u32; 3],
    /// Rows in each plane (the chroma's rounded up).
    pub rows: [u32; 3],
    /// The bytes of picture in a row of each plane (the rest of the pitch is padding).
    pub row_bytes: [u32; 3],
    /// The buffer's size, whole pages, at least [`PITCH_ALIGN`] past the last plane.
    pub size: u64,
}

/// The layout of a `width` x `height` buffer in `fourcc`: `None` for a format that isn't
/// one of [`yuv_format`]'s, an empty size, or one past 8192 (the HVS's limit is lower).
pub fn layout(fourcc: u32, width: u32, height: u32) -> Option<Layout> {
    let f = yuv_format(fourcc)?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 {
        return None;
    }
    let mut l = Layout {
        format: f,
        width,
        height,
        planes: f.planes,
        pitch: [0; 3],
        offset: [0; 3],
        rows: [0; 3],
        row_bytes: [0; 3],
        size: 0,
    };
    let (sx, sy) = f.chroma_shift;
    let mut at: u64 = 0;
    for i in 0..f.planes {
        let (w, h) = if i == 0 {
            (width, height)
        } else {
            (width.div_ceil(1 << sx), height.div_ceil(1 << sy))
        };
        // the interleaved plane of NV12/NV16/P010 holds Cb and Cr side by side
        let samples = if i == 1 && f.planes == 2 { w * 2 } else { w };
        let row = samples * f.bytes_per_sample;
        l.row_bytes[i] = row;
        l.pitch[i] = row.div_ceil(PITCH_ALIGN) * PITCH_ALIGN;
        l.rows[i] = h;
        l.offset[i] = u32::try_from(at).ok()?;
        at += u64::from(l.pitch[i]) * u64::from(h);
    }
    // whole pages, with a row's alignment to spare past the last row (a SIMD writer may
    // round its last store up)
    l.size = (at + u64::from(PITCH_ALIGN)).div_ceil(4096) * 4096;
    Some(l)
}

/// A fourcc as text ("NV12").
pub fn fourcc_name(f: u32) -> String {
    f.to_le_bytes()
        .iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                char::from(c)
            } else {
                '?'
            }
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// A modifier as text, for the log.
pub fn modifier_name(m: u64) -> String {
    match m {
        MOD_LINEAR => "LINEAR".into(),
        MOD_INVALID => "INVALID".into(),
        _ if base_modifier(m) == MOD_BROADCOM_SAND128 => {
            format!("SAND128(col_height {})", (m >> 8) & ((1 << 48) - 1))
        }
        _ if m >> 56 == VENDOR_BROADCOM => match m & 0xff {
            1 => "VC4_T_TILED".into(),
            2 => "SAND32".into(),
            3 => "SAND64".into(),
            5 => "SAND256".into(),
            6 => "UIF".into(),
            _ => format!("BROADCOM(0x{m:016x})"),
        },
        _ => format!("0x{m:016x}"),
    }
}

/// One format of a plane and the modifiers it takes with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatModifiers {
    pub format: u32,
    pub modifiers: Vec<u64>,
}

/// Parses `struct drm_format_modifier_blob`: version, flags, count_formats, formats_offset,
/// count_modifiers, modifiers_offset (u32 each); the formats (u32); then
/// `struct drm_format_modifier { u64 formats; u32 offset; u32 pad; u64 modifier; }`, where bit
/// i of `formats` says format `offset + i` takes the modifier.
pub fn parse_in_formats(blob: &[u8]) -> Option<Vec<FormatModifiers>> {
    let u32_at = |at: usize| -> Option<u32> {
        blob.get(at..at + 4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
    };
    let u64_at = |at: usize| -> Option<u64> {
        let b = blob.get(at..at + 8)?;
        Some(u64::from_ne_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    };
    let count_formats = u32_at(8)? as usize;
    let formats_offset = u32_at(12)? as usize;
    let count_modifiers = u32_at(16)? as usize;
    let modifiers_offset = u32_at(20)? as usize;
    if count_formats > 4096 || count_modifiers > 4096 {
        return None;
    }
    let mut out: Vec<FormatModifiers> = (0..count_formats)
        .map(|i| {
            Some(FormatModifiers {
                format: u32_at(formats_offset + 4 * i)?,
                modifiers: Vec::new(),
            })
        })
        .collect::<Option<_>>()?;
    for m in 0..count_modifiers {
        let at = modifiers_offset + 24 * m;
        let mask = u64_at(at)?;
        let offset = u32_at(at + 8)? as usize;
        let modifier = u64_at(at + 16)?;
        for bit in 0..64 {
            if mask & (1 << bit) != 0
                && let Some(f) = out.get_mut(offset + bit)
            {
                f.modifiers.push(modifier);
            }
        }
    }
    Some(out)
}

/// Whether a plane's format list takes `format` with `modifier` (Broadcom parameters masked).
pub fn supports(list: &[FormatModifiers], format: u32, modifier: u64) -> bool {
    list.iter().any(|f| {
        f.format == format
            && (f.modifiers.is_empty() && modifier == MOD_LINEAR
                || f.modifiers
                    .iter()
                    .any(|&m| base_modifier(m) == base_modifier(modifier)))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An IN_FORMATS blob as vc4 builds it for gen 6, trimmed: ARGB8888, NV12, P030; LINEAR
    /// for the first two, SAND128 for NV12 and P030.
    pub fn sample_blob() -> Vec<u8> {
        let formats = [ARGB8888, NV12, P030];
        let mods: [(u64, u32, u64); 2] = [(0b011, 0, MOD_LINEAR), (0b110, 0, MOD_BROADCOM_SAND128)];
        let mut b = Vec::new();
        let header = [1u32, 0, 3, 24, 2, 24 + 12];
        for v in header {
            b.extend_from_slice(&v.to_ne_bytes());
        }
        for f in formats {
            b.extend_from_slice(&f.to_ne_bytes());
        }
        for (mask, offset, m) in mods {
            b.extend_from_slice(&mask.to_ne_bytes());
            b.extend_from_slice(&offset.to_ne_bytes());
            b.extend_from_slice(&0u32.to_ne_bytes());
            b.extend_from_slice(&m.to_ne_bytes());
        }
        b
    }

    #[test]
    fn fourccs_and_modifiers() {
        assert_eq!(NV12, 0x3231_564e);
        assert_eq!(P030, 0x3033_3050);
        assert_eq!(ARGB8888, 0x3432_5241);
        assert_eq!(fourcc_name(P030), "P030");
        // drm_fourcc.h's values (the target build checks them against the header too)
        assert_eq!(YUV420, 0x3231_5559);
        assert_eq!(S010, 0x3031_3053);
        assert_eq!(fourcc_name(S010), "S010");
        assert_eq!(fourcc_name(YUV444), "YU24");
        assert_eq!(MOD_BROADCOM_SAND128, 0x0700_0000_0000_0004);
        assert_eq!(sand128_col_height(1088), 0x0700_0000_0004_4004);
        assert_eq!(
            base_modifier(sand128_col_height(2192)),
            MOD_BROADCOM_SAND128
        );
        assert_eq!(base_modifier(MOD_LINEAR), MOD_LINEAR);
        assert_eq!(
            modifier_name(sand128_col_height(2192)),
            "SAND128(col_height 2192)"
        );
    }

    #[test]
    fn layouts_of_the_copy_formats() {
        // 1080p 8-bit 4:2:0: three planes, chroma half each way
        let l = layout(YUV420, 1920, 1080).unwrap();
        assert_eq!(l.planes, 3);
        assert_eq!(l.pitch, [1920, 960, 960]);
        assert_eq!(l.rows, [1080, 540, 540]);
        assert_eq!(l.offset, [0, 1920 * 1080, 1920 * 1080 + 960 * 540]);
        assert_eq!(l.row_bytes, [1920, 960, 960]);
        assert_eq!(l.size, (1920 * 1080 * 3 / 2 + 64u64).div_ceil(4096) * 4096);
        // odd sizes: the chroma rounds up, every pitch is a multiple of 64
        let l = layout(YUV420, 719, 405).unwrap();
        assert_eq!(l.row_bytes, [719, 360, 360]);
        assert_eq!(l.pitch, [768, 384, 384]);
        assert_eq!(l.rows, [405, 203, 203]);
        assert!(l.pitch.iter().all(|p| p % PITCH_ALIGN == 0));
        assert!(l.offset.iter().all(|o| o % PITCH_ALIGN == 0));
        // 10-bit: two bytes a sample
        let l = layout(S010, 3840, 2160).unwrap();
        assert_eq!(l.pitch, [7680, 3840, 3840]);
        // exactly 6075 pages of picture, so one more for the slack
        assert_eq!(l.size, 3840 * 2160 * 3 + 4096);
        // interleaved chroma: Cb and Cr side by side, full width in bytes
        let l = layout(NV12, 1279, 719).unwrap();
        assert_eq!(l.planes, 2);
        assert_eq!(l.row_bytes[..2], [1279, 1280]);
        assert_eq!(l.rows[..2], [719, 360]);
        let l = layout(P010, 1920, 1080).unwrap();
        assert_eq!(l.row_bytes[..2], [3840, 3840]);
        // 4:2:2 halves the width only, 4:4:4 nothing
        let l = layout(YUV422, 1921, 1080).unwrap();
        assert_eq!((l.row_bytes[1], l.rows[1]), (961, 1080));
        let l = layout(YUV444, 720, 576).unwrap();
        assert_eq!((l.row_bytes[2], l.rows[2]), (720, 576));
        // not a copy format, or no picture
        assert_eq!(layout(P030, 1920, 1080), None);
        assert_eq!(layout(ARGB8888, 1920, 1080), None);
        assert_eq!(layout(YUV420, 0, 1080), None);
        assert_eq!(layout(YUV420, 16384, 1080), None);
    }

    #[test]
    fn in_formats_blob() {
        let list = parse_in_formats(&sample_blob()).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].modifiers, vec![MOD_LINEAR]);
        assert_eq!(list[1].modifiers, vec![MOD_LINEAR, MOD_BROADCOM_SAND128]);
        assert_eq!(list[2].modifiers, vec![MOD_BROADCOM_SAND128]);
        // the decoder's frames carry a column height; the plane lists height 0
        assert!(supports(&list, P030, sand128_col_height(2192)));
        assert!(supports(&list, NV12, sand128_col_height(1088)));
        assert!(!supports(&list, P030, MOD_LINEAR));
        assert!(supports(&list, ARGB8888, MOD_LINEAR));
        assert!(!supports(&list, XRGB8888, MOD_LINEAR));
        // cut short: no panic, no list
        assert_eq!(parse_in_formats(&sample_blob()[..30]), None);
        assert_eq!(parse_in_formats(&[]), None);
    }
}
