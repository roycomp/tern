// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's settings as a person sets them (docs/decisions/0010-settings-store-and-auto.md):
//! the values in layers, the Auto groups, and the effective [`Settings`] the player gets.
//!
//! Layers, lowest to highest:
//! 1. built-in defaults, and the values detected from the TV ([`detect`]);
//! 2. the image's defaults file (`store::IMAGE_DEFAULTS_PATH`, read-only);
//! 3. the user's store on the box (`store::STORE_PATH`);
//! 4. `TERN_*` environment variables: test overrides that win when set (validly), shown as
//!    fixed by configuration.
//!
//! Two Auto groups, Video and Audio, each with an Auto switch (on by default). While Auto
//! is on its members show the detected values, can't be changed, and follow every new
//! detection; the store's and the image's values for them are not used. Turning Auto off
//! writes the values shown into the store, where they are the member's own from then on;
//! turning it on again removes them (the next off copies afresh). With no TV detected in
//! this run, the last detection (kept in the store as `cache.*`) stands in, marked as such;
//! with none at all, the built-in defaults.
//!
//! Pure: no file is read or written here. The caller loads the files (`store::load`), hands
//! the TV's detection over as it comes, saves [`Prefs::store_text`] when an edit says so, and
//! gives the player [`Prefs::settings`] before each file.

pub mod catalogue;
pub mod detect;

pub use detect::{Detected, FORMATS, Formats, detect};

use std::time::Duration;

use crate::language;
use crate::mode::{ModeKey, UiModeOutcome, parse_rate, parse_size};
use crate::settings::{HdrPolicy, Settings};
use crate::store::Store;
use crate::subtitle::SubtitleMode;

pub const VIDEO_AUTO: &str = "video.auto";
pub const VIDEO_RESOLUTION: &str = "video.resolution";
pub const VIDEO_REFRESH: &str = "video.refresh_rate";
/// The row that opens the allowed modes; the store keeps the modes switched off.
pub const VIDEO_MODES: &str = "video.modes";
pub const VIDEO_MODES_OFF: &str = "video.modes_off";
/// A mode's switch in the allowed modes' list: this prefix and the mode (`3840x2160@23.976`).
pub const VIDEO_MODE_PREFIX: &str = "video.mode.";
pub const VIDEO_HDR10: &str = "video.hdr10";
pub const VIDEO_HLG: &str = "video.hlg";
pub const VIDEO_ADJUST_REFRESH: &str = "video.adjust_refresh_rate";
pub const VIDEO_MATCH_RESOLUTION: &str = "video.match_resolution";
pub const VIDEO_SETTLE: &str = "video.refresh_change_delay_ms";
pub const AUDIO_AUTO: &str = "audio.auto";
pub const AUDIO_PASSTHROUGH: &str = "audio.passthrough";
pub const AUDIO_CHANNELS: &str = "audio.channels";
pub const AUDIO_OFFSET: &str = "audio.offset_ms";
pub const PLAYER_LANGUAGE: &str = "player.audio_language";
pub const PLAYER_SUBTITLES: &str = "player.subtitles";
pub const PLAYER_SUBTITLE_LANGUAGE: &str = "player.subtitle_language";
pub const CEC_DEVICE_TYPE: &str = "cec.device_type";

/// The audio languages offered, as ISO 639-2/T codes: "any" first, then by English name.
pub const LANGUAGES: &[(&str, &str)] = &[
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

const CEC_TYPES: &[(&str, &str)] = &[
    ("playback", "Playback device"),
    ("recording", "Recording device"),
];

/// An Auto group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Video,
    Audio,
}

impl Group {
    pub fn auto_key(self) -> &'static str {
        match self {
            Group::Video => VIDEO_AUTO,
            Group::Audio => AUDIO_AUTO,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Video => "Video",
            Group::Audio => "Audio",
        }
    }
}

/// When a change takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    /// At once (the screen's mode).
    Now,
    /// At the next file played.
    NextPlayback,
    /// When the program starts again.
    NextStart,
    /// Nothing acts on it yet; why.
    NotYet(&'static str),
    /// Information, nothing to set.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Switch,
    Choice,
    /// A whole number: min, max, step, unit.
    Number(i64, i64, i64, Unit),
    Info,
    /// The allowed modes' list.
    Modes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    Ms,
    Seconds,
}

/// One of Tern's settings: its key, where the screen shows it, what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Def {
    pub key: &'static str,
    pub label: &'static str,
    pub section: &'static str,
    pub category: &'static str,
    /// The Auto group it belongs to; the group's switch itself has its group too.
    pub group: Option<Group>,
    kind: Kind,
    /// The variable that fixes it when set.
    pub env: Option<&'static str>,
    pub applies: Applies,
}

const SYSTEM: &str = "System";

/// Tern's settings, in the order the screen shows them in each category.
pub const DEFS: &[Def] = &[
    Def {
        key: VIDEO_AUTO,
        label: "Auto (from the TV)",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Switch,
        env: None,
        applies: Applies::NextPlayback,
    },
    Def {
        key: VIDEO_RESOLUTION,
        label: "Resolution",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Choice,
        env: None,
        applies: Applies::Now,
    },
    Def {
        key: VIDEO_REFRESH,
        label: "Refresh rate",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Choice,
        env: None,
        applies: Applies::Now,
    },
    Def {
        key: VIDEO_MODES,
        label: "Allowed modes",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Modes,
        env: None,
        applies: Applies::NextPlayback,
    },
    Def {
        key: VIDEO_HDR10,
        label: "HDR10 output",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Switch,
        env: Some("TERN_HDR"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: VIDEO_HLG,
        label: "HLG output",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Switch,
        env: Some("TERN_HDR"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: VIDEO_ADJUST_REFRESH,
        label: "Adjust refresh rate to the video",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Switch,
        env: Some("TERN_MODE_SWITCH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: VIDEO_MATCH_RESOLUTION,
        label: "Match resolution to the video",
        section: SYSTEM,
        category: "Display",
        group: Some(Group::Video),
        kind: Kind::Switch,
        env: Some("TERN_MATCH_RESOLUTION"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: VIDEO_SETTLE,
        label: "Delay after a refresh rate change",
        section: SYSTEM,
        category: "Display",
        group: None,
        kind: Kind::Number(0, 10_000, 500, Unit::Seconds),
        env: Some("TERN_SETTLE_MS"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: AUDIO_AUTO,
        label: "Auto (from the TV or sound system)",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: None,
        applies: Applies::NextPlayback,
    },
    Def {
        key: AUDIO_PASSTHROUGH,
        label: "Passthrough",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: Some("TERN_PASSTHROUGH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: "audio.ac3",
        label: "Dolby Digital",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: Some("TERN_PASSTHROUGH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: "audio.eac3",
        label: "Dolby Digital Plus",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: Some("TERN_PASSTHROUGH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: "audio.truehd",
        label: "Dolby TrueHD",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: Some("TERN_PASSTHROUGH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: "audio.dts",
        label: "DTS",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: Some("TERN_PASSTHROUGH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: "audio.dtshd",
        label: "DTS-HD",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Switch,
        env: Some("TERN_PASSTHROUGH"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: AUDIO_CHANNELS,
        label: "Channels",
        section: SYSTEM,
        category: "Audio",
        group: Some(Group::Audio),
        kind: Kind::Info,
        env: None,
        applies: Applies::Never,
    },
    Def {
        key: AUDIO_OFFSET,
        label: "Audio offset (positive: the picture later)",
        section: SYSTEM,
        category: "Audio",
        group: None,
        kind: Kind::Number(-1000, 1000, 25, Unit::Ms),
        env: Some("TERN_AUDIO_OFFSET_MS"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: CEC_DEVICE_TYPE,
        label: "CEC device type",
        section: SYSTEM,
        category: "Input",
        group: None,
        kind: Kind::Choice,
        env: Some("TERN_CEC_DEVICE_TYPE"),
        applies: Applies::NextStart,
    },
    Def {
        key: PLAYER_LANGUAGE,
        label: "Preferred audio language",
        section: "Player",
        category: "Language",
        group: None,
        kind: Kind::Choice,
        env: Some("TERN_AUDIO_LANG"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: PLAYER_SUBTITLES,
        label: "Subtitles",
        section: "Player",
        category: "Language",
        group: None,
        kind: Kind::Choice,
        env: Some("TERN_SUBTITLES"),
        applies: Applies::NextPlayback,
    },
    Def {
        key: PLAYER_SUBTITLE_LANGUAGE,
        label: "Preferred subtitle language",
        section: "Player",
        category: "Language",
        group: None,
        kind: Kind::Choice,
        env: Some("TERN_SUB_LANG"),
        applies: Applies::NextPlayback,
    },
];

/// Tern's setting by key (a mode's switch is the allowed modes' row).
pub fn def(key: &str) -> Option<&'static Def> {
    let key = if key.starts_with(VIDEO_MODE_PREFIX) {
        VIDEO_MODES
    } else {
        key
    };
    DEFS.iter().find(|d| d.key == key)
}

/// The control a row has, with its current state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Switch(bool),
    /// (stored value, label) options; `current` is `None` when the value is none of them
    /// (several languages from a file, say).
    Choice {
        options: Vec<(String, String)>,
        current: Option<usize>,
    },
    Number {
        value: i64,
        min: i64,
        max: i64,
        step: i64,
    },
    Info,
    /// Opens the allowed modes ([`Prefs::mode_items`]).
    Modes,
}

/// Whether a row can be changed, and if not why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lock {
    Open,
    /// Its group's Auto is on.
    Auto,
    /// A `TERN_*` variable sets it.
    Fixed(&'static str),
    /// Information only.
    Info,
}

/// Where the values shown for an Auto group come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detection {
    /// A TV this run.
    Live(String),
    /// The store's cache from an earlier run: no TV now.
    Cached(String),
    /// Nothing ever: the built-in defaults.
    None,
}

/// One of Tern's settings as the screen shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub label: String,
    /// The value in words ("On", "3840×2160", "+25 ms", "8").
    pub value: String,
    pub control: Control,
    pub lock: Lock,
    /// A member of an Auto group (shown under its Auto switch).
    pub member: bool,
    /// One line for when it has the focus: why it can't be changed, or when a change applies.
    pub note: String,
}

/// A line of a category's active part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// An Auto group's heading, with where its values come from.
    Heading {
        label: String,
        detail: String,
    },
    Item(Item),
}

/// What an edit does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// OK on a switch.
    Toggle,
    /// Left (-1) or Right (+1): a switch toggles, a choice or number steps.
    Step(i32),
    /// A choice's option, by its stored value.
    Pick(String),
}

/// The settings: the layers, the detection, and what follows from them.
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    /// The environment's settings over the built-in defaults.
    base: Settings,
    /// The variables that are set, with a value the program takes.
    fixed: Vec<(&'static str, String)>,
    image: Store,
    store: Store,
    /// This run's detection.
    live: Option<Detected>,
    /// What the display last made of [`Prefs::ui_mode`] (the screen shows a refusal).
    ui_outcome: Option<UiModeOutcome>,
}

/// Every variable a setting can be fixed by.
pub fn variables() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = DEFS.iter().filter_map(|d| d.env).collect();
    out.dedup();
    out
}

fn on_off(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

fn on_off_label(v: bool) -> String {
    if v { "On".into() } else { "Off".into() }
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "yes" | "true" => Some(true),
        "off" | "0" | "no" | "false" => Some(false),
        _ => None,
    }
}

/// Whether a variable's value is one the program takes (else the default stays and the
/// setting isn't fixed).
fn env_takes(var: &str, value: &str) -> bool {
    if value.trim().is_empty() {
        return false;
    }
    if var == "TERN_CEC_DEVICE_TYPE" {
        return CEC_TYPES
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(value.trim()));
    }
    let (_, warnings) = Settings::from_lookup(|n| (n == var).then(|| value.to_string()));
    warnings.is_empty()
}

fn language_label(value: &str) -> String {
    match language::parse_preferences(value) {
        Ok(list) if list.is_empty() => "Any".into(),
        Ok(list) => list
            .iter()
            .map(|code| {
                LANGUAGES
                    .iter()
                    .find(|(c, _)| c == code)
                    .map_or(code.clone(), |(_, name)| name.to_string())
            })
            .collect::<Vec<_>>()
            .join(", "),
        Err(_) => value.to_string(),
    }
}

fn number_label(v: i64, unit: Unit) -> String {
    match unit {
        Unit::Ms if v > 0 => format!("+{v} ms"),
        Unit::Ms => format!("{v} ms"),
        Unit::Seconds if v == 0 => "Off".into(),
        Unit::Seconds => format!("{}.{} s", v / 1000, (v % 1000) / 100),
    }
}

impl Prefs {
    /// The settings from their layers. `base` is `Settings::from_lookup(env)`; `env` the same
    /// lookup, to tell which settings it fixes. Returns warnings for values in the files
    /// that aren't ones the setting takes (they are ignored).
    pub fn new(
        base: Settings,
        env: &dyn Fn(&str) -> Option<String>,
        image: Store,
        store: Store,
    ) -> (Prefs, Vec<String>) {
        let mut fixed = Vec::new();
        for var in variables() {
            if let Some(v) = env(var)
                && env_takes(var, &v)
            {
                fixed.push((var, v.trim().to_string()));
            }
        }
        let prefs = Prefs {
            base,
            fixed,
            image,
            store,
            live: None,
            ui_outcome: None,
        };
        let mut warnings = Vec::new();
        for (name, file) in [("image defaults", &prefs.image), ("store", &prefs.store)] {
            for (key, value) in file.entries() {
                // a mode's switch is the page's row, never a stored key (the store keeps
                // video.modes_off): such a key is an unknown one, kept and not used
                if def(key).is_some()
                    && !key.starts_with(VIDEO_MODE_PREFIX)
                    && !prefs.value_ok(key, value)
                {
                    warnings.push(format!(
                        "settings {name}: {key}={value} is not a value it takes; ignored"
                    ));
                }
            }
        }
        (prefs, warnings)
    }

    /// The defaults alone: no environment, no files.
    pub fn defaults() -> Prefs {
        Prefs::new(Settings::default(), &|_| None, Store::new(), Store::new()).0
    }

    fn value_ok(&self, key: &str, value: &str) -> bool {
        let Some(d) = def(key) else {
            return true;
        };
        match (d.kind, key) {
            (Kind::Switch, _) => parse_bool(value).is_some(),
            (Kind::Number(min, max, _, _), _) => value
                .trim()
                .parse::<i64>()
                .is_ok_and(|v| (min..=max).contains(&v)),
            (_, VIDEO_RESOLUTION) => parse_size(value).is_some(),
            (_, VIDEO_REFRESH) => parse_rate(value).is_some(),
            (_, VIDEO_MODES) => true,
            (_, PLAYER_LANGUAGE | PLAYER_SUBTITLE_LANGUAGE) => {
                language::parse_preferences(value).is_ok()
            }
            (_, PLAYER_SUBTITLES) => SubtitleMode::parse(value).is_some(),
            (_, CEC_DEVICE_TYPE) => CEC_TYPES.iter().any(|(k, _)| *k == value.trim()),
            _ => false,
        }
    }

    /// The file layers' value for `key`, if a usable one: the store's, else the image's.
    fn layered(&self, key: &str) -> Option<&str> {
        [&self.store, &self.image]
            .into_iter()
            .filter_map(|s| s.get(key))
            .find(|v| self.value_ok(key, v))
    }

    /// The variable fixing `key`, if one does.
    pub fn fixed_by(&self, key: &str) -> Option<&'static str> {
        let var = def(key)?.env?;
        self.fixed.iter().any(|(v, _)| *v == var).then_some(var)
    }

    fn fixed_value(&self, var: &str) -> Option<&str> {
        self.fixed
            .iter()
            .find(|(v, _)| *v == var)
            .map(|(_, value)| value.as_str())
    }

    /// Whether the group's Auto is on.
    pub fn auto(&self, group: Group) -> bool {
        self.layered(group.auto_key())
            .and_then(parse_bool)
            .unwrap_or(true)
    }

    /// The detection the Auto groups show: this run's, else the cache's.
    pub fn detected(&self) -> Option<Detected> {
        self.live
            .clone()
            .or_else(|| Detected::from_store(&self.store))
    }

    pub fn detection(&self) -> Detection {
        let name = |d: &Detected| {
            if d.sink.is_empty() {
                "the TV".to_string()
            } else {
                d.sink.clone()
            }
        };
        match (&self.live, Detected::from_store(&self.store)) {
            (Some(d), _) => Detection::Live(name(d)),
            (None, Some(d)) => Detection::Cached(name(&d)),
            (None, None) => Detection::None,
        }
    }

    /// A TV was found: its values are the Auto groups' from now on, and the store's cache.
    /// Returns whether the store changed (the caller saves it).
    pub fn sink_detected(&mut self, d: Detected) -> bool {
        let changed = d.to_store(&mut self.store);
        self.live = Some(d);
        changed
    }

    /// The TV went (unplugged, or its EDID gone): what was detected stays as the cache,
    /// shown as the last detection. Returns whether there was a live one.
    pub fn sink_lost(&mut self) -> bool {
        self.live.take().is_some()
    }

    /// The store's text, to save.
    pub fn store_text(&self) -> String {
        self.store.to_text()
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    // --- values ---

    /// A member's value as Auto has it: the detection's, else the built-in default.
    fn auto_bool(&self, key: &str, d: Option<&Detected>) -> bool {
        match (key, d) {
            (VIDEO_HDR10, Some(d)) => d.pq,
            (VIDEO_HLG, Some(d)) => d.hlg,
            (AUDIO_PASSTHROUGH, Some(d)) => d.formats.any(),
            (k, Some(d)) if k.starts_with("audio.") => d.formats.get(&k["audio.".len()..]),
            (k, None) if k.starts_with("audio.") => {
                Settings::default().passes(&k["audio.".len()..]) || k == AUDIO_PASSTHROUGH
            }
            _ => true,
        }
    }

    /// A switch's value as the environment's settings have it (when fixed).
    fn base_bool(&self, key: &str) -> bool {
        let b = &self.base;
        match key {
            VIDEO_HDR10 | VIDEO_HLG => b.hdr != HdrPolicy::Off,
            VIDEO_ADJUST_REFRESH => b.mode_switch,
            VIDEO_MATCH_RESOLUTION => b.match_resolution,
            AUDIO_PASSTHROUGH => !b.passthrough.is_empty(),
            k if k.starts_with("audio.") => b.passes(&k["audio.".len()..]),
            _ => false,
        }
    }

    /// A switch's value.
    pub fn bool_value(&self, key: &str) -> bool {
        let Some(d) = def(key) else {
            return false;
        };
        if key == VIDEO_AUTO || key == AUDIO_AUTO {
            return self.auto(d.group.unwrap_or(Group::Video));
        }
        if self.fixed_by(key).is_some() {
            return self.base_bool(key);
        }
        let detected = self.detected();
        match d.group {
            Some(g) if self.auto(g) => self.auto_bool(key, detected.as_ref()),
            _ => self
                .layered(key)
                .and_then(parse_bool)
                .unwrap_or_else(|| self.auto_bool(key, detected.as_ref())),
        }
    }

    fn number_value(&self, key: &str) -> i64 {
        if self.fixed_by(key).is_none()
            && let Some(v) = self.layered(key).and_then(|v| v.trim().parse().ok())
        {
            return v;
        }
        match key {
            AUDIO_OFFSET => self.base.audio_offset_us / 1000,
            VIDEO_SETTLE => self.base.settle.as_millis() as i64,
            _ => 0,
        }
    }

    /// The modes Auto would offer and their state: (mode, allowed).
    fn modes(&self) -> Vec<(ModeKey, bool)> {
        let Some(d) = self.detected() else {
            return Vec::new();
        };
        let off = self.modes_off();
        d.modes.iter().map(|k| (*k, !off.contains(k))).collect()
    }

    /// The modes switched off (none while Auto is on).
    fn modes_off(&self) -> Vec<ModeKey> {
        if self.auto(Group::Video) {
            return Vec::new();
        }
        self.layered(VIDEO_MODES_OFF)
            .map(|v| v.split(',').filter_map(ModeKey::parse).collect())
            .unwrap_or_default()
    }

    /// The UI mode the settings ask for: `None` while Auto is on (the display takes the TV's
    /// preferred mode), else the Resolution and Refresh rate as set (a part not set: the
    /// detected preferred mode's). The display takes it as it is (`tern_display`'s
    /// `Display::set_ui_mode`): a mode the connected TV doesn't list falls back there to the
    /// TV's preferred mode, and [`Prefs::ui_mode_applied`] brings the outcome back.
    pub fn ui_mode(&self) -> Option<ModeKey> {
        if self.auto(Group::Video) {
            return None;
        }
        let ((width, height), millihertz) = self.ui_choice(self.detected().as_ref())?;
        Some(ModeKey {
            width,
            height,
            millihertz,
        })
    }

    /// What the display made of [`Prefs::ui_mode`] (at start, a connection, a change).
    pub fn ui_mode_applied(&mut self, outcome: UiModeOutcome) {
        self.ui_outcome = Some(outcome);
    }

    pub fn ui_mode_outcome(&self) -> Option<UiModeOutcome> {
        self.ui_outcome
    }

    /// The resolution and rate shown: Auto's (the preferred mode's) or the files'.
    fn ui_choice(&self, d: Option<&Detected>) -> Option<((u16, u16), u32)> {
        let preferred = d.and_then(|d| d.preferred.or_else(|| d.modes.first().copied()));
        let auto = preferred.map(|p| ((p.width, p.height), p.millihertz));
        if self.auto(Group::Video) {
            return auto;
        }
        let size = self
            .layered(VIDEO_RESOLUTION)
            .and_then(parse_size)
            .or(auto.map(|a| a.0))?;
        let rate = self
            .layered(VIDEO_REFRESH)
            .and_then(parse_rate)
            .or(auto.map(|a| a.1))?;
        Some((size, rate))
    }

    /// The CEC device type: `playback` or `recording`.
    pub fn cec_device_type(&self) -> String {
        if let Some(v) = self.fixed_value("TERN_CEC_DEVICE_TYPE") {
            return v.to_ascii_lowercase();
        }
        self.layered(CEC_DEVICE_TYPE)
            .unwrap_or("playback")
            .trim()
            .to_string()
    }

    fn language_value(&self) -> String {
        if let Some(v) = self.fixed_value("TERN_AUDIO_LANG") {
            return v.to_string();
        }
        self.layered(PLAYER_LANGUAGE)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if self.base.audio_languages.is_empty() {
                    "any".into()
                } else {
                    self.base.audio_languages.join(",")
                }
            })
    }

    fn subtitle_language_value(&self) -> String {
        if let Some(v) = self.fixed_value("TERN_SUB_LANG") {
            return v.to_string();
        }
        self.layered(PLAYER_SUBTITLE_LANGUAGE)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if self.base.subtitle_languages.is_empty() {
                    "any".into()
                } else {
                    self.base.subtitle_languages.join(",")
                }
            })
    }

    fn subtitle_mode(&self) -> SubtitleMode {
        if let Some(m) = self
            .fixed_value("TERN_SUBTITLES")
            .and_then(SubtitleMode::parse)
        {
            return m;
        }
        self.layered(PLAYER_SUBTITLES)
            .and_then(SubtitleMode::parse)
            .unwrap_or(self.base.subtitle_mode)
    }

    /// The effective settings for the next file: the environment's, with every setting it
    /// doesn't fix taken from these.
    pub fn settings(&self) -> Settings {
        let mut s = self.base.clone();
        if self.fixed_by(VIDEO_ADJUST_REFRESH).is_none() {
            s.mode_switch = self.bool_value(VIDEO_ADJUST_REFRESH);
        }
        if self.fixed_by(VIDEO_MATCH_RESOLUTION).is_none() {
            s.match_resolution = self.bool_value(VIDEO_MATCH_RESOLUTION);
        }
        if self.fixed_by(VIDEO_HDR10).is_none() {
            s.hdr10_output = self.bool_value(VIDEO_HDR10);
            s.hlg_output = self.bool_value(VIDEO_HLG);
        }
        if self.fixed_by(AUDIO_PASSTHROUGH).is_none() {
            s.passthrough = if self.bool_value(AUDIO_PASSTHROUGH) {
                FORMATS
                    .iter()
                    .filter(|(n, _, _)| self.bool_value(&format!("audio.{n}")))
                    .map(|(n, _, _)| n.to_string())
                    .collect()
            } else {
                Vec::new()
            };
        }
        s.modes_off = self.modes_off();
        if self.fixed_by(PLAYER_LANGUAGE).is_none()
            && let Ok(list) = language::parse_preferences(&self.language_value())
        {
            s.audio_languages = list;
        }
        if self.fixed_by(PLAYER_SUBTITLE_LANGUAGE).is_none()
            && let Ok(list) = language::parse_preferences(&self.subtitle_language_value())
        {
            s.subtitle_languages = list;
        }
        s.subtitle_mode = self.subtitle_mode();
        if self.fixed_by(AUDIO_OFFSET).is_none() {
            s.audio_offset_us = self.number_value(AUDIO_OFFSET) * 1000;
        }
        if self.fixed_by(VIDEO_SETTLE).is_none() {
            s.settle = Duration::from_millis(self.number_value(VIDEO_SETTLE).max(0) as u64);
        }
        s.ui_mode = self.ui_mode();
        s
    }

    /// One line for the log: each of Tern's settings and where its value comes from.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for d in DEFS {
            let item = self.item(d);
            let from = match &item.lock {
                Lock::Fixed(var) => var.to_string(),
                Lock::Auto => "auto".into(),
                Lock::Info => "detected".into(),
                Lock::Open if self.store.get(d.key).is_some() => "store".into(),
                Lock::Open if self.image.get(d.key).is_some() => "image".into(),
                Lock::Open => "default".into(),
            };
            parts.push(format!("{}={} ({from})", d.key, item.value));
        }
        let detection = match self.detection() {
            Detection::Live(n) => format!("detected from {n}"),
            Detection::Cached(n) => format!("last detected from {n} (cached)"),
            Detection::None => "nothing detected yet".into(),
        };
        format!("{detection}; {}", parts.join(", "))
    }

    // --- what the screen shows ---

    /// Tern's settings for a section and category, with the Auto groups' headings.
    pub fn lines(&self, section: &str, category: &str) -> Vec<Line> {
        let mut out = Vec::new();
        let mut group: Option<Group> = None;
        for d in DEFS
            .iter()
            .filter(|d| d.section == section && d.category == category)
        {
            if d.group != group {
                if let Some(g) = d.group {
                    out.push(Line::Heading {
                        label: g.label().to_string(),
                        detail: self.heading_detail(),
                    });
                }
                group = d.group;
            }
            out.push(Line::Item(self.item(d)));
        }
        out
    }

    /// The sections and categories Tern's settings sit in.
    pub fn places() -> Vec<(&'static str, &'static str)> {
        let mut out: Vec<(&'static str, &'static str)> = Vec::new();
        for d in DEFS {
            if !out.contains(&(d.section, d.category)) {
                out.push((d.section, d.category));
            }
        }
        out
    }

    fn heading_detail(&self) -> String {
        match self.detection() {
            Detection::Live(n) => format!("from {n}"),
            Detection::Cached(n) => format!("last detected from {n} · no TV now"),
            Detection::None => "no TV detected yet".into(),
        }
    }

    fn auto_note(&self) -> String {
        match self.detection() {
            Detection::Live(n) => format!("Set by Auto from {n}"),
            Detection::Cached(n) => {
                format!("Set by Auto: last detected from {n} (no TV now)")
            }
            Detection::None => "Set by Auto: no TV detected yet, so Tern's default".into(),
        }
    }

    fn open_note(d: &Def) -> String {
        match d.applies {
            Applies::Now => "Applies at once".into(),
            Applies::NextPlayback => "Applies from the next video".into(),
            Applies::NextStart => "Applies when Tern starts again".into(),
            Applies::NotYet(why) => format!("Not applied yet: {why}"),
            Applies::Never => String::new(),
        }
    }

    fn lock_of(&self, d: &Def) -> Lock {
        if d.kind == Kind::Info {
            return Lock::Info;
        }
        if let Some(var) = self.fixed_by(d.key) {
            return Lock::Fixed(var);
        }
        match d.group {
            Some(g) if d.key != g.auto_key() && self.auto(g) => Lock::Auto,
            _ => Lock::Open,
        }
    }

    fn note_of(&self, d: &Def, lock: &Lock) -> String {
        match lock {
            Lock::Fixed(var) => format!("Fixed by configuration: {var}"),
            Lock::Auto => self.auto_note(),
            Lock::Info => match self.detection() {
                Detection::Live(n) => format!("Read from {n}"),
                Detection::Cached(n) => format!("Last read from {n} (no TV now)"),
                Detection::None => "No TV detected yet".into(),
            },
            Lock::Open if d.group.is_some_and(|g| g.auto_key() == d.key) => {
                if self.auto(d.group.unwrap_or(Group::Video)) {
                    "On: the settings below follow what is detected".into()
                } else {
                    "Off: the settings below are yours; On returns to detection".into()
                }
            }
            Lock::Open if d.key == VIDEO_RESOLUTION || d.key == VIDEO_REFRESH => {
                self.ui_mode_note(d)
            }
            // what Off means: the track is decoded and sent as PCM, not dropped
            Lock::Open if d.key == AUDIO_PASSTHROUGH => format!(
                "{}; off: every track is decoded and sent as PCM",
                Self::open_note(d)
            ),
            // DTS-HD off: MA decoded where the sink takes multichannel PCM (it ranks above the
            // lossy core), else the DTS core if DTS is on
            Lock::Open if d.key == "audio.dtshd" => format!(
                "{}; off: decoded to PCM, or its DTS core when PCM would lose more",
                Self::open_note(d)
            ),
            Lock::Open
                if ["audio.ac3", "audio.eac3", "audio.truehd", "audio.dts"].contains(&d.key) =>
            {
                format!("{}; off: decoded and sent as PCM", Self::open_note(d))
            }
            Lock::Open
                if d.key == VIDEO_MATCH_RESOLUTION && !self.bool_value(VIDEO_ADJUST_REFRESH) =>
            {
                format!(
                    "{}; with the refresh rate not adjusted, at the screen's rate",
                    Self::open_note(d)
                )
            }
            Lock::Open => Self::open_note(d),
        }
    }

    /// Resolution and Refresh rate: applied at once, or why the screen isn't in that mode.
    fn ui_mode_note(&self, d: &Def) -> String {
        let wanted = self.ui_mode();
        match self.ui_outcome {
            Some(UiModeOutcome::NotOffered { wanted: w, used }) if Some(w) == wanted => format!(
                "This TV doesn't offer {}: the screen uses {}",
                w.label(),
                used.map_or("its preferred mode".into(), |k| format!(
                    "its preferred mode, {}",
                    k.label()
                ))
            ),
            Some(UiModeOutcome::Refused { wanted: w, kept }) if Some(w) == wanted => format!(
                "The switch to {} failed: the screen stays in {}",
                w.label(),
                kept.map_or("the mode it had".into(), |k| k.label())
            ),
            _ => Self::open_note(d),
        }
    }

    fn item(&self, d: &Def) -> Item {
        let lock = self.lock_of(d);
        let note = self.note_of(d, &lock);
        let (value, control) = self.value_and_control(d);
        Item {
            key: d.key.to_string(),
            label: d.label.to_string(),
            value,
            control,
            member: d.group.is_some_and(|g| g.auto_key() != d.key),
            note,
            lock,
        }
    }

    fn value_and_control(&self, d: &Def) -> (String, Control) {
        match (d.kind, d.key) {
            (Kind::Switch, key) => {
                let v = self.bool_value(key);
                let mut label = on_off_label(v);
                if (key == VIDEO_HDR10 || key == VIDEO_HLG)
                    && self.fixed_by(key).is_some()
                    && self.base.hdr == HdrPolicy::Force
                {
                    label = "On (forced)".into();
                }
                (label, Control::Switch(v))
            }
            (Kind::Number(min, max, step, unit), key) => {
                let v = self.number_value(key);
                (
                    number_label(v, unit),
                    Control::Number {
                        value: v,
                        min,
                        max,
                        step,
                    },
                )
            }
            (Kind::Info, _) => {
                let text = match self.detected() {
                    Some(d) if d.channels > 0 => d.channels.to_string(),
                    Some(_) => "None listed".into(),
                    None => "Not detected yet".into(),
                };
                (text, Control::Info)
            }
            (Kind::Modes, _) => {
                let modes = self.modes();
                let on = modes.iter().filter(|(_, a)| *a).count();
                let text = if modes.is_empty() {
                    "Not detected yet".into()
                } else if on == modes.len() {
                    format!("All {on}")
                } else {
                    format!("{on} of {}", modes.len())
                };
                (text, Control::Modes)
            }
            (Kind::Choice, key) => self.choice(key),
        }
    }

    fn choice(&self, key: &str) -> (String, Control) {
        let options: Vec<(String, String)>;
        let current: String;
        match key {
            VIDEO_RESOLUTION | VIDEO_REFRESH => {
                let Some(d) = self.detected() else {
                    return (
                        "The TV's preferred".into(),
                        Control::Choice {
                            options: Vec::new(),
                            current: None,
                        },
                    );
                };
                let chosen = self.ui_choice(Some(&d));
                if key == VIDEO_RESOLUTION {
                    let mut sizes: Vec<(u16, u16)> = Vec::new();
                    for k in &d.modes {
                        if !sizes.contains(&(k.width, k.height)) {
                            sizes.push((k.width, k.height));
                        }
                    }
                    options = sizes
                        .iter()
                        .map(|(w, h)| (format!("{w}x{h}"), format!("{w}×{h}")))
                        .collect();
                    current = chosen.map_or(String::new(), |((w, h), _)| format!("{w}x{h}"));
                } else {
                    let size = chosen.map(|c| c.0);
                    options = d
                        .modes
                        .iter()
                        .filter(|k| Some((k.width, k.height)) == size)
                        .map(|k| (k.rate_text(), k.rate_label()))
                        .collect();
                    current = self
                        .ui_mode()
                        .or_else(|| {
                            chosen.map(|((w, h), r)| ModeKey {
                                width: w,
                                height: h,
                                millihertz: r,
                            })
                        })
                        .map_or(String::new(), |k| k.rate_text());
                }
            }
            PLAYER_LANGUAGE => {
                options = LANGUAGES
                    .iter()
                    .map(|(c, n)| (c.to_string(), n.to_string()))
                    .collect();
                current = match language::parse_preferences(&self.language_value()) {
                    Ok(list) if list.is_empty() => "any".into(),
                    Ok(list) => list.join(","),
                    Err(_) => self.language_value(),
                };
                let at = options.iter().position(|(k, _)| *k == current);
                let label = language_label(&self.language_value());
                return (
                    label,
                    Control::Choice {
                        options,
                        current: at,
                    },
                );
            }
            PLAYER_SUBTITLE_LANGUAGE => {
                options = LANGUAGES
                    .iter()
                    .map(|(c, n)| {
                        let label = if *c == "any" { "None (the audio's)" } else { n };
                        (c.to_string(), label.to_string())
                    })
                    .collect();
                let value = self.subtitle_language_value();
                current = match language::parse_preferences(&value) {
                    Ok(list) if list.is_empty() => "any".into(),
                    Ok(list) => list.join(","),
                    Err(_) => value.clone(),
                };
                let at = options.iter().position(|(k, _)| *k == current);
                let label = match at.and_then(|i| options.get(i)) {
                    Some((_, l)) => l.clone(),
                    None => language_label(&value),
                };
                return (
                    label,
                    Control::Choice {
                        options,
                        current: at,
                    },
                );
            }
            PLAYER_SUBTITLES => {
                options = SubtitleMode::ALL
                    .iter()
                    .map(|m| (m.name().to_string(), m.label().to_string()))
                    .collect();
                current = self.subtitle_mode().name().to_string();
            }
            CEC_DEVICE_TYPE => {
                options = CEC_TYPES
                    .iter()
                    .map(|(k, l)| (k.to_string(), l.to_string()))
                    .collect();
                current = self.cec_device_type();
            }
            _ => {
                options = Vec::new();
                current = String::new();
            }
        }
        let at = options.iter().position(|(k, _)| *k == current);
        let label = match at.and_then(|i| options.get(i)) {
            Some((_, l)) => l.clone(),
            // a rate this TV doesn't list (set for another): in words all the same
            None if key == VIDEO_REFRESH => parse_rate(&current).map_or(current.clone(), |r| {
                ModeKey {
                    width: 0,
                    height: 0,
                    millihertz: r,
                }
                .rate_label()
            }),
            None => current.clone(),
        };
        (
            label,
            Control::Choice {
                options,
                current: at,
            },
        )
    }

    /// The allowed modes' list: one switch a mode, under the Video group's lock.
    pub fn mode_items(&self) -> Vec<Item> {
        let d = def(VIDEO_MODES).copied();
        let lock = d.map_or(Lock::Open, |d| self.lock_of(&d));
        let note = d.map_or(String::new(), |d| self.note_of(&d, &lock));
        self.modes()
            .into_iter()
            .map(|(k, on)| Item {
                key: format!("{VIDEO_MODE_PREFIX}{k}"),
                label: k.label(),
                value: on_off_label(on),
                control: Control::Switch(on),
                lock: lock.clone(),
                member: true,
                note: note.clone(),
            })
            .collect()
    }

    /// The item for `key` (one of Tern's settings, or a mode's switch).
    pub fn item_for(&self, key: &str) -> Option<Item> {
        if key.starts_with(VIDEO_MODE_PREFIX) {
            return self.mode_items().into_iter().find(|i| i.key == key);
        }
        def(key).map(|d| self.item(d))
    }

    // --- edits ---

    /// Changes a setting. `Ok(true)`: the store changed (save it); `Ok(false)`: nothing to
    /// do; `Err(why)`: it can't be changed (the row's note says why).
    pub fn edit(&mut self, key: &str, edit: Edit) -> Result<bool, String> {
        let item = self
            .item_for(key)
            .ok_or_else(|| format!("{key} is not a setting"))?;
        if item.lock != Lock::Open {
            return Err(item.note);
        }
        if let Some(mode) = key.strip_prefix(VIDEO_MODE_PREFIX) {
            let mode = ModeKey::parse(mode).ok_or_else(|| format!("{key}: not a mode"))?;
            let on = matches!(item.control, Control::Switch(true));
            return Ok(self.set_mode_allowed(mode, !on));
        }
        match (&item.control, edit) {
            (Control::Switch(v), Edit::Toggle | Edit::Step(_)) => {
                if key == VIDEO_AUTO || key == AUDIO_AUTO {
                    let group = if key == VIDEO_AUTO {
                        Group::Video
                    } else {
                        Group::Audio
                    };
                    Ok(self.set_auto(group, !v))
                } else {
                    Ok(self.store.set(key, on_off(!v)))
                }
            }
            (Control::Choice { options, current }, Edit::Step(by)) => {
                if options.is_empty() {
                    return Ok(false);
                }
                let at = match current {
                    Some(i) => (*i as i64 + i64::from(by)).clamp(0, options.len() as i64 - 1),
                    None => 0,
                } as usize;
                let value = options[at].0.clone();
                Ok(self.pick(key, &value))
            }
            (Control::Choice { options, .. }, Edit::Pick(value)) => {
                if options.iter().any(|(k, _)| *k == value) {
                    Ok(self.pick(key, &value))
                } else {
                    Err(format!("{value} is not one of the choices"))
                }
            }
            (
                Control::Number {
                    value,
                    min,
                    max,
                    step,
                },
                Edit::Step(by),
            ) => {
                let v = (value + i64::from(by) * step).clamp(*min, *max);
                Ok(self.store.set(key, &v.to_string()))
            }
            _ => Ok(false),
        }
    }

    fn pick(&mut self, key: &str, value: &str) -> bool {
        let mut changed = self.store.set(key, value);
        // a new resolution keeps the rate if it has it, else takes its first
        if key == VIDEO_RESOLUTION
            && let Some(d) = self.detected()
            && let Some(size) = parse_size(value)
        {
            let rate = self.layered(VIDEO_REFRESH).and_then(parse_rate);
            let rates: Vec<u32> = d
                .modes
                .iter()
                .filter(|k| (k.width, k.height) == size)
                .map(|k| k.millihertz)
                .collect();
            // else the preferred mode's rate if this size has it, else its fastest
            let fallback = d
                .preferred
                .map(|p| p.millihertz)
                .filter(|r| rates.contains(r))
                .or_else(|| rates.first().copied());
            if !rate.is_some_and(|r| rates.contains(&r))
                && let Some(r) = fallback
            {
                let key = ModeKey {
                    width: size.0,
                    height: size.1,
                    millihertz: r,
                };
                changed |= self.store.set(VIDEO_REFRESH, &key.rate_text());
            }
        }
        changed
    }

    fn set_mode_allowed(&mut self, mode: ModeKey, allowed: bool) -> bool {
        let mut off = self.modes_off();
        let before = off.clone();
        off.retain(|k| *k != mode);
        if !allowed {
            off.push(mode);
        }
        off.sort();
        if off == before && self.store.get(VIDEO_MODES_OFF).is_some() {
            return false;
        }
        let text: Vec<String> = off.iter().map(|k| k.to_string()).collect();
        self.store.set(VIDEO_MODES_OFF, &text.join(","))
    }

    /// Auto on or off. Off writes the values shown into the store, as the members' own;
    /// on removes them (and detection governs again).
    fn set_auto(&mut self, group: Group, on: bool) -> bool {
        let members: Vec<&Def> = DEFS
            .iter()
            .filter(|d| d.group == Some(group) && d.key != group.auto_key())
            .collect();
        let mut changed = false;
        if on {
            for d in &members {
                changed |= self.store.remove(d.key);
            }
            if group == Group::Video {
                changed |= self.store.remove(VIDEO_MODES_OFF);
            }
            changed |= self.store.set(group.auto_key(), "on");
            return changed;
        }
        // the values as shown now, before Auto goes off
        let mut values: Vec<(&'static str, String)> = Vec::new();
        for d in &members {
            if self.fixed_by(d.key).is_some() {
                continue;
            }
            match d.kind {
                Kind::Switch => values.push((d.key, on_off(self.bool_value(d.key)).into())),
                Kind::Choice => {
                    if let Some(det) = self.detected()
                        && let Some(((w, h), rate)) = self.ui_choice(Some(&det))
                    {
                        let value = if d.key == VIDEO_RESOLUTION {
                            format!("{w}x{h}")
                        } else {
                            ModeKey {
                                width: w,
                                height: h,
                                millihertz: rate,
                            }
                            .rate_text()
                        };
                        values.push((d.key, value));
                    }
                }
                Kind::Modes => values.push((VIDEO_MODES_OFF, String::new())),
                Kind::Number(..) | Kind::Info => {}
            }
        }
        for (key, value) in values {
            changed |= self.store.set(key, &value);
        }
        changed |= self.store.set(group.auto_key(), "off");
        changed
    }
}

#[cfg(test)]
mod tests;
