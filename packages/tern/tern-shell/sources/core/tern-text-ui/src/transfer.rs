// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI's greys on an SDR, PQ or HLG output. The display plane blends the UI over the video
//! in the output's code values, with no conversion (the HVS has none), so an sRGB UI drawn
//! into a PQ output would put its white at about 10,000 cd/m² (clipped to the TV's peak).
//! Tern's barebones UI is grey only, so the BT.709 to BT.2020 matrix is the identity and one
//! 256-entry table per transfer is exact: sRGB code value → linear → scaled so white sits at
//! the reference white of 203 cd/m² (ITU-R BT.2408) → the output's encoding.
//! (docs/logs/2026-12-12-m0-playback-recipe.md, section 4.5; the 203 cd/m² white is the same
//! as Tern's Kodi used for its GUI over PQ.)

use tern_api::playback::status::Dynamic;

/// The output's transfer characteristic, as `Display::ui_transfer()` reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Transfer {
    #[default]
    Sdr,
    /// SMPTE ST 2084 (HDR10).
    Pq,
    /// ARIB STD-B67 / BT.2100 HLG.
    Hlg,
}

impl From<Dynamic> for Transfer {
    fn from(d: Dynamic) -> Transfer {
        match d {
            Dynamic::Sdr => Transfer::Sdr,
            Dynamic::Hdr10 => Transfer::Pq,
            Dynamic::Hlg => Transfer::Hlg,
        }
    }
}

/// Reference white for graphics in HDR (ITU-R BT.2408), in cd/m².
pub const REFERENCE_WHITE: f64 = 203.0;
/// PQ's absolute peak.
const PQ_PEAK: f64 = 10_000.0;
/// HLG's nominal peak, for the inverse OOTF (BT.2100: a 1000 cd/m² display, system gamma 1.2).
const HLG_PEAK: f64 = 1_000.0;
const HLG_GAMMA: f64 = 1.2;

/// A grey level (0 to 255, as an sRGB UI would use it) to the output's code value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreyLut {
    table: [u8; 256],
}

impl GreyLut {
    pub fn new(transfer: Transfer) -> GreyLut {
        let mut table = [0u8; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let v = i as f64 / 255.0;
            let out = match transfer {
                Transfer::Sdr => v,
                Transfer::Pq => pq_oetf(srgb_eotf(v) * REFERENCE_WHITE / PQ_PEAK),
                Transfer::Hlg => {
                    let display = srgb_eotf(v) * REFERENCE_WHITE / HLG_PEAK;
                    hlg_oetf(display.powf(1.0 / HLG_GAMMA))
                }
            };
            *slot = (out * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        GreyLut { table }
    }

    pub fn map(&self, grey: u8) -> u8 {
        self.table[grey as usize]
    }
}

/// sRGB (IEC 61966-2-1) code value to linear light, both 0 to 1.
fn srgb_eotf(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light relative to 10,000 cd/m² to a PQ code value (SMPTE ST 2084 inverse EOTF).
fn pq_oetf(y: f64) -> f64 {
    const M1: f64 = 2610.0 / 16384.0;
    const M2: f64 = 2523.0 / 4096.0 * 128.0;
    const C1: f64 = 3424.0 / 4096.0;
    const C2: f64 = 2413.0 / 4096.0 * 32.0;
    const C3: f64 = 2392.0 / 4096.0 * 32.0;
    let ym = y.max(0.0).powf(M1);
    ((C1 + C2 * ym) / (1.0 + C3 * ym)).powf(M2)
}

/// Scene light (0 to 1) to an HLG code value (BT.2100 OETF).
fn hlg_oetf(e: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 1.0 - 4.0 * A;
    let c = 0.5 - A * (4.0 * A).ln();
    if e <= 1.0 / 12.0 {
        (3.0 * e.max(0.0)).sqrt()
    } else {
        A * (12.0 * e - B).ln() + c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdr_is_the_identity() {
        let lut = GreyLut::new(Transfer::Sdr);
        for v in 0..=255u8 {
            assert_eq!(lut.map(v), v);
        }
    }

    #[test]
    fn pq_white_is_203_nits() {
        let lut = GreyLut::new(Transfer::Pq);
        // PQ(203 cd/m²) = 0.5807 of full scale: code 148 of 255
        assert_eq!(lut.map(255), 148);
        assert_eq!(lut.map(0), 0);
        assert!((pq_oetf(REFERENCE_WHITE / PQ_PEAK) - 0.5807).abs() < 0.0005);
        // 100 cd/m² is 0.508 in PQ
        assert!((pq_oetf(0.01) - 0.5081).abs() < 0.0005);
    }

    #[test]
    fn hlg_white_is_75_percent() {
        let lut = GreyLut::new(Transfer::Hlg);
        // BT.2408: graphics white at 75% HLG signal
        assert_eq!(lut.map(255), 191);
        assert_eq!(lut.map(0), 0);
        assert!((hlg_oetf(1.0 / 12.0) - 0.5).abs() < 1e-9);
        assert!((hlg_oetf(1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn every_table_keeps_the_order_of_greys() {
        for t in [Transfer::Sdr, Transfer::Pq, Transfer::Hlg] {
            let lut = GreyLut::new(t);
            for v in 1..=255u8 {
                assert!(lut.map(v) >= lut.map(v - 1), "{t:?} at {v}");
            }
        }
    }

    #[test]
    fn from_the_player_status() {
        assert_eq!(Transfer::from(Dynamic::Hdr10), Transfer::Pq);
        assert_eq!(Transfer::from(Dynamic::Hlg), Transfer::Hlg);
        assert_eq!(Transfer::from(Dynamic::Sdr), Transfer::Sdr);
    }
}
