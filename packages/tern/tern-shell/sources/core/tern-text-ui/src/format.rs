// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! `PlayerStatus` as text for the playback overlay: times, rates, the video, the display as
//! set, the audio and the counters. Pure; what the overlay shows is tested here, not in
//! pixels.

use std::time::Duration;

use tern_core::status::{AudioInfo, Counters, DisplayInfo, Dynamic, PlayerState, VideoInfo};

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

/// A frame rate fraction: `23.976`, `24`, `29.97`, `59.94`.
pub fn frame_rate((num, den): (u32, u32)) -> String {
    if den == 0 || num == 0 {
        return "?".to_string();
    }
    if num % den == 0 {
        return (num / den).to_string();
    }
    let s = format!("{:.3}", num as f64 / den as f64);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// A refresh rate in millihertz, exactly: `23.976 Hz`, `60.000 Hz`.
pub fn refresh(millihertz: u32) -> String {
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

/// A codec's name as people know it.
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

pub fn state(s: &PlayerState) -> String {
    match s {
        PlayerState::Idle => "Stopped".to_string(),
        PlayerState::Opening => "Opening…".to_string(),
        PlayerState::Playing => "Playing".to_string(),
        PlayerState::Paused => "Paused".to_string(),
        PlayerState::Ended => "Ended".to_string(),
        PlayerState::Failed(reason) => format!("Failed: {reason}"),
    }
}

/// `HEVC 3840×2160 · 23.976 fps · 10-bit · HDR10 · hardware`; a software decoder as the
/// player names it (`software h264, 4 threads`).
pub fn video(v: Option<&VideoInfo>) -> String {
    let Some(v) = v else { return "—".to_string() };
    let decoder = if !v.decoder.is_empty() {
        v.decoder.as_str()
    } else if v.hardware {
        "hardware"
    } else {
        "software"
    };
    format!(
        "{} {}×{} · {} fps · {}-bit · {} · {decoder}",
        codec(&v.codec),
        v.width,
        v.height,
        frame_rate(v.frame_rate),
        v.bit_depth,
        dynamic(v.dynamic)
    )
}

/// `3840×2160 @ 23.976 Hz (exact) · HDR10 · 12 bpc · BT2020_RGB · YCbCr 4:2:2`.
pub fn display(d: Option<&DisplayInfo>) -> String {
    let Some(d) = d else {
        return "not set yet".to_string();
    };
    let mut mode = format!(
        "{}×{} @ {}",
        d.width,
        d.height,
        refresh(d.refresh_millihertz)
    );
    if !d.mode_match.is_empty() {
        mode.push_str(&format!(" ({})", d.mode_match));
    }
    let mut parts = vec![mode];
    parts.push(dynamic(d.dynamic).to_string());
    if d.max_bpc > 0 {
        parts.push(format!("{} bpc", d.max_bpc));
    }
    if !d.colorspace.is_empty() {
        parts.push(d.colorspace.clone());
    }
    if !d.output_format.is_empty() {
        parts.push(d.output_format.clone());
    }
    parts.join(" · ")
}

/// `TrueHD Atmos · eng · 48 kHz 8 ch · passthrough, HDMI 192 kHz 8 ch HBR` (the stream's
/// language as the file tags it, when it does); decoded: `decoded, PCM 48 kHz 2 ch, downmix
/// 5.1 to 2.0`, and why it wasn't passed through. Nothing on the wire (FFmpeg can't decode
/// the track, or the output failed): `no sound: <why>`.
pub fn audio(a: Option<&AudioInfo>) -> String {
    let Some(a) = a else { return "—".to_string() };
    let atmos = if a.atmos { " Atmos" } else { "" };
    let hbr = if a.hbr { " HBR" } else { "" };
    let wire = format!("{} {} ch{hbr}", sample_rate(a.wire_rate), a.wire_channels);
    let mut path = if a.passthrough {
        format!("passthrough, HDMI {wire}")
    } else if a.wire_rate == 0 {
        String::new()
    } else {
        let downmix = if a.downmix.is_empty() {
            String::new()
        } else {
            format!(", downmix {}", a.downmix)
        };
        format!("decoded, PCM {wire}{downmix}")
    };
    if path.is_empty() {
        path = if a.note.is_empty() {
            "no sound".into()
        } else if a.note.starts_with("no sound") || a.note == "no audio stream" {
            a.note.clone()
        } else {
            format!("no sound: {}", a.note)
        };
    } else if !a.note.is_empty() {
        path.push_str(&format!(" ({})", a.note));
    }
    let language = if a.language.is_empty() {
        String::new()
    } else {
        format!(" · {}", a.language)
    };
    format!(
        "{}{atmos}{language} · {} {} ch · {path}",
        codec(&a.codec),
        sample_rate(a.stream_rate),
        a.stream_channels
    )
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
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(time(Duration::from_secs(0)), "0:00");
        assert_eq!(time(Duration::from_secs(83)), "1:23");
        assert_eq!(time(Duration::from_secs(3723)), "1:02:03");
        assert_eq!(time(Duration::from_millis(59_999)), "0:59");
    }

    #[test]
    fn rates() {
        assert_eq!(frame_rate((24000, 1001)), "23.976");
        assert_eq!(frame_rate((30000, 1001)), "29.97");
        assert_eq!(frame_rate((60000, 1001)), "59.94");
        assert_eq!(frame_rate((25, 1)), "25");
        assert_eq!(frame_rate((50000, 1000)), "50");
        assert_eq!(frame_rate((0, 0)), "?");
        assert_eq!(refresh(23976), "23.976 Hz");
        assert_eq!(refresh(60000), "60.000 Hz");
        assert_eq!(refresh(59940), "59.940 Hz");
        assert_eq!(sample_rate(48000), "48 kHz");
        assert_eq!(sample_rate(44100), "44.1 kHz");
        assert_eq!(sample_rate(192000), "192 kHz");
    }

    #[test]
    fn lines_for_an_hdr10_truehd_film() {
        let v = VideoInfo {
            codec: "hevc".into(),
            width: 3840,
            height: 2160,
            frame_rate: (24000, 1001),
            bit_depth: 10,
            dynamic: Dynamic::Hdr10,
            hardware: true,
            decoder: String::new(),
            ..VideoInfo::default()
        };
        assert_eq!(
            video(Some(&v)),
            "HEVC 3840×2160 · 23.976 fps · 10-bit · HDR10 · hardware"
        );
        // a software decoder as the player names it
        let sw = VideoInfo {
            codec: "h264".into(),
            width: 1920,
            height: 1080,
            frame_rate: (25, 1),
            bit_depth: 8,
            dynamic: Dynamic::Sdr,
            hardware: false,
            decoder: "software h264, 4 threads, bwdif".into(),
            ..VideoInfo::default()
        };
        assert!(
            video(Some(&sw)).ends_with("· software h264, 4 threads, bwdif"),
            "{}",
            video(Some(&sw))
        );
        let d = DisplayInfo {
            width: 3840,
            height: 2160,
            refresh_millihertz: 23976,
            dynamic: Dynamic::Hdr10,
            max_bpc: 12,
            colorspace: "BT2020_RGB".into(),
            output_format: "YCbCr 4:2:2".into(),
            mode_match: "exact".into(),
        };
        assert_eq!(
            display(Some(&d)),
            "3840×2160 @ 23.976 Hz (exact) · HDR10 · 12 bpc · BT2020_RGB · YCbCr 4:2:2"
        );
        let a = AudioInfo {
            codec: "truehd".into(),
            language: "eng".into(),
            passthrough: true,
            atmos: true,
            stream_rate: 48000,
            stream_channels: 8,
            wire_rate: 192000,
            wire_channels: 8,
            hbr: true,
            note: String::new(),
            downmix: String::new(),
            ..AudioInfo::default()
        };
        assert_eq!(
            audio(Some(&a)),
            "TrueHD Atmos · eng · 48 kHz 8 ch · passthrough, HDMI 192 kHz 8 ch HBR"
        );
        let pcm = AudioInfo {
            codec: "eac3".into(),
            stream_rate: 48000,
            stream_channels: 6,
            wire_rate: 48000,
            wire_channels: 6,
            note: "the sink doesn't list E-AC3".into(),
            ..Default::default()
        };
        assert_eq!(
            audio(Some(&pcm)),
            "E-AC-3 · 48 kHz 6 ch · decoded, PCM 48 kHz 6 ch (the sink doesn't list E-AC3)"
        );
        let stereo = AudioInfo {
            codec: "aac".into(),
            wire_channels: 2,
            downmix: "5.1 to 2.0".into(),
            note: String::new(),
            ..pcm
        };
        assert_eq!(
            audio(Some(&stereo)),
            "AAC · 48 kHz 6 ch · decoded, PCM 48 kHz 2 ch, downmix 5.1 to 2.0"
        );
        // nothing on the wire: no track could go out, or the output failed
        let silent = AudioInfo {
            codec: "dts".into(),
            language: "eng".into(),
            stream_rate: 48000,
            stream_channels: 6,
            note: "no sound: #1 DTS: FFmpeg has no decoder for it".into(),
            ..Default::default()
        };
        assert_eq!(
            audio(Some(&silent)),
            "DTS · eng · 48 kHz 6 ch · no sound: #1 DTS: FFmpeg has no decoder for it"
        );
        let failed = AudioInfo {
            note: "the audio output failed: EIO".into(),
            ..silent
        };
        assert_eq!(
            audio(Some(&failed)),
            "DTS · eng · 48 kHz 6 ch · no sound: the audio output failed: EIO"
        );
        let c = Counters {
            shown: 1234,
            dropped: 3,
            repeated: 1,
            late: 2,
            dropped_in_jumps: 2,
            ..Default::default()
        };
        assert_eq!(
            counters(&c, 2400),
            "shown 1234 · dropped 3 (2 in jumps) · repeated 1 · late 2 · corrupt 0 · underruns 0 · A/V +2.4 ms"
        );
        assert_eq!(av_offset(-850), "-0.9 ms");
        assert_eq!(av_offset(0), "+0.0 ms");
    }

    #[test]
    fn missing_parts() {
        assert_eq!(video(None), "—");
        assert_eq!(display(None), "not set yet");
        assert_eq!(audio(None), "—");
        let d = DisplayInfo {
            width: 1920,
            height: 1080,
            refresh_millihertz: 60000,
            ..Default::default()
        };
        assert_eq!(display(Some(&d)), "1920×1080 @ 60.000 Hz · SDR");
        assert_eq!(
            state(&PlayerState::Failed("no decoder".into())),
            "Failed: no decoder"
        );
    }
}
