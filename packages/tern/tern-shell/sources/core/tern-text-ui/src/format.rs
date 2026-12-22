// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The playback overlay's words, from what the core tells of a session's file
//! (`tern_api::playback::status` and `tracks`): times, rates, the video, the display as set,
//! the audio, the subtitles, the chapter and the counters. Pure; what the overlay shows is
//! tested here, not in pixels. The wording is the overlay's own (since ADR-0011's step 9 the
//! core says none of it); the reasons in the audio's note read as the core's journal words
//! them, so the screen and the log say the same.

use std::time::Duration;

use tern_api::playback::status::{
    Counters, Decoding, Dynamic, Media, ModeMatch, Output, PixelEncoding, PlayState, Progress,
    RateMatch, Rational, SizeMatch, Threading,
};
use tern_api::playback::tracks::{
    AudioState, AudioTrack, Bitstream, ChosenBy, Delivery, NotDecoded, NotPassed, PassRefusal,
    Playable, SubtitleFailure, SubtitleOrigin, SubtitleSelection, SubtitleState, SubtitleTrack,
    TrackId,
};

/// `1:02:03` from an hour on, `2:03` below.
pub fn time(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// A frame rate: `23.976`, `24`, `29.97`, `59.94`; `?` when unknown.
pub fn frame_rate(rate: Option<Rational>) -> String {
    let Some(r) = rate else {
        return "?".to_string();
    };
    // a rational's parts are never zero
    let (num, den) = (r.num(), r.den());
    if num % den == 0 {
        return (num / den).to_string();
    }
    let s = format!("{:.3}", num as f64 / den as f64);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A refresh rate to the millihertz: `23.976 Hz`, `60.000 Hz`.
pub fn refresh(rate: Option<Rational>) -> String {
    // in u128: a pixel clock's numerator times 1000 stays far inside it
    let millihertz = rate.map_or(0, |r| {
        let (num, den) = (u128::from(r.num()), u128::from(r.den()));
        (num * 1000 + den / 2) / den
    });
    format!("{}.{:03} Hz", millihertz / 1000, millihertz % 1000)
}

/// A sample rate: `48 kHz`, `44.1 kHz`, `192 kHz`.
pub fn sample_rate(hz: u32) -> String {
    if hz.is_multiple_of(1000) {
        format!("{} kHz", hz / 1000)
    } else {
        let s = format!("{:.1}", hz as f64 / 1000.0);
        format!("{} kHz", s.trim_end_matches('0').trim_end_matches('.'))
    }
}

pub fn dynamic(d: Dynamic) -> &'static str {
    match d {
        Dynamic::Sdr => "SDR",
        Dynamic::Hdr10 => "HDR10",
        Dynamic::Hlg => "HLG",
    }
}

/// A codec's name (FFmpeg's) as people know it.
pub fn codec(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "hevc" | "h265" => "HEVC".to_string(),
        "h264" | "avc" => "H.264".to_string(),
        "truehd" => "TrueHD".to_string(),
        "eac3" | "e-ac3" => "E-AC-3".to_string(),
        "ac3" => "AC-3".to_string(),
        "dts" => "DTS".to_string(),
        "aac" => "AAC".to_string(),
        "flac" => "FLAC".to_string(),
        "" => "?".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

/// A bitstream format as people know it.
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

/// A bitstream format as the audio's reasons name it (the core's journal's names).
fn format_name(b: Bitstream) -> &'static str {
    match b {
        Bitstream::Ac3 => "AC3",
        Bitstream::Eac3 => "E-AC3",
        Bitstream::TrueHd => "TrueHD",
        Bitstream::Dts => "DTS",
        Bitstream::DtsHdMa => "DTS-HD MA",
        Bitstream::DtsHdHra => "DTS-HD HRA",
    }
}

pub fn state(s: PlayState) -> &'static str {
    match s {
        PlayState::Opening => "Opening…",
        PlayState::Playing => "Playing",
        PlayState::Paused => "Paused",
    }
}

/// The decoder: `hardware`, or `software h264, 4 frame threads` (`, bwdif` while it
/// deinterlaces).
pub fn decoder(d: &Decoding) -> String {
    match d {
        Decoding::Hardware => "hardware".to_string(),
        Decoding::Software(s) => {
            let threads = match (s.threads, s.threading) {
                (..=1, _) => "1 thread".to_string(),
                (n, Threading::Frame) => format!("{n} frame threads"),
                (n, Threading::Slice) => format!("{n} slice threads"),
                (n, Threading::Unknown) => format!("{n} threads"),
            };
            let bwdif = if s.deinterlacing { ", bwdif" } else { "" };
            format!("software {}, {threads}{bwdif}", s.decoder)
        }
    }
}

/// `HEVC 3840×2160 · 23.976 fps · 10-bit · HDR10 · hardware`; the decoder once it is open.
pub fn video(media: Option<&Media>, decoding: Option<&Decoding>) -> String {
    let Some(v) = media.map(|m| &m.video) else {
        return "—".to_string();
    };
    let mut s = format!(
        "{} {}×{} · {} fps · {}-bit · {}",
        codec(&v.codec),
        v.width,
        v.height,
        frame_rate(v.frame_rate),
        v.bit_depth,
        dynamic(v.dynamic)
    );
    if let Some(d) = decoding {
        s.push_str(" · ");
        s.push_str(&decoder(d));
    }
    s
}

/// How the mode was chosen: `exact`, `2x`, `exact, content size`, `no match`; `off` when the
/// refresh rate isn't adjusted and the UI mode stayed.
pub fn mode_match(m: ModeMatch) -> String {
    match (m.adjusting, m.size, m.rate) {
        (false, SizeMatch::Ui, RateMatch::Exact | RateMatch::Multiple(_) | RateMatch::None) => {
            "off".to_string()
        }
        (true, SizeMatch::Ui, RateMatch::Exact) => "exact".to_string(),
        (true, SizeMatch::Ui, RateMatch::Multiple(n)) => format!("{n}x"),
        (true, SizeMatch::Ui, RateMatch::None) => "no match".to_string(),
        (_, SizeMatch::Other, RateMatch::Exact) => "exact, other size".to_string(),
        (_, SizeMatch::Other, RateMatch::Multiple(n)) => format!("{n}x, other size"),
        (_, SizeMatch::Other, RateMatch::None) => "no match, other size".to_string(),
        (_, SizeMatch::Content, RateMatch::Exact) => "exact, content size".to_string(),
        (_, SizeMatch::Content, RateMatch::Multiple(n)) => format!("{n}x, content size"),
        (_, SizeMatch::Content, RateMatch::None) => "content size, refresh rate kept".to_string(),
    }
}

pub fn encoding(e: PixelEncoding) -> &'static str {
    match e {
        PixelEncoding::Rgb => "RGB",
        PixelEncoding::Ycbcr444 => "YCbCr 4:4:4",
        PixelEncoding::Ycbcr422 => "YCbCr 4:2:2",
        PixelEncoding::Ycbcr420 => "YCbCr 4:2:0",
    }
}

/// `3840×2160 @ 23.976 Hz (exact) · HDR10 · 12 bpc · BT2020_RGB · YCbCr 4:2:2`.
pub fn display(o: Option<&Output>) -> String {
    let Some(o) = o else {
        return "not set yet".to_string();
    };
    let mut parts = vec![
        format!(
            "{}×{} @ {} ({})",
            o.mode.width,
            o.mode.height,
            refresh(o.mode.refresh),
            mode_match(o.matched)
        ),
        dynamic(o.dynamic).to_string(),
    ];
    if let Some(bpc) = o.max_bpc {
        parts.push(format!("{bpc} bpc"));
    }
    if let Some(c) = &o.colorimetry {
        parts.push(c.clone());
    }
    if let Some(e) = o.encoding {
        parts.push(encoding(e).to_string());
    }
    parts.join(" · ")
}

/// Why a format isn't passed through, after the track's name.
fn not_passed(why: NotPassed) -> String {
    match why {
        NotPassed::AllOff => "passthrough is off (the settings, or TERN_PASSTHROUGH)".into(),
        NotPassed::FormatOff => "its passthrough is off (the settings, or TERN_PASSTHROUGH)".into(),
        NotPassed::NoLinkRate => "no IEC 61937 rate the HDMI output takes".into(),
        NotPassed::NotListed => "the sink's ELD doesn't list it".into(),
        NotPassed::DriverRefuses { rate, channels } => format!(
            "the sink's ELD allows no {rate} Hz {channels} ch, so the HDMI audio driver would refuse it"
        ),
    }
}

/// `#2 DTS-HD MA at 48000 Hz: ...`: a format refused for a track, named.
fn not_passed_named(t: &AudioTrack, format: Bitstream, why: NotPassed) -> String {
    let at = match why {
        NotPassed::NoLinkRate | NotPassed::DriverRefuses { .. } => {
            format!(" at {} Hz", t.rate.unwrap_or(0))
        }
        NotPassed::AllOff | NotPassed::FormatOff | NotPassed::NotListed => String::new(),
    };
    format!(
        "#{} {}{at}: {}",
        t.id.0,
        format_name(format),
        not_passed(why)
    )
}

/// Why a track isn't passed through, without its name (its DTS core's too).
fn pass_refusal(r: PassRefusal) -> String {
    match r.core {
        Some(core) => format!(
            "{}; as its DTS core: {}",
            not_passed(r.why),
            not_passed(core)
        ),
        None => not_passed(r.why),
    }
}

fn not_decoded(t: &AudioTrack, why: NotDecoded) -> String {
    match why {
        NotDecoded::NoDecoder => "FFmpeg has no decoder for it".into(),
        NotDecoded::NoChannelsOrRate => "no channels or rate in the file".into(),
        NotDecoded::TooManyChannels { max } => {
            format!("{} channels, more than Tern decodes ({max})", t.channels)
        }
    }
}

/// Why a track can't play at all, named: the journal's words.
fn unplayable(t: &AudioTrack) -> Option<String> {
    let Playable::No {
        not_passed: pass,
        not_decoded: dec,
    } = t.playable
    else {
        return None;
    };
    Some(match (t.bitstream, pass) {
        (Some(format), Some(r)) => {
            let mut s = not_passed_named(t, format, r.why);
            if let Some(core) = r.core {
                s.push_str(&format!("; as its DTS core: {}", not_passed(core)));
            }
            format!("{s}; {}", not_decoded(t, dec))
        }
        (Some(_), None) | (None, Some(_)) | (None, None) => {
            format!("#{} {}: {}", t.id.0, t.codec, not_decoded(t, dec))
        }
    })
}

/// `TrueHD Atmos · eng · 48 kHz 8 ch · passthrough, HDMI 192 kHz 8 ch HBR` (the track's
/// language as the file tags it, when it does); decoded: `decoded, PCM 48 kHz 2 ch, downmix
/// 5.1 to 2.0`, and why it wasn't passed through, and (as the core chose at the start) why
/// the tracks that can't play can't. Nothing on the wire (no track can play, or the output
/// failed): `no sound: <why>`.
pub fn audio(media: Option<&Media>, a: Option<&AudioState>) -> String {
    let (Some(m), Some(a)) = (media, a) else {
        return "—".to_string();
    };
    let track = a.track.and_then(|id| m.audio.iter().find(|t| t.id == id));
    let others = || -> Vec<String> {
        match a.chosen_by {
            ChosenBy::Core => m.audio.iter().filter_map(unplayable).collect(),
            ChosenBy::Request => Vec::new(),
        }
    };
    let head = |codec: String, t: &AudioTrack, atmos: bool| {
        let atmos = if atmos { " Atmos" } else { "" };
        let language = if t.language.is_empty() {
            String::new()
        } else {
            format!(" · {}", t.language)
        };
        format!(
            "{codec}{atmos}{language} · {} {} ch",
            sample_rate(t.rate.unwrap_or(0)),
            t.channels
        )
    };
    let (Some(t), Some(delivery)) = (track, a.delivery) else {
        // no track plays: the first one's facts, and why none can
        return match m.audio.first() {
            None => "? · 0 kHz 0 ch · no audio stream".to_string(),
            Some(first) => format!(
                "{} · no sound: {}",
                head(codec(&first.codec), first, false),
                others().join("; ")
            ),
        };
    };
    let name = match delivery {
        Delivery::Passthrough { format, .. } => bitstream(format).to_string(),
        Delivery::Decoded { .. } => t
            .bitstream
            .map_or_else(|| codec(&t.codec), |b| bitstream(b).to_string()),
    };
    let head = head(name, t, t.atmos);
    if let Some(f) = a.failed {
        let errno = f
            .errno
            .map(|e| format!(": {}", std::io::Error::from_raw_os_error(e)))
            .unwrap_or_default();
        return format!("{head} · no sound: the audio output failed{errno}");
    }
    let path = match delivery {
        Delivery::Passthrough {
            rate,
            channels,
            hbr,
            ..
        } => format!(
            "passthrough, HDMI {} {channels} ch{}",
            sample_rate(rate),
            if hbr { " HBR" } else { "" }
        ),
        Delivery::Decoded {
            rate,
            channels,
            downmix,
        } => {
            let downmix = downmix.map_or_else(String::new, |d| {
                format!(
                    ", downmix {}.{} to {}.{}",
                    d.from.main, d.from.lfe, d.to.main, d.to.lfe
                )
            });
            format!("decoded, PCM {} {channels} ch{downmix}", sample_rate(rate))
        }
    };
    let mut note = Vec::new();
    match (delivery, t.playable) {
        (
            Delivery::Passthrough { .. },
            Playable::Passthrough {
                not_whole: Some(why),
                ..
            },
        ) => note.push(format!("as its DTS core: {}", not_passed(why))),
        (
            Delivery::Decoded { .. },
            Playable::Decoded {
                not_passed: Some(r),
            },
        ) => note.push(pass_refusal(r)),
        (Delivery::Passthrough { .. } | Delivery::Decoded { .. }, _) => {}
    }
    note.extend(others());
    if note.is_empty() {
        format!("{head} · {path}")
    } else {
        format!("{head} · {path} ({})", note.join("; "))
    }
}

/// A subtitle track: `#3 eng PGS forced default SDH external, "Title"`.
pub fn subtitle_track(t: &SubtitleTrack) -> String {
    let kind = match t.codec.as_str() {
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
    };
    let language = if t.language.is_empty() {
        "(no language)"
    } else {
        &t.language
    };
    let mut out = format!("#{} {language} {kind}", t.id.0);
    for (on, what) in [
        (t.flags.forced, "forced"),
        (t.flags.default, "default"),
        (t.flags.hearing_impaired, "SDH"),
        (t.origin == SubtitleOrigin::Beside, "external"),
        (t.origin == SubtitleOrigin::Online, "online"),
    ] {
        if on {
            out.push(' ');
            out.push_str(what);
        }
    }
    if !t.title.is_empty() {
        out.push_str(&format!(", {:?}", t.title));
    }
    out
}

/// What subtitles show: `Off`, `Forced only: none`, `Forced only: #3 eng PGS forced`, a track;
/// ` (can't be decoded)` when it couldn't show as the file opened, ` (can't be shown)` on a
/// change since. None for a file without subtitle tracks.
pub fn subtitles(media: Option<&Media>, s: Option<&SubtitleState>) -> Option<String> {
    let (m, s) = (media?, s?);
    if m.subtitles.is_empty() {
        return None;
    }
    let name = |id: TrackId| {
        m.subtitles
            .iter()
            .find(|t| t.id == id)
            .map_or(format!("#{}", id.0), subtitle_track)
    };
    let mut out = match s.selection {
        SubtitleSelection::Off => "Off".to_string(),
        SubtitleSelection::Forced(None) => "Forced only: none".to_string(),
        SubtitleSelection::Forced(Some(f)) => format!("Forced only: {}", name(f.track)),
        SubtitleSelection::Track(id) => name(id),
    };
    match s.failed {
        None => {}
        Some(SubtitleFailure::Opening) => out.push_str(" (can't be decoded)"),
        Some(SubtitleFailure::Change) => out.push_str(" (can't be shown)"),
    }
    Some(out)
}

/// "Chapter 7/13 · The Long Night": where the position is, by the file's chapters, its title
/// left out when the muxer made one up ("Chapter 07"). None without chapters to move between.
pub fn chapter(media: Option<&Media>, progress: Option<&Progress>) -> Option<String> {
    chapter_label(media, progress?.chapter)
}

/// The same for the chapter of index `chapter` (where the skips on their way go, say).
pub fn chapter_label(media: Option<&Media>, chapter: Option<u32>) -> Option<String> {
    let chapters = &media?.chapters;
    let c = usize::try_from(chapter?).ok()?;
    let title = chapters.get(c)?.title.trim();
    let mut s = format!("Chapter {}/{}", c + 1, chapters.len());
    if !title.is_empty() && !generic_title(title) {
        s.push_str(" · ");
        s.push_str(title);
    }
    Some(s)
}

/// "Chapter 3", "Chapter 03", "chapter3": what muxers write when the disc had no titles.
fn generic_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.strip_prefix("chapter").is_some_and(|rest| {
        let rest = rest.trim();
        !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
    })
}

/// `shown 1234 · dropped 3 (2 in jumps) · repeated 1 · late 0 · corrupt 0 · underruns 0 ·
/// A/V +2.4 ms`.
pub fn counters(c: &Counters, av_offset_micros: i64) -> String {
    let jumps = if c.dropped_in_jumps > 0 {
        format!(" ({} in jumps)", c.dropped_in_jumps)
    } else {
        String::new()
    };
    format!(
        "shown {} · dropped {}{jumps} · repeated {} · late {} · corrupt {} · underruns {} · A/V {}",
        c.shown,
        c.dropped,
        c.repeated,
        c.late,
        c.corrupt,
        c.audio_underruns,
        av_offset(av_offset_micros)
    )
}

/// `+2.4 ms`, `-0.8 ms`.
pub fn av_offset(micros: i64) -> String {
    let sign = if micros < 0 { '-' } else { '+' };
    let tenths = (micros.unsigned_abs() + 50) / 100;
    format!("{sign}{}.{} ms", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests;
