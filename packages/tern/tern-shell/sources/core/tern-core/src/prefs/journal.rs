// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings in the journal: one line with each setting, its value as a person reads it
//! and where it comes from (`tern-shell: settings: …`, at start and at each TV connection).
//! The core's own log words, as every crate has its log's; nothing here reaches a UI (the API
//! carries no words, and a UI words the settings its own way).

use super::{
    AUDIO_IDLE_PCM, AUDIO_IDLE_TRUEHD, AUDIO_KEEP_ALIVE, AUDIO_OFFSET, BackdropSize,
    CEC_DEVICE_TYPE, DEFS, Def, Detected, Detection, EXPLORE_TOP_RATED_BY, LIBRARY_BACKDROP_SIZE,
    Lock, PLAYER_SKIP_DELAY, PLAYER_SKIP_WITHOUT_CHAPTERS, PLAYER_SUBTITLE_LANGUAGE, Prefs,
    RatingSource, Shape, UI_RATINGS_ICONS, Unit, VIDEO_HDR10, VIDEO_HLG, VIDEO_REFRESH,
    VIDEO_RESOLUTION, VIDEO_SETTLE, parse_idle_fill, parse_pcm_idle,
};
use crate::language;
use crate::mode::{ModeKey, parse_rate};
use crate::settings::{HdrPolicy, IdleFill, KeepAlive, PcmIdle};
use crate::subtitle::SubtitleMode;

/// The languages' names, for the journal.
const NAMES: [(&str, &str); 37] = [
    ("any", "Any"),
    ("ara", "Arabic"),
    ("bul", "Bulgarian"),
    ("zho", "Chinese"),
    ("hrv", "Croatian"),
    ("ces", "Czech"),
    ("dan", "Danish"),
    ("nld", "Dutch"),
    ("eng", "English"),
    ("fin", "Finnish"),
    ("fra", "French"),
    ("deu", "German"),
    ("ell", "Greek"),
    ("heb", "Hebrew"),
    ("hin", "Hindi"),
    ("hun", "Hungarian"),
    ("isl", "Icelandic"),
    ("ind", "Indonesian"),
    ("ita", "Italian"),
    ("jpn", "Japanese"),
    ("kor", "Korean"),
    ("msa", "Malay"),
    ("nor", "Norwegian"),
    ("fas", "Persian"),
    ("pol", "Polish"),
    ("por", "Portuguese"),
    ("ron", "Romanian"),
    ("rus", "Russian"),
    ("srp", "Serbian"),
    ("slk", "Slovak"),
    ("slv", "Slovenian"),
    ("spa", "Spanish"),
    ("swe", "Swedish"),
    ("tha", "Thai"),
    ("tur", "Turkish"),
    ("ukr", "Ukrainian"),
    ("vie", "Vietnamese"),
];

/// The line: where the detection comes from, then `key=value (source)` for each setting.
pub(super) fn describe(p: &Prefs) -> String {
    let detected = p.detected();
    let mut parts = Vec::new();
    // (a UI's memory of its lists' order is no setting of the box's: left out)
    for d in DEFS
        .iter()
        .filter(|d| !d.key.starts_with("ui.sort.") && d.key != super::SETUP_DONE)
    {
        let from = match p.lock_of(d) {
            Lock::Fixed { variable, .. } => variable.to_string(),
            Lock::Auto => "auto".into(),
            Lock::Info if d.key == super::POWER_SUSPEND_WITH_CEC => "this box can't sleep".into(),
            Lock::Info => "detected".into(),
            Lock::Open if p.store.get(d.key).is_some() => "store".into(),
            Lock::Open
                if matches!(d.shape, Shape::Secret | Shape::Password)
                    && p.keys.get(d.key).is_some() =>
            {
                "image's keys".into()
            }
            Lock::Open if p.image.get(d.key).is_some() => "image".into(),
            Lock::Open => "default".into(),
        };
        parts.push(format!(
            "{}={} ({from})",
            d.key,
            shown(p, d, detected.as_ref())
        ));
    }
    let detection = match p.detection() {
        Detection::Live(n) => format!("detected from {}", sink(&n)),
        Detection::Cached(n) => format!("last detected from {} (cached)", sink(&n)),
        Detection::None => "nothing detected yet".into(),
    };
    format!("{detection}; {}", parts.join(", "))
}

fn sink(name: &str) -> &str {
    if name.is_empty() { "the TV" } else { name }
}

fn on_off(v: bool) -> String {
    if v { "On".into() } else { "Off".into() }
}

fn rate(millihertz: u32) -> String {
    ModeKey {
        width: 0,
        height: 0,
        millihertz,
    }
    .rate_label()
}

fn name(code: &str) -> String {
    NAMES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or(code.to_string(), |(_, n)| n.to_string())
}

fn languages(value: &str) -> String {
    match language::parse_preferences(value) {
        Ok(list) if list.is_empty() => "Any".into(),
        Ok(list) => list.iter().map(|c| name(c)).collect::<Vec<_>>().join(", "),
        Err(_) => value.to_string(),
    }
}

/// One of the skips' steps: `10 s back`, `5 min forward`.
fn step(seconds: &str) -> String {
    let (length, way) = match seconds.strip_prefix('-') {
        Some(back) => (back, "back"),
        None => (seconds, "forward"),
    };
    match length.parse::<u32>() {
        Ok(s) if s >= 60 && s % 60 == 0 => format!("{} min {way}", s / 60),
        _ => format!("{length} s {way}"),
    }
}

/// A setting's value as the journal reads it.
fn shown(p: &Prefs, d: &Def, detected: Option<&Detected>) -> String {
    match (d.shape, d.key) {
        (Shape::Switch, key) => {
            if (key == VIDEO_HDR10 || key == VIDEO_HLG)
                && p.fixed_by(key).is_some()
                && p.base.hdr == HdrPolicy::Force
            {
                "On (forced)".into()
            } else {
                on_off(p.bool_value(key))
            }
        }
        (Shape::Number(.., Unit::Seconds), key) => format!("{} s", p.number_value(key)),
        (Shape::Number(.., Unit::Percent), key) => format!("{} %", p.number_value(key)),
        (Shape::Number(.., Unit::Megabytes), key) => format!("{} MB", p.number_value(key)),
        (Shape::Number(..), key) => {
            let v = p.number_value(key);
            match key {
                VIDEO_SETTLE if v == 0 => "Off".into(),
                VIDEO_SETTLE => format!("{}.{} s", v / 1000, (v % 1000) / 100),
                AUDIO_OFFSET if v > 0 => format!("+{v} ms"),
                PLAYER_SKIP_DELAY if v == 0 => "None".into(),
                _ => format!("{v} ms"),
            }
        }
        (Shape::Info, _) => match detected {
            Some(d) if d.channels > 0 => d.channels.to_string(),
            Some(_) => "None listed".into(),
            None => "Not detected yet".into(),
        },
        (Shape::List, _) => {
            let modes = p.modes();
            let on = modes.iter().filter(|(_, a)| *a).count();
            if modes.is_empty() {
                "Not detected yet".into()
            } else if on == modes.len() {
                format!("All {on}")
            } else {
                format!("{on} of {}", modes.len())
            }
        }
        (Shape::Steps, _) => {
            let steps = p.skip_steps();
            if steps.is_empty() {
                "None".into()
            } else {
                steps.into_iter().map(step).collect::<Vec<_>>().join(", ")
            }
        }
        // never a key's text, nor any part of it
        (Shape::Secret | Shape::Password, key) => {
            if p.secret(key).is_some() {
                "set".into()
            } else {
                "not set".into()
            }
        }
        (Shape::Text(super::TextRule::Locale), _) => p.library_language(),
        // never an instance's URL nor a name the user typed: whether one is set
        (Shape::Text(super::TextRule::ArrUrl), key) => {
            if p.plain_text(key).is_empty() {
                "off".into()
            } else {
                "set".into()
            }
        }
        (Shape::Text(super::TextRule::Plain), key) => {
            if p.plain_text(key).is_empty() {
                if key == super::LIBRARY_OPENSUBTITLES_USER {
                    return "not set".into();
                }
                "the first".into()
            } else {
                "set".into()
            }
        }
        (Shape::Text(super::TextRule::Region), _) => {
            let region = p.explore_region();
            if region.is_empty() {
                "Automatic".into()
            } else {
                region
            }
        }
        (Shape::Text(super::TextRule::TimeZone), _) => {
            let zone = p.time_zone();
            if zone.is_empty() {
                "Automatic".into()
            } else {
                zone
            }
        }
        (Shape::Text(_), PLAYER_SUBTITLE_LANGUAGE) => {
            let value = p.subtitle_language_value();
            match super::canonical_languages(&value).as_str() {
                "any" => "None (the audio's)".into(),
                code if super::LANGUAGES.contains(&code) => name(code),
                _ => languages(&value),
            }
        }
        (Shape::Text(_), _) => languages(&p.language_value()),
        (Shape::Choice, VIDEO_RESOLUTION | VIDEO_REFRESH) if detected.is_none() => {
            "Best up to 1080p60".into()
        }
        (Shape::Choice, key) => {
            let (options, current) = p.choice(key, detected);
            let listed = options.contains(&current);
            match key {
                VIDEO_RESOLUTION if listed => current.replace('x', "×"),
                VIDEO_RESOLUTION => current,
                VIDEO_REFRESH => parse_rate(&current).map_or(current, rate),
                CEC_DEVICE_TYPE => match current.as_str() {
                    "playback" => "Playback device".into(),
                    "recording" => "Recording device".into(),
                    _ => current,
                },
                PLAYER_SKIP_WITHOUT_CHAPTERS => format!("{current} min"),
                AUDIO_KEEP_ALIVE => match KeepAlive::parse(&current) {
                    Some(KeepAlive::Off) => "Off".into(),
                    Some(KeepAlive::Minutes(m)) => format!("{m} min"),
                    Some(KeepAlive::Always) => "Always".into(),
                    None => current,
                },
                AUDIO_IDLE_PCM => match parse_pcm_idle(&current) {
                    Some(PcmIdle::Noise) => "Low-volume noise".into(),
                    Some(PcmIdle::Zeros) => "Zeros".into(),
                    None => current,
                },
                AUDIO_IDLE_TRUEHD => match parse_idle_fill(&current) {
                    Some(IdleFill::PauseBursts) => "Pause bursts".into(),
                    Some(IdleFill::Zeros) => "Zeros".into(),
                    Some(IdleFill::EmptyMat) => "Empty MAT frames".into(),
                    None => current,
                },
                LIBRARY_BACKDROP_SIZE => match BackdropSize::parse(&current) {
                    Some(BackdropSize::P720) => "720p".into(),
                    Some(BackdropSize::P1080) => "1080p".into(),
                    Some(BackdropSize::Uhd) => "4K".into(),
                    Some(BackdropSize::Original) => "Original".into(),
                    None => current,
                },
                UI_RATINGS_ICONS => match current.as_str() {
                    "colour" => "Colour".into(),
                    "mono" => "One colour".into(),
                    _ => current,
                },
                EXPLORE_TOP_RATED_BY => match RatingSource::parse(&current) {
                    Some(RatingSource::Imdb) => "IMDb".into(),
                    Some(RatingSource::RtCritics) => "Rotten Tomatoes critics".into(),
                    Some(RatingSource::RtAudience) => "Rotten Tomatoes audience".into(),
                    None => current,
                },
                _ => SubtitleMode::parse(&current).map_or(current, |m| m.label().to_string()),
            }
        }
    }
}
