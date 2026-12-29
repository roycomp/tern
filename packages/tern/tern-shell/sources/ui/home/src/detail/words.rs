// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's information in words (`crate::detail`, `crate::layout`'s film screen): who made
//! it, and what its file is as the core read it (`tern_api::library::FileInfo`: FFmpeg's
//! names, made into the ones people know). Every word is Home's own.

use tern_api::library::{
    AudioInfo, Details, FileInfo, LibraryError, ProbeError, Season, VideoInfo,
};
use tern_api::playback::status::Dynamic;
use tern_api::playback::tracks::Bitstream;

use crate::library::words as lib_words;
use crate::player::words as play_words;

/// A label and its value, one row of the information.
pub type Fact = (&'static str, String);

/// The film's facts, those it has, in order: its directors, writers, length, release date
/// and certification (the ratings are drawn as marks, apart).
pub fn film_facts(d: &Details, file: Option<&FileInfo>) -> Vec<Fact> {
    let mut out = Vec::new();
    if !d.directors.is_empty() {
        let label = if d.directors.len() == 1 {
            "Director"
        } else {
            "Directors"
        };
        out.push((label, d.directors.join(", ")));
    }
    if !d.writers.is_empty() {
        let label = if d.writers.len() == 1 {
            "Writer"
        } else {
            "Writers"
        };
        out.push((label, d.writers.join(", ")));
    }
    if let Some(r) = d.runtime.or_else(|| file.and_then(|f| f.duration)) {
        out.push(("Runtime", lib_words::runtime(r)));
    }
    if let Some(date) = d.date {
        out.push(("Released", lib_words::date(date)));
    } else if let Some(y) = d.year {
        out.push(("Released", y.to_string()));
    }
    if let Some(c) = &d.certification {
        out.push(("Rated", c.clone()));
    }
    out
}

/// Who is in it, the first few.
fn cast(d: &Details) -> Option<Fact> {
    let names: Vec<&str> = d.cast.iter().take(6).map(|c| c.name.as_str()).collect();
    (!names.is_empty()).then(|| ("With", names.join(", ")))
}

/// A series' facts, those TMDB gave, in order: its creators, when it first aired, a typical
/// episode's length, its certification, who is in it. (Its seasons are [`season_facts`].)
pub fn show_facts(d: &Details) -> Vec<Fact> {
    let mut out = Vec::new();
    if !d.creators.is_empty() {
        out.push(("Created by", d.creators.join(", ")));
    }
    if let Some(date) = d.date {
        out.push(("First aired", lib_words::date(date)));
    } else if let Some(y) = d.year {
        out.push(("First aired", y.to_string()));
    }
    if let Some(r) = d.runtime {
        out.push(("Runtime", lib_words::runtime(r)));
    }
    if let Some(c) = d.certification.as_ref().filter(|c| !c.trim().is_empty()) {
        out.push(("Rated", c.clone()));
    }
    out.extend(cast(d));
    out
}

/// What of a series is on the box, in `max` lines at most: its episodes and how many are
/// watched, then the same of each season ; the
/// seasons past the last line in a count.
pub fn season_facts(seasons: &[Season], max: usize) -> Vec<Fact> {
    let count = |s: &[Season]| {
        let all = || s.iter().flat_map(|s| s.episodes.iter());
        let (n, seen) = (all().count(), all().filter(|e| e.state.watched).count());
        let of = lib_words::episodes_word(u32::try_from(n).unwrap_or(u32::MAX));
        match seen {
            0 => of,
            seen if seen == n => format!("{of} \u{b7} all watched"),
            seen => format!("{of} \u{b7} {seen} watched"),
        }
    };
    let name = |s: &Season| match s.number {
        Some(0) => "Specials".to_string(),
        Some(n) => format!("Season {n}"),
        None => "Others".to_string(),
    };
    let line = |s: &Season| format!("{}: {}", name(s), count(std::slice::from_ref(s)));
    let mut out = vec![("On the box", count(seasons))];
    let room = max.saturating_sub(1);
    let fits = if seasons.len() > room {
        room.saturating_sub(1)
    } else {
        seasons.len()
    };
    for (n, s) in seasons.iter().take(fits).enumerate() {
        out.push((if n == 0 { "Seasons" } else { "" }, line(s)));
    }
    if seasons.len() > fits {
        out.push(("", format!("and {} more", seasons.len() - fits)));
    }
    out
}

/// An Explore title's facts (one the library hasn't), those it has, in order: a film's as
/// [`film_facts`], a show's creators, seasons, years and certification; then who is in it.
pub fn title_facts(shows: bool, d: &Details) -> Vec<Fact> {
    let mut out = if shows {
        let mut out = Vec::new();
        let by: Vec<&String> = if d.creators.is_empty() {
            d.directors.iter().collect()
        } else {
            d.creators.iter().collect()
        };
        if !by.is_empty() {
            let names: Vec<&str> = by.iter().map(|s| s.as_str()).collect();
            out.push(("Created by", names.join(", ")));
        }
        if let Some(n) = d.seasons.filter(|n| *n > 0) {
            out.push(("Seasons", n.to_string()));
        }
        if let Some(y) = d.year {
            let years = match d.last_year {
                Some(last) if last != y => format!("{y}\u{2013}{last}"),
                Some(_) => y.to_string(),
                None => format!("{y}\u{2013}"),
            };
            out.push(("Aired", years));
        }
        if let Some(c) = d.certification.as_ref().filter(|c| !c.trim().is_empty()) {
            out.push(("Rated", c.clone()));
        }
        out
    } else {
        film_facts(d, None)
    };
    out.extend(cast(d));
    out
}

/// A container's name: `Matroska`, `MP4`.
pub fn container(name: &str) -> String {
    let first = name.split(',').next().unwrap_or(name);
    match first {
        "matroska" => "Matroska".to_string(),
        "mov" => "MP4".to_string(),
        "mpegts" => "MPEG-TS".to_string(),
        "avi" => "AVI".to_string(),
        "webm" => "WebM".to_string(),
        "" => "Unknown".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

/// A file's size: `54.4 GB`, `812 MB` (decimal, as drives are sold).
pub fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / 1e6)
    }
}

/// The video's codec and profile: `HEVC Main 10`.
fn codec(v: &VideoInfo) -> String {
    let c = play_words::codec(&v.codec);
    match &v.profile {
        Some(p) if !p.is_empty() => format!("{c} {p}"),
        Some(_) | None => c,
    }
}

/// The picture's size and rate: `3840×2160 · 23.976 fps`.
fn picture(v: &VideoInfo) -> String {
    let mut s = format!("{}\u{d7}{}", v.width, v.height);
    if let Some(r) = play_words::frame_rate(v.frame_rate) {
        s.push_str(&format!(" \u{b7} {r} fps"));
    }
    s
}

/// The video's codec and depth: `HEVC Main 10 · 10-bit`.
fn coding(v: &VideoInfo) -> String {
    format!("{} \u{b7} {}-bit", codec(v), v.bit_depth)
}

/// Its dynamic range: `Dolby Vision 8.1 (HDR10 base) · HDR10+`, `HDR10`, `HLG`, `SDR`.
pub fn dynamic(v: &VideoInfo) -> String {
    let base = match v.dynamic {
        Dynamic::Hdr10 if v.hdr10_plus => "HDR10+",
        Dynamic::Hdr10 => "HDR10",
        Dynamic::Hlg => "HLG",
        Dynamic::Sdr => "SDR",
    };
    let Some(dv) = v.dolby_vision else {
        return base.to_string();
    };
    let profile = match dv.base {
        // profile 5: no layer without Dolby Vision
        None => format!("Dolby Vision {}", dv.profile),
        Some(b) => format!(
            "Dolby Vision {}.{} ({} base)",
            dv.profile,
            dv.compatibility,
            play_words::dynamic(b)
        ),
    };
    if v.hdr10_plus {
        format!("{profile} \u{b7} HDR10+")
    } else {
        profile
    }
}

/// An audio track: `English · TrueHD Atmos 7.1`, `DTS:X 7.1`.
pub fn audio(a: &AudioInfo) -> String {
    let format = match (a.format, a.atmos, a.dts_x) {
        (_, _, true) => "DTS:X".to_string(),
        (Some(b), atmos, false) => {
            let name = play_words::bitstream(b);
            if atmos && matches!(b, Bitstream::TrueHd | Bitstream::Eac3) {
                format!("{name} Atmos")
            } else {
                name.to_string()
            }
        }
        (None, true, false) => format!("{} Atmos", play_words::codec(&a.codec)),
        (None, false, false) => play_words::codec(&a.codec),
    };
    let channels = match a.layout {
        Some(l) => format!("{}.{}", l.main, l.lfe),
        None if a.channels == 0 => String::new(),
        None => format!("{} ch", a.channels),
    };
    let language = play_words::language(&a.language, a.language_code.as_deref());
    format!("{language} \u{b7} {format} {channels}")
        .trim_end()
        .to_string()
}

/// The subtitles in the file, by language: `English, English (forced), French`; none in it.
pub fn subtitles(f: &FileInfo) -> String {
    if f.subtitles.is_empty() {
        return "None in the file".to_string();
    }
    let mut seen: Vec<String> = Vec::new();
    for s in &f.subtitles {
        let mut l = play_words::language(&s.language, s.language_code.as_deref());
        if s.flags.forced {
            l.push_str(" (forced)");
        }
        if !seen.contains(&l) {
            seen.push(l);
        }
    }
    seen.join(", ")
}

/// The file's facts, in order: its name, its container and size, its video (coding, picture,
/// dynamic range), each audio track, its subtitles.
pub fn file_facts(f: &FileInfo) -> Vec<Fact> {
    let mut out = vec![
        ("File", f.name.clone()),
        (
            "Container",
            format!("{} \u{b7} {}", container(&f.container), size(f.size)),
        ),
    ];
    match &f.video {
        Some(v) => {
            out.push(("Video", coding(v)));
            out.push(("Picture", picture(v)));
            out.push(("Range", dynamic(v)));
        }
        None => out.push(("Video", "None".to_string())),
    }
    if f.audio.is_empty() {
        out.push(("Audio", "None".to_string()));
    }
    for (n, a) in f.audio.iter().enumerate() {
        out.push((if n == 0 { "Audio" } else { "" }, audio(a)));
    }
    out.push(("Subtitles", subtitles(f)));
    out
}

/// Why the file couldn't be read, in plain words.
pub fn file_failed(e: LibraryError) -> String {
    match e {
        LibraryError::Probe(ProbeError::NotFound) | LibraryError::Missing => {
            "The file isn't there any more.".to_string()
        }
        LibraryError::Probe(ProbeError::Unreadable) => {
            "The file can't be read just now. Is its share or drive offline?".to_string()
        }
        LibraryError::Probe(ProbeError::NotMedia) => {
            "Tern can't read this file as a video.".to_string()
        }
        LibraryError::Probe(ProbeError::TimedOut) => {
            "The file took too long to read. Come back to it in a moment.".to_string()
        }
        LibraryError::Probe(ProbeError::NoProbe) => {
            "This build of Tern can't read files.".to_string()
        }
        LibraryError::NoSuchItem => "This title has no single file to read.".to_string(),
        LibraryError::NotYet(_)
        | LibraryError::NoLibrary
        | LibraryError::Store { .. }
        | LibraryError::Busy
        | LibraryError::NoPicture
        | LibraryError::Unreachable
        | LibraryError::Playback(_)
        | LibraryError::Backlog => {
            format!("The file can't be read: {}.", lib_words::refusal(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::{DolbyVisionInfo, SubtitleInfo};
    use tern_api::playback::status::Rational;
    use tern_api::playback::tracks::{Layout, TrackFlags, TrackId};

    fn video() -> VideoInfo {
        VideoInfo {
            codec: "hevc".into(),
            profile: Some("Main 10".into()),
            width: 3840,
            height: 2160,
            frame_rate: Rational::new(24_000, 1001),
            bit_depth: 10,
            dynamic: Dynamic::Hdr10,
            dolby_vision: Some(DolbyVisionInfo {
                profile: 8,
                level: Some(6),
                compatibility: 1,
                base: DolbyVisionInfo::base_of(1),
            }),
            hdr10_plus: true,
            max_luminance: Some(1000),
            max_cll: None,
            max_fall: None,
        }
    }

    fn track(codec: &str, format: Option<Bitstream>, atmos: bool, dts_x: bool) -> AudioInfo {
        AudioInfo {
            id: TrackId(1),
            codec: codec.into(),
            format,
            atmos,
            dts_x,
            channels: 8,
            layout: Some(Layout { main: 7, lfe: 1 }),
            rate: Some(48_000),
            language: "eng".into(),
            language_code: Some("eng".into()),
            title: String::new(),
            flags: TrackFlags::default(),
        }
    }

    #[test]
    fn the_file_is_said_as_people_know_it() {
        let v = video();
        assert_eq!(coding(&v), "HEVC Main 10 \u{b7} 10-bit");
        assert_eq!(picture(&v), "3840\u{d7}2160 \u{b7} 23.976 fps");
        assert_eq!(dynamic(&v), "Dolby Vision 8.1 (HDR10 base) \u{b7} HDR10+");
        let p5 = VideoInfo {
            dolby_vision: Some(DolbyVisionInfo {
                profile: 5,
                level: None,
                compatibility: 0,
                base: None,
            }),
            hdr10_plus: false,
            ..video()
        };
        assert_eq!(dynamic(&p5), "Dolby Vision 5");
        let plain = VideoInfo {
            dolby_vision: None,
            ..video()
        };
        assert_eq!(dynamic(&plain), "HDR10+");
        let sdr = VideoInfo {
            dolby_vision: None,
            hdr10_plus: false,
            dynamic: Dynamic::Sdr,
            ..video()
        };
        assert_eq!(dynamic(&sdr), "SDR");
        assert!(
            audio(&track("truehd", Some(Bitstream::TrueHd), true, false))
                .ends_with("TrueHD Atmos 7.1")
        );
        assert!(audio(&track("dts", Some(Bitstream::DtsHdMa), false, true)).ends_with("DTS:X 7.1"));
        assert!(
            audio(&track("dts", Some(Bitstream::DtsHdMa), false, false)).ends_with("DTS-HD MA 7.1")
        );
        assert!(audio(&track("eac3", Some(Bitstream::Eac3), true, false)).contains("E-AC-3 Atmos"));
        assert_eq!(container("matroska,webm"), "Matroska");
        assert_eq!(container("mov,mp4,m4a,3gp,3g2,mj2"), "MP4");
        assert_eq!(size(58_412_903_118), "58.4 GB");
        assert_eq!(size(812_000_000), "812 MB");
        let sub = |lang: &str, forced: bool| SubtitleInfo {
            id: TrackId(2),
            codec: "subrip".into(),
            pictures: false,
            language: lang.into(),
            language_code: Some(lang.into()),
            title: String::new(),
            flags: TrackFlags {
                forced,
                ..TrackFlags::default()
            },
        };
        let f = FileInfo {
            name: "Film.mkv".into(),
            container: "matroska,webm".into(),
            size: 1,
            duration: None,
            video: Some(video()),
            audio: vec![track("truehd", Some(Bitstream::TrueHd), true, false)],
            subtitles: vec![sub("eng", false), sub("eng", false), sub("eng", true)],
        };
        let s = subtitles(&f);
        assert!(s.contains("(forced)") && s.matches(',').count() == 1, "{s}");
        let labels: Vec<&str> = file_facts(&f).iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            [
                "File",
                "Container",
                "Video",
                "Picture",
                "Range",
                "Audio",
                "Subtitles"
            ]
        );
    }

    #[test]
    fn a_file_not_read_says_why_in_plain_words() {
        for e in [
            ProbeError::NotFound,
            ProbeError::Unreadable,
            ProbeError::NotMedia,
            ProbeError::TimedOut,
            ProbeError::NoProbe,
        ] {
            let w = file_failed(LibraryError::Probe(e));
            assert!(w.ends_with(['.', '?']) && !w.contains("Probe"), "{w}");
        }
        assert_eq!(
            file_failed(LibraryError::NoSuchItem),
            "This title has no single file to read."
        );
    }
}
