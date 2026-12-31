// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The core's settings as a UI's tests see them: the box's settings with no `TERN_*` variable,
//! no image defaults and no store at start, a TV that connects and goes, and the requests
//! answered by the core's rules (the module above): the Auto groups, the locks, the ranges and
//! options, a new resolution keeping its rate or taking the TV's. `tern-host`'s tests hold it
//! to the core: the same TVs and the same requests give the same snapshots.
//!
//! Its one simplification: a text's rule (languages) is checked by shape only (each entry
//! `any` or two or three letters) and kept in lower case, where the core reads the codes
//! (ISO 639) and keeps their ISO 639-2/T form; give it codes in that form.
//!
//! The library's keys start unset (no image keys file); a key set is kept and shown as the
//! core shows it: set, and its last 4 characters from 12 on.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Applies, AutoGroup, Detection, GroupState, Kind, ListItem, Lock, Refusal, SKIP_STEPS,
    SKIP_STEPS_ON, Setting, SettingKey, SettingsEvent, SettingsId, SettingsRequest, Snapshot,
    TextRule, Unit, Value, changes,
};
use crate::display::{Mode, UiModeOutcome};

/// A TV as a connection finds it (what the core reads from the connector and the EDID).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FakeTv {
    /// Its name; may be empty.
    pub sink: String,
    /// The progressive modes it lists, as the core orders them: largest first, then fastest.
    pub modes: Vec<Mode>,
    /// Its preferred mode (else the first listed).
    pub preferred: Option<Mode>,
    /// It lists HDR10 (PQ) and HLG.
    pub pq: bool,
    pub hlg: bool,
    /// The bitstream formats its audio lists: `ac3`, `eac3`, `truehd`, `dts`, `dtshd`.
    pub formats: Vec<String>,
    /// The most channels its audio lists (0: no audio block).
    pub channels: u8,
}

/// The formats passed through with nothing detected (the core's default).
const DEFAULT_FORMATS: [&str; 3] = ["ac3", "eac3", "truehd"];
/// The languages offered, as the core offers them.
pub const LANGUAGES: [&str; 37] = [
    "any", "ara", "bul", "zho", "hrv", "ces", "dan", "nld", "eng", "fin", "fra", "deu", "ell",
    "heb", "hin", "hun", "isl", "ind", "ita", "jpn", "kor", "msa", "nor", "fas", "pol", "por",
    "ron", "rus", "srp", "slk", "slv", "spa", "swe", "tha", "tur", "ukr", "vie",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Switch,
    Resolution,
    Refresh,
    Modes,
    /// The skips' steps ([`SKIP_STEPS`]).
    Steps,
    /// min, max, step, default, unit.
    Number(i64, i64, i64, i64, Unit),
    Channels,
    Choice(&'static [&'static str], &'static str),
    Languages,
    /// A key (`library.tmdb_key`).
    Secret,
    /// A password: a key of which nothing is shown (`library.opensubtitles_password`).
    Password,
    /// TMDB's language (`library.language`), with its default.
    Locale(&'static str),
    /// The time zone (`interface.time_zone`): empty by default (automatic).
    TimeZone,
    /// Explore's country (`explore.region`): empty by default (automatic).
    Region,
    /// A Radarr's or a Sonarr's URL (`radarr.url`): empty by default (off).
    ArrUrl,
    /// Plain text (`radarr.quality_profile`): empty by default.
    Plain,
}

/// The library's languages offered, as the core offers them.
pub const LIBRARY_LANGUAGES: [&str; 16] = [
    "en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "nl-NL", "pt-PT", "pt-BR", "sv-SE",
    "da-DK", "nb-NO", "fi-FI", "pl-PL", "ja-JP", "ko-KR",
];

/// Explore's countries offered after the empty one, as the core offers them.
pub const EXPLORE_REGIONS: [&str; 16] = [
    "US", "GB", "DE", "FR", "ES", "IT", "NL", "PT", "BR", "SE", "DK", "NO", "FI", "PL", "JP", "KR",
];

/// A setting: its key, Auto group, shape, when a change applies.
type Row = (&'static str, Option<AutoGroup>, Shape, Option<Applies>);

/// The core's settings in its order: key, Auto group, shape (a number's range, step, default
/// and unit; a choice's options and default), when a change applies.
const BOX: [Row; 61] = {
    use AutoGroup::{Audio, Video};
    const NEXT: Option<Applies> = Some(Applies::NextFile);
    [
        (
            "video.resolution",
            Some(Video),
            Shape::Resolution,
            Some(Applies::Now),
        ),
        (
            "video.refresh_rate",
            Some(Video),
            Shape::Refresh,
            Some(Applies::Now),
        ),
        ("video.modes", Some(Video), Shape::Modes, NEXT),
        ("video.hdr10", Some(Video), Shape::Switch, NEXT),
        ("video.hlg", Some(Video), Shape::Switch, NEXT),
        (
            "video.adjust_refresh_rate",
            Some(Video),
            Shape::Switch,
            NEXT,
        ),
        ("video.match_resolution", Some(Video), Shape::Switch, NEXT),
        (
            "video.refresh_change_delay_ms",
            None,
            Shape::Number(0, 10_000, 500, 2000, Unit::Milliseconds),
            NEXT,
        ),
        ("audio.passthrough", Some(Audio), Shape::Switch, NEXT),
        ("audio.ac3", Some(Audio), Shape::Switch, NEXT),
        ("audio.eac3", Some(Audio), Shape::Switch, NEXT),
        ("audio.truehd", Some(Audio), Shape::Switch, NEXT),
        ("audio.dts", Some(Audio), Shape::Switch, NEXT),
        ("audio.dtshd", Some(Audio), Shape::Switch, NEXT),
        ("audio.channels", Some(Audio), Shape::Channels, None),
        (
            "audio.offset_ms",
            None,
            Shape::Number(-1000, 1000, 25, 0, Unit::Milliseconds),
            NEXT,
        ),
        (
            "audio.keep_alive",
            None,
            Shape::Choice(&["off", "1", "5", "15", "30", "60", "always"], "always"),
            NEXT,
        ),
        (
            "audio.idle_pcm",
            None,
            Shape::Choice(&["noise", "zeros"], "noise"),
            NEXT,
        ),
        (
            "audio.idle_truehd",
            None,
            Shape::Choice(&["mat", "pause", "zeros"], "mat"),
            NEXT,
        ),
        (
            "cec.device_type",
            None,
            Shape::Choice(&["playback", "recording"], "playback"),
            Some(Applies::NextStart),
        ),
        (SUSPEND_WITH_CEC, None, Shape::Switch, Some(Applies::Now)),
        ("player.audio_language", None, Shape::Languages, NEXT),
        (
            "player.subtitles",
            None,
            Shape::Choice(&["off", "forced", "on"], "off"),
            NEXT,
        ),
        ("player.subtitle_language", None, Shape::Languages, NEXT),
        (
            "player.skip_without_chapters",
            None,
            Shape::Choice(&["1", "2", "5", "10", "15", "30"], "5"),
            NEXT,
        ),
        ("player.skip_steps", None, Shape::Steps, Some(Applies::Now)),
        (
            "player.skip_delay",
            None,
            Shape::Number(0, 3000, 250, 750, Unit::Milliseconds),
            Some(Applies::Now),
        ),
        ("player.up_next", None, Shape::Switch, NEXT),
        ("player.skip_intro", None, Shape::Switch, NEXT),
        (
            "ui.glass_frost",
            None,
            Shape::Number(0, 100, 10, 30, Unit::Percent),
            Some(Applies::Now),
        ),
        ("ui.glass_blur", None, Shape::Switch, Some(Applies::Now)),
        ("ui.debug_overlay", None, Shape::Switch, Some(Applies::Now)),
        (
            "ui.ratings.icons",
            None,
            Shape::Choice(&["colour", "mono"], "colour"),
            Some(Applies::Now),
        ),
        (
            "interface.hero_seconds",
            None,
            Shape::Number(4, 30, 1, 8, Unit::Seconds),
            Some(Applies::Now),
        ),
        (
            "interface.time_zone",
            None,
            Shape::TimeZone,
            Some(Applies::Now),
        ),
        (
            "network.wait_at_boot",
            None,
            Shape::Switch,
            Some(Applies::NextStart),
        ),
        ("library.tmdb_key", None, Shape::Secret, Some(Applies::Now)),
        (
            "library.mdblist_key",
            None,
            Shape::Secret,
            Some(Applies::Now),
        ),
        (
            "library.opensubtitles_key",
            None,
            Shape::Secret,
            Some(Applies::Now),
        ),
        (
            "library.opensubtitles_user",
            None,
            Shape::Plain,
            Some(Applies::Now),
        ),
        (
            "library.opensubtitles_password",
            None,
            Shape::Password,
            Some(Applies::Now),
        ),
        (
            "explore.top_rated_by",
            None,
            Shape::Choice(&["imdb", "rt_critics", "rt_audience"], "imdb"),
            Some(Applies::Now),
        ),
        ("explore.region", None, Shape::Region, Some(Applies::Now)),
        (
            "explore.english_only",
            None,
            Shape::Switch,
            Some(Applies::Now),
        ),
        (
            "library.language",
            None,
            Shape::Locale("en-US"),
            Some(Applies::Now),
        ),
        ("library.adult", None, Shape::Switch, Some(Applies::Now)),
        (
            "library.backdrop_size",
            None,
            Shape::Choice(&["720p", "1080p", "4k", "original"], "1080p"),
            Some(Applies::Now),
        ),
        (
            "library.picture_cache_mb",
            None,
            Shape::Number(64, 16_384, 64, 2048, Unit::Megabytes),
            Some(Applies::Now),
        ),
        ("radarr.url", None, Shape::ArrUrl, Some(Applies::Now)),
        ("radarr.api_key", None, Shape::Secret, Some(Applies::Now)),
        (
            "radarr.quality_profile",
            None,
            Shape::Plain,
            Some(Applies::Now),
        ),
        ("radarr.root_folder", None, Shape::Plain, Some(Applies::Now)),
        (
            "radarr.search_on_add",
            None,
            Shape::Switch,
            Some(Applies::Now),
        ),
        ("sonarr.url", None, Shape::ArrUrl, Some(Applies::Now)),
        ("sonarr.api_key", None, Shape::Secret, Some(Applies::Now)),
        (
            "sonarr.quality_profile",
            None,
            Shape::Plain,
            Some(Applies::Now),
        ),
        ("sonarr.root_folder", None, Shape::Plain, Some(Applies::Now)),
        (
            "sonarr.search_on_add",
            None,
            Shape::Switch,
            Some(Applies::Now),
        ),
        (
            "ui.sort.films",
            None,
            Shape::Number(0, 255, 1, 0, Unit::Percent),
            Some(Applies::Now),
        ),
        (
            "ui.sort.shows",
            None,
            Shape::Number(0, 255, 1, 0, Unit::Percent),
            Some(Applies::Now),
        ),
        ("setup.done", None, Shape::Switch, Some(Applies::Now)),
    ]
};

/// A key as the core shows it: set, and its last 4 characters from 12 on.
fn shown(key: Option<&String>) -> Value {
    match key.filter(|k| !k.is_empty()) {
        None => Value::Secret {
            set: false,
            last4: String::new(),
        },
        Some(k) if k.len() < 12 || !k.is_ascii() => Value::Secret {
            set: true,
            last4: String::new(),
        },
        Some(k) => Value::Secret {
            set: true,
            last4: k[k.len() - 4..].to_string(),
        },
    }
}

/// `ll` or `ll-CC` in its canonical case, as the core takes `library.language`.
fn locale(v: &str) -> Option<String> {
    let v = v.trim();
    let (lang, region) = match v.split_once('-') {
        Some((l, r)) => (l, Some(r)),
        None => (v, None),
    };
    let alpha2 = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic());
    if !alpha2(lang) || region.is_some_and(|r| !alpha2(r)) {
        return None;
    }
    Some(match region {
        Some(r) => format!("{}-{}", lang.to_ascii_lowercase(), r.to_ascii_uppercase()),
        None => lang.to_ascii_lowercase(),
    })
}

/// A country as the core keeps `explore.region` (`TextRule::Region`): empty, or two letters
/// in upper case.
fn region(v: &str) -> Option<String> {
    let v = v.trim();
    (v.is_empty() || (v.len() == 2 && v.bytes().all(|b| b.is_ascii_alphabetic())))
        .then(|| v.to_ascii_uppercase())
}

/// Whether the core's rule takes `v` as a time zone's name (`TextRule::TimeZone`).
fn time_zone(v: &str) -> bool {
    v.is_empty()
        || (v.len() <= 64
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'/'))
            && !v.starts_with('/')
            && !v.ends_with('/')
            && !v.contains("//"))
}

/// A Radarr's or a Sonarr's URL as the core keeps it (`TextRule::ArrUrl`): empty, or the URL
/// as typed less a trailing `/`, the scheme in lower case; none for one the rule doesn't
/// take.
fn arr_url(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some(String::new());
    }
    if v.len() > 200 || !v.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let lower = v.to_ascii_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        ("https", &v[8..])
    } else if lower.starts_with("http://") {
        ("http", &v[7..])
    } else {
        return None;
    };
    if rest.contains(['?', '#', '@', '\\']) {
        return None;
    }
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (addr, after) = inner.split_once(']')?;
        addr.parse::<std::net::Ipv6Addr>().ok()?;
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':')?),
        };
        (format!("[{addr}]"), port)
    } else {
        let (h, p) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        let ok = if h.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            h.parse::<std::net::Ipv4Addr>().is_ok()
        } else {
            h.len() <= 253
                && h.split('.').all(|l| {
                    !l.is_empty()
                        && l.len() <= 63
                        && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && !l.starts_with('-')
                        && !l.ends_with('-')
                })
        };
        if h.is_empty() || !ok {
            return None;
        }
        (h.to_string(), p)
    };
    let port = match port {
        None => String::new(),
        Some(p) => {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            format!(":{}", p.parse::<u16>().ok().filter(|n| *n > 0)?)
        }
    };
    let base = path.strip_suffix('/').unwrap_or(path);
    let safe = |seg: &str| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
    };
    if !base.is_empty()
        && !base
            .strip_prefix('/')
            .is_some_and(|r| r.split('/').all(safe))
    {
        return None;
    }
    Some(format!("{scheme}://{host}{port}{base}"))
}

/// Whether the core takes `v` as plain text (`TextRule::Plain`): at most 200 characters, no
/// control or format character.
fn plain(v: &str) -> bool {
    v.chars().count() <= 200
        && !v.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
                    | '\u{FFF9}'..='\u{FFFB}')
        })
}

const SUSPEND_WITH_CEC: &str = "power.suspend_with_cec";
const RESOLUTION: &str = "video.resolution";
const REFRESH: &str = "video.refresh_rate";
const MODES: &str = "video.modes";

/// The fake settings: see the module's comment.
#[derive(Clone, Debug, Default)]
pub struct FakeSettings {
    /// The TV last detected, and whether it is there now.
    tv: Option<FakeTv>,
    live: bool,
    /// The groups switched off (the default is on).
    auto_off: BTreeSet<AutoGroup>,
    /// The user's values (the store), by key.
    user: BTreeMap<&'static str, Value>,
    /// The modes switched off by the user; none: not written.
    modes_off: Option<BTreeSet<String>>,
    outcome: Option<UiModeOutcome>,
    /// The library's keys as set, by key (never in a snapshot).
    secrets: BTreeMap<&'static str, String>,
    /// The system's time zones offered ([`FakeSettings::with_time_zones`]).
    time_zones: Vec<String>,
    /// A box that can't sleep ([`FakeSettings::without_suspend`]).
    no_suspend: bool,
}

impl FakeSettings {
    /// The box's settings at start: nothing detected, nothing set.
    pub fn new() -> FakeSettings {
        FakeSettings::default()
    }

    /// With the system's time zones, offered after the empty name (automatic) as the core
    /// offers them; none by default. The fake takes any name the rule takes, listed or not
    /// (the core also checks the system has the zone).
    pub fn with_time_zones(mut self, zones: Vec<String>) -> FakeSettings {
        self.time_zones = zones;
        self
    }

    /// A box whose kernel can't suspend it: `power.suspend_with_cec` is off and
    /// [`Lock::ReadOnly`].
    pub fn without_suspend(mut self) -> FakeSettings {
        self.no_suspend = true;
        self
    }

    /// As the core sends them.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            settings: BOX.iter().map(|row| self.setting(row)).collect(),
            groups: AutoGroup::ALL
                .iter()
                .map(|&group| GroupState {
                    group,
                    auto: self.auto(group),
                })
                .collect(),
            detection: match (&self.tv, self.live) {
                (Some(tv), true) => Detection::Live {
                    sink: tv.sink.clone(),
                },
                (Some(tv), false) => Detection::Cached {
                    sink: tv.sink.clone(),
                },
                (None, _) => Detection::Nothing,
            },
            ui_mode: self.ui_mode(),
            ui_mode_outcome: self.outcome,
        }
    }

    /// A TV connected: the event the core sends, if anything changed.
    pub fn connect(&mut self, tv: FakeTv) -> Option<SettingsEvent> {
        self.by_the_core(|s| {
            s.tv = Some(tv);
            s.live = true;
        })
    }

    /// The TV went: its detection stands in, as the last one.
    pub fn disconnect(&mut self) -> Option<SettingsEvent> {
        self.by_the_core(|s| s.live = false)
    }

    /// What the display made of the UI mode.
    pub fn ui_mode_applied(&mut self, outcome: UiModeOutcome) -> Option<SettingsEvent> {
        self.by_the_core(|s| s.outcome = Some(outcome))
    }

    /// A request, answered as the core answers it.
    pub fn request(&mut self, request: &SettingsRequest) -> SettingsEvent {
        let before = self.snapshot();
        let id = request.id();
        let done = match request {
            SettingsRequest::Set { key, value, .. } => self.set(key, value),
            SettingsRequest::Auto { group, on, .. } => {
                self.set_auto(*group, *on);
                Ok(())
            }
            SettingsRequest::Reset { key, .. } => self.reset(key),
        };
        match done {
            Err(refusal) => SettingsEvent::Refused { id, refusal },
            Ok(()) => self
                .answer(Some(id), &before)
                .unwrap_or(SettingsEvent::Unchanged { id }),
        }
    }

    /// A switch set by the core itself (`setup.done`, by the setup's requests): the event the
    /// core sends, if anything changed.
    pub(crate) fn set_by_the_core(&mut self, key: &str, value: Value) -> Option<SettingsEvent> {
        let row = FakeSettings::row(key)?;
        self.by_the_core(|s| {
            s.user.insert(row.0, value);
        })
    }

    fn by_the_core(&mut self, change: impl FnOnce(&mut FakeSettings)) -> Option<SettingsEvent> {
        let before = self.snapshot();
        change(self);
        self.answer(None, &before)
    }

    fn answer(&self, by: Option<SettingsId>, before: &Snapshot) -> Option<SettingsEvent> {
        let settings = self.snapshot();
        let changes = changes(before, &settings);
        (!changes.is_empty()).then_some(SettingsEvent::Changed {
            by,
            changes,
            settings,
        })
    }

    fn auto(&self, group: AutoGroup) -> bool {
        !self.auto_off.contains(&group)
    }

    // --- values, as the core has them ---

    fn auto_switch(&self, key: &str) -> bool {
        let name = key.strip_prefix("audio.");
        match (&self.tv, key, name) {
            (Some(tv), "video.hdr10", _) => tv.pq,
            (Some(tv), "video.hlg", _) => tv.hlg,
            (Some(tv), "audio.passthrough", _) => !tv.formats.is_empty(),
            (Some(tv), _, Some(name)) => tv.formats.iter().any(|f| f == name),
            (None, "audio.passthrough", _) => true,
            (None, _, Some(name)) => DEFAULT_FORMATS.contains(&name),
            (_, "library.adult" | "ui.debug_overlay" | "setup.done", _) => false,
            _ => true,
        }
    }

    fn switch(&self, key: &str, group: Option<AutoGroup>) -> bool {
        if key == SUSPEND_WITH_CEC && self.no_suspend {
            return false;
        }
        match (group, self.user.get(key)) {
            (Some(g), _) if self.auto(g) => self.auto_switch(key),
            (_, Some(Value::Switch(on))) => *on,
            _ => self.auto_switch(key),
        }
    }

    /// The mode Auto has, as the core picks it (`tern_core::mode::auto_ui_key`): the TV's
    /// largest (by area, then height), then fastest, up to 1920x1080 at 60 Hz; with none
    /// within that, its preferred mode, else the first listed.
    fn preferred(&self) -> Option<Mode> {
        let tv = self.tv.as_ref()?;
        tv.modes
            .iter()
            .filter(|m| m.width <= 1920 && m.height <= 1080 && m.millihertz <= 60_000)
            .max_by_key(|m| {
                (
                    u32::from(m.width) * u32::from(m.height),
                    m.height,
                    m.millihertz,
                )
            })
            .copied()
            .or(tv.preferred)
            .or_else(|| tv.modes.first().copied())
    }

    /// The resolution and rate chosen (Auto's, else the user's over Auto's).
    fn chosen(&self) -> Option<Mode> {
        let auto = self.preferred();
        if self.auto(AutoGroup::Video) {
            return auto;
        }
        let user = |key: &str| match self.user.get(key) {
            Some(Value::Choice(v)) => Some(v.clone()),
            _ => None,
        };
        let (width, height) = user(RESOLUTION)
            .and_then(|v| Mode::parse_size(&v))
            .or(auto.map(|a| (a.width, a.height)))?;
        let millihertz = user(REFRESH)
            .and_then(|v| Mode::parse_rate(&v))
            .or(auto.map(|a| a.millihertz))?;
        Some(Mode {
            width,
            height,
            millihertz,
        })
    }

    fn ui_mode(&self) -> Option<Mode> {
        if self.auto(AutoGroup::Video) {
            None
        } else {
            self.chosen()
        }
    }

    fn modes(&self) -> Vec<ListItem> {
        let off = match (&self.modes_off, self.auto(AutoGroup::Video)) {
            (Some(off), false) => off.clone(),
            _ => BTreeSet::new(),
        };
        let listed = self.tv.as_ref().map_or(&[][..], |tv| &tv.modes[..]);
        listed
            .iter()
            .map(|m| {
                let item = m.text();
                ListItem {
                    on: !off.contains(&item),
                    item,
                }
            })
            .collect()
    }

    fn setting(&self, &(key, group, shape, applies): &Row) -> Setting {
        let user = self.user.get(key).cloned();
        let tv_modes = self.tv.as_ref().map_or(&[][..], |tv| &tv.modes[..]);
        let (kind, value, auto) = match shape {
            Shape::Switch => (
                Kind::Switch,
                Value::Switch(self.switch(key, group)),
                Value::Switch(self.auto_switch(key)),
            ),
            Shape::Resolution => {
                let mut options: Vec<String> = Vec::new();
                for m in tv_modes {
                    let s = m.size_text();
                    if !options.contains(&s) {
                        options.push(s);
                    }
                }
                let size =
                    |m: Option<Mode>| Value::Choice(m.map_or(String::new(), |m| m.size_text()));
                (
                    Kind::Choice { options },
                    size(self.chosen()),
                    size(self.preferred()),
                )
            }
            Shape::Refresh => {
                let chosen = self.chosen();
                let options = tv_modes
                    .iter()
                    .filter(|m| chosen.is_some_and(|c| (c.width, c.height) == (m.width, m.height)))
                    .map(Mode::rate_text)
                    .collect();
                let rate =
                    |m: Option<Mode>| Value::Choice(m.map_or(String::new(), |m| m.rate_text()));
                (
                    Kind::Choice { options },
                    rate(chosen),
                    rate(self.preferred()),
                )
            }
            Shape::Modes => {
                let items = self.modes();
                let all_on = items
                    .iter()
                    .map(|i| ListItem {
                        item: i.item.clone(),
                        on: true,
                    })
                    .collect();
                (
                    Kind::List {
                        items: items.iter().map(|i| i.item.clone()).collect(),
                    },
                    Value::List(items),
                    Value::List(all_on),
                )
            }
            Shape::Steps => {
                let first = SKIP_STEPS.iter().map(|s| ListItem {
                    item: s.to_string(),
                    on: SKIP_STEPS_ON.contains(s),
                });
                let first = Value::List(first.collect());
                (
                    Kind::List {
                        items: SKIP_STEPS.iter().map(|s| s.to_string()).collect(),
                    },
                    user.unwrap_or_else(|| first.clone()),
                    first,
                )
            }
            Shape::Number(min, max, step, default, unit) => {
                let v = match user {
                    Some(Value::Number(n)) => n,
                    _ => default,
                };
                let kind = Kind::Number {
                    min,
                    max,
                    step,
                    unit,
                };
                (kind, Value::Number(v), Value::Number(v))
            }
            Shape::Channels => {
                let n = Value::Info(self.tv.as_ref().map(|tv| i64::from(tv.channels)));
                (Kind::Info, n.clone(), n)
            }
            Shape::Choice(options, default) => {
                let v = match user {
                    Some(Value::Choice(v)) => v,
                    _ => default.to_string(),
                };
                let kind = Kind::Choice {
                    options: options.iter().map(|o| o.to_string()).collect(),
                };
                (kind, Value::Choice(v.clone()), Value::Choice(v))
            }
            Shape::Languages => {
                let v = match user {
                    Some(Value::Text(v)) => v,
                    _ => "any".to_string(),
                };
                let kind = Kind::Text {
                    rule: TextRule::Languages,
                    suggestions: LANGUAGES.iter().map(|l| l.to_string()).collect(),
                };
                (kind, Value::Text(v.clone()), Value::Text(v))
            }
            Shape::Secret => {
                let v = shown(self.secrets.get(key));
                (Kind::Secret, v.clone(), v)
            }
            Shape::Password => {
                let v = Value::Secret {
                    set: self.secrets.get(key).is_some_and(|p| !p.is_empty()),
                    last4: String::new(),
                };
                (Kind::Secret, v.clone(), v)
            }
            Shape::Locale(default) => {
                let v = match user {
                    Some(Value::Text(v)) => v,
                    _ => default.to_string(),
                };
                let kind = Kind::Text {
                    rule: TextRule::Locale,
                    suggestions: LIBRARY_LANGUAGES.iter().map(|l| l.to_string()).collect(),
                };
                (kind, Value::Text(v.clone()), Value::Text(v))
            }
            Shape::TimeZone => {
                let v = match user {
                    Some(Value::Text(v)) => v,
                    _ => String::new(),
                };
                let kind = Kind::Text {
                    rule: TextRule::TimeZone,
                    suggestions: std::iter::once(String::new())
                        .chain(self.time_zones.iter().cloned())
                        .collect(),
                };
                (kind, Value::Text(v.clone()), Value::Text(v))
            }
            Shape::Region => {
                let v = match user {
                    Some(Value::Text(v)) => v,
                    _ => String::new(),
                };
                let kind = Kind::Text {
                    rule: TextRule::Region,
                    suggestions: std::iter::once("")
                        .chain(EXPLORE_REGIONS)
                        .map(str::to_string)
                        .collect(),
                };
                (kind, Value::Text(v.clone()), Value::Text(v))
            }
            Shape::ArrUrl | Shape::Plain => {
                let v = match user {
                    Some(Value::Text(v)) => v,
                    _ => String::new(),
                };
                let kind = Kind::Text {
                    rule: if shape == Shape::ArrUrl {
                        TextRule::ArrUrl
                    } else {
                        TextRule::Plain
                    },
                    suggestions: Vec::new(),
                };
                (kind, Value::Text(v.clone()), Value::Text(v))
            }
        };
        let lock = match (shape, group) {
            (Shape::Channels, _) => Lock::ReadOnly,
            _ if key == SUSPEND_WITH_CEC && self.no_suspend => Lock::ReadOnly,
            (_, Some(g)) if self.auto(g) => Lock::Auto,
            _ => Lock::Open,
        };
        Setting {
            key: SettingKey::new(key),
            kind,
            group,
            value,
            auto: group.map(|_| auto),
            lock,
            applies,
        }
    }

    // --- changes ---

    fn row(key: &str) -> Option<&'static Row> {
        BOX.iter().find(|(k, _, _, _)| *k == key)
    }

    /// The row, if it can be changed now.
    fn open(&self, key: &SettingKey) -> Result<&'static Row, Refusal> {
        let row = Self::row(key.as_str()).ok_or(Refusal::UnknownKey)?;
        match self.setting(row).lock {
            Lock::Open => Ok(row),
            Lock::Auto => Err(Refusal::Auto {
                group: row.1.unwrap_or(AutoGroup::Video),
            }),
            Lock::Fixed { variable, .. } => Err(Refusal::Fixed { variable }),
            Lock::ReadOnly => Err(Refusal::ReadOnly),
        }
    }

    fn set(&mut self, key: &SettingKey, value: &Value) -> Result<(), Refusal> {
        let row = self.open(key)?;
        let setting = self.setting(row);
        let key = row.0;
        match (&setting.kind, value) {
            (Kind::Switch, Value::Switch(_)) => {
                self.user.insert(key, value.clone());
            }
            (Kind::Choice { options }, Value::Choice(v)) => {
                if !options.contains(v) {
                    return Err(Refusal::NotAnOption);
                }
                self.user.insert(key, value.clone());
                if key == RESOLUTION {
                    self.keep_a_rate(v);
                }
            }
            (Kind::Number { min, max, .. }, Value::Number(n)) => {
                if !(*min..=*max).contains(n) {
                    return Err(Refusal::OutOfRange {
                        min: *min,
                        max: *max,
                    });
                }
                self.user.insert(key, value.clone());
            }
            (Kind::Secret, Value::Text(t)) if row.2 == Shape::Password => {
                if t.chars().count() > 200 || t.trim() != t || t.chars().any(char::is_control) {
                    return Err(Refusal::Invalid);
                }
                self.secrets.insert(key, t.clone());
            }
            (Kind::Secret, Value::Text(t)) => {
                let t = t.trim();
                if t.len() > 1024 || !t.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(Refusal::Invalid);
                }
                self.secrets.insert(key, t.to_string());
            }
            (
                Kind::Text {
                    rule: TextRule::Locale,
                    ..
                },
                Value::Text(t),
            ) => {
                let l = locale(t).ok_or(Refusal::Invalid)?;
                self.user.insert(key, Value::Text(l));
            }
            (
                Kind::Text {
                    rule: TextRule::TimeZone,
                    ..
                },
                Value::Text(t),
            ) => {
                let t = t.trim();
                if !time_zone(t) {
                    return Err(Refusal::Invalid);
                }
                self.user.insert(key, Value::Text(t.to_string()));
            }
            (
                Kind::Text {
                    rule: TextRule::Region,
                    ..
                },
                Value::Text(t),
            ) => {
                let r = region(t).ok_or(Refusal::Invalid)?;
                self.user.insert(key, Value::Text(r));
            }
            (
                Kind::Text {
                    rule: TextRule::ArrUrl,
                    ..
                },
                Value::Text(t),
            ) => {
                let u = arr_url(t).ok_or(Refusal::Invalid)?;
                let before = self.user.insert(key, Value::Text(u));
                self.arr_key_follows(key, before);
            }
            (
                Kind::Text {
                    rule: TextRule::Plain,
                    ..
                },
                Value::Text(t),
            ) => {
                let t = t.trim();
                if !plain(t) {
                    return Err(Refusal::Invalid);
                }
                self.user.insert(key, Value::Text(t.to_string()));
            }
            (Kind::Text { .. }, Value::Text(t)) => {
                let mut codes: Vec<String> = Vec::new();
                for entry in t.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                    let code = entry.to_ascii_lowercase();
                    let letters = (2..=3).contains(&code.len())
                        && code.bytes().all(|b| b.is_ascii_lowercase());
                    if code == "any" {
                        continue;
                    }
                    if !letters {
                        return Err(Refusal::Invalid);
                    }
                    if !codes.contains(&code) {
                        codes.push(code);
                    }
                }
                let text = if codes.is_empty() {
                    "any".into()
                } else {
                    codes.join(",")
                };
                self.user.insert(key, Value::Text(text));
            }
            (Kind::List { items }, Value::List(given)) => {
                if given.iter().any(|g| !items.contains(&g.item)) {
                    return Err(Refusal::NotAnOption);
                }
                if row.2 == Shape::Steps {
                    // those not given stay as they are
                    let Value::List(mut all) = setting.value.clone() else {
                        return Err(Refusal::WrongKind);
                    };
                    for i in &mut all {
                        if let Some(g) = given.iter().find(|g| g.item == i.item) {
                            i.on = g.on;
                        }
                    }
                    self.user.insert(key, Value::List(all));
                    return Ok(());
                }
                let off = self.modes_off.get_or_insert_with(BTreeSet::new);
                for g in given {
                    if g.on {
                        off.remove(&g.item);
                    } else {
                        off.insert(g.item.clone());
                    }
                }
            }
            (
                Kind::Switch
                | Kind::Choice { .. }
                | Kind::Number { .. }
                | Kind::Text { .. }
                | Kind::List { .. }
                | Kind::Info
                | Kind::Secret,
                _,
            ) => return Err(Refusal::WrongKind),
        }
        Ok(())
    }

    /// A new resolution keeps the rate if the TV has it at that size, else takes the
    /// preferred mode's rate if it has that, else its first.
    fn keep_a_rate(&mut self, size: &str) {
        let (Some(tv), Some(size)) = (self.tv.clone(), Mode::parse_size(size)) else {
            return;
        };
        let rates: Vec<u32> = tv
            .modes
            .iter()
            .filter(|m| (m.width, m.height) == size)
            .map(|m| m.millihertz)
            .collect();
        let rate = match self.user.get(REFRESH) {
            Some(Value::Choice(v)) => Mode::parse_rate(v),
            _ => None,
        };
        let fallback = tv
            .preferred
            .map(|p| p.millihertz)
            .filter(|r| rates.contains(r))
            .or_else(|| rates.first().copied());
        if !rate.is_some_and(|r| rates.contains(&r))
            && let Some(r) = fallback
        {
            let m = Mode {
                width: size.0,
                height: size.1,
                millihertz: r,
            };
            self.user.insert(REFRESH, Value::Choice(m.rate_text()));
        }
    }

    fn set_auto(&mut self, group: AutoGroup, on: bool) {
        if self.auto(group) == on {
            return;
        }
        let members: Vec<_> = BOX.iter().filter(|r| r.1 == Some(group)).collect();
        if on {
            for r in &members {
                self.user.remove(r.0);
            }
            if group == AutoGroup::Video {
                self.modes_off = None;
            }
            self.auto_off.remove(&group);
            return;
        }
        // the values as shown, before Auto goes off
        let chosen = self.chosen();
        for &&(key, _, shape, _) in &members {
            match shape {
                Shape::Switch => {
                    let v = Value::Switch(self.switch(key, Some(group)));
                    self.user.insert(key, v);
                }
                Shape::Resolution | Shape::Refresh => {
                    if self.tv.is_some()
                        && let Some(m) = chosen
                    {
                        let v = if shape == Shape::Resolution {
                            m.size_text()
                        } else {
                            m.rate_text()
                        };
                        self.user.insert(key, Value::Choice(v));
                    }
                }
                Shape::Modes => self.modes_off = Some(BTreeSet::new()),
                Shape::Number(..)
                | Shape::Steps
                | Shape::Channels
                | Shape::Choice(..)
                | Shape::Languages
                | Shape::Secret
                | Shape::Password
                | Shape::Locale(_)
                | Shape::TimeZone
                | Shape::Region
                | Shape::ArrUrl
                | Shape::Plain => {}
            }
        }
        self.auto_off.insert(group);
    }

    fn reset(&mut self, key: &SettingKey) -> Result<(), Refusal> {
        let row = self.open(key)?;
        if row.0 == MODES {
            self.modes_off = None;
        } else if matches!(row.2, Shape::Secret | Shape::Password) {
            self.secrets.remove(row.0);
        } else {
            let before = self.user.remove(row.0);
            self.arr_key_follows(row.0, before);
        }
        Ok(())
    }

    /// The core's rule: Radarr's or Sonarr's key cleared when its URL (`key`) was `before`
    /// and now names another server (scheme, host, port) or none.
    fn arr_key_follows(&mut self, key: &'static str, before: Option<Value>) {
        let api = match key {
            "radarr.url" => "radarr.api_key",
            "sonarr.url" => "sonarr.api_key",
            _ => return,
        };
        let server = |v: Option<&Value>| match v {
            Some(Value::Text(u)) => arr_server(u),
            _ => None,
        };
        let Some(was) = server(before.as_ref()) else {
            return;
        };
        if server(self.user.get(key)) != Some(was) {
            self.secrets.remove(api);
        }
    }
}

/// A kept URL's server: whether it is HTTPS, its host in lower case, its port (the
/// scheme's when none is given).
fn arr_server(u: &str) -> Option<(bool, String, u16)> {
    let (tls, rest) = match u.strip_prefix("https://") {
        Some(r) => (true, r),
        None => (false, u.strip_prefix("http://")?),
    };
    let authority = rest.split('/').next()?;
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (addr, after) = inner.split_once(']')?;
            (addr, after.strip_prefix(':'))
        }
        None => match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        },
    };
    let port = match port {
        Some(p) => p.parse().ok()?,
        None if tls => 443,
        None => 80,
    };
    Some((tls, host.to_ascii_lowercase(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u16, height: u16, millihertz: u32) -> Mode {
        Mode {
            width,
            height,
            millihertz,
        }
    }

    fn tv() -> FakeTv {
        FakeTv {
            sink: "Example TV".into(),
            modes: vec![
                mode(3840, 2160, 60_000),
                mode(3840, 2160, 23_976),
                mode(1920, 1080, 60_000),
                mode(1920, 1080, 50_000),
            ],
            preferred: Some(mode(3840, 2160, 60_000)),
            pq: true,
            hlg: false,
            formats: vec!["ac3".into(), "eac3".into()],
            channels: 6,
        }
    }

    fn set(key: &str, value: Value) -> SettingsRequest {
        SettingsRequest::Set {
            id: SettingsId(1),
            key: key.into(),
            value,
        }
    }

    fn value(s: &FakeSettings, key: &str) -> Value {
        s.snapshot()
            .get(key)
            .map(|s| s.value.clone())
            .expect("a setting")
    }

    #[test]
    fn a_box_that_can_t_sleep_says_so() {
        let mut s = FakeSettings::new();
        assert_eq!(value(&s, "power.suspend_with_cec"), Value::Switch(true));
        s.request(&set("power.suspend_with_cec", Value::Switch(false)));
        assert_eq!(value(&s, "power.suspend_with_cec"), Value::Switch(false));

        let mut s = FakeSettings::new().without_suspend();
        let snap = s.snapshot();
        let sleep = snap.get("power.suspend_with_cec").expect("a setting");
        assert_eq!(
            (&sleep.value, &sleep.lock),
            (&Value::Switch(false), &Lock::ReadOnly)
        );
        assert_eq!(
            s.request(&set("power.suspend_with_cec", Value::Switch(true))),
            SettingsEvent::Refused {
                id: SettingsId(1),
                refusal: Refusal::ReadOnly
            }
        );
    }

    #[test]
    fn with_nothing_detected_the_core_s_defaults() {
        let s = FakeSettings::new().snapshot();
        assert_eq!(s.settings.len(), 61);
        assert_eq!(s.detection, Detection::Nothing);
        assert!(s.groups.iter().all(|g| g.auto));
        assert_eq!(
            s.get("audio.dts").map(|s| &s.value),
            Some(&Value::Switch(false))
        );
        assert_eq!(s.get("audio.truehd").map(|s| &s.lock), Some(&Lock::Auto));
        assert_eq!(
            s.get("video.resolution").map(|s| &s.value),
            Some(&Value::Choice(String::new()))
        );
        assert_eq!(
            s.get("audio.channels").map(|s| &s.value),
            Some(&Value::Info(None))
        );
        assert_eq!(s.get("audio.offset_ms").and_then(|s| s.auto.as_ref()), None);
        // keep-alive: always, in no Auto group, open while Audio's Auto is on
        let keep = s.get("audio.keep_alive").expect("keep-alive");
        assert_eq!(
            (&keep.value, keep.group, &keep.lock),
            (&Value::Choice("always".into()), None, &Lock::Open)
        );
        // the idle signals: low-level noise for PCM, empty MAT frames for TrueHD, the same
        let pcm = s.get("audio.idle_pcm").expect("PCM's idle signal");
        assert_eq!(
            (&pcm.value, pcm.group, &pcm.lock),
            (&Value::Choice("noise".into()), None, &Lock::Open)
        );
        let idle = s.get("audio.idle_truehd").expect("the idle signal");
        assert_eq!(
            (&idle.value, idle.group, &idle.lock),
            (&Value::Choice("mat".into()), None, &Lock::Open)
        );
        // a UI's look: frosted glass, 30 %, at once
        let frost = s.get("ui.glass_frost").expect("frosted glass");
        assert_eq!(
            (&frost.value, frost.group, &frost.lock, frost.applies),
            (&Value::Number(30), None, &Lock::Open, Some(Applies::Now))
        );
        assert_eq!(
            frost.kind,
            Kind::Number {
                min: 0,
                max: 100,
                step: 10,
                unit: Unit::Percent
            }
        );
        assert_eq!(s.ui_mode, None);
    }

    /// Frosted glass as a UI uses it: read from the snapshot, set by a request, told by the
    /// change; out of range refused, a reset back to 50.
    #[test]
    fn a_ui_reads_sets_and_follows_the_glass_frost() {
        let mut s = FakeSettings::new();
        let SettingsEvent::Changed {
            by,
            changes,
            settings,
        } = s.request(&set("ui.glass_frost", Value::Number(80)))
        else {
            panic!("a change")
        };
        assert_eq!(by, Some(SettingsId(1)));
        assert_eq!(
            changes,
            [super::super::Change::Value("ui.glass_frost".into())]
        );
        assert_eq!(
            settings.get("ui.glass_frost").map(|s| &s.value),
            Some(&Value::Number(80))
        );
        assert_eq!(
            s.request(&set("ui.glass_frost", Value::Number(80))),
            SettingsEvent::Unchanged { id: SettingsId(1) }
        );
        assert_eq!(
            s.request(&set("ui.glass_frost", Value::Number(110))),
            SettingsEvent::Refused {
                id: SettingsId(1),
                refusal: Refusal::OutOfRange { min: 0, max: 100 }
            }
        );
        s.request(&SettingsRequest::Reset {
            id: SettingsId(2),
            key: "ui.glass_frost".into(),
        });
        assert_eq!(value(&s, "ui.glass_frost"), Value::Number(30));
    }

    /// Background blur (on) and the debug overlay (off): switches a UI reads, sets and
    /// follows, at once; a reset goes back to the default.
    #[test]
    fn a_ui_reads_and_sets_the_glass_blur_and_the_debug_overlay() {
        let mut s = FakeSettings::new();
        let snap = s.snapshot();
        for (key, on) in [("ui.glass_blur", true), ("ui.debug_overlay", false)] {
            let k = snap.get(key).expect("the setting");
            assert_eq!(
                (&k.kind, &k.value, k.group, &k.lock, k.applies),
                (
                    &Kind::Switch,
                    &Value::Switch(on),
                    None,
                    &Lock::Open,
                    Some(Applies::Now)
                ),
                "{key}"
            );
            let SettingsEvent::Changed { changes, .. } = s.request(&set(key, Value::Switch(!on)))
            else {
                panic!("a change")
            };
            assert_eq!(changes, [super::super::Change::Value(key.into())]);
            assert_eq!(value(&s, key), Value::Switch(!on));
            s.request(&SettingsRequest::Reset {
                id: SettingsId(2),
                key: key.into(),
            });
            assert_eq!(value(&s, key), Value::Switch(on));
        }
    }

    #[test]
    fn auto_off_keeps_the_values_and_refusals_are_typed() {
        let mut s = FakeSettings::new();
        assert!(s.connect(tv()).is_some());
        assert!(s.connect(tv()).is_none(), "the same TV: nothing new");
        let id = SettingsId(1);
        assert_eq!(
            s.request(&set("audio.dts", Value::Switch(true))),
            SettingsEvent::Refused {
                id,
                refusal: Refusal::Auto {
                    group: AutoGroup::Audio
                }
            }
        );
        let off = SettingsRequest::Auto {
            id,
            group: AutoGroup::Audio,
            on: false,
        };
        let SettingsEvent::Changed { by, changes, .. } = s.request(&off) else {
            panic!("a change")
        };
        assert_eq!(by, Some(id));
        assert_eq!(changes[0], super::super::Change::Auto(AutoGroup::Audio));
        assert_eq!(
            value(&s, "audio.ac3"),
            Value::Switch(true),
            "the same values"
        );
        assert_eq!(s.request(&off), SettingsEvent::Unchanged { id });
        assert!(matches!(
            s.request(&set("audio.dts", Value::Switch(true))),
            SettingsEvent::Changed { .. }
        ));
        assert_eq!(
            s.request(&set("audio.dts", Value::Switch(true))),
            SettingsEvent::Unchanged { id }
        );
        for (request, refusal) in [
            (set("no.such", Value::Switch(true)), Refusal::UnknownKey),
            (set("audio.dts", Value::Number(1)), Refusal::WrongKind),
            (
                set("audio.offset_ms", Value::Number(1025)),
                Refusal::OutOfRange {
                    min: -1000,
                    max: 1000,
                },
            ),
            (
                set("player.subtitles", Value::Choice("sometimes".into())),
                Refusal::NotAnOption,
            ),
            (
                set("player.audio_language", Value::Text("español".into())),
                Refusal::Invalid,
            ),
            (
                set("audio.channels", Value::Info(Some(2))),
                Refusal::ReadOnly,
            ),
            (
                set("video.modes", Value::List(Vec::new())),
                Refusal::Auto {
                    group: AutoGroup::Video,
                },
            ),
        ] {
            assert_eq!(s.request(&request), SettingsEvent::Refused { id, refusal });
        }
        // Auto on: the detection again
        let on = SettingsRequest::Auto {
            id,
            group: AutoGroup::Audio,
            on: true,
        };
        assert!(matches!(s.request(&on), SettingsEvent::Changed { .. }));
        assert_eq!(value(&s, "audio.dts"), Value::Switch(false));
    }

    #[test]
    fn the_video_group_s_mode_follows_its_choices() {
        let mut s = FakeSettings::new();
        s.connect(tv());
        assert_eq!(
            value(&s, "video.refresh_rate"),
            Value::Choice("60.000".into())
        );
        s.request(&SettingsRequest::Auto {
            id: SettingsId(1),
            group: AutoGroup::Video,
            on: false,
        });
        // Auto's mode copied: up to 1080p60, though the TV prefers 2160p60
        assert_eq!(s.snapshot().ui_mode, Some(mode(1920, 1080, 60_000)));
        s.request(&set("video.resolution", Value::Choice("3840x2160".into())));
        assert_eq!(s.snapshot().ui_mode, Some(mode(3840, 2160, 60_000)));
        s.request(&set("video.refresh_rate", Value::Choice("23.976".into())));
        assert_eq!(s.snapshot().ui_mode, Some(mode(3840, 2160, 23_976)));
        // 1080p has no 23.976: the preferred rate, 60
        s.request(&set("video.resolution", Value::Choice("1920x1080".into())));
        assert_eq!(s.snapshot().ui_mode, Some(mode(1920, 1080, 60_000)));
        let Some(Kind::Choice { options }) = s
            .snapshot()
            .get("video.refresh_rate")
            .map(|s| s.kind.clone())
        else {
            panic!("a choice")
        };
        assert_eq!(options, ["60.000", "50.000"]);
        // a mode off, then the list as it is
        let item = |item: &str, on| ListItem {
            item: item.into(),
            on,
        };
        s.request(&set(
            "video.modes",
            Value::List(vec![item("1920x1080@50.000", false)]),
        ));
        let Value::List(items) = value(&s, "video.modes") else {
            panic!("a list")
        };
        assert_eq!(items.iter().filter(|i| !i.on).count(), 1);
        assert_eq!(
            s.request(&set(
                "video.modes",
                Value::List(vec![item("1280x720@60.000", false)])
            )),
            SettingsEvent::Refused {
                id: SettingsId(1),
                refusal: Refusal::NotAnOption
            }
        );
        // reset: the mode back to the TV's
        s.request(&SettingsRequest::Reset {
            id: SettingsId(1),
            key: "video.modes".into(),
        });
        let Value::List(items) = value(&s, "video.modes") else {
            panic!("a list")
        };
        assert!(items.iter().all(|i| i.on));
        // the TV goes: the same values, the detection marked as the last one
        assert!(s.disconnect().is_some());
        assert_eq!(
            s.snapshot().detection,
            Detection::Cached {
                sink: "Example TV".into()
            }
        );
        assert!(s.ui_mode_applied(UiModeOutcome::Auto).is_some());
    }

    /// The hero's seconds and the time zone, as the core has them: 8 by default (4 to 30),
    /// automatic (empty) by default, the zones offered after the empty name, a name its rule
    /// doesn't take refused.
    #[test]
    fn a_ui_reads_and_sets_the_hero_s_seconds_and_the_time_zone() {
        let mut s = FakeSettings::new().with_time_zones(vec!["Europe/Paris".into(), "UTC".into()]);
        let snap = s.snapshot();
        let hero = snap
            .get("interface.hero_seconds")
            .expect("the hero's seconds");
        assert_eq!(
            (&hero.value, &hero.kind, hero.applies),
            (
                &Value::Number(8),
                &Kind::Number {
                    min: 4,
                    max: 30,
                    step: 1,
                    unit: Unit::Seconds
                },
                Some(Applies::Now)
            )
        );
        let zone = snap.get("interface.time_zone").expect("the time zone");
        assert_eq!(
            (&zone.value, &zone.kind),
            (
                &Value::Text(String::new()),
                &Kind::Text {
                    rule: TextRule::TimeZone,
                    suggestions: vec!["".into(), "Europe/Paris".into(), "UTC".into()]
                }
            )
        );
        let set = |id, key: &str, value| SettingsRequest::Set {
            id: SettingsId(id),
            key: key.into(),
            value,
        };
        assert!(matches!(
            s.request(&set(1, "interface.hero_seconds", Value::Number(15))),
            SettingsEvent::Changed { .. }
        ));
        assert_eq!(
            s.request(&set(2, "interface.hero_seconds", Value::Number(40))),
            SettingsEvent::Refused {
                id: SettingsId(2),
                refusal: Refusal::OutOfRange { min: 4, max: 30 }
            }
        );
        assert!(matches!(
            s.request(&set(3, "interface.time_zone", Value::Text(" UTC ".into()))),
            SettingsEvent::Changed { .. }
        ));
        assert_eq!(value(&s, "interface.time_zone"), Value::Text("UTC".into()));
        assert_eq!(
            s.request(&set(4, "interface.time_zone", Value::Text("../etc".into()))),
            SettingsEvent::Refused {
                id: SettingsId(4),
                refusal: Refusal::Invalid
            }
        );
    }

    /// Explore's country and English switch as the core has them: empty (automatic) and on
    /// by default; a country kept in upper case, anything but two letters refused.
    #[test]
    fn explore_s_region_and_english_switch() {
        let mut s = FakeSettings::new();
        let snap = s.snapshot();
        let region = snap.get("explore.region").expect("the region");
        let Kind::Text { rule, suggestions } = &region.kind else {
            panic!("a text")
        };
        assert_eq!(
            (rule, &suggestions[..2]),
            (&TextRule::Region, &["".to_string(), "US".into()][..])
        );
        assert_eq!(region.value, Value::Text(String::new()));
        assert_eq!(value(&s, "explore.english_only"), Value::Switch(true));
        let set = |id, value| SettingsRequest::Set {
            id: SettingsId(id),
            key: "explore.region".into(),
            value,
        };
        assert!(matches!(
            s.request(&set(1, Value::Text("jp".into()))),
            SettingsEvent::Changed { .. }
        ));
        assert_eq!(value(&s, "explore.region"), Value::Text("JP".into()));
        assert_eq!(
            s.request(&set(2, Value::Text("GBR".into()))),
            SettingsEvent::Refused {
                id: SettingsId(2),
                refusal: Refusal::Invalid
            }
        );
    }

    /// The skips' steps: 10 s each way at first, each switched by itself, the others left; a
    /// step not offered is refused.
    #[test]
    fn the_skip_steps_are_switched_one_by_one() {
        let mut s = FakeSettings::new();
        let on = |s: &FakeSettings| match value(s, "player.skip_steps") {
            Value::List(all) => {
                let on = all.into_iter().filter(|i| i.on);
                on.map(|i| i.item).collect::<Vec<_>>()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(on(&s), ["-10", "10"]);
        let give = |item: &str, on| {
            Value::List(vec![ListItem {
                item: item.into(),
                on,
            }])
        };
        let key = SettingKey::new("player.skip_steps");
        assert_eq!(s.set(&key, &give("60", true)), Ok(()));
        assert_eq!(s.set(&key, &give("-10", false)), Ok(()));
        assert_eq!(on(&s), ["10", "60"]);
        assert_eq!(s.set(&key, &give("7", true)), Err(Refusal::NotAnOption));
        assert_eq!(value(&s, "player.skip_delay"), Value::Number(750));
    }
}
