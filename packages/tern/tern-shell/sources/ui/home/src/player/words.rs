// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The player's words: what the overlay says of the file (its video, the TV's mode, the
//! audio, the subtitles, the frames), the lists' items, and the messages at a file's end or
//! a refusal. The core sends the facts as data (`tern_api::playback::status` and `tracks`);
//! every word here is Home's own.

use std::time::Duration;

use tern_api::playback::status::{
    Counters, Decoding, Dynamic, Media, ModeMatch, Output, PlayState, RateMatch, Rational,
    SdrReason, SizeMatch, Threading,
};
use tern_api::playback::tracks::{
    AudioState, AudioTrack, Bitstream, Delivery, NotDecoded, NotPassed, Playable, SubtitleFailure,
    SubtitleOrigin, SubtitleSelection, SubtitleState, SubtitleTrack,
};
use tern_api::playback::{End, Failure, FailureKind, Fallback, Refusal};

/// `1:02:03` from an hour on, `2:03` below.
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// What the file is doing, beside its title.
pub fn state(s: PlayState) -> &'static str {
    match s {
        PlayState::Opening => "Opening\u{2026}",
        PlayState::Playing => "Playing",
        PlayState::Paused => "Paused",
    }
}

/// A frame rate: `23.976`, `24`, `59.94`.
pub fn frame_rate(rate: Option<Rational>) -> Option<String> {
    let r = rate?;
    let (num, den) = (r.num(), r.den());
    if num % den == 0 {
        return Some((num / den).to_string());
    }
    let s = format!("{:.3}", num as f64 / den as f64);
    Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
}

/// A refresh rate to the millihertz: `23.976 Hz`, `60 Hz`.
pub fn refresh(rate: Option<Rational>) -> Option<String> {
    let r = rate?;
    let (num, den) = (u128::from(r.num()), u128::from(r.den()));
    let mhz = (num * 1000 + den / 2) / den;
    Some(if mhz % 1000 == 0 {
        format!("{} Hz", mhz / 1000)
    } else {
        format!("{}.{:03} Hz", mhz / 1000, mhz % 1000)
    })
}

/// A codec's name (FFmpeg's) as people know it.
pub fn codec(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "hevc" | "h265" => "HEVC".to_string(),
        "h264" | "avc" => "H.264".to_string(),
        "av1" => "AV1".to_string(),
        "vp9" => "VP9".to_string(),
        "mpeg2video" => "MPEG-2".to_string(),
        "truehd" => "TrueHD".to_string(),
        "eac3" | "e-ac3" => "E-AC-3".to_string(),
        "ac3" => "AC-3".to_string(),
        "dts" => "DTS".to_string(),
        "aac" => "AAC".to_string(),
        "flac" => "FLAC".to_string(),
        "opus" => "Opus".to_string(),
        "mp3" => "MP3".to_string(),
        "" => "Unknown".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

pub fn bitstream(b: Bitstream) -> &'static str {
    match b {
        Bitstream::Ac3 => "AC-3",
        Bitstream::Eac3 => "E-AC-3",
        Bitstream::TrueHd => "TrueHD",
        Bitstream::Dts => "DTS",
        Bitstream::DtsHdMa => "DTS-HD MA",
        Bitstream::DtsHdHra => "DTS-HD HRA",
    }
}

pub fn dynamic(d: Dynamic) -> &'static str {
    match d {
        Dynamic::Sdr => "SDR",
        Dynamic::Hdr10 => "HDR10",
        Dynamic::Hlg => "HLG",
    }
}

/// `HEVC · 3840×2160 · 23.976 fps · 10-bit · HDR10` (Dolby Vision's profile when there).
pub fn video(media: Option<&Media>) -> String {
    let Some(v) = media.map(|m| &m.video) else {
        return "\u{2014}".to_string();
    };
    let mut parts = vec![codec(&v.codec), format!("{}\u{d7}{}", v.width, v.height)];
    if let Some(r) = frame_rate(v.frame_rate) {
        parts.push(format!("{r} fps"));
    }
    parts.push(format!("{}-bit", v.bit_depth));
    parts.push(dynamic(v.dynamic).to_string());
    if let Some(dv) = v.dolby_vision {
        parts.push(format!("Dolby Vision {}.{}", dv.profile, dv.compatibility));
    }
    parts.join(" \u{b7} ")
}

/// How the video is decoded: `Hardware`, `Software (h264, 4 threads)`.
pub fn decoder(d: Option<&Decoding>) -> String {
    match d {
        None => "\u{2014}".to_string(),
        Some(Decoding::Hardware) => "Hardware".to_string(),
        Some(Decoding::Software(s)) => {
            let threads = match (s.threads, s.threading) {
                (..=1, _) => "1 thread".to_string(),
                (n, Threading::Frame) => format!("{n} frame threads"),
                (n, Threading::Slice) => format!("{n} slice threads"),
                (n, Threading::Unknown) => format!("{n} threads"),
            };
            let deint = if s.deinterlacing {
                ", deinterlaced"
            } else {
                ""
            };
            format!("Software ({}, {threads}{deint})", s.decoder)
        }
    }
}

/// How the mode was chosen, after the mode: none when the TV's usual mode stayed.
fn matched(m: ModeMatch) -> Option<String> {
    let rate = match m.rate {
        RateMatch::Exact => "rate matched".to_string(),
        RateMatch::Multiple(n) => format!("{n}\u{d7} the rate"),
        RateMatch::None => "rate not matched".to_string(),
    };
    match (m.adjusting, m.size) {
        (false, SizeMatch::Ui) => None,
        (true, SizeMatch::Ui) => Some(rate),
        (_, SizeMatch::Content) => Some(format!("{rate}, the video's size")),
        (_, SizeMatch::Other) => Some(format!("{rate}, another size")),
    }
}

/// Why the TV gets SDR for an HDR file.
fn sdr_reason(r: SdrReason) -> &'static str {
    match r {
        SdrReason::Off => "HDR output is off",
        SdrReason::NoHdrProperty | SdrReason::NoHdrBlock => "the TV doesn't say it takes HDR",
        SdrReason::NoPq => "the TV takes no HDR10",
        SdrReason::NoHlg => "the TV takes no HLG",
        SdrReason::Refused => "the TV refused HDR",
    }
}

/// The TV's mode for the file: `3840×2160 at 23.976 Hz · HDR10 · 12-bit (rate matched)`.
pub fn display(o: Option<&Output>) -> String {
    let Some(o) = o else {
        return "Not set yet".to_string();
    };
    let mut s = format!("{}\u{d7}{}", o.mode.width, o.mode.height);
    if let Some(r) = refresh(o.mode.refresh) {
        s.push_str(&format!(" at {r}"));
    }
    s.push_str(" \u{b7} ");
    s.push_str(dynamic(o.dynamic));
    if let Some(bpc) = o.max_bpc {
        s.push_str(&format!(" \u{b7} {bpc}-bit"));
    }
    if let Some(m) = matched(o.matched) {
        s.push_str(&format!(" ({m})"));
    }
    if let Some(r) = o.sdr
        && o.dynamic == Dynamic::Sdr
    {
        s.push_str(&format!(": {}", sdr_reason(r)));
    }
    s
}

/// A track's channels: `7.1` by its layout, `2 ch` without one.
pub fn channels(t: &AudioTrack) -> String {
    match t.layout {
        Some(l) => format!("{}.{}", l.main, l.lfe),
        None if t.channels == 0 => "? ch".to_string(),
        None => format!("{} ch", t.channels),
    }
}

/// A language by name: its variant when the tag tells one Home names (`por-BR`, a subtitle
/// got online), the core's ISO code's when Home names it, else the tag.
pub fn language(tag: &str, code: Option<&str>) -> String {
    if let Some(n) = crate::languages::of_tag(tag) {
        return n.to_string();
    }
    if let Some(n) = code.and_then(crate::settings::words::language) {
        return n.to_string();
    }
    if tag.is_empty() || tag == "und" {
        return "Unknown language".to_string();
    }
    tag.to_string()
}

/// A track's format: `TrueHD Atmos 7.1`.
fn format(t: &AudioTrack) -> String {
    let name = t
        .bitstream
        .map_or_else(|| codec(&t.codec), |b| bitstream(b).to_string());
    let atmos = if t.atmos { " Atmos" } else { "" };
    format!("{name}{atmos} {}", channels(t))
}

/// Why a format isn't passed through, short.
fn not_passed(why: NotPassed) -> &'static str {
    match why {
        NotPassed::AllOff => "passthrough is off",
        NotPassed::FormatOff => "its passthrough is off",
        NotPassed::NoLinkRate => "HDMI can't carry its rate",
        NotPassed::NotListed => "the TV or receiver doesn't take it",
        NotPassed::DriverRefuses { .. } => "the HDMI audio driver would refuse it",
    }
}

/// Why a track can't be decoded.
fn not_decoded(why: NotDecoded) -> String {
    match why {
        NotDecoded::NoDecoder => "no decoder for it".to_string(),
        NotDecoded::NoChannelsOrRate => "the file doesn't say its channels".to_string(),
        NotDecoded::TooManyChannels { max } => format!("more than {max} channels"),
    }
}

/// Why a track can't play here, for a track that can't.
pub fn unplayable(t: &AudioTrack) -> Option<String> {
    match t.playable {
        Playable::No {
            not_passed: pass,
            not_decoded: dec,
        } => Some(match pass {
            Some(p) => format!(
                "Can't play here: {}, and {}",
                not_passed(p.why),
                not_decoded(dec)
            ),
            None => format!("Can't play here: {}", not_decoded(dec)),
        }),
        Playable::Passthrough { .. } | Playable::Decoded { .. } => None,
    }
}

/// An audio track in the list: its language and title; its format and how it would play.
pub fn audio_item(t: &AudioTrack) -> (String, String) {
    let mut label = language(&t.language, t.language_code.as_deref());
    if t.flags.commentary {
        label.push_str(" \u{b7} Commentary");
    } else if t.flags.descriptions {
        label.push_str(" \u{b7} Audio description");
    } else if !t.title.is_empty() {
        label.push_str(" \u{b7} ");
        label.push_str(&t.title);
    }
    let how = match t.playable {
        Playable::Passthrough { .. } => "passed through",
        Playable::Decoded { .. } => "decoded",
        Playable::No { .. } => "can't play here",
    };
    (label, format!("{} \u{b7} {how}", format(t)))
}

/// What plays now: `English · TrueHD Atmos 7.1 · passed through`; `no sound: …` when none.
pub fn audio_now(media: Option<&Media>, a: Option<&AudioState>) -> String {
    let (Some(m), Some(a)) = (media, a) else {
        return "\u{2014}".to_string();
    };
    let track = a.track.and_then(|id| m.audio.iter().find(|t| t.id == id));
    let (Some(t), Some(d)) = (track, a.delivery) else {
        return if m.audio.is_empty() {
            "No audio track".to_string()
        } else {
            "No sound: no track can play here".to_string()
        };
    };
    let head = format!(
        "{} \u{b7} {}",
        language(&t.language, t.language_code.as_deref()),
        format(t)
    );
    if let Some(f) = a.failed {
        let why = f
            .errno
            .map(|e| format!(" ({})", std::io::Error::from_raw_os_error(e)))
            .unwrap_or_default();
        return format!("{head} \u{b7} no sound: the sound output failed{why}");
    }
    let how = match d {
        // a DTS-HD track the sink can't take whole goes as its DTS core
        Delivery::Passthrough { format, .. } => match t.playable {
            Playable::Passthrough {
                not_whole: Some(why),
                ..
            } => format!(
                "passed through as {} ({})",
                bitstream(format),
                not_passed(why)
            ),
            Playable::Passthrough {
                not_whole: None, ..
            }
            | Playable::Decoded { .. }
            | Playable::No { .. } => "passed through".to_string(),
        },
        Delivery::Decoded {
            channels, downmix, ..
        } => {
            let mut s = match downmix {
                Some(dm) => format!(
                    "decoded, {}.{} folded to {}.{}",
                    dm.from.main, dm.from.lfe, dm.to.main, dm.to.lfe
                ),
                None => format!("decoded to {channels} ch"),
            };
            if let Playable::Decoded {
                not_passed: Some(r),
            } = t.playable
            {
                s.push_str(&format!(" ({})", not_passed(r.why)));
            }
            s
        }
    };
    format!("{head} \u{b7} {how}")
}

/// A subtitle track's kind.
fn subtitle_kind(codec: &str) -> &str {
    match codec {
        "hdmv_pgs_subtitle" => "PGS",
        "dvd_subtitle" => "VobSub",
        "dvb_subtitle" => "DVB",
        "xsub" => "XSUB",
        "subrip" | "srt" => "SRT",
        "ass" | "ssa" => "ASS",
        "webvtt" => "WebVTT",
        "mov_text" => "MP4 text",
        "eia_608" => "CC",
        other => other,
    }
}

/// A subtitle track in the list: its language; its kind and flags. One got online says that
/// first, then the release it was made for (several in a language are told apart by it).
pub fn subtitle_item(t: &SubtitleTrack) -> (String, String) {
    let mut label = language(&t.language, t.language_code.as_deref());
    if t.origin == SubtitleOrigin::Online {
        let mut detail = vec!["Got online"];
        if t.flags.forced {
            detail.push("forced");
        }
        if !t.title.is_empty() {
            detail.push(&t.title);
        }
        return (label, detail.join(" \u{b7} "));
    }
    if !t.title.is_empty() {
        label.push_str(" \u{b7} ");
        label.push_str(&t.title);
    }
    let mut detail = vec![subtitle_kind(&t.codec).to_string()];
    for (on, what) in [
        (t.flags.forced, "forced"),
        (t.flags.hearing_impaired, "SDH"),
        (t.origin == SubtitleOrigin::Beside, "beside the file"),
        (!t.playable, "can't be shown"),
    ] {
        if on {
            detail.push(what.to_string());
        }
    }
    (label, detail.join(" \u{b7} "))
}

/// What subtitles show now; none for a file without subtitle tracks.
pub fn subtitles_now(media: Option<&Media>, s: Option<&SubtitleState>) -> Option<String> {
    let (m, s) = (media?, s?);
    if m.subtitles.is_empty() {
        return None;
    }
    let name = |id| {
        m.subtitles
            .iter()
            .find(|t| t.id == id)
            .map_or_else(|| "a track".to_string(), |t| subtitle_item(t).0)
    };
    let mut out = match s.selection {
        SubtitleSelection::Off => "Off".to_string(),
        SubtitleSelection::Forced(None) => "Forced only (none in this file)".to_string(),
        SubtitleSelection::Forced(Some(f)) => format!("Forced only \u{b7} {}", name(f.track)),
        SubtitleSelection::Track(id) => name(id),
    };
    match s.failed {
        None => {}
        Some(SubtitleFailure::Opening | SubtitleFailure::Change) => {
            out.push_str(" (can't be shown)")
        }
    }
    Some(out)
}

/// `1,234`.
fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `+2.4 ms`, `-0.8 ms`.
pub fn av_offset(micros: i64) -> String {
    let sign = if micros < 0 { '-' } else { '+' };
    let tenths = (micros.unsigned_abs() + 50) / 100;
    format!("{sign}{}.{} ms", tenths / 10, tenths % 10)
}

/// `1,234 shown · 3 dropped · 1 repeated · A/V +2.4 ms`, and what else went wrong.
pub fn frames(c: &Counters, av_offset_micros: i64) -> String {
    let mut parts = vec![
        format!("{} shown", count(c.shown)),
        format!("{} dropped", count(c.dropped)),
        format!("{} repeated", count(c.repeated)),
    ];
    for (n, what) in [
        (c.late, "late"),
        (c.corrupt, "corrupt"),
        (c.decode_errors, "decode errors"),
        (c.audio_underruns, "sound underruns"),
    ] {
        if n > 0 {
            parts.push(format!("{} {what}", count(n)));
        }
    }
    parts.push(format!("A/V {}", av_offset(av_offset_micros)));
    parts.join(" \u{b7} ")
}

/// A chapter step's muxer-made title ("Chapter 03"): not worth showing.
fn generic_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.strip_prefix("chapter").is_some_and(|rest| {
        let rest = rest.trim();
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
    })
}

/// A chapter's name: its title, or `Chapter 7` when it has none worth showing.
pub fn chapter_name(media: &Media, i: usize) -> String {
    let title = media.chapters.get(i).map_or("", |c| c.title.trim());
    if title.is_empty() || generic_title(title) {
        format!("Chapter {}", i + 1)
    } else {
        title.to_string()
    }
}

/// `Chapter 7 of 13 · The Long Night`; none without chapters to move between.
pub fn chapter_label(media: Option<&Media>, chapter: Option<u32>) -> Option<String> {
    let m = media?;
    if m.chapters.len() < 2 {
        return None;
    }
    let i = usize::try_from(chapter?).ok()?;
    m.chapters.get(i)?;
    let name = chapter_name(m, i);
    let head = format!("Chapter {} of {}", i + 1, m.chapters.len());
    if name == format!("Chapter {}", i + 1) {
        Some(head)
    } else {
        Some(format!("{head} \u{b7} {name}"))
    }
}

/// Why a file couldn't play, as a clause.
pub fn failure(f: Failure) -> String {
    let what = match f.kind {
        FailureKind::NotFound => "the file is no longer there",
        FailureKind::Unreadable => "the file can't be read",
        FailureKind::NotMedia => "it isn't a video Tern can play",
        FailureKind::NoVideo => "the file has no picture",
        FailureKind::VideoUnsupported => "its video format isn't supported",
        FailureKind::ModeRefused => "the TV refused its picture mode",
        FailureKind::AudioSink => "the sound output failed",
        FailureKind::Decoder => "the video decoder failed",
        FailureKind::Display => "the display failed",
        FailureKind::Stalled => "no picture came",
        FailureKind::LeftBehind => "the player got stuck",
        FailureKind::NoDisplay => "no TV is connected, or it is off",
        FailureKind::NoPlayer => "the player isn't available",
        FailureKind::Internal => "something went wrong in Tern",
    };
    match f.errno {
        Some(e) => format!("{what} ({})", std::io::Error::from_raw_os_error(e)),
        None => what.to_string(),
    }
}

/// What the player getting stuck means: said wherever the person is.
pub const PLAYER_STUCK: &str = "The player got stuck: Tern is restarting";

/// What Home says when a file ends without being asked to: none for an end the person
/// expects (the file's end, a stop, another file).
pub fn end_message(title: &str, end: End) -> Option<String> {
    match end {
        End::Finished | End::Stopped | End::Replaced => None,
        End::TvStandby => Some(format!("Stopped {title}: the TV went to standby")),
        End::SourceLost => Some(format!("Stopped {title}: the TV switched to another input")),
        End::ModeGone => Some(format!(
            "Stopped {title}: the TV no longer takes its picture mode"
        )),
        End::Failed(Failure {
            kind: FailureKind::LeftBehind,
            ..
        }) => Some(PLAYER_STUCK.to_string()),
        End::Failed(f) => Some(format!("Couldn't play {title}: {}", failure(f))),
    }
}

/// Why the core didn't open a file, as a clause.
pub fn refusal(r: Refusal) -> &'static str {
    match r {
        Refusal::Busy | Refusal::Backlog => "Tern is busy, try again in a moment",
        Refusal::NoPlayer => "the player isn't available",
        Refusal::InUse => "it is open already",
        Refusal::NotCurrent => "it was asked for too late",
        Refusal::NoSuchTrack => "that track isn't in the file",
        Refusal::NotPlayable => "that track can't play here",
    }
}

/// A track choice the core refused, in words.
pub fn track_refused(r: Refusal) -> &'static str {
    match r {
        Refusal::NotPlayable => "That track can't play here",
        Refusal::NoSuchTrack => "That track isn't in this file",
        Refusal::Busy | Refusal::Backlog => "Tern is busy: try again in a moment",
        Refusal::NoPlayer => "The player isn't available",
        Refusal::InUse | Refusal::NotCurrent => "That file has ended",
    }
}

/// A file going on without something, in words.
pub fn fallback(f: Fallback) -> &'static str {
    match f {
        Fallback::Silent => "Playing without sound: the sound output failed",
        Fallback::Sdr => "Playing in SDR: the TV refused HDR",
        Fallback::UiMode => "Playing in the TV's usual mode: it refused the video's",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::playback::fake::{sample_audio, sample_media, sample_output};

    #[test]
    fn the_facts_read_as_people_write_them() {
        let m = sample_media("Film 2160p.mkv");
        assert_eq!(
            video(Some(&m)),
            "HEVC \u{b7} 3840\u{d7}2160 \u{b7} 23.976 fps \u{b7} 10-bit \u{b7} HDR10"
        );
        assert_eq!(
            audio_now(Some(&m), Some(&sample_audio("Film 2160p.mkv"))),
            "English \u{b7} TrueHD Atmos 7.1 \u{b7} passed through"
        );
        assert_eq!(
            display(Some(&sample_output("Film 2160p.mkv"))),
            "3840\u{d7}2160 at 23.976 Hz \u{b7} HDR10 \u{b7} 12-bit (rate matched)"
        );
        assert_eq!(decoder(Some(&Decoding::Hardware)), "Hardware");
        assert_eq!(frame_rate(Rational::new(24, 1)).as_deref(), Some("24"));
        assert_eq!(refresh(Rational::new(60, 1)).as_deref(), Some("60 Hz"));
        let c = Counters {
            shown: 1234,
            dropped: 3,
            repeated: 1,
            ..Counters::default()
        };
        assert_eq!(
            frames(&c, 2400),
            "1,234 shown \u{b7} 3 dropped \u{b7} 1 repeated \u{b7} A/V +2.4 ms"
        );
        assert_eq!(av_offset(-800), "-0.8 ms");
        assert_eq!(clock(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn tracks_and_chapters_are_named() {
        let m = sample_media("Film 1080p.mkv");
        let (label, detail) = audio_item(&m.audio[1]);
        assert_eq!(label, "English \u{b7} Commentary");
        assert!(detail.starts_with("AAC 2.0"), "{detail}");
        assert!(unplayable(&m.audio[2]).is_some());
        assert!(unplayable(&m.audio[0]).is_none());
        let (_, detail) = subtitle_item(&m.subtitles[2]);
        assert!(detail.ends_with("can't be shown"), "{detail}");
        let film = sample_media("Film 2160p.mkv");
        assert_eq!(chapter_name(&film, 0), "Chapter 1");
        assert_eq!(chapter_name(&film, 6), "The Long Night");
        assert_eq!(
            chapter_label(Some(&film), Some(6)).as_deref(),
            Some("Chapter 7 of 13 \u{b7} The Long Night")
        );
        assert_eq!(
            chapter_label(Some(&film), Some(0)).as_deref(),
            Some("Chapter 1 of 13")
        );
        assert_eq!(chapter_label(Some(&m), Some(0)), None);
    }

    #[test]
    fn every_end_says_why_unless_asked_for() {
        assert_eq!(end_message("A", End::Stopped), None);
        assert_eq!(end_message("A", End::Finished), None);
        assert_eq!(
            end_message("A", End::TvStandby).as_deref(),
            Some("Stopped A: the TV went to standby")
        );
        let stuck = End::Failed(Failure {
            kind: FailureKind::LeftBehind,
            errno: None,
        });
        assert_eq!(end_message("A", stuck).as_deref(), Some(PLAYER_STUCK));
        let failed = End::Failed(Failure {
            kind: FailureKind::Unreadable,
            errno: None,
        });
        assert_eq!(
            end_message("A", failed).as_deref(),
            Some("Couldn't play A: the file can't be read")
        );
    }
}
