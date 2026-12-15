// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A video stream's colour tags as the file gives them, by ITU-T H.273's code points (which
//! FFmpeg's `AVColorPrimaries`, `AVColorTransferCharacteristic` and `AVColorSpace` keep, and
//! its `AVColorRange`), "unspecified" kept apart from every value; and what Tern assumes
//! where the file gives none ([`ColourTags::assumed`]), by the rule the software path uses
//! for the plane's `COLOR_ENCODING` (`tern_media::soft::color`, held to it by a test there).

/// The colour primaries (H.273 `ColourPrimaries`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Primaries {
    #[default]
    Unspecified,
    Bt709,
    /// BT.470 System M.
    Bt470M,
    /// BT.601 625-line (BT.470 System B, G).
    Bt470Bg,
    /// BT.601 525-line.
    Smpte170M,
    Smpte240M,
    /// Generic film (colour filters, illuminant C).
    Film,
    Bt2020,
    /// SMPTE ST 428-1 (CIE 1931 XYZ).
    Smpte428,
    /// DCI-P3 (SMPTE RP 431-2).
    DciP3,
    /// Display P3 (SMPTE EG 432-1).
    DisplayP3,
    /// EBU Tech. 3213-E.
    Ebu3213,
    /// A code point not named here (reserved, or newer).
    Other(u8),
}

/// The transfer characteristics (H.273 `TransferCharacteristics`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Transfer {
    #[default]
    Unspecified,
    Bt709,
    /// Gamma 2.2 (BT.470 System M).
    Bt470M,
    /// Gamma 2.8 (BT.470 System B, G).
    Bt470Bg,
    /// BT.601.
    Smpte170M,
    Smpte240M,
    Linear,
    /// Logarithmic, 100:1.
    Log100,
    /// Logarithmic, 316.22777:1.
    Log316,
    /// xvYCC.
    Iec61966_2_4,
    Bt1361,
    /// sRGB.
    Iec61966_2_1,
    Bt2020_10,
    Bt2020_12,
    /// SMPTE ST 2084: HDR10.
    Pq,
    Smpte428,
    /// ARIB STD-B67.
    Hlg,
    /// A code point not named here.
    Other(u8),
}

/// The matrix coefficients (H.273 `MatrixCoefficients`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Matrix {
    /// The identity: RGB, or XYZ.
    Rgb,
    Bt709,
    #[default]
    Unspecified,
    Fcc,
    /// BT.601 625-line.
    Bt470Bg,
    /// BT.601 525-line.
    Smpte170M,
    Smpte240M,
    YCgCo,
    Bt2020Ncl,
    Bt2020Cl,
    Smpte2085,
    ChromaDerivedNcl,
    ChromaDerivedCl,
    ICtCp,
    /// A code point not named here.
    Other(u8),
}

/// The sample range (FFmpeg's `AVColorRange`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Range {
    #[default]
    Unspecified,
    /// Limited ("MPEG", 16..235 at 8 bits).
    Limited,
    /// Full ("JPEG").
    Full,
}

/// A stream's colour tags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColourTags {
    pub primaries: Primaries,
    pub transfer: Transfer,
    pub matrix: Matrix,
    pub range: Range,
}

/// A code point as the H.273 tables number it; anything outside a byte is `u8::MAX`, no code
/// point.
fn byte(code: i32) -> u8 {
    u8::try_from(code).unwrap_or(u8::MAX)
}

impl Primaries {
    pub fn from_code(code: i32) -> Primaries {
        match byte(code) {
            1 => Primaries::Bt709,
            2 => Primaries::Unspecified,
            4 => Primaries::Bt470M,
            5 => Primaries::Bt470Bg,
            6 => Primaries::Smpte170M,
            7 => Primaries::Smpte240M,
            8 => Primaries::Film,
            9 => Primaries::Bt2020,
            10 => Primaries::Smpte428,
            11 => Primaries::DciP3,
            12 => Primaries::DisplayP3,
            22 => Primaries::Ebu3213,
            n => Primaries::Other(n),
        }
    }
}

impl Transfer {
    pub fn from_code(code: i32) -> Transfer {
        match byte(code) {
            1 => Transfer::Bt709,
            2 => Transfer::Unspecified,
            4 => Transfer::Bt470M,
            5 => Transfer::Bt470Bg,
            6 => Transfer::Smpte170M,
            7 => Transfer::Smpte240M,
            8 => Transfer::Linear,
            9 => Transfer::Log100,
            10 => Transfer::Log316,
            11 => Transfer::Iec61966_2_4,
            12 => Transfer::Bt1361,
            13 => Transfer::Iec61966_2_1,
            14 => Transfer::Bt2020_10,
            15 => Transfer::Bt2020_12,
            16 => Transfer::Pq,
            17 => Transfer::Smpte428,
            18 => Transfer::Hlg,
            n => Transfer::Other(n),
        }
    }
}

impl Matrix {
    pub fn from_code(code: i32) -> Matrix {
        match byte(code) {
            0 => Matrix::Rgb,
            1 => Matrix::Bt709,
            2 => Matrix::Unspecified,
            4 => Matrix::Fcc,
            5 => Matrix::Bt470Bg,
            6 => Matrix::Smpte170M,
            7 => Matrix::Smpte240M,
            8 => Matrix::YCgCo,
            9 => Matrix::Bt2020Ncl,
            10 => Matrix::Bt2020Cl,
            11 => Matrix::Smpte2085,
            12 => Matrix::ChromaDerivedNcl,
            13 => Matrix::ChromaDerivedCl,
            14 => Matrix::ICtCp,
            n => Matrix::Other(n),
        }
    }
}

impl Range {
    /// FFmpeg's `AVColorRange`: 1 MPEG, 2 JPEG, anything else unspecified.
    pub fn from_ffmpeg(code: i32) -> Range {
        match code {
            1 => Range::Limited,
            2 => Range::Full,
            _ => Range::Unspecified,
        }
    }
}

impl ColourTags {
    /// Each tag of these, or `assumed`'s where these leave it unspecified.
    pub fn or(self, assumed: ColourTags) -> ColourTags {
        ColourTags {
            primaries: if self.primaries == Primaries::Unspecified {
                assumed.primaries
            } else {
                self.primaries
            },
            transfer: if self.transfer == Transfer::Unspecified {
                assumed.transfer
            } else {
                self.transfer
            },
            matrix: if self.matrix == Matrix::Unspecified {
                assumed.matrix
            } else {
                self.matrix
            },
            range: if self.range == Range::Unspecified {
                assumed.range
            } else {
                self.range
            },
        }
    }

    /// The tags from FFmpeg's numbers for a stream (`AVCodecParameters`' `color_primaries`,
    /// `color_trc`, `color_space`, `color_range`).
    pub fn from_codes(primaries: i32, transfer: i32, matrix: i32, range: i32) -> ColourTags {
        ColourTags {
            primaries: Primaries::from_code(primaries),
            transfer: Transfer::from_code(transfer),
            matrix: Matrix::from_code(matrix),
            range: Range::from_ffmpeg(range),
        }
    }

    /// What Tern takes for each tag a `width` x `height` stream of `depth` bits doesn't give
    /// (each used only where the file's is unspecified): BT.2020 for HDR (`hdr`: its transfer
    /// says PQ or HLG) and for UHD (wider than 2560 or over 1440 lines) above 8 bits; BT.709
    /// for HD (1280 wide or more, or over 576 lines) and 8-bit UHD; BT.601 for SD (625-line
    /// above 480 lines, 525-line else); limited range.
    pub fn assumed(width: u32, height: u32, depth: u8, hdr: bool) -> ColourTags {
        let uhd = width > 2560 || height > 1440;
        let (primaries, transfer, matrix) = if hdr || (uhd && depth > 8) {
            let transfer = if depth > 10 {
                Transfer::Bt2020_12
            } else {
                Transfer::Bt2020_10
            };
            (Primaries::Bt2020, transfer, Matrix::Bt2020Ncl)
        } else if width >= 1280 || height > 576 {
            (Primaries::Bt709, Transfer::Bt709, Matrix::Bt709)
        } else if height > 480 {
            (Primaries::Bt470Bg, Transfer::Smpte170M, Matrix::Bt470Bg)
        } else {
            (Primaries::Smpte170M, Transfer::Smpte170M, Matrix::Smpte170M)
        };
        ColourTags {
            primaries,
            transfer,
            matrix,
            range: Range::Limited,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_s_tags_first_the_assumed_where_it_says_nothing() {
        let file = ColourTags {
            transfer: Transfer::Pq,
            ..ColourTags::default()
        };
        let t = file.or(ColourTags::assumed(3840, 2160, 10, true));
        assert_eq!(t.transfer, Transfer::Pq);
        assert_eq!(t.primaries, Primaries::Bt2020);
        assert_eq!(t.matrix, Matrix::Bt2020Ncl);
        assert_eq!(t.range, Range::Limited);
        let full = ColourTags {
            range: Range::Full,
            ..file
        };
        assert_eq!(full.or(ColourTags::default()).range, Range::Full);
    }

    #[test]
    fn tags_by_their_code_points_unspecified_apart() {
        let t = ColourTags::from_codes(9, 16, 9, 1);
        assert_eq!(
            t,
            ColourTags {
                primaries: Primaries::Bt2020,
                transfer: Transfer::Pq,
                matrix: Matrix::Bt2020Ncl,
                range: Range::Limited,
            }
        );
        assert_eq!(ColourTags::from_codes(2, 2, 2, 0), ColourTags::default());
        // reserved, newer, or no code point at all: named as such, not as unspecified
        assert_eq!(Primaries::from_code(3), Primaries::Other(3));
        assert_eq!(Transfer::from_code(0), Transfer::Other(0));
        assert_eq!(Matrix::from_code(0), Matrix::Rgb);
        assert_eq!(Matrix::from_code(-1), Matrix::Other(u8::MAX));
        assert_eq!(Transfer::from_code(18), Transfer::Hlg);
        assert_eq!(Primaries::from_code(22), Primaries::Ebu3213);
        assert_eq!(Range::from_ffmpeg(2), Range::Full);
        assert_eq!(Range::from_ffmpeg(3), Range::Unspecified);
    }

    #[test]
    fn untagged_by_size_depth_and_dynamic() {
        let m = |w, h, d, hdr| ColourTags::assumed(w, h, d, hdr).matrix;
        assert_eq!(m(3840, 2160, 10, false), Matrix::Bt2020Ncl);
        assert_eq!(m(3840, 1600, 10, false), Matrix::Bt2020Ncl, "scope UHD");
        assert_eq!(m(3840, 2160, 8, false), Matrix::Bt709);
        assert_eq!(m(2560, 1440, 10, false), Matrix::Bt709, "not UHD");
        assert_eq!(m(1920, 1080, 8, true), Matrix::Bt2020Ncl, "HDR");
        assert_eq!(m(1280, 720, 8, false), Matrix::Bt709);
        assert_eq!(m(720, 576, 8, false), Matrix::Bt470Bg);
        assert_eq!(m(720, 480, 8, false), Matrix::Smpte170M);
        assert_eq!(m(960, 540, 8, false), Matrix::Bt470Bg);
        let uhd = ColourTags::assumed(3840, 2160, 12, false);
        assert_eq!(
            (uhd.primaries, uhd.transfer, uhd.range),
            (Primaries::Bt2020, Transfer::Bt2020_12, Range::Limited)
        );
        let sd = ColourTags::assumed(720, 480, 8, false);
        assert_eq!(
            (sd.primaries, sd.transfer),
            (Primaries::Smpte170M, Transfer::Smpte170M)
        );
    }
}
