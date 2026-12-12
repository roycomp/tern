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
