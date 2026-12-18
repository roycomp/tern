// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A file's facts for its information page (`tern_api::library::FileInfo`): what the
//! player's demuxer reads of it when it opens (the container, the streams, HDR by the
//! transfer, Dolby Vision's record, Atmos), and what only a probe looks for: the codecs'
//! profiles' names, Dolby Vision's level, DTS:X, and HDR10+ in the first frames.
//!
//! The probe ([`probe`]) is FFmpeg's, on the Pi (`cfg(tern_hw)`); a build for this machine
//! has none ([`ProbeFailure::NoProbe`]). It opens the file read-only as the player does
//! (`tern_core::readonly`), reads at most [`PROBE_PACKETS`] of the video's packets (of
//! [`PROBE_READS`] in all) and closes it; it blocks while it reads, so the caller runs it on
//! a thread of its own, at a low priority, with a timeout. HDR10+ is found in the
//! container's side data (Matroska's BlockAdditional) or in HEVC's SEI
//! ([`hevc_has_hdr10_plus`], which needs no FFmpeg and is tested here).

use std::path::Path;

use crate::backend::MediaInfo;

/// The video's packets read for HDR10+ at most (a second or two: it comes with each frame).
pub const PROBE_PACKETS: usize = 48;
/// The packets read at most, of every stream.
pub const PROBE_READS: usize = 2000;

/// What a probe found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileFacts {
    /// What the player's demuxer reads of it.
    pub media: MediaInfo,
    /// FFmpeg's name of the video's profile ("Main 10").
    pub video_profile: Option<String>,
    /// Dolby Vision's level, by its record.
    pub dovi_level: Option<u8>,
    /// HDR10+ metadata found in the video's first packets.
    pub hdr10_plus: bool,
    /// The audio streams (by index) whose profile is DTS:X's.
    pub dts_x: Vec<usize>,
}

/// Why a probe found nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The file isn't there.
    NotFound,
    /// It can't be read (permission, a read error, a share gone).
    Unreadable,
    /// FFmpeg reads no media in it.
    NotMedia,
    /// This build has no FFmpeg.
    NoProbe,
}

/// Probes the file at `path` (blocking: see the module's comment).
pub fn probe(path: &Path) -> Result<FileFacts, ProbeFailure> {
    #[cfg(tern_hw)]
    {
        crate::hw::probe_file(path)
    }
    #[cfg(not(tern_hw))]
    {
        let _ = path;
        Err(ProbeFailure::NoProbe)
    }
}

/// HEVC's prefix SEI NAL unit type.
const PREFIX_SEI: u8 = 39;
/// SEI's `user_data_registered_itu_t_t35`.
const T35: u32 = 4;
/// ITU-T T.35's start of an HDR10+ message (SMPTE ST 2094-40, its annex for HEVC): the
/// country (United States), the provider (Samsung), its code, the application (4).
const HDR10_PLUS: [u8; 6] = [0xb5, 0x00, 0x3c, 0x00, 0x01, 0x04];

/// Whether an HEVC access unit (`data`, a packet's bytes: NAL units with 4-byte lengths, as
/// Matroska and MP4 carry them, or with start codes, as a transport stream does) has an
/// HDR10+ SEI message. Anything malformed is no message.
pub fn hevc_has_hdr10_plus(data: &[u8]) -> bool {
    nal_units(data).any(|nal| {
        nal.len() > 2 && (nal[0] >> 1) & 0x3f == PREFIX_SEI && sei_has_hdr10_plus(&nal[2..])
    })
}

/// The NAL units of an access unit (with start codes when it begins with one, else with
/// 4-byte lengths); stops at the first that doesn't fit.
fn nal_units(data: &[u8]) -> Box<dyn Iterator<Item = &[u8]> + '_> {
    if data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]) {
        return Box::new(annex_b(data));
    }
    let mut rest = data;
    Box::new(std::iter::from_fn(move || {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let n = u32::from_be_bytes(*len) as usize;
        if n == 0 || n > tail.len() {
            rest = &[];
            return None;
        }
        let (nal, after) = tail.split_at(n);
        rest = after;
        Some(nal)
    }))
}

/// The NAL units between start codes.
fn annex_b(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|s| {
            // the next start code, its leading zero byte left out
            let mut e = s - 3;
            while e > 0 && data[e - 1] == 0 {
                e -= 1;
            }
            e
        })
        .chain(std::iter::once(data.len()))
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .filter(|(s, e)| s < e)
        .map(move |(s, e)| &data[s..e])
}

/// The RBSP of a NAL unit's payload: its emulation prevention bytes (0x03 after two zeros)
/// left out.
fn rbsp(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len());
    let mut zeros = 0;
    for &b in payload {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// Whether an SEI NAL unit's payload (after its header) has an HDR10+ message.
fn sei_has_hdr10_plus(payload: &[u8]) -> bool {
    let data = rbsp(payload);
    let mut i = 0;
    // each message: its type and size (each a run of 0xff and a last byte), its payload
    let read = |i: &mut usize| -> Option<u32> {
        let mut v = 0u32;
        loop {
            let b = *data.get(*i)?;
            *i += 1;
            v = v.checked_add(u32::from(b))?;
            if b != 0xff {
                return Some(v);
            }
        }
    };
    // the RBSP's trailing bits (0x80) end the messages
    while i < data.len() && data[i] != 0x80 {
        let (Some(kind), Some(size)) = (read(&mut i), read(&mut i)) else {
            return false;
        };
        let size = size as usize;
        let Some(body) = data.get(i..i + size) else {
            return false;
        };
        if kind == T35 && body.starts_with(&HDR10_PLUS) {
            return true;
        }
        i += size;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An HEVC NAL unit: its header (type, layer 0, temporal id 1) and payload.
    fn nal(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![kind << 1, 1];
        v.extend_from_slice(payload);
        v
    }

    /// An SEI message of `kind` with `body`, as an SEI NAL unit's payload ends it.
    fn sei(messages: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut v = Vec::new();
        for (kind, body) in messages {
            let mut k = *kind;
            while k >= 255 {
                v.push(0xff);
                k -= 255;
            }
            v.push(k as u8);
            let mut n = body.len();
            while n >= 255 {
                v.push(0xff);
                n -= 255;
            }
            v.push(n as u8);
            v.extend_from_slice(body);
        }
        v.push(0x80);
        v
    }

    fn hdr10_plus_body(len: usize) -> Vec<u8> {
        let mut b = HDR10_PLUS.to_vec();
        // the rest of an ST 2094-40 message, with a run that needs emulation prevention
        b.extend((0..len).map(|i| if i % 7 == 0 { 0 } else { i as u8 }));
        b
    }

    /// Lengths of 4 bytes before each NAL unit, as Matroska and MP4 have them.
    fn length_prefixed(nals: &[Vec<u8>]) -> Vec<u8> {
        nals.iter()
            .flat_map(|n| {
                let mut v = (n.len() as u32).to_be_bytes().to_vec();
                v.extend_from_slice(n);
                v
            })
            .collect()
    }

    /// Emulation prevention, as an encoder adds it.
    fn escape(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut zeros = 0;
        for &b in payload {
            if zeros >= 2 && b <= 3 {
                out.push(3);
                zeros = 0;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            out.push(b);
        }
        out
    }

    #[test]
    fn hdr10_plus_is_found_in_a_length_prefixed_access_unit() {
        let body = hdr10_plus_body(300);
        let au = length_prefixed(&[
            nal(35, &[0x10]), // AUD
            nal(
                PREFIX_SEI,
                &escape(&sei(&[(137, vec![0; 24]), (T35, body)])),
            ), // mastering, then ours
            nal(1, &[0xaf, 0, 0, 0, 1, 2]), // a slice
        ]);
        assert!(hevc_has_hdr10_plus(&au));
    }

    #[test]
    fn hdr10_plus_is_found_after_start_codes() {
        let mut au = vec![0, 0, 0, 1];
        au.extend(nal(35, &[0x10]));
        au.extend([0, 0, 1]);
        au.extend(nal(
            PREFIX_SEI,
            &escape(&sei(&[(T35, hdr10_plus_body(40))])),
        ));
        au.extend([0, 0, 0, 1]);
        au.extend(nal(1, &[0xaf, 1]));
        assert!(hevc_has_hdr10_plus(&au));
    }

    /// Other T.35 messages (Dolby's, another country's), other SEI, a suffix SEI, and
    /// broken data are not HDR10+.
    #[test]
    fn other_messages_and_broken_data_are_not_hdr10_plus() {
        let dolby = vec![0xb5, 0x00, 0x3b, 0x00, 0x00, 0x08, 0x00, 0x37];
        let other_country = vec![0x26, 0x00, 0x3c, 0x00, 0x01, 0x04];
        for body in [dolby, other_country] {
            let au = length_prefixed(&[nal(PREFIX_SEI, &sei(&[(T35, body)]))]);
            assert!(!hevc_has_hdr10_plus(&au));
        }
        let suffix = length_prefixed(&[nal(40, &sei(&[(T35, hdr10_plus_body(8))]))]);
        assert!(!hevc_has_hdr10_plus(&suffix));
        let mut cut = length_prefixed(&[nal(PREFIX_SEI, &sei(&[(T35, hdr10_plus_body(80))]))]);
        cut.truncate(40);
        assert!(!hevc_has_hdr10_plus(&cut));
        // a size past the end
        let lying = length_prefixed(&[nal(PREFIX_SEI, &[4, 0xff, 0xff, 9, 0xb5])]);
        assert!(!hevc_has_hdr10_plus(&lying));
        assert!(!hevc_has_hdr10_plus(&[]));
        assert!(!hevc_has_hdr10_plus(&[0, 0, 0, 0, 0, 0]));
    }

    /// Emulation prevention inside the header's bytes is undone before they are compared.
    #[test]
    fn emulation_prevention_is_undone() {
        assert_eq!(rbsp(&[0, 0, 3, 1, 0, 0, 3, 0, 7]), [0, 0, 1, 0, 0, 0, 7]);
        // the provider code 0x003c behind a 0x0000 run
        let mut body = vec![0, 0];
        body.extend(HDR10_PLUS);
        let mut payload = sei(&[(5, body), (T35, hdr10_plus_body(3))]);
        payload = escape(&payload);
        assert!(hevc_has_hdr10_plus(&length_prefixed(&[nal(
            PREFIX_SEI, &payload
        )])));
    }

    #[test]
    fn this_build_has_no_probe() {
        if cfg!(tern_hw) {
            return;
        }
        assert_eq!(
            probe(Path::new("/nonexistent.mkv")),
            Err(ProbeFailure::NoProbe)
        );
    }
}
