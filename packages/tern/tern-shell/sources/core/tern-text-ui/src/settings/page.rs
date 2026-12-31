// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings page's words: where each of the core's settings shows (a section and category
//! of the catalogue's, so it is found where Kodi had it), its label, how its value and its
//! options read, and the note under the list (when a change applies, why a row can't be
//! changed, what Off means). The core sends keys, kinds, values and locks only
//! (`tern_api::settings`); every sentence is here. A setting this table doesn't name still
//! shows, under its key, in "Tern › Other".

use tern_api::display::{Mode, UiModeOutcome};
use tern_api::settings::{
    Applies, AutoGroup, Detection, Kind, Lock, Setting, Snapshot, TextRule, Unit, Value,
};

/// How a number reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// `+25 ms`, `0 ms`.
    Ms,
    /// A wait: `750 ms`; 0 is `None`.
    Wait,
    /// `2.0 s`; 0 is `Off`.
    Seconds,
    /// `50 %`.
    Percent,
    /// `1024 MB`.
    Megabytes,
    /// Whole seconds: `8 s`.
    WholeSeconds,
}

/// Where a setting shows and what it is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: &'static str,
    pub section: &'static str,
    pub category: &'static str,
    pub label: &'static str,
    pub shown: Shown,
}

const fn entry(
    key: &'static str,
    section: &'static str,
    category: &'static str,
    label: &'static str,
) -> Entry {
    Entry {
        key,
        section,
        category,
        label,
        shown: Shown::Ms,
    }
}

/// The core's settings by key, in its order.
pub const PAGE: [Entry; 58] = [
    entry("video.resolution", "System", "Display", "Resolution"),
    entry("video.refresh_rate", "System", "Display", "Refresh rate"),
    entry("video.modes", "System", "Display", "Allowed modes"),
    entry("video.hdr10", "System", "Display", "HDR10 output"),
    entry("video.hlg", "System", "Display", "HLG output"),
    entry(
        "video.adjust_refresh_rate",
        "System",
        "Display",
        "Adjust refresh rate to the video",
    ),
    entry(
        "video.match_resolution",
        "System",
        "Display",
        "Match resolution to the video",
    ),
    Entry {
        shown: Shown::Seconds,
        ..entry(
            "video.refresh_change_delay_ms",
            "System",
            "Display",
            "Delay after a refresh rate change",
        )
    },
    entry("audio.passthrough", "System", "Audio", "Passthrough"),
    entry("audio.ac3", "System", "Audio", "Dolby Digital"),
    entry("audio.eac3", "System", "Audio", "Dolby Digital Plus"),
    entry("audio.truehd", "System", "Audio", "Dolby TrueHD"),
    entry("audio.dts", "System", "Audio", "DTS"),
    entry("audio.dtshd", "System", "Audio", "DTS-HD"),
    entry("audio.channels", "System", "Audio", "Channels"),
    entry(
        "audio.offset_ms",
        "System",
        "Audio",
        "Audio offset (positive: the picture later)",
    ),
    entry(
        "audio.keep_alive",
        "System",
        "Audio",
        "Keep audio device alive",
    ),
    entry("audio.idle_pcm", "System", "Audio", "Idle signal for PCM"),
    entry(
        "audio.idle_truehd",
        "System",
        "Audio",
        "Idle signal for TrueHD",
    ),
    entry("cec.device_type", "System", "Input", "CEC device type"),
    entry(
        SUSPEND_WITH_CEC,
        "System",
        "Power saving",
        "Suspend with CEC",
    ),
    entry(
        "player.audio_language",
        "Player",
        "Language",
        "Preferred audio language",
    ),
    entry("player.subtitles", "Player", "Language", "Subtitles"),
    entry(
        "player.subtitle_language",
        "Player",
        "Language",
        "Preferred subtitle language",
    ),
    entry(
        SKIP_WITHOUT_CHAPTERS,
        "Player",
        "Videos",
        "Skip without chapters",
    ),
    entry(SKIP_STEPS, "Player", "Videos", "Skip steps"),
    Entry {
        shown: Shown::Wait,
        ..entry(SKIP_DELAY, "Player", "Videos", "Skip delay")
    },
    entry("player.up_next", "Player", "Videos", "Up next"),
    entry("player.skip_intro", "Player", "Videos", "Skip intro button"),
    // a look for the interfaces that draw glass, under Kodi's look and feel
    Entry {
        shown: Shown::Percent,
        ..entry("ui.glass_frost", "Interface", "Skin", "Frosted glass")
    },
    entry("ui.glass_blur", "Interface", "Skin", "Background blur"),
    entry("ui.debug_overlay", "Interface", "Skin", "Debug overlay"),
    entry("ui.ratings.icons", "Interface", "Skin", "Rating icons"),
    Entry {
        shown: Shown::WholeSeconds,
        ..entry(
            HERO_SECONDS,
            "Interface",
            "Skin",
            "Featured title changes every",
        )
    },
    entry(TIME_ZONE, "Interface", "Regional", "Time zone"),
    // a section of Tern's own: LibreELEC's hold inactive settings only
    entry(
        "network.wait_at_boot",
        "Network",
        "At start",
        "Wait for the network at start",
    ),
    // the library's (TMDB), under Kodi's Media › Library
    entry("library.tmdb_key", "Media", "Library", "TMDB key"),
    entry("library.mdblist_key", "Media", "Library", "MDBList key"),
    entry(
        "library.opensubtitles_key",
        "Media",
        "Library",
        "OpenSubtitles key",
    ),
    entry(
        "library.opensubtitles_user",
        "Media",
        "Library",
        "OpenSubtitles user name",
    ),
    entry(
        "library.opensubtitles_password",
        "Media",
        "Library",
        "OpenSubtitles password",
    ),
    entry(
        "library.language",
        "Media",
        "Library",
        "Language of titles and overviews",
    ),
    entry("library.adult", "Media", "Library", "Include adult titles"),
    entry("library.backdrop_size", "Media", "Library", "Backdrop size"),
    Entry {
        shown: Shown::Megabytes,
        ..entry(
            "library.picture_cache_mb",
            "Media",
            "Library",
            "Picture cache size",
        )
    },
    entry("explore.top_rated_by", "Media", "Library", "Top rated by"),
    entry("explore.region", "Media", "Library", "Explore's country"),
    entry(
        "explore.english_only",
        "Media",
        "Library",
        "Explore English titles only",
    ),
    // the requests to the user's Radarr and Sonarr, beside the library's services
    entry("radarr.url", "Media", "Library", "Radarr URL"),
    entry("radarr.api_key", "Media", "Library", "Radarr API key"),
    entry(
        "radarr.quality_profile",
        "Media",
        "Library",
        "Radarr quality profile",
    ),
    entry(
        "radarr.root_folder",
        "Media",
        "Library",
        "Radarr root folder",
    ),
    entry(
        "radarr.search_on_add",
        "Media",
        "Library",
        "Radarr: search when added",
    ),
    entry("sonarr.url", "Media", "Library", "Sonarr URL"),
    entry("sonarr.api_key", "Media", "Library", "Sonarr API key"),
    entry(
        "sonarr.quality_profile",
        "Media",
        "Library",
        "Sonarr quality profile",
    ),
    entry(
        "sonarr.root_folder",
        "Media",
        "Library",
        "Sonarr root folder",
    ),
    entry(
        "sonarr.search_on_add",
        "Media",
        "Library",
        "Sonarr: search when added",
    ),
];

/// Where a setting the table doesn't name shows.
pub const OTHER: (&str, &str) = ("Tern", "Other");

/// The languages' names, by their codes (the core offers these).
pub const LANGUAGES: [(&str, &str); 37] = [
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

pub fn find(key: &str) -> Option<&'static Entry> {
    PAGE.iter().find(|e| e.key == key)
}

/// A setting's section and category.
pub fn place(key: &str) -> (&'static str, &'static str) {
    find(key).map_or(OTHER, |e| (e.section, e.category))
}

pub fn label(key: &str) -> String {
    find(key).map_or(key.to_string(), |e| e.label.to_string())
}

/// An Auto group's heading.
pub fn group_label(g: AutoGroup) -> &'static str {
    match g {
        AutoGroup::Video => "Video",
        AutoGroup::Audio => "Audio",
    }
}

/// An Auto group's switch.
pub fn auto_label(g: AutoGroup) -> &'static str {
    match g {
        AutoGroup::Video => "Auto (from the TV)",
        AutoGroup::Audio => "Auto (from the TV or sound system)",
    }
}

pub fn auto_note(on: bool) -> &'static str {
    if on {
        "On: the settings below follow what is detected"
    } else {
        "Off: the settings below are yours; On returns to detection"
    }
}

pub fn on_off(on: bool) -> String {
    if on { "On".into() } else { "Off".into() }
}

/// The TV by its name.
fn sink(name: &str) -> &str {
    if name.is_empty() { "the TV" } else { name }
}

/// Beside an Auto group's heading: where its values come from.
pub fn heading_detail(d: &Detection) -> String {
    match d {
        Detection::Live { sink: n } => format!("from {}", sink(n)),
        Detection::Cached { sink: n } => format!("last detected from {} · no TV now", sink(n)),
        Detection::Nothing => "no TV detected yet".into(),
    }
}

/// `23.976 Hz`, `59.94 Hz`, `60 Hz`.
pub fn rate_label(millihertz: u32) -> String {
    let m = Mode {
        width: 0,
        height: 0,
        millihertz,
    };
    let text = m.rate_text();
    format!("{} Hz", text.trim_end_matches('0').trim_end_matches('.'))
}

/// `3840×2160 @ 23.976 Hz`.
pub fn mode_label(m: &Mode) -> String {
    format!("{}×{} @ {}", m.width, m.height, rate_label(m.millihertz))
}

/// One of a list's items, as its row says it (the item as the core writes it): an allowed mode,
/// a skip's step.
pub fn item_label(key: &str, item: &str) -> String {
    if key == SKIP_STEPS {
        return step_label(item);
    }
    Mode::parse(item).map_or(item.to_string(), |m| mode_label(&m))
}

/// A skip's step: `10 s back`, `5 min forward`, `1 h forward`.
fn step_label(item: &str) -> String {
    let (length, way) = match item.strip_prefix('-') {
        Some(back) => (back, "back"),
        None => (item, "forward"),
    };
    match length.parse::<u32>() {
        Ok(0) | Err(_) => item.to_string(),
        Ok(s) if s % 3600 == 0 => format!("{} h {way}", s / 3600),
        Ok(s) if s % 60 == 0 => format!("{} min {way}", s / 60),
        Ok(s) => format!("{s} s {way}"),
    }
}

fn language_name(code: &str) -> Option<&'static str> {
    LANGUAGES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n)
}

/// A language preference (`spa,eng`, `any`) by its languages' names.
fn languages(value: &str) -> String {
    if value == "any" || value.is_empty() {
        return "Any".into();
    }
    value
        .split(',')
        .map(|code| language_name(code).map_or(code.to_string(), str::to_string))
        .collect::<Vec<_>>()
        .join(", ")
}

const SUBTITLE_LANGUAGE: &str = "player.subtitle_language";
const KEEP_ALIVE: &str = "audio.keep_alive";
const SKIP_WITHOUT_CHAPTERS: &str = "player.skip_without_chapters";
const SKIP_STEPS: &str = "player.skip_steps";
const SKIP_DELAY: &str = "player.skip_delay";
/// The skips' steps are named on their row while at most this many are on.
const STEPS_NAMED: usize = 4;
const IDLE_PCM: &str = "audio.idle_pcm";
const BACKDROP_SIZE: &str = "library.backdrop_size";
const IDLE_TRUEHD: &str = "audio.idle_truehd";
const GLASS_FROST: &str = "ui.glass_frost";
const GLASS_BLUR: &str = "ui.glass_blur";
const DEBUG_OVERLAY: &str = "ui.debug_overlay";
const LIBRARY_LANGUAGE: &str = "library.language";
const HERO_SECONDS: &str = "interface.hero_seconds";
const TIME_ZONE: &str = "interface.time_zone";
const SUSPEND_WITH_CEC: &str = "power.suspend_with_cec";

/// One of a choice's options (or a text's suggestions) as the options list shows it.
pub fn option_label(key: &str, option: &str) -> String {
    match (key, option) {
        ("video.resolution", o) => o.replace('x', "×"),
        ("video.refresh_rate", o) => Mode::parse_rate(o).map_or(o.to_string(), rate_label),
        (SUBTITLE_LANGUAGE, "any") => "None (the audio's)".into(),
        ("player.audio_language" | SUBTITLE_LANGUAGE, o) => languages(o),
        ("player.subtitles", "off") => "Off".into(),
        ("player.subtitles", "forced") => "Forced only".into(),
        ("player.subtitles", "on") => "On".into(),
        ("cec.device_type", "playback") => "Playback device".into(),
        ("cec.device_type", "recording") => "Recording device".into(),
        (KEEP_ALIVE, "off") => "Off".into(),
        (KEEP_ALIVE, "always") => "Always".into(),
        (KEEP_ALIVE | SKIP_WITHOUT_CHAPTERS, "1") => "1 minute".into(),
        (KEEP_ALIVE | SKIP_WITHOUT_CHAPTERS, o) if o.parse::<u32>().is_ok() => {
            format!("{o} minutes")
        }
        (IDLE_PCM, "noise") => "Low-volume noise".into(),
        (IDLE_PCM | IDLE_TRUEHD, "zeros") => "Silence".into(),
        (IDLE_TRUEHD, "mat") => "Empty TrueHD frames".into(),
        (IDLE_TRUEHD, "pause") => "Pause bursts".into(),
        (BACKDROP_SIZE, "4k") => "4K".into(),
        (BACKDROP_SIZE, "original") => "Original".into(),
        ("ui.ratings.icons", "colour") => "Colour".into(),
        ("ui.ratings.icons", "mono") => "One colour".into(),
        ("explore.top_rated_by", "imdb") => "IMDb".into(),
        ("explore.top_rated_by", "rt_critics") => "Rotten Tomatoes critics".into(),
        ("explore.top_rated_by", "rt_audience") => "Rotten Tomatoes audience".into(),
        (TIME_ZONE, "") => "Automatic (from where the box is)".into(),
        ("explore.region", "") => "Automatic (the language's, else the time zone's)".into(),
        (TIME_ZONE, o) => o.replace('_', " "),
        (_, o) => o.to_string(),
    }
}

/// A setting's value as its row shows it.
pub fn value(s: &Setting, snap: &Snapshot) -> String {
    let key = s.key.as_str();
    match &s.value {
        Value::Switch(on) => {
            // HDR forced by configuration: on whatever the TV says
            let forced = matches!(&s.lock, Lock::Fixed { variable, value }
                if variable == "TERN_HDR" && value.trim().eq_ignore_ascii_case("force"));
            if forced {
                "On (forced)".into()
            } else {
                on_off(*on)
            }
        }
        Value::Number(n) => match find(key).map_or(shown_by_unit(&s.kind), |e| e.shown) {
            Shown::Seconds if *n == 0 => "Off".into(),
            Shown::Seconds => format!("{}.{} s", n / 1000, (n % 1000) / 100),
            Shown::Ms if *n > 0 => format!("+{n} ms"),
            Shown::Ms => format!("{n} ms"),
            Shown::Wait if *n == 0 => "None".into(),
            Shown::Wait => format!("{n} ms"),
            Shown::Percent => format!("{n} %"),
            Shown::Megabytes => format!("{n} MB"),
            Shown::WholeSeconds => format!("{n} s"),
        },
        Value::Info(Some(n)) if *n > 0 => n.to_string(),
        Value::Info(Some(_)) => "None listed".into(),
        Value::Info(None) => "Not detected yet".into(),
        Value::List(items) => {
            let on = items.iter().filter(|i| i.on).count();
            if key == SKIP_STEPS && on == 0 {
                "None".into()
            } else if key == SKIP_STEPS && on <= STEPS_NAMED {
                let on = items.iter().filter(|i| i.on);
                let named: Vec<String> = on.map(|i| step_label(&i.item)).collect();
                named.join(", ")
            } else if items.is_empty() {
                "Not detected yet".into()
            } else if on == items.len() {
                format!("All {on}")
            } else {
                format!("{on} of {}", items.len())
            }
        }
        Value::Text(t) if key == LIBRARY_LANGUAGE => t.clone(),
        // an instance's URL, a profile's name, a folder's path: as kept
        Value::Text(t) => match &s.kind {
            Kind::Text {
                rule: TextRule::ArrUrl,
                ..
            } if t.is_empty() => "Off".into(),
            Kind::Text {
                rule: TextRule::Plain,
                ..
            } if t.is_empty() => "The instance's first".into(),
            Kind::Text {
                rule: TextRule::ArrUrl | TextRule::Plain,
                ..
            } => t.clone(),
            Kind::Text { .. }
            | Kind::Switch
            | Kind::Choice { .. }
            | Kind::Number { .. }
            | Kind::List { .. }
            | Kind::Info
            | Kind::Secret => {
                if key == TIME_ZONE || (key == SUBTITLE_LANGUAGE && t == "any") {
                    option_label(key, t)
                } else {
                    languages(t)
                }
            }
        },
        Value::Choice(_) if is_mode_part(key) && snap.detection == Detection::Nothing => {
            "Best up to 1080p60".into()
        }
        // a key: whether it is set and its last characters, never the key
        Value::Secret { set: false, .. } => "Not set".into(),
        Value::Secret { last4, .. } if last4.is_empty() => "Set".into(),
        Value::Secret { last4, .. } => format!("Set (…{last4})"),
        Value::Choice(c) => match &s.kind {
            // a resolution this TV doesn't list (set for another): as it is stored
            Kind::Choice { options } if key == "video.resolution" && !options.contains(c) => {
                c.clone()
            }
            Kind::Choice { .. }
            | Kind::Switch
            | Kind::Number { .. }
            | Kind::Text { .. }
            | Kind::List { .. }
            | Kind::Info
            | Kind::Secret => option_label(key, c),
        },
    }
}

/// How a number the table doesn't name reads: by its unit.
fn shown_by_unit(kind: &Kind) -> Shown {
    match kind {
        Kind::Number {
            unit: Unit::Percent,
            ..
        } => Shown::Percent,
        Kind::Number {
            unit: Unit::Megabytes,
            ..
        } => Shown::Megabytes,
        Kind::Number {
            unit: Unit::Seconds,
            ..
        } => Shown::WholeSeconds,
        Kind::Number {
            unit: Unit::Milliseconds,
            ..
        }
        | Kind::Switch
        | Kind::Choice { .. }
        | Kind::Text { .. }
        | Kind::List { .. }
        | Kind::Info
        | Kind::Secret => Shown::Ms,
    }
}

fn is_mode_part(key: &str) -> bool {
    key == "video.resolution" || key == "video.refresh_rate"
}

/// When a change applies.
fn applies_note(a: Option<Applies>) -> String {
    match a {
        Some(Applies::Now) => "Applies at once".into(),
        Some(Applies::NextFile) => "Applies from the next video".into(),
        Some(Applies::NextStart) => "Applies when Tern starts again".into(),
        None => String::new(),
    }
}

/// The line under the list while the setting has the focus.
pub fn note(s: &Setting, snap: &Snapshot) -> String {
    let key = s.key.as_str();
    match &s.lock {
        Lock::Fixed { variable, .. } => format!("Fixed by configuration: {variable}"),
        Lock::Auto => match &snap.detection {
            Detection::Live { sink: n } => format!("Set by Auto from {}", sink(n)),
            Detection::Cached { sink: n } => {
                format!("Set by Auto: last detected from {} (no TV now)", sink(n))
            }
            Detection::Nothing => "Set by Auto: no TV detected yet, so Tern's default".into(),
        },
        Lock::ReadOnly if key == SUSPEND_WITH_CEC => "This box can't sleep".into(),
        Lock::ReadOnly => match &snap.detection {
            Detection::Live { sink: n } => format!("Read from {}", sink(n)),
            Detection::Cached { sink: n } => format!("Last read from {} (no TV now)", sink(n)),
            Detection::Nothing => "No TV detected yet".into(),
        },
        Lock::Open if is_mode_part(key) => ui_mode_note(s, snap),
        // what Off means: the track is decoded and sent as PCM, not dropped
        Lock::Open if key == "audio.passthrough" => format!(
            "{}; off: every track is decoded and sent as PCM",
            applies_note(s.applies)
        ),
        // DTS-HD off: MA decoded where the sink takes multichannel PCM (it ranks above the
        // lossy core), else the DTS core if DTS is on
        Lock::Open if key == "audio.dtshd" => format!(
            "{}; off: decoded to PCM, or its DTS core when PCM would lose more",
            applies_note(s.applies)
        ),
        Lock::Open if ["audio.ac3", "audio.eac3", "audio.truehd", "audio.dts"].contains(&key) => {
            format!("{}; off: decoded and sent as PCM", applies_note(s.applies))
        }
        Lock::Open if key == SUSPEND_WITH_CEC => format!(
            "{}; the box sleeps when the TV is switched off, and wakes with it",
            applies_note(s.applies)
        ),
        // what it is for: the sound system holds its signal, so the sound comes back with the
        // picture; how long in one pause is the value
        Lock::Open if key == KEEP_ALIVE => format!(
            "{}; keeps the sound system locked through pauses and seeks",
            applies_note(s.applies)
        ),
        // with the audio device not kept alive nothing is sent while paused: the row stays
        // open (a choice for when it is), and says so
        Lock::Open
            if (key == IDLE_PCM || key == IDLE_TRUEHD)
                && snap
                    .get(KEEP_ALIVE)
                    .is_some_and(|k| k.value == Value::Choice("off".into())) =>
        {
            format!(
                "{}; unused while Keep audio device alive is Off",
                applies_note(s.applies)
            )
        }
        // what it is: what the sound system gets while the device is kept alive
        Lock::Open if key == IDLE_PCM => format!(
            "{}; noise: a hiss too quiet to hear, so the sound system never sees silence",
            applies_note(s.applies)
        ),
        Lock::Open if key == IDLE_TRUEHD => format!(
            "{}; what the link carries while TrueHD is paused or seeking",
            applies_note(s.applies)
        ),
        // a look this interface doesn't draw: it is kept for those that do
        // a key can't be typed with a remote: set from the image's keys, or an interface with
        // a keyboard
        Lock::Open if matches!(s.kind, Kind::Secret) => {
            "Set with the image's keys or an interface with a keyboard; never shown in full".into()
        }
        Lock::Open if key == LIBRARY_LANGUAGE => format!(
            "{}; TMDB's titles, overviews and certifications in this language",
            applies_note(s.applies)
        ),
        Lock::Open if key == BACKDROP_SIZE => format!(
            "{}; every backdrop fetched again at this size, in the background",
            applies_note(s.applies)
        ),
        Lock::Open if key == GLASS_FROST => {
            "For interfaces that draw glass (100: the most frosted); no effect in this text one"
                .into()
        }
        Lock::Open if key == GLASS_BLUR => {
            "For interfaces that draw glass (off: no blur behind it); no effect in this text one"
                .into()
        }
        Lock::Open if key == DEBUG_OVERLAY => {
            "For interfaces with a debug overlay; no effect in this text one".into()
        }
        Lock::Open if key == HERO_SECONDS => {
            "For interfaces with a featured title; no effect in this text one".into()
        }
        // this interface's own skips stay as they are (`crate::app`)
        Lock::Open if key == SKIP_STEPS || key == SKIP_DELAY => {
            "For interfaces that skip step by step; no effect in this text one".into()
        }
        Lock::Open if key == TIME_ZONE => format!(
            "{}; the clock's time zone (Automatic: looked up from the box's address)",
            applies_note(s.applies)
        ),
        Lock::Open if key == "ui.ratings.icons" => {
            "For interfaces that draw the ratings' icons; this text one writes them out".into()
        }
        Lock::Open if key == "explore.top_rated_by" => format!(
            "{}; the order of Explore's Top rated lists (from MDBList, with its key)",
            applies_note(s.applies)
        ),
        Lock::Open
            if key == "video.match_resolution"
                && snap
                    .get("video.adjust_refresh_rate")
                    .is_some_and(|a| a.value == Value::Switch(false)) =>
        {
            format!(
                "{}; with the refresh rate not adjusted, at the screen's rate",
                applies_note(s.applies)
            )
        }
        Lock::Open => applies_note(s.applies),
    }
}

/// Resolution and Refresh rate: applied at once, or why the screen isn't in that mode.
fn ui_mode_note(s: &Setting, snap: &Snapshot) -> String {
    let wanted = snap.ui_mode;
    match snap.ui_mode_outcome {
        Some(UiModeOutcome::NotOffered { wanted: w, used }) if Some(w) == wanted => format!(
            "This TV doesn't offer {}: the screen uses {}",
            mode_label(&w),
            used.map_or("Auto's mode".into(), |k| format!(
                "Auto's mode, {}",
                mode_label(&k)
            ))
        ),
        Some(UiModeOutcome::Refused { wanted: w, kept }) if Some(w) == wanted => format!(
            "The switch to {} failed: the screen stays in {}",
            mode_label(&w),
            kept.map_or("the mode it had".into(), |k| mode_label(&k))
        ),
        Some(UiModeOutcome::Auto | UiModeOutcome::Applied(_))
        | Some(UiModeOutcome::NotOffered { .. } | UiModeOutcome::Refused { .. })
        | None => applies_note(s.applies),
    }
}

#[cfg(test)]
mod tests;
