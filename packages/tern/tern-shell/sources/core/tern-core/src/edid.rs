// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The little of the sink's EDID that playback needs: its name, whether it takes HDR (the
//! CTA-861 HDR static metadata block, which the kernel parses but doesn't export), its deep
//! colour and YCbCr support (for the log), and its audio formats.

use crate::iec61937::Sad;

/// The sink's HDR static metadata capabilities (CTA-861.3 data block, extended tag 6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SinkHdr {
    pub sdr: bool,
    pub hdr_gamma: bool,
    /// SMPTE ST 2084 (HDR10).
    pub pq: bool,
    /// ARIB STD-B67.
    pub hlg: bool,
    /// Static metadata type 1, the one the infoframe carries.
    pub static_type1: bool,
    /// The desired content luminance codes as the block lists them, when present.
    pub max_luminance_code: Option<u8>,
    pub max_fall_code: Option<u8>,
    pub min_luminance_code: Option<u8>,
}

/// What [`parse`] finds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edid {
    pub manufacturer: String,
    pub monitor_name: Option<String>,
    pub hdr: Option<SinkHdr>,
    /// HDMI VSDB deep colour: 30 and 36 bits per pixel.
    pub deep_color_30: bool,
    pub deep_color_36: bool,
    pub ycbcr444: bool,
    pub ycbcr422: bool,
    /// The short audio descriptors of the CTA audio data blocks.
    pub sads: Vec<Sad>,
    /// The physical address from the HDMI VSDB (a.b.c.d), for the log.
    pub physical_address: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EdidError {
    TooShort,
    BadHeader,
}

impl std::fmt::Display for EdidError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EdidError::TooShort => f.write_str("EDID shorter than one block"),
            EdidError::BadHeader => f.write_str("EDID header is wrong"),
        }
    }
}

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];

/// Parses an EDID (base block and extensions, as the connector's `EDID` blob holds it).
/// Extension blocks that are cut short or aren't CTA-861 are skipped.
pub fn parse(edid: &[u8]) -> Result<Edid, EdidError> {
    if edid.len() < 128 {
        return Err(EdidError::TooShort);
    }
    if edid[..8] != HEADER {
        return Err(EdidError::BadHeader);
    }
    let mut out = Edid::default();
    let m = u16::from_be_bytes([edid[8], edid[9]]);
    out.manufacturer = [(m >> 10) & 0x1f, (m >> 5) & 0x1f, m & 0x1f]
        .iter()
        .map(|&c| {
            if (1..=26).contains(&c) {
                char::from(b'@' + c as u8)
            } else {
                '?'
            }
        })
        .collect();
    for d in 0..4 {
        let at = 54 + d * 18;
        let desc = &edid[at..at + 18];
        if desc[0] == 0 && desc[1] == 0 && desc[3] == 0xfc {
            let name: String = desc[5..18]
                .iter()
                .take_while(|&&c| c != 0x0a && c != 0)
                .map(|&c| {
                    if c.is_ascii_graphic() || c == b' ' {
                        char::from(c)
                    } else {
                        '?'
                    }
                })
                .collect();
            out.monitor_name = Some(name.trim_end().to_string());
        }
    }
    let extensions = usize::from(edid[126]);
    for e in 1..=extensions {
        let Some(block) = edid.get(e * 128..(e + 1) * 128) else {
            break;
        };
        if block[0] == 0x02 {
            parse_cta(block, &mut out);
        }
    }
    Ok(out)
}

fn parse_cta(block: &[u8], out: &mut Edid) {
    let dtd_offset = usize::from(block[2]);
    if block[1] >= 2 {
        out.ycbcr444 |= block[3] & 0x20 != 0;
        out.ycbcr422 |= block[3] & 0x10 != 0;
    }
    if !(4..=127).contains(&dtd_offset) {
        return;
    }
    let mut at = 4;
    while at < dtd_offset {
        let tag = block[at] >> 5;
        let len = usize::from(block[at] & 0x1f);
        let Some(payload) = block.get(at + 1..at + 1 + len) else {
            break;
        };
        if at + 1 + len > dtd_offset {
            break;
        }
        match tag {
            1 => {
                for sad in payload.as_chunks::<3>().0 {
                    out.sads.push(Sad::from_bytes(*sad));
                }
            }
            3 if payload.len() >= 5 && payload[..3] == [0x03, 0x0c, 0x00] => {
                out.physical_address = Some(u16::from_be_bytes([payload[3], payload[4]]));
                if let Some(&flags) = payload.get(5) {
                    out.deep_color_30 = flags & 0x10 != 0;
                    out.deep_color_36 = flags & 0x20 != 0;
                }
            }
            7 if payload.len() >= 3 && payload[0] == 6 => {
                let eotf = payload[1];
                out.hdr = Some(SinkHdr {
                    sdr: eotf & 0x01 != 0,
                    hdr_gamma: eotf & 0x02 != 0,
                    pq: eotf & 0x04 != 0,
                    hlg: eotf & 0x08 != 0,
                    static_type1: payload[2] & 0x01 != 0,
                    max_luminance_code: payload.get(3).copied(),
                    max_fall_code: payload.get(4).copied(),
                    min_luminance_code: payload.get(5).copied(),
                });
            }
            _ => {}
        }
        at += 1 + len;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small EDID: base block with a name descriptor, one CTA block with an audio block
    /// (AC3, E-AC3, MAT), the HDMI VSDB (deep colour 30 and 36) and the HDR static block
    /// (SDR, PQ, HLG, type 1). Checksums are not checked by the parser and are left 0.
    pub fn sample_edid() -> Vec<u8> {
        let mut e = vec![0u8; 256];
        e[..8].copy_from_slice(&HEADER);
        // manufacturer "SAM": S=19 A=1 M=13 -> 0b0_10011_00001_01101
        let m: u16 = (19 << 10) | (1 << 5) | 13;
        e[8..10].copy_from_slice(&m.to_be_bytes());
        // descriptor 2 (offset 72): monitor name
        e[72..77].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        let name = b"Test TV\n     ";
        e[77..90].copy_from_slice(name);
        e[126] = 1;
        let c = &mut e[128..256];
        c[0] = 0x02;
        c[1] = 3;
        c[3] = 0x30 | 0x40; // YCbCr 4:4:4 and 4:2:2, basic audio
        let mut at = 4;
        let mut put = |bytes: &[u8]| {
            c[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        // audio: AC3 6ch 32/44.1/48, E-AC3 8ch 44.1/48 (byte 3: JOC), MAT 8ch 48/96/192
        put(&[
            (1 << 5) | 9,
            0x15,
            0x07,
            0x50,
            0x57,
            0x06,
            0x01,
            0x67,
            0x54,
            0x01,
        ]);
        // HDMI VSDB: OUI 00-0C-03, PA 1.0.0.0, flags DC_36bit | DC_30bit, max TMDS
        put(&[(3 << 5) | 7, 0x03, 0x0c, 0x00, 0x10, 0x00, 0x30, 0x78]);
        // HDR static metadata: extended tag 6, EOTF SDR|PQ|HLG, type 1, 3 luminance codes
        put(&[(7 << 5) | 6, 0x06, 0x0d, 0x01, 0x78, 0x5a, 0x10]);
        c[2] = at as u8;
        e
    }

    #[test]
    fn finds_name_hdr_deep_colour_and_audio() {
        let e = parse(&sample_edid()).unwrap();
        assert_eq!(e.manufacturer, "SAM");
        assert_eq!(e.monitor_name.as_deref(), Some("Test TV"));
        let hdr = e.hdr.unwrap();
        assert!(hdr.sdr && hdr.pq && hdr.hlg && hdr.static_type1 && !hdr.hdr_gamma);
        assert_eq!(hdr.max_luminance_code, Some(0x78));
        assert!(e.deep_color_30 && e.deep_color_36);
        assert!(e.ycbcr444 && e.ycbcr422);
        assert_eq!(e.physical_address, Some(0x1000));
        let codes: Vec<u8> = e.sads.iter().map(|s| s.format_code).collect();
        assert_eq!(codes, vec![2, 10, 12]);
        assert_eq!(e.sads[2].max_channels, 8);
    }

    #[test]
    fn no_cta_block_means_no_hdr() {
        let mut e = sample_edid();
        e.truncate(128);
        e[126] = 1; // says one extension, but it is missing
        let p = parse(&e).unwrap();
        assert!(p.hdr.is_none() && p.sads.is_empty());
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse(&[0u8; 10]), Err(EdidError::TooShort));
        assert_eq!(parse(&[1u8; 128]), Err(EdidError::BadHeader));
        // a data block length running past the DTD offset stops the walk, without a panic
        let mut e = sample_edid();
        e[128 + 4] = (1 << 5) | 31;
        let p = parse(&e).unwrap();
        assert!(p.sads.is_empty());
    }
}
