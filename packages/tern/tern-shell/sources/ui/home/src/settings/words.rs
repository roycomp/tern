// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings' words, Home's own (ADR-0011, point 3): where each of the core's settings shows
//! (a section and category of the catalogue's, so it is found where it used to be), its
//! label, how its value and options read, the line under the list (when a change applies,
//! why a row can't be changed, what Off means), and a refusal in words. The core sends keys,
//! kinds, values and locks only (`tern_api::settings`). A setting this table doesn't name
//! still shows, under its key, in "Tern", "Other".

use tern_api::display::{Mode, UiModeOutcome};
use tern_api::settings::{
    Applies, AutoGroup, Detection, Kind, ListItem, Lock, Refusal, Setting, Snapshot, Unit, Value,
};

use crate::player::steps::{DELAY_KEY as SKIP_DELAY, STEPS_KEY as SKIP_STEPS, switched_on};
use crate::requests::{self, Arr};

/// How a number reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// `+25 ms`, `0 ms`.
    Ms,
    /// `750 ms`; 0 is None.
    Wait,
    /// `2.0 s`; 0 is Off.
    Seconds,
    /// `50%`.
    Percent,
}

/// Where a setting shows, what it is called, how its number reads.
struct Place {
    key: &'static str,
    section: &'static str,
    category: &'static str,
    label: &'static str,
    shown: Shown,
}

const fn at(
    key: &'static str,
    section: &'static str,
    category: &'static str,
    label: &'static str,
) -> Place {
    Place {
        key,
        section,
        category,
        label,
        shown: Shown::Ms,
    }
}

/// The section of what Tern has for the network: WireGuard, SSH, the wait for it at start.
pub const NETWORK: &str = "Network";
/// How the names of LibreELEC's old sections start: they hold inactive rows only, so what
/// works never has its place in one (the user, 2026-12-22).
#[cfg(test)]
pub const LIBREELEC: &str = "LibreELEC: ";

const PLACES: [Place; 58] = [
    at("video.resolution", "System", "Display", "Resolution"),
    at("video.refresh_rate", "System", "Display", "Refresh rate"),
    at("video.modes", "System", "Display", "Allowed modes"),
    at("video.hdr10", "System", "Display", "HDR10 output"),
    at("video.hlg", "System", "Display", "HLG output"),
    at(
        "video.adjust_refresh_rate",
        "System",
        "Display",
        "Match the refresh rate to the video",
    ),
    at(
        "video.match_resolution",
        "System",
        "Display",
        "Match the resolution to the video",
    ),
    Place {
        shown: Shown::Seconds,
        ..at(
            "video.refresh_change_delay_ms",
            "System",
            "Display",
            "Pause after a refresh rate change",
        )
    },
    at("audio.passthrough", "System", "Audio", "Passthrough"),
    at("audio.ac3", "System", "Audio", "Dolby Digital"),
    at("audio.eac3", "System", "Audio", "Dolby Digital Plus"),
    at("audio.truehd", "System", "Audio", "Dolby TrueHD"),
    at("audio.dts", "System", "Audio", "DTS"),
    at("audio.dtshd", "System", "Audio", "DTS-HD"),
    at("audio.channels", "System", "Audio", "Channels"),
    at("audio.offset_ms", "System", "Audio", "Audio offset"),
    at(
        "audio.keep_alive",
        "System",
        "Audio",
        "Keep the audio device alive",
    ),
    at("audio.idle_pcm", "System", "Audio", "Idle signal for PCM"),
    at(
        "audio.idle_truehd",
        "System",
        "Audio",
        "Idle signal for TrueHD",
    ),
    at("cec.device_type", "System", "Input", "CEC device type"),
    at(
        SUSPEND_WITH_CEC,
        "System",
        "Power saving",
        "Suspend with CEC",
    ),
    at(
        "player.audio_language",
        "Player",
        "Language",
        "Audio language",
    ),
    at("player.subtitles", "Player", "Language", "Subtitles"),
    at(
        "player.subtitle_language",
        "Player",
        "Language",
        "Subtitle language",
    ),
    at(
        SKIP_WITHOUT_CHAPTERS,
        "Player",
        "Videos",
        "Skip without chapters",
    ),
    at(SKIP_STEPS, "Player", "Videos", "Skip steps"),
    Place {
        shown: Shown::Wait,
        ..at(SKIP_DELAY, "Player", "Videos", "Skip delay")
    },
    at(UP_NEXT, "Player", "Videos", "Up next"),
    at(SKIP_INTRO, "Player", "Videos", "Skip intro button"),
    // the look of the front ends that draw glass, where the old look and feel was
    Place {
        shown: Shown::Percent,
        ..at("ui.glass_frost", "Interface", "Skin", "Glass frost")
    },
    at("ui.glass_blur", "Interface", "Skin", "Background blur"),
    at("ui.debug_overlay", "Interface", "Skin", "Debug overlay"),
    at("ui.ratings.icons", "Interface", "Skin", "Rating icons"),
    at(
        "interface.hero_seconds",
        "Interface",
        "Skin",
        "Hero rotation",
    ),
    at("interface.time_zone", "Interface", "Regional", "Time zone"),
    at(
        "network.wait_at_boot",
        NETWORK,
        "At start",
        "Wait for the network at start",
    ),
    // the library's (TMDB), where the old library settings were
    at("library.tmdb_key", "Media", "Library", "TMDB key"),
    at("library.mdblist_key", "Media", "Library", "MDBList key"),
    at(SUBS_KEY, "Media", "Library", "OpenSubtitles key"),
    at(SUBS_USER, "Media", "Library", "OpenSubtitles user name"),
    at(SUBS_PASSWORD, "Media", "Library", "OpenSubtitles password"),
    at("library.language", "Media", "Library", "Language of titles"),
    at("library.adult", "Media", "Library", "Include adult titles"),
    at("library.backdrop_size", "Media", "Library", "Backdrop size"),
    at(
        "library.picture_cache_mb",
        "Media",
        "Library",
        "Picture cache size",
    ),
    at("explore.top_rated_by", "Media", "Library", "Top rated by"),
    at(
        "explore.english_only",
        "Media",
        "Library",
        "English-language titles only",
    ),
    at("explore.region", "Media", "Library", "Explore's country"),
    // the user's Radarr and Sonarr (ADR-0015): a section of their own, after Media sources
    at("radarr.url", requests::SECTION, "Radarr (films)", "Address"),
    at(
        "radarr.api_key",
        requests::SECTION,
        "Radarr (films)",
        "API key",
    ),
    at(
        "radarr.quality_profile",
        requests::SECTION,
        "Radarr (films)",
        "Quality profile",
    ),
    at(
        "radarr.root_folder",
        requests::SECTION,
        "Radarr (films)",
        "Root folder",
    ),
    at(
        "radarr.search_on_add",
        requests::SECTION,
        "Radarr (films)",
        "Search when added",
    ),
    at("sonarr.url", requests::SECTION, "Sonarr (shows)", "Address"),
    at(
        "sonarr.api_key",
        requests::SECTION,
        "Sonarr (shows)",
        "API key",
    ),
    at(
        "sonarr.quality_profile",
        requests::SECTION,
        "Sonarr (shows)",
        "Quality profile",
    ),
    at(
        "sonarr.root_folder",
        requests::SECTION,
        "Sonarr (shows)",
        "Root folder",
    ),
    at(
        "sonarr.search_on_add",
        requests::SECTION,
        "Sonarr (shows)",
        "Search when added",
    ),
];

/// Where a setting the table doesn't name shows.
pub const OTHER: (&str, &str) = ("Tern", "Other");

/// Countries by their ISO 3166-1 codes, for Explore's country: those the core is likely to
/// suggest; any other shows as its code.
const COUNTRIES: [(&str, &str); 30] = [
    ("AR", "Argentina"),
    ("AT", "Austria"),
    ("AU", "Australia"),
    ("BE", "Belgium"),
    ("BR", "Brazil"),
    ("CA", "Canada"),
    ("CH", "Switzerland"),
    ("DE", "Germany"),
    ("DK", "Denmark"),
    ("ES", "Spain"),
    ("FI", "Finland"),
    ("FR", "France"),
    ("GB", "United Kingdom"),
    ("IE", "Ireland"),
    ("IN", "India"),
    ("IT", "Italy"),
    ("JP", "Japan"),
    ("KR", "South Korea"),
    ("MX", "Mexico"),
    ("NL", "Netherlands"),
    ("NO", "Norway"),
    ("NZ", "New Zealand"),
    ("PL", "Poland"),
    ("PT", "Portugal"),
    ("SE", "Sweden"),
    ("TR", "Turkey"),
    ("US", "United States"),
    ("ZA", "South Africa"),
    ("CZ", "Czechia"),
    ("GR", "Greece"),
];

/// Explore's country (`explore.region`).
pub const REGION: &str = "explore.region";
/// The last item of Explore's country's list: the keyboard, for a country not suggested.
pub const ANOTHER_COUNTRY: &str = "Another country\u{2026}";

/// A country as its row and list read: empty is Automatic, a known code its name and code
/// (`Japan (JP)`), any other its code.
pub fn country(code: &str) -> String {
    if code.is_empty() {
        return "Automatic".to_string();
    }
    let upper = code.to_ascii_uppercase();
    COUNTRIES
        .iter()
        .find(|(c, _)| *c == upper)
        .map_or(upper.clone(), |(_, n)| format!("{n} ({upper})"))
}

/// TMDB's language for titles as the core has it (`en-US`); empty without the setting.
pub fn titles_locale(snap: &Snapshot) -> String {
    match snap.get("library.language").map(|s| &s.value) {
        Some(Value::Text(t)) => t.clone(),
        _ => String::new(),
    }
}

const RESOLUTION: &str = "video.resolution";
const REFRESH: &str = "video.refresh_rate";
const SUBTITLES: &str = "player.subtitles";
const SUBTITLE_LANGUAGE: &str = "player.subtitle_language";
/// Up and Down in a video without chapters, in minutes.
const SKIP_WITHOUT_CHAPTERS: &str = "player.skip_without_chapters";
/// What an episode offers over the video: the next one, a button past its titles.
const UP_NEXT: &str = "player.up_next";
const SKIP_INTRO: &str = "player.skip_intro";
/// OpenSubtitles.com's key and the optional account ("Get more subs…" in the player).
const SUBS_KEY: &str = "library.opensubtitles_key";
const SUBS_USER: &str = "library.opensubtitles_user";
pub const SUBS_PASSWORD: &str = "library.opensubtitles_password";
const KEEP_ALIVE: &str = "audio.keep_alive";
const IDLE_PCM: &str = "audio.idle_pcm";
const IDLE_TRUEHD: &str = "audio.idle_truehd";
/// The box sleeps when the TV is switched off and wakes with it.
const SUSPEND_WITH_CEC: &str = "power.suspend_with_cec";

fn find(key: &str) -> Option<&'static Place> {
    PLACES.iter().find(|p| p.key == key)
}

/// The sections the core's settings have their places in.
#[cfg(test)]
pub fn placed() -> impl Iterator<Item = (&'static str, &'static str)> {
    PLACES.iter().map(|p| (p.key, p.section))
}

/// A setting's section and category.
pub fn place(key: &str) -> (&'static str, &'static str) {
    find(key).map_or(OTHER, |p| (p.section, p.category))
}

pub fn label(key: &str) -> String {
    find(key).map_or_else(|| key.to_string(), |p| p.label.to_string())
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
        AutoGroup::Video => "Auto, from the TV",
        AutoGroup::Audio => "Auto, from the TV or sound system",
    }
}

pub fn auto_note(on: bool) -> &'static str {
    if on {
        "On: the settings below follow what is detected"
    } else {
        "Off: the settings below are yours; On returns them to what is detected"
    }
}

pub fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn sink(name: &str) -> &str {
    if name.is_empty() { "the TV" } else { name }
}

/// Beside an Auto group's heading: where its values come from.
pub fn detection(d: &Detection) -> String {
    match d {
        Detection::Live { sink: n } => format!("from {}", sink(n)),
        Detection::Cached { sink: n } => format!("last from {} \u{b7} no TV now", sink(n)),
        Detection::Nothing => "no TV detected yet".to_string(),
    }
}

/// `23.976 Hz`, `60 Hz`.
fn rate(millihertz: u32) -> String {
    let m = Mode {
        width: 0,
        height: 0,
        millihertz,
    };
    let t = m.rate_text();
    format!("{} Hz", t.trim_end_matches('0').trim_end_matches('.'))
}

/// `3840×2160 at 23.976 Hz`.
fn mode(m: &Mode) -> String {
    format!("{}\u{d7}{} at {}", m.width, m.height, rate(m.millihertz))
}

/// One of the allowed modes (as the core writes it), as its row reads.
fn mode_item(item: &str) -> String {
    Mode::parse(item).map_or_else(|| item.to_string(), |m| mode(&m))
}

/// A list's item as its row reads: a skip's step in words, a mode.
pub fn list_item(key: &str, item: &str) -> String {
    match key {
        SKIP_STEPS => step_item(item),
        _ => mode_item(item),
    }
}

/// A whole number of hours, minutes or seconds: how many, of which (0, 1, 2).
fn span(secs: i64) -> (i64, usize) {
    match secs {
        s if s > 0 && s % 3600 == 0 => (s / 3600, 0),
        s if s > 0 && s % 60 == 0 => (s / 60, 1),
        s => (s, 2),
    }
}

/// `-3600`: `1 hour back`; `5`: `5 seconds forward`.
fn step_item(item: &str) -> String {
    let Ok(secs) = item.parse::<i32>().map(i64::from) else {
        return item.to_string();
    };
    let (n, unit) = span(secs.abs());
    let unit = ["hour", "minute", "second"][unit];
    let s = if n == 1 { "" } else { "s" };
    let way = if secs < 0 { "back" } else { "forward" };
    format!("{n} {unit}{s} {way}")
}

/// The steps that are on: one at most each way, how long (`10 s back, 10 s forward`); more, how many
/// (`3 back, 4 forward`).
fn steps(items: &[ListItem]) -> String {
    let (back, on) = switched_on(items);
    let many = back.len() > 1 || on.len() > 1;
    let words: Vec<String> = [(back, "back"), (on, "forward")]
        .into_iter()
        .filter_map(|(steps, way)| {
            let (n, unit) = span(*steps.first()?);
            Some(if many {
                format!("{} {way}", steps.len())
            } else {
                format!("{n} {} {way}", ["h", "min", "s"][unit])
            })
        })
        .collect();
    if words.is_empty() {
        "None".to_string()
    } else {
        words.join(", ")
    }
}

/// A language's name by its ISO 639-2/T code, for the ones the core offers.
pub fn language(code: &str) -> Option<&'static str> {
    match code {
        "any" => Some("Any"),
        c => crate::languages::name(c),
    }
}

/// A language preference (`spa,eng`, `any`) by its languages' names.
fn languages(value: &str) -> String {
    if value.is_empty() || value == "any" {
        return "Any".to_string();
    }
    value
        .split(',')
        .map(|c| language(c).map_or_else(|| c.to_string(), str::to_string))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A choice's option (or a text's suggestion) as its list shows it.
pub fn option(key: &str, option: &str) -> String {
    let named = match (key, option) {
        (RESOLUTION, o) => return o.replace('x', "\u{d7}"),
        (REFRESH, o) => return Mode::parse_rate(o).map_or_else(|| o.to_string(), rate),
        (REGION, o) => return country(o),
        (SUBTITLE_LANGUAGE, "any") => "None (the audio's)",
        ("player.audio_language" | SUBTITLE_LANGUAGE, o) => return languages(o),
        (SUBTITLES, "off") => "Off",
        (SUBTITLES, "forced") => "Forced only",
        (SUBTITLES, "on") => "On",
        ("library.backdrop_size", "720p") => "720p",
        ("library.backdrop_size", "1080p") => "1080p",
        ("library.backdrop_size", "4k") => "4K",
        ("library.backdrop_size", "original") => "Original",
        ("ui.ratings.icons", "colour") => "Colour",
        ("ui.ratings.icons", "mono") => "Black and white",
        ("explore.top_rated_by", "imdb") => "IMDb",
        ("explore.top_rated_by", "rt_critics") => "Rotten Tomatoes critics",
        ("explore.top_rated_by", "rt_audience") => "Rotten Tomatoes audience",
        ("cec.device_type", "playback") => "Playback device",
        ("cec.device_type", "recording") => "Recording device",
        (KEEP_ALIVE, "off") => "Off",
        (KEEP_ALIVE, "always") => "Always",
        (KEEP_ALIVE | SKIP_WITHOUT_CHAPTERS, "1") => "1 minute",
        (KEEP_ALIVE | SKIP_WITHOUT_CHAPTERS, o) if o.parse::<u32>().is_ok() => {
            return format!("{o} minutes");
        }
        (IDLE_PCM, "noise") => "Low-volume noise",
        (IDLE_PCM | IDLE_TRUEHD, "zeros") => "Silence",
        (IDLE_TRUEHD, "mat") => "Empty TrueHD frames",
        (IDLE_TRUEHD, "pause") => "Pause bursts",
        (_, o) => return o.to_string(),
    };
    named.to_string()
}

fn shown_of(s: &Setting) -> Shown {
    if let Some(p) = find(s.key.as_str()) {
        return p.shown;
    }
    match &s.kind {
        Kind::Number {
            unit: Unit::Percent,
            ..
        } => Shown::Percent,
        Kind::Number {
            unit: Unit::Milliseconds | Unit::Megabytes | Unit::Seconds,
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

/// A number as its row reads.
pub fn number(s: &Setting, n: i64) -> String {
    if let Kind::Number {
        unit: Unit::Megabytes,
        ..
    } = s.kind
    {
        return format!("{n} MB");
    }
    if let Kind::Number {
        unit: Unit::Seconds,
        ..
    } = s.kind
    {
        return format!("{n} s");
    }
    match shown_of(s) {
        Shown::Wait if n == 0 => "None".to_string(),
        Shown::Wait => format!("{n} ms"),
        Shown::Seconds if n == 0 => "Off".to_string(),
        Shown::Seconds => format!("{}.{} s", n / 1000, (n % 1000) / 100),
        Shown::Ms if n > 0 => format!("+{n} ms"),
        Shown::Ms => format!("{n} ms"),
        Shown::Percent => format!("{n}%"),
    }
}

/// What the picture cache holds, in the unit its size is given in.
pub fn cached(bytes: u64) -> String {
    match bytes.saturating_add(1 << 19) >> 20 {
        0 if bytes > 0 => "1 MB".to_string(),
        mb => format!("{mb} MB"),
    }
}

/// A setting's value as its row reads.
pub fn value(s: &Setting, snap: &Snapshot) -> String {
    let key = s.key.as_str();
    match &s.value {
        // a switch for something this box can't do (`Lock::ReadOnly`)
        Value::Switch(_) if s.lock == Lock::ReadOnly => "Not available".to_string(),
        Value::Switch(on) => {
            // HDR forced by the configuration: on whatever the TV says
            let forced = matches!(&s.lock, Lock::Fixed { variable, value }
                if variable == "TERN_HDR" && value.trim().eq_ignore_ascii_case("force"));
            if forced {
                "On (forced)".to_string()
            } else {
                on_off(*on).to_string()
            }
        }
        Value::Number(n) => number(s, *n),
        Value::Info(Some(n)) if *n > 0 => n.to_string(),
        Value::Info(Some(_)) => "None listed".to_string(),
        Value::Info(None) => "Not detected yet".to_string(),
        Value::List(items) if key == SKIP_STEPS => steps(items),
        Value::List(items) => {
            let on = items.iter().filter(|i| i.on).count();
            if items.is_empty() {
                "Not detected yet".to_string()
            } else if on == items.len() {
                format!("All {on}")
            } else {
                format!("{on} of {}", items.len())
            }
        }
        Value::Text(t) if key == SUBTITLE_LANGUAGE && t == "any" => option(key, t),
        Value::Text(t) if key == "interface.time_zone" => zone(t),
        Value::Text(t) if key == REGION => country(t),
        // a name as it was typed, never read as a language
        Value::Text(t) if key == SUBS_USER => {
            if t.is_empty() {
                "Not set".to_string()
            } else {
                t.clone()
            }
        }
        // a Radarr's or a Sonarr's: as kept; empty, what that means
        Value::Text(t) if Arr::of_key(key).is_some() => {
            if !t.is_empty() {
                t.clone()
            } else if key.ends_with(".url") {
                "Off".to_string()
            } else {
                crate::requests::PICK_DEFAULT.to_string()
            }
        }
        Value::Text(t) => languages(t),
        Value::Choice(_)
            if (key == RESOLUTION || key == REFRESH) && snap.detection == Detection::Nothing =>
        {
            "Best up to 1080p60".to_string()
        }
        Value::Choice(c) if c.is_empty() => "Best up to 1080p60".to_string(),
        Value::Choice(c) => option(key, c),
        // a key: whether it is set and its last characters, never the key
        Value::Secret { set: false, .. } => "Not set".to_string(),
        Value::Secret { last4, .. } if last4.is_empty() => "Set".to_string(),
        Value::Secret { last4, .. } => format!("Set (…{last4})"),
    }
}

fn applies(a: Option<Applies>) -> &'static str {
    match a {
        Some(Applies::Now) => "Applies at once",
        Some(Applies::NextFile) => "Applies from the next video",
        Some(Applies::NextStart) => "Applies when Tern starts again",
        None => "",
    }
}

/// Why a locked setting can't be changed now; none when it can.
pub fn locked(s: &Setting, snap: &Snapshot) -> Option<String> {
    Some(match &s.lock {
        Lock::Open => return None,
        Lock::Fixed { variable, .. } => format!("Set by this box's configuration ({variable})"),
        Lock::Auto => match &snap.detection {
            Detection::Live { sink: n } => format!("Set by Auto from {}", sink(n)),
            Detection::Cached { sink: n } => {
                format!("Set by Auto: last detected from {} (no TV now)", sink(n))
            }
            Detection::Nothing => "Set by Auto: no TV detected yet, so Tern's default".to_string(),
        },
        Lock::ReadOnly if s.key.as_str() == SUSPEND_WITH_CEC => {
            "This box can't sleep: it stays on when the TV is switched off".to_string()
        }
        Lock::ReadOnly if matches!(s.value, Value::Switch(_)) => {
            "This box can't do this".to_string()
        }
        Lock::ReadOnly => match &snap.detection {
            Detection::Live { sink: n } => format!("Read from {}", sink(n)),
            Detection::Cached { sink: n } => format!("Last read from {} (no TV now)", sink(n)),
            Detection::Nothing => "No TV detected yet".to_string(),
        },
    })
}

/// The line under the list while the setting has the focus.
/// A time zone's name (or a part of it) in words: empty is Automatic, `_` a space and each
/// `/` spaced (`America/New_York`: "America / New York").
pub fn zone(z: &str) -> String {
    if z.is_empty() {
        return "Automatic".to_string();
    }
    z.replace('_', " ").replace('/', " / ")
}

pub fn note(s: &Setting, snap: &Snapshot) -> String {
    if let Some(why) = locked(s, snap) {
        return why;
    }
    let key = s.key.as_str();
    let when = applies(s.applies);
    let keep_alive_off = snap
        .get(KEEP_ALIVE)
        .is_some_and(|k| k.value == Value::Choice("off".to_string()));
    match key {
        RESOLUTION | REFRESH => ui_mode_note(when, snap),
        "audio.passthrough" => format!("{when}; Off: every track is decoded and sent as PCM"),
        "audio.dtshd" => {
            format!("{when}; Off: decoded to PCM, or its DTS core where PCM would lose more")
        }
        "audio.ac3" | "audio.eac3" | "audio.truehd" | "audio.dts" => {
            format!("{when}; Off: decoded and sent as PCM")
        }
        SUBTITLES => {
            format!("{when}; Off: none, forced ones neither, until you pick some in the player")
        }
        SKIP_WITHOUT_CHAPTERS => {
            format!("{when}; how far Up and Down skip in a video without chapters")
        }
        SKIP_STEPS => format!(
            "{when}; how far Left, Right, Rewind and Fast forward skip. Each press goes to the \
             next longer step that is on; after the longest, that one is added again"
        ),
        SKIP_DELAY => format!(
            "{when}; how long a skip waits for another press before the video jumps, so several \
             presses make one jump. None: it jumps at each press"
        ),
        UP_NEXT => format!(
            "{when}; offers the next episode when the credits start, and plays it when this \
             one ends"
        ),
        SKIP_INTRO => format!(
            "{when}; shows a button that skips an episode's opening titles, when Tern knows \
             where they are"
        ),
        SUBS_KEY => "For Get more subs\u{2026} in the player. A free key from your profile on \
                     opensubtitles.com; easier from your phone: System > Setup wizard"
            .to_string(),
        SUBS_USER => "Optional: with an OpenSubtitles.com account you can download more \
                      subtitles a day. Set its password too"
            .to_string(),
        SUBS_PASSWORD => "The OpenSubtitles.com account's, never shown. If it has a character \
                          this keyboard lacks, set it from your phone: System > Setup wizard"
            .to_string(),
        KEEP_ALIVE => {
            format!("{when}; keeps the sound system locked through pauses and seeks")
        }
        IDLE_PCM | IDLE_TRUEHD if keep_alive_off => {
            format!("{when}; unused while the audio device isn't kept alive")
        }
        IDLE_PCM => format!("{when}; a hiss too quiet to hear, so the sound system never sleeps"),
        IDLE_TRUEHD => format!("{when}; what the link carries while TrueHD is paused"),
        SUSPEND_WITH_CEC => "The box sleeps when the TV is switched off and wakes with it; while \
                             asleep it can't be reached over the network"
            .to_string(),
        "audio.offset_ms" => format!("{when}; positive: the picture later"),
        "ui.glass_frost" => "Applies at once; 100: the most frosted, 0: almost clear".to_string(),
        "ui.glass_blur" => {
            "Applies at once; Off: the glass bends what is behind it without blurring it, \
             which costs the GPU less"
                .to_string()
        }
        "ui.debug_overlay" => {
            "Applies at once; frame times, the GPU's work and the box's load in a corner"
                .to_string()
        }
        "ui.ratings.icons" => {
            format!("{when}; the critics', audience's and IMDb's marks beside a film's scores")
        }
        "explore.top_rated_by" => {
            format!("{when}; the score Explore's Top rated row is ordered by")
        }
        // Applies::NextStart reads "when Tern starts again"; this one waits for the box's boot
        "network.wait_at_boot" => "Applies when the box next boots (restarting Tern isn't \
                                   enough); On: waits up to 10 s for the network before the \
                                   shares are mounted"
            .to_string(),
        "explore.english_only" => {
            "Explore shows only titles whose original language is English".to_string()
        }
        _ if key.ends_with(".url") && Arr::of_key(key).is_some() => {
            Arr::of_key(key).map(requests::url_note).unwrap_or_default()
        }
        _ if Arr::of_key(key).is_some() => arr_note(key),
        REGION => "The country whose streaming, rental and purchase listings Explore uses; \
                   Automatic follows the language, then the time zone"
            .to_string(),
        "video.match_resolution"
            if snap
                .get("video.adjust_refresh_rate")
                .is_some_and(|a| a.value == Value::Switch(false)) =>
        {
            format!("{when}; with the refresh rate not matched, at the screen's rate")
        }
        _ => when.to_string(),
    }
}

/// A Radarr's or a Sonarr's setting's note (not its URL's: `requests::url_note`).
fn arr_note(key: &str) -> String {
    let Some(arr) = Arr::of_key(key) else {
        return String::new();
    };
    let n = arr.name();
    match key.split_once('.').map_or("", |(_, k)| k) {
        "api_key" => format!("{n}'s Settings > General > API Key; never shown here"),
        "quality_profile" => "Leave empty to use the instance's default profile".to_string(),
        "root_folder" => "Leave empty to use the instance's default folder".to_string(),
        "search_on_add" => {
            format!("{n} starts searching as soon as a title is added; Off: only added")
        }
        _ => String::new(),
    }
}

/// Resolution and refresh rate: applied at once, or why the screen isn't in that mode.
fn ui_mode_note(when: &str, snap: &Snapshot) -> String {
    let wanted = snap.ui_mode;
    match snap.ui_mode_outcome {
        Some(UiModeOutcome::NotOffered { wanted: w, used }) if Some(w) == wanted => format!(
            "This TV doesn't offer {}: the screen uses {}",
            mode(&w),
            used.map_or_else(
                || "Auto's mode".to_string(),
                |k| format!("Auto's mode, {}", mode(&k))
            )
        ),
        Some(UiModeOutcome::Refused { wanted: w, kept }) if Some(w) == wanted => format!(
            "The switch to {} failed: the screen stays in {}",
            mode(&w),
            kept.map_or_else(|| "the mode it had".to_string(), |k| mode(&k))
        ),
        Some(UiModeOutcome::Auto | UiModeOutcome::Applied(_))
        | Some(UiModeOutcome::NotOffered { .. } | UiModeOutcome::Refused { .. })
        | None => when.to_string(),
    }
}

/// A refused change, in words.
pub fn refusal(r: &Refusal) -> String {
    match r {
        Refusal::UnknownKey => "Tern doesn't have this setting".to_string(),
        Refusal::WrongKind | Refusal::NotAnOption | Refusal::Invalid => {
            "That value can't be used here".to_string()
        }
        Refusal::OutOfRange { min, max } => format!("That value is outside {min} to {max}"),
        Refusal::Fixed { variable } => {
            format!("Set by this box's configuration ({variable})")
        }
        Refusal::Auto { group } => format!(
            "Switch {}'s Auto off first to change this",
            group_label(*group)
        ),
        Refusal::Failed => "Couldn't apply that: try again".to_string(),
        Refusal::ReadOnly => "This can't be changed".to_string(),
        Refusal::Backlog => "Tern is busy: try again in a moment".to_string(),
    }
}

/// An old setting's note: what it shows instead.
pub fn inactive_note(section: &str) -> &'static str {
    if section.starts_with("LibreELEC") {
        "Not in Tern yet: shows LibreELEC's default"
    } else {
        "Not in Tern yet: shows Kodi's default"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::settings::{ListItem, SettingKey};

    fn setting(key: &str, kind: Kind, value: Value, lock: Lock) -> Setting {
        Setting {
            key: SettingKey::new(key),
            kind,
            group: None,
            value,
            auto: None,
            lock,
            applies: Some(Applies::NextFile),
        }
    }

    #[test]
    fn values_read_as_people_expect() {
        let snap = tern_api::fake::FakeCore::new().settings();
        let num = |key: &str, n| {
            let s = setting(
                key,
                Kind::Number {
                    min: -1000,
                    max: 10_000,
                    step: 1,
                    unit: Unit::Milliseconds,
                },
                Value::Number(n),
                Lock::Open,
            );
            value(&s, &snap)
        };
        assert_eq!(num("audio.offset_ms", 25), "+25 ms");
        assert_eq!(num("audio.offset_ms", -50), "-50 ms");
        assert_eq!(num("video.refresh_change_delay_ms", 2500), "2.5 s");
        assert_eq!(num("video.refresh_change_delay_ms", 0), "Off");
        assert_eq!(num("ui.glass_frost", 40), "40%");
        let list = setting(
            "video.modes",
            Kind::List { items: Vec::new() },
            Value::List(vec![
                ListItem {
                    item: "3840x2160@23.976".into(),
                    on: true,
                },
                ListItem {
                    item: "1920x1080@60.000".into(),
                    on: false,
                },
            ]),
            Lock::Open,
        );
        assert_eq!(value(&list, &snap), "1 of 2");
        assert_eq!(mode_item("3840x2160@23.976"), "3840\u{d7}2160 at 23.976 Hz");
        assert_eq!(mode_item("1920x1080@60.000"), "1920\u{d7}1080 at 60 Hz");
        assert_eq!(
            option("player.audio_language", "spa,eng"),
            "Spanish, English"
        );
        assert_eq!(option(SUBTITLE_LANGUAGE, "any"), "None (the audio's)");
        assert_eq!(option(KEEP_ALIVE, "5"), "5 minutes");
        assert_eq!(option("some.key", "x"), "x");
        let forced = setting(
            "video.hdr10",
            Kind::Switch,
            Value::Switch(false),
            Lock::Fixed {
                variable: "TERN_HDR".into(),
                value: "force".into(),
            },
        );
        assert_eq!(value(&forced, &snap), "On (forced)");
        assert!(note(&forced, &snap).contains("TERN_HDR"));
        assert_eq!(place("no.such.key"), OTHER);
        assert_eq!(label("no.such.key"), "no.such.key");
    }
}
