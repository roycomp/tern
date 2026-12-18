// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a library file is, read from it ([`super::LibraryRequest::FileInfo`]): plain data for
//! a title's page to word ("HEVC Main 10, 3840×2160, 23.976 fps, Dolby Vision 8.1, HDR10+";
//! "TrueHD Atmos 7.1, English"). Codec, container and profile names are FFmpeg's, as
//! identifiers; languages as the file tags them, with their ISO 639-2/T code beside.

use std::time::Duration;

use crate::playback::status::{Dynamic, Rational};
use crate::playback::tracks::{Bitstream, Layout, TrackFlags, TrackId};

/// A file as FFmpeg reads it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileInfo {
    /// The file's name (its last component, as UTF-8 with any other byte replaced).
    pub name: String,
    /// FFmpeg's name of the container ("matroska,webm", "mov,mp4,m4a,3gp,3g2,mj2").
    pub container: String,
    /// In bytes.
    pub size: u64,
    /// None when the file doesn't say.
    pub duration: Option<Duration>,
    /// The video stream playback uses (FFmpeg's best); none in a file without one.
    pub video: Option<VideoInfo>,
    /// The audio tracks, in file order.
    pub audio: Vec<AudioInfo>,
    /// The subtitle tracks in the file, in file order (not the files beside it).
    pub subtitles: Vec<SubtitleInfo>,
}

/// The video stream.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VideoInfo {
    /// FFmpeg's name of the codec ("hevc", "h264", "av1").
    pub codec: String,
    /// FFmpeg's name of the codec's profile ("Main 10", "High"); none when it has none.
    pub profile: Option<String>,
    pub width: u32,
    pub height: u32,
    /// As the file gives it; none when it doesn't.
    pub frame_rate: Option<Rational>,
    pub bit_depth: u8,
    /// The stream's own dynamic range by its transfer (PQ: HDR10; HLG; else SDR). For a
    /// Dolby Vision stream with a base layer this is the base layer's.
    pub dynamic: Dynamic,
    /// Dolby Vision, by the file's configuration record.
    pub dolby_vision: Option<DolbyVisionInfo>,
    /// HDR10+ (SMPTE ST 2094-40) metadata found in the first frames read (HEVC's SEI, or the
    /// container's); false when none was found there.
    pub hdr10_plus: bool,
    /// The mastering display's peak, in cd/m², when the file says.
    pub max_luminance: Option<u32>,
    /// MaxCLL and MaxFALL in cd/m², when the file says.
    pub max_cll: Option<u32>,
    pub max_fall: Option<u32>,
}

/// A Dolby Vision stream's configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DolbyVisionInfo {
    /// 4, 5, 7, 8, 9, 10…
    pub profile: u8,
    /// 1 to 13; none when the record doesn't say.
    pub level: Option<u8>,
    /// The base layer's compatibility id as the record has it (0 none, 1 HDR10, 2 SDR,
    /// 4 HLG, 6 Blu-ray HDR10).
    pub compatibility: u8,
    /// What the base layer plays as without Dolby Vision, by `compatibility`: none when it
    /// has no compatible base layer (profile 5).
    pub base: Option<Dynamic>,
}

impl DolbyVisionInfo {
    /// The base layer a compatibility id names.
    pub fn base_of(compatibility: u8) -> Option<Dynamic> {
        match compatibility {
            1 | 6 => Some(Dynamic::Hdr10),
            2 => Some(Dynamic::Sdr),
            4 => Some(Dynamic::Hlg),
            _ => None,
        }
    }
}

/// An audio track.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AudioInfo {
    pub id: TrackId,
    /// FFmpeg's name of the codec ("truehd", "eac3", "dts", "aac", "flac").
    pub codec: String,
    /// The bitstream it is, when it is one HDMI carries (DTS-HD MA and HRA told apart).
    pub format: Option<Bitstream>,
    /// Dolby Atmos: TrueHD's, or E-AC-3's joint object coding.
    pub atmos: bool,
    /// DTS:X (DTS-HD MA with its object extension, as FFmpeg's profile says).
    pub dts_x: bool,
    pub channels: u8,
    /// Main channels and LFE, when the file gives its layout.
    pub layout: Option<Layout>,
    /// None when the file doesn't say.
    pub rate: Option<u32>,
    /// As the file tags it ("eng", "en-US"); empty when it doesn't.
    pub language: String,
    /// Its ISO 639-2/T code; none when the tag names no language.
    pub language_code: Option<String>,
    /// The track's title; empty when none.
    pub title: String,
    pub flags: TrackFlags,
}

/// A subtitle track in the file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SubtitleInfo {
    pub id: TrackId,
    /// FFmpeg's name of the format ("subrip", "ass", "hdmv_pgs_subtitle", "dvd_subtitle").
    pub codec: String,
    /// Pictures (PGS, VobSub, DVB), not text.
    pub pictures: bool,
    pub language: String,
    pub language_code: Option<String>,
    pub title: String,
    pub flags: TrackFlags,
}
