// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! `--play <file>`: one file, no UI or input, a status line a second, stopped by SIGTERM or
//! SIGINT, the screen back in SDR afterwards. With `--exercise <s>`, every `s` seconds the
//! next of: pause, play, seek forward 60 s, seek back 30 s (seek and pause tests without a
//! remote). `--probe`: what the Pi has, without playing.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use tern_core::settings::Settings;
use tern_core::status::{Dynamic, PlayerControl, PlayerEvent, PlayerState, PlayerStatus};
use tern_display::Display;

use crate::signals::StopSignals;

fn settings() -> Settings {
    let (settings, warnings) = Settings::from_env();
    for w in warnings {
        eprintln!("tern-shell: {w}");
    }
    settings
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn dynamic(d: Dynamic) -> &'static str {
    match d {
        Dynamic::Sdr => "SDR",
        Dynamic::Hdr10 => "HDR10",
        Dynamic::Hlg => "HLG",
    }
}

/// The one-line status the journal gets every second.
pub fn status_line(st: &PlayerStatus) -> String {
    let state = match &st.state {
        PlayerState::Idle => "idle".to_string(),
        PlayerState::Opening => "opening".into(),
        PlayerState::Playing => "playing".into(),
        PlayerState::Paused => "paused".into(),
        PlayerState::Ended => "ended".into(),
        PlayerState::Failed(e) => format!("failed ({e})"),
    };
    let display = match &st.display {
        Some(d) => format!(
            "{}x{}@{}.{:03} ({}) {} {} bpc {}",
            d.width,
            d.height,
            d.refresh_millihertz / 1000,
            d.refresh_millihertz % 1000,
            if d.mode_match.is_empty() {
                "-"
            } else {
                &d.mode_match
            },
            dynamic(d.dynamic),
            if d.max_bpc == 0 {
                "?".to_string()
            } else {
                d.max_bpc.to_string()
            },
            if d.colorspace.is_empty() {
                "?"
            } else {
                &d.colorspace
            }
        ),
        None => "no mode set".into(),
    };
    let audio = match &st.audio {
        Some(a) if a.passthrough => format!(
            "{}{}{} -> IEC 61937 {} Hz {} ch{}",
            a.codec,
            if a.atmos { " Atmos" } else { "" },
            if a.language.is_empty() {
                String::new()
            } else {
                format!(" {}", a.language)
            },
            a.wire_rate,
            a.wire_channels,
            if a.hbr { " HBR" } else { "" }
        ),
        Some(a) => format!(
            "{} silent ({})",
            if a.codec.is_empty() { "-" } else { &a.codec },
            a.note
        ),
        None => "-".into(),
    };
    let c = &st.counters;
    format!(
        "status: {state} {}/{} | {display} | {audio} | shown {} dropped {} (jumps {}, decoding {}) repeated {} late {} underruns {} corrupt {} errors {} | A/V {:+.1} ms",
        clock(st.position),
        clock(st.duration),
        c.shown,
        c.dropped,
        c.dropped_in_jumps,
        c.dropped_decoding,
        c.repeated,
        c.late,
        c.audio_underruns,
        c.corrupt,
        c.decode_errors,
        st.av_offset_micros as f64 / 1000.0
    )
}

pub fn play(path: &Path, exercise: Option<u64>, stop: &StopSignals) -> ExitCode {
    let settings = settings();
    eprintln!("tern-shell: settings: {}", settings.describe());
    let display = match Display::open(&settings) {
        Ok(d) => Arc::new(d),
        Err(e) => {
            eprintln!("tern-shell: no display: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (tx, rx) = mpsc::channel();
    let mut player = match tern_media::hw_player(display.clone(), settings, tx) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("tern-shell: no player: {e}");
            return ExitCode::FAILURE;
        }
    };
    player.open(path);
    let mut code = ExitCode::SUCCESS;
    let mut done = false;
    let mut seconds = 0u64;
    let mut step = 0u64;
    while !done {
        match stop.wait_timeout(Duration::from_secs(1)) {
            Ok(Some(signal)) => {
                eprintln!("tern-shell: {signal}: stopping");
                done = true;
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("tern-shell: waiting for a stop signal failed: {e}");
                code = ExitCode::FAILURE;
                done = true;
            }
        }
        while let Ok(ev) = rx.try_recv() {
            eprintln!("tern-shell: event {ev:?}");
            match ev {
                PlayerEvent::Ended => done = true,
                PlayerEvent::Failed(_) => {
                    code = ExitCode::FAILURE;
                    done = true;
                }
                PlayerEvent::Opening
                | PlayerEvent::Started
                | PlayerEvent::ModeChanged
                | PlayerEvent::Paused
                | PlayerEvent::Resumed
                | PlayerEvent::Seeking
                | PlayerEvent::Seeked
                | PlayerEvent::Stopped
                | PlayerEvent::LeftBehind
                | PlayerEvent::Changed
                | PlayerEvent::TrackDone(_)
                | PlayerEvent::SubtitleAdded(_)
                | PlayerEvent::Fallback(..) => {}
            }
        }
        eprintln!("{}", status_line(&player.status()));
        seconds += 1;
        if let Some(every) = exercise
            && !done
            && seconds.is_multiple_of(every)
            && player.status().state != PlayerState::Opening
        {
            match step % 4 {
                0 => player.pause(),
                1 => player.play(),
                2 => player.seek(60.0, true),
                _ => player.seek(-30.0, true),
            }
            eprintln!(
                "tern-shell: exercise step {}",
                ["pause", "play", "seek +60 s", "seek -30 s"][(step % 4) as usize]
            );
            step += 1;
        }
    }
    // the player joins its threads and puts the UI mode back; the display, dropped last,
    // makes sure the output is SDR
    drop(player);
    drop(display);
    eprintln!("tern-shell: done");
    code
}

pub fn probe() -> ExitCode {
    let settings = settings();
    println!("settings: {}", settings.describe());
    print!("{}", tern_display::probe_report(&settings));
    print!("{}", tern_media::probe_report(&settings));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_core::status::{AudioInfo, Counters, DisplayInfo};

    #[test]
    fn the_status_line_says_everything_the_journal_needs() {
        let st = PlayerStatus {
            state: PlayerState::Playing,
            name: "film.mkv".into(),
            opened: 1,
            position: Duration::from_secs(3725),
            duration: Duration::from_secs(7200),
            video: None,
            display: Some(DisplayInfo {
                width: 3840,
                height: 2160,
                refresh_millihertz: 23976,
                dynamic: Dynamic::Hdr10,
                max_bpc: 12,
                colorspace: "BT2020_RGB".into(),
                output_format: String::new(),
                mode_match: "exact".into(),
            }),
            audio: Some(AudioInfo {
                codec: "TrueHD".into(),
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
            }),
            subtitles: String::new(),
            audio_tracks: 1,
            counters: Counters {
                shown: 89000,
                dropped: 1,
                repeated: 2,
                late: 3,
                audio_underruns: 0,
                dropped_in_jumps: 0,
                dropped_decoding: 0,
                corrupt: 0,
                decode_errors: 0,
            },
            av_offset_micros: -1250,
            chapters: Arc::default(),
            ..PlayerStatus::default()
        };
        assert_eq!(
            status_line(&st),
            "status: playing 1:02:05/2:00:00 | 3840x2160@23.976 (exact) HDR10 12 bpc BT2020_RGB | \
             TrueHD Atmos eng -> IEC 61937 192000 Hz 8 ch HBR | shown 89000 dropped 1 (jumps 0, decoding 0) repeated 2 \
             late 3 underruns 0 corrupt 0 errors 0 | A/V -1.2 ms"
        );
        let idle = status_line(&PlayerStatus::default());
        assert!(
            idle.starts_with("status: idle 0:00:00/0:00:00 | no mode set | - |"),
            "{idle}"
        );
    }
}
