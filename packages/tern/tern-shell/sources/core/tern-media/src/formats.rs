// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The container formats Tern opens: FFmpeg's demuxers by name, the only ones a file may
//! reach. LibreELEC's FFmpeg is built with every demuxer (`--enable-demuxers`); without a
//! list, a file named anything would get whichever demuxer its first bytes look like (an HLS
//! or concat playlist, an image sequence, one of a few hundred rarely used parsers). The
//! list is checked twice in csrc/ffshim.c: against the name FFmpeg's probe gives (a file
//! outside it is refused before its demuxer reads anything, [`refusal`] says so plainly)
//! and as the format context's `format_whitelist`, which FFmpeg checks itself.
//!
//! The names are each demuxer's first name in FFmpeg 9.0.3 (`.p.name`, "matroska" of
//! "matroska,webm"); FFmpeg matches any of a demuxer's names against the list, as
//! [`allowed`] does.

/// The demuxers Tern opens: what a library of videos holds (every extension the browser shows,
/// `tern_core::browse::VIDEO_EXTENSIONS`, has its demuxer here) and the subtitle files read
/// beside the media (`tern_core::subfile`). None for files of sound alone (`wav`, `flac`,
/// `mp3`, `aac`, `ac3`, `dts`, `truehd`, …): Tern plays no music (the user, 2026-12-31). A
/// video's own sound needs none of them, whatever its codec: FFmpeg checks the list against
/// the file's container only (libavformat/demux.c, `avformat_open_input`), and tells an
/// unnamed stream's codec in a transport or program stream by its probes, not by the list
/// (`set_codec_from_probe_data`).
pub const DEMUXERS: &[&str] = &[
    // video containers
    "matroska", // .mkv .webm
    "mov",      // .mp4 .m4v .mov .3gp
    "mpegts",   // .ts .m2ts .mts .m2t (192-byte Blu-ray packets too)
    "mpeg",     // MPEG program streams: .mpg .mpeg .vob
    "avi",      // .avi .divx
    "asf",      // .wmv .asf
    "flv",      // .flv
    "ogg",      // .ogv .ogm
    // raw video streams the browser lists
    "hevc",      // .hevc .h265 .265
    "h264",      // .h264 .264 .avc
    "mpegvideo", // .m2v
    "vc1",       // .vc1
    "ivf",       // .ivf (VP8, VP9, AV1)
    "obu",       // .obu (AV1)
    // subtitle files beside the media
    "srt",
    "ass",
    "webvtt",
    "sup", // PGS
];

/// [`DEMUXERS`] as FFmpeg takes a list: comma-separated.
pub fn whitelist() -> String {
    DEMUXERS.join(",")
}

/// Whether a demuxer FFmpeg names `name` (its names comma-separated, "mov,mp4,m4a,3gp,3g2,mj2")
/// is one Tern opens: any of its names in [`DEMUXERS`], as FFmpeg's `av_match_list` matches.
pub fn allowed(name: &str) -> bool {
    name.split(',').any(|n| DEMUXERS.contains(&n))
}

/// The error text for a file FFmpeg reads as `name`, a demuxer Tern doesn't open.
pub fn refusal(name: &str) -> String {
    let first = name.split(',').next().unwrap_or(name);
    format!("its format ({first}) is not one Tern plays")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The demuxer FFmpeg 9.0.3 gives each extension the browser shows (each demuxer's
    /// `extensions`, or its probe for those that list none: `mpeg`, `mpegts`, `mpegvideo`).
    const BY_EXTENSION: &[(&str, &str)] = &[
        ("mkv", "matroska"),
        ("webm", "matroska"),
        ("mp4", "mov"),
        ("m4v", "mov"),
        ("mov", "mov"),
        ("3gp", "mov"),
        ("ts", "mpegts"),
        ("m2ts", "mpegts"),
        ("mts", "mpegts"),
        ("m2t", "mpegts"),
        ("mpg", "mpeg"),
        ("mpeg", "mpeg"),
        ("vob", "mpeg"),
        ("avi", "avi"),
        ("divx", "avi"),
        ("wmv", "asf"),
        ("asf", "asf"),
        ("flv", "flv"),
        ("ogv", "ogg"),
        ("ogm", "ogg"),
        ("hevc", "hevc"),
        ("h265", "hevc"),
        ("265", "hevc"),
        ("h264", "h264"),
        ("264", "h264"),
        ("avc", "h264"),
        ("m2v", "mpegvideo"),
        ("vc1", "vc1"),
        ("ivf", "ivf"),
        ("obu", "obu"),
    ];

    #[test]
    fn every_extension_the_browser_shows_has_its_demuxer() {
        for ext in tern_core::browse::VIDEO_EXTENSIONS {
            let demuxer = BY_EXTENSION
                .iter()
                .find(|(e, _)| e == ext)
                .map(|(_, d)| *d)
                .unwrap_or_else(|| panic!(".{ext}: no demuxer recorded for it"));
            assert!(allowed(demuxer), ".{ext}: {demuxer} is not on the list");
        }
    }

    #[test]
    fn subtitle_files_beside_the_media_are_opened() {
        for file in ["a.srt", "a.ass", "a.ssa", "a.vtt"] {
            let demuxer = tern_core::subfile::text_demuxer(file).expect("a text subtitle file");
            assert!(allowed(demuxer), "{file}: {demuxer}");
        }
        assert!(allowed("sup"));
    }

    #[test]
    fn a_demuxer_matches_by_any_of_its_names_and_whole_names_only() {
        assert!(allowed("matroska,webm"));
        assert!(allowed("mov,mp4,m4a,3gp,3g2,mj2"));
        assert!(allowed("mpegvideo"));
        // a name that starts like one on the list isn't on it
        for refused in ["mpegtsraw", "mpegps", "srtp", "h264x", "movie"] {
            assert!(!allowed(refused), "{refused}");
        }
        // playlists, image sequences, terminal art and broadcast formats are refused
        for refused in [
            "hls", "dash", "concat", "image2", "png_pipe", "tty", "mxf", "au",
        ] {
            assert!(!allowed(refused), "{refused}");
        }
        assert!(!allowed(""));
    }

    /// A file of sound alone is not one Tern plays; the containers that carry the same codecs
    /// beside a picture all are.
    #[test]
    fn files_of_sound_alone_are_refused() {
        for refused in [
            "wav", "w64", "flac", "mp3", "aac", "ac3", "eac3", "dts", "dtshd", "truehd", "mlp",
            "ape", "aiff", "caf", "tta", "wv", "loas",
        ] {
            assert!(!allowed(refused), "{refused}");
        }
        for container in ["matroska,webm", "mpegts", "mpeg", "avi", "asf"] {
            assert!(allowed(container), "{container}");
        }
    }

    #[test]
    fn the_list_is_plain_names_once_each() {
        for (i, d) in DEMUXERS.iter().enumerate() {
            assert!(
                !d.is_empty() && d.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "{d:?}"
            );
            assert!(!DEMUXERS[..i].contains(d), "{d} twice");
        }
        assert_eq!(whitelist().split(',').count(), DEMUXERS.len());
        assert!(whitelist().starts_with("matroska,mov,"));
    }

    #[test]
    fn a_refused_format_is_named_plainly() {
        assert_eq!(refusal("au"), "its format (au) is not one Tern plays");
        assert_eq!(
            refusal("image2,png"),
            "its format (image2) is not one Tern plays"
        );
    }
}
