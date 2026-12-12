// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! HDR signalling: the connector's `HDR_OUTPUT_METADATA` blob from the stream's mastering
//! display and content light data.
//!
//! The blob is `struct hdr_output_metadata` (kernel `include/uapi/drm/drm_mode.h`): a u32
//! metadata type and the CTA-861.3 static metadata infoframe, 30 bytes of fields padded to 32
//! by the struct's alignment. The kernel refuses any other size.

use crate::status::Dynamic;

/// `sizeof(struct hdr_output_metadata)` on every Linux ABI.
pub const HDR_OUTPUT_METADATA_SIZE: usize = 32;

/// A fraction as FFmpeg's `AVRational` carries it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rational {
    pub num: i32,
    pub den: i32,
}

impl Rational {
    pub const fn new(num: i32, den: i32) -> Self {
        Self { num, den }
    }

    /// `round(num / den * scale)`, clamped to a u16; 0 for a zero or negative denominator or a
    /// negative value, the CTA-861.3 "unknown".
    fn scaled_u16(&self, scale: i64) -> u16 {
        if self.den <= 0 || self.num <= 0 {
            return 0;
        }
        let num = i64::from(self.num) * scale;
        let den = i64::from(self.den);
        ((2 * num + den) / (2 * den)).clamp(0, i64::from(u16::MAX)) as u16
    }
}

/// The mastering display, as `AVMasteringDisplayMetadata` holds it: primaries in R, G, B order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MasteringDisplay {
    /// x, y of red, green and blue.
    pub primaries: [[Rational; 2]; 3],
    pub white_point: [Rational; 2],
    /// cd/m².
    pub min_luminance: Rational,
    pub max_luminance: Rational,
    pub has_primaries: bool,
    pub has_luminance: bool,
}

/// Content light level, as `AVContentLightMetadata` holds it (cd/m²).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentLight {
    pub max_cll: u32,
    pub max_fall: u32,
}

/// The infoframe's EOTF field (CTA-861.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Eotf {
    Sdr = 0,
    HdrGamma = 1,
    Pq = 2,
    Hlg = 3,
}

/// The static metadata sent to the TV, in the infoframe's units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdrMetadata {
    pub eotf: Eotf,
    /// x, y of the display primaries, R, G, B, in units of 0.00002.
    pub primaries: [(u16, u16); 3],
    pub white_point: (u16, u16),
    /// cd/m².
    pub max_mastering_luminance: u16,
    /// units of 0.0001 cd/m².
    pub min_mastering_luminance: u16,
    pub max_cll: u16,
    pub max_fall: u16,
}

impl HdrMetadata {
    /// The metadata for content of the given dynamic; `None` for SDR, which sends no infoframe
    /// at all (the property is set to 0). Missing data is sent as zeros ("unknown").
    pub fn new(
        dynamic: Dynamic,
        mastering: Option<&MasteringDisplay>,
        light: Option<&ContentLight>,
    ) -> Option<Self> {
        let eotf = match dynamic {
            Dynamic::Sdr => return None,
            Dynamic::Hdr10 => Eotf::Pq,
            Dynamic::Hlg => Eotf::Hlg,
        };
        let mut md = HdrMetadata {
            eotf,
            primaries: [(0, 0); 3],
            white_point: (0, 0),
            max_mastering_luminance: 0,
            min_mastering_luminance: 0,
            max_cll: 0,
            max_fall: 0,
        };
        if let Some(m) = mastering {
            if m.has_primaries {
                for (out, p) in md.primaries.iter_mut().zip(m.primaries.iter()) {
                    *out = (p[0].scaled_u16(50_000), p[1].scaled_u16(50_000));
                }
                md.white_point = (
                    m.white_point[0].scaled_u16(50_000),
                    m.white_point[1].scaled_u16(50_000),
                );
            }
            if m.has_luminance {
                md.max_mastering_luminance = m.max_luminance.scaled_u16(1);
                md.min_mastering_luminance = m.min_luminance.scaled_u16(10_000);
            }
        }
        if let Some(l) = light {
            md.max_cll = l.max_cll.min(u32::from(u16::MAX)) as u16;
            md.max_fall = l.max_fall.min(u32::from(u16::MAX)) as u16;
        }
        Some(md)
    }

    /// The bytes of `struct hdr_output_metadata` (little-endian, as on the Pi):
    /// 0..4 metadata_type 0 (static metadata type 1); 4 eotf; 5 descriptor id 0; 6..18 the
    /// primaries' x, y; 18..22 the white point; 22 max and 24 min mastering luminance; 26
    /// MaxCLL; 28 MaxFALL; 30..32 padding.
    pub fn to_blob(&self) -> [u8; HDR_OUTPUT_METADATA_SIZE] {
        let mut b = [0u8; HDR_OUTPUT_METADATA_SIZE];
        b[4] = self.eotf as u8;
        b[5] = 0;
        let mut at = 6;
        let mut put = |v: u16| {
            b[at..at + 2].copy_from_slice(&v.to_le_bytes());
            at += 2;
        };
        for (x, y) in self.primaries {
            put(x);
            put(y);
        }
        put(self.white_point.0);
        put(self.white_point.1);
        put(self.max_mastering_luminance);
        put(self.min_mastering_luminance);
        put(self.max_cll);
        put(self.max_fall);
        b
    }
}

impl std::fmt::Display for HdrMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "eotf {:?}, primaries R{:?} G{:?} B{:?} W{:?}, mastering {}..{} (0.0001) cd/m², MaxCLL {}, MaxFALL {}",
            self.eotf,
            self.primaries[0],
            self.primaries[1],
            self.primaries[2],
            self.white_point,
            self.min_mastering_luminance,
            self.max_mastering_luminance,
            self.max_cll,
            self.max_fall
        )
    }
}

/// What the stream's colour tags say about its dynamic range. `trc_pq`/`trc_hlg` are whether
/// the transfer characteristic is SMPTE ST 2084 or ARIB STD-B67.
pub fn dynamic_from_transfer(trc_pq: bool, trc_hlg: bool) -> Dynamic {
    if trc_pq {
        Dynamic::Hdr10
    } else if trc_hlg {
        Dynamic::Hlg
    } else {
        Dynamic::Sdr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A typical UHD Blu-ray HDR10 stream as FFmpeg reports it: P3-D65 mastering display in
    /// BT.2020 coordinates units of 0.00002 over 50000, luminance in 0.0001 over 10000.
    fn p3_mastering() -> MasteringDisplay {
        MasteringDisplay {
            primaries: [
                [Rational::new(34000, 50000), Rational::new(16000, 50000)], // R 0.680 0.320
                [Rational::new(13250, 50000), Rational::new(34500, 50000)], // G 0.265 0.690
                [Rational::new(7500, 50000), Rational::new(3000, 50000)],   // B 0.150 0.060
            ],
            white_point: [Rational::new(15635, 50000), Rational::new(16450, 50000)],
            min_luminance: Rational::new(50, 10000), // 0.005 cd/m²
            max_luminance: Rational::new(10_000_000, 10000), // 1000 cd/m²
            has_primaries: true,
            has_luminance: true,
        }
    }

    #[test]
    fn hdr10_blob_byte_for_byte() {
        let md = HdrMetadata::new(
            Dynamic::Hdr10,
            Some(&p3_mastering()),
            Some(&ContentLight {
                max_cll: 1000,
                max_fall: 400,
            }),
        )
        .unwrap();
        assert_eq!(md.primaries, [(34000, 16000), (13250, 34500), (7500, 3000)]);
        assert_eq!(md.white_point, (15635, 16450));
        assert_eq!(md.max_mastering_luminance, 1000);
        assert_eq!(md.min_mastering_luminance, 50);
        let expect: [u8; 32] = [
            0, 0, 0, 0, // metadata_type
            2, 0, // eotf PQ, descriptor 0
            0xd0, 0x84, 0x80, 0x3e, // R 34000 16000
            0xc2, 0x33, 0xc4, 0x86, // G 13250 34500
            0x4c, 0x1d, 0xb8, 0x0b, // B 7500 3000
            0x13, 0x3d, 0x42, 0x40, // W 15635 16450
            0xe8, 0x03, 0x32, 0x00, // 1000 cd/m², 0.0050 cd/m²
            0xe8, 0x03, 0x90, 0x01, // MaxCLL 1000, MaxFALL 400
            0, 0, // padding
        ];
        assert_eq!(md.to_blob(), expect);
    }

    #[test]
    fn rounding_and_other_denominators() {
        // the same values given as decimals over other denominators round to the same units
        let m = MasteringDisplay {
            primaries: [
                [Rational::new(708, 1000), Rational::new(292, 1000)],
                [Rational::new(170, 1000), Rational::new(797, 1000)],
                [Rational::new(131, 1000), Rational::new(46, 1000)],
            ],
            white_point: [Rational::new(3127, 10000), Rational::new(3290, 10000)],
            min_luminance: Rational::new(1, 10000),
            max_luminance: Rational::new(40005, 10),
            has_primaries: true,
            has_luminance: true,
        };
        let md = HdrMetadata::new(Dynamic::Hdr10, Some(&m), None).unwrap();
        assert_eq!(md.primaries, [(35400, 14600), (8500, 39850), (6550, 2300)]);
        assert_eq!(md.white_point, (15635, 16450));
        assert_eq!(md.max_mastering_luminance, 4001); // 4000.5 rounds up
        assert_eq!(md.min_mastering_luminance, 1);
        assert_eq!((md.max_cll, md.max_fall), (0, 0));
    }

    #[test]
    fn missing_or_flagged_off_data_is_zero() {
        let mut m = p3_mastering();
        m.has_primaries = false;
        m.has_luminance = false;
        let md = HdrMetadata::new(Dynamic::Hdr10, Some(&m), None).unwrap();
        let b = md.to_blob();
        assert_eq!(b[4], 2);
        assert!(b[6..].iter().all(|&x| x == 0));
        let md = HdrMetadata::new(Dynamic::Hdr10, None, None).unwrap();
        assert_eq!(md.to_blob()[6..], [0u8; 26]);
        // a zero denominator is "unknown", not a division by zero
        assert_eq!(Rational::new(5, 0).scaled_u16(50_000), 0);
        assert_eq!(Rational::new(-5, 1).scaled_u16(1), 0);
        // out of range values clamp
        assert_eq!(Rational::new(20, 1).scaled_u16(50_000), u16::MAX);
        let l = ContentLight {
            max_cll: 100_000,
            max_fall: 70_000,
        };
        let md = HdrMetadata::new(Dynamic::Hdr10, None, Some(&l)).unwrap();
        assert_eq!((md.max_cll, md.max_fall), (u16::MAX, u16::MAX));
    }

    #[test]
    fn hlg_and_sdr() {
        let md = HdrMetadata::new(Dynamic::Hlg, None, None).unwrap();
        assert_eq!(md.to_blob()[4], 3);
        assert!(HdrMetadata::new(Dynamic::Sdr, Some(&p3_mastering()), None).is_none());
        assert_eq!(dynamic_from_transfer(true, false), Dynamic::Hdr10);
        assert_eq!(dynamic_from_transfer(false, true), Dynamic::Hlg);
        assert_eq!(dynamic_from_transfer(false, false), Dynamic::Sdr);
    }
}
