// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's settings as a person sets them (docs/decisions/0010-settings-store-and-auto.md):
//! the values in layers, the Auto groups, and the effective [`Settings`] the player gets.
//!
//! Layers, lowest to highest:
//! 1. built-in defaults, and the values detected from the TV ([`detect`]);
//! 2. the image's defaults file (`store::IMAGE_DEFAULTS_PATH`, read-only): starting values. The
//!    box keeps them in its own store at its first start with them ([`Prefs::tidy`]), and from
//!    then on its own count, whatever a later image has;
//! 3. the box's own store (`store::STORE_PATH`): what the user set and what was kept of the
//!    image's, through every update. A line this version doesn't read is removed at the start;
//! 4. `TERN_*` environment variables: test overrides that win when set (validly), shown as
//!    fixed by configuration.
//!
//! The library's keys (`library.tmdb_key`, `library.mdblist_key`, `library.opensubtitles_key`,
//! `library.opensubtitles_password`: [`Shape::Secret`], [`Shape::Password`]) have a
//! layer of their own under the store instead of the image's defaults: the image's keys file
//! (`store::KEYS_PATH`, written at build time from the developer's options), set with
//! [`Prefs::with_keys`] and kept in the store as the defaults are. A key is never shown: a UI gets whether it is set and its last 4
//! characters ([`Value::Secret`]), the journal whether it is set; no variable fixes one (a
//! fixed setting shows its value).
//!
//! Two Auto groups, Video and Audio, each with an Auto switch (on by default). While Auto
//! is on its members show the detected values, can't be changed, and follow every new
//! detection; the store's and the image's values for them are not used. Turning Auto off
//! writes the values shown into the store, where they are the member's own from then on;
//! turning it on again removes them (the next off copies afresh). With no TV detected in
//! this run, the last detection (kept in the store as `cache.*`) stands in, marked as such;
//! with none at all, the built-in defaults.
//!
//! The core's side only: each setting's key, kind (with its range or options), Auto group,
//! value as stored, what Auto gives it, lock and when a change applies ([`Setting`],
//! [`Prefs::all`]), changed by [`Prefs::set`], [`Prefs::set_auto`] and [`Prefs::reset`],
//! which refuse with a reason ([`Refusal`]). No words: labels, places, notes and how a value
//! reads are a UI's (`tern_api::settings` carries this to it). The one sentence here is the
//! journal's ([`Prefs::describe`], in `journal`).
//!
//! Pure: no file is read or written here. The caller (`tern-host`) loads the files
//! (`store::load`), hands the TV's detection over as it comes, saves [`Prefs::store_text`]
//! when a change says so, and gives the player [`Prefs::settings`] before each file.

mod arr;
pub mod detect;
mod journal;
mod tidy;

pub use arr::{ArrInstance, ArrPrefs, ArrUrl, MAX_ARR_URL, MAX_PLAIN, arr_url_text, valid_plain};
pub use detect::{Detected, FORMATS, Formats, detect};
pub use tidy::{Tidied, VERSION, VERSION_KEY, known, of_the_box};

use std::time::Duration;

use crate::language;
use crate::mode::{ModeKey, UiModeOutcome, parse_rate, parse_size};
use crate::settings::{HdrPolicy, IdleFill, KeepAlive, PcmIdle, Settings};
use crate::store::Store;
use crate::subtitle::SubtitleMode;

pub const VIDEO_AUTO: &str = "video.auto";
pub const VIDEO_RESOLUTION: &str = "video.resolution";
pub const VIDEO_REFRESH: &str = "video.refresh_rate";
/// The allowed modes, a list; the store keeps the modes switched off ([`VIDEO_MODES_OFF`]).
pub const VIDEO_MODES: &str = "video.modes";
pub const VIDEO_MODES_OFF: &str = "video.modes_off";
pub const VIDEO_HDR10: &str = "video.hdr10";
pub const VIDEO_HLG: &str = "video.hlg";
pub const VIDEO_ADJUST_REFRESH: &str = "video.adjust_refresh_rate";
pub const VIDEO_MATCH_RESOLUTION: &str = "video.match_resolution";
pub const VIDEO_SETTLE: &str = "video.refresh_change_delay_ms";
pub const AUDIO_AUTO: &str = "audio.auto";
pub const AUDIO_PASSTHROUGH: &str = "audio.passthrough";
pub const AUDIO_CHANNELS: &str = "audio.channels";
pub const AUDIO_OFFSET: &str = "audio.offset_ms";
/// How long a pause keeps the HDMI audio running (`Settings::audio_keep_alive`): one of
/// [`KEEP_ALIVE`].
pub const AUDIO_KEEP_ALIVE: &str = "audio.keep_alive";
/// What kept-alive decoded audio carries while paused or seeking, and the silence its sink
/// makes up (`Settings::audio_idle_pcm`): one of [`PCM_IDLES`].
pub const AUDIO_IDLE_PCM: &str = "audio.idle_pcm";
/// What a kept-alive TrueHD stream carries while paused or seeking
/// (`Settings::audio_idle_truehd`): one of [`IDLE_FILLS`].
pub const AUDIO_IDLE_TRUEHD: &str = "audio.idle_truehd";
pub const PLAYER_LANGUAGE: &str = "player.audio_language";
pub const PLAYER_SUBTITLES: &str = "player.subtitles";
pub const PLAYER_SUBTITLE_LANGUAGE: &str = "player.subtitle_language";
/// How far a chapter step goes in a file without chapters (`Settings::step_without_chapters`),
/// in minutes: one of [`SKIPS_WITHOUT_CHAPTERS`].
pub const PLAYER_SKIP_WITHOUT_CHAPTERS: &str = "player.skip_without_chapters";
/// The steps a UI's back and on keys take while a file plays, a switch for each of
/// [`SKIP_STEPS`]; the store keeps those that are on (`-10,10`, or [`NO_SKIP_STEPS`]). The
/// skipping is the UI's: nothing in the core reads it.
pub const PLAYER_SKIP_STEPS: &str = "player.skip_steps";
/// How long after the last press the skip is made, in milliseconds
/// ([`DEFAULT_SKIP_DELAY_MS`] by default; 0: at each press): the UI's too.
pub const PLAYER_SKIP_DELAY: &str = "player.skip_delay";
/// The skip delay when nothing sets it, in milliseconds.
pub const DEFAULT_SKIP_DELAY_MS: i64 = 750;
/// Whether an episode's end offers the next one and plays it, and whether its title sequence
/// has a button to skip it (docs/decisions/0022-up-next-and-skip-intro.md): both on by
/// default. The core leaves out of an episode's marks what is off.
pub const PLAYER_UP_NEXT: &str = "player.up_next";
pub const PLAYER_SKIP_INTRO: &str = "player.skip_intro";
pub const CEC_DEVICE_TYPE: &str = "cec.device_type";
/// How frosted a UI's glass is, in percent (`Settings::ui_glass_frost`): a look for the front
/// ends that draw glass, which read it from the settings and follow its changes.
pub const UI_GLASS_FROST: &str = "ui.glass_frost";
/// Whether a UI's glass blurs what is behind it (`Settings::ui_glass_blur`): on by default;
/// off, glass is drawn with no blur.
pub const UI_GLASS_BLUR: &str = "ui.glass_blur";
/// Whether a UI draws its debug overlay (`Settings::ui_debug_overlay`): off by default.
pub const UI_DEBUG_OVERLAY: &str = "ui.debug_overlay";
/// How a UI draws the ratings' marks: one of [`RATINGS_ICONS`] (`colour` by default): a look
/// for the front ends, read by nothing in the core.
pub const UI_RATINGS_ICONS: &str = "ui.ratings.icons";
/// How long a UI's hero (Home's one title shown large) stays before the next, in seconds
/// ([`DEFAULT_HERO_SECONDS`] by default): a look for the front ends, read by nothing in the
/// core.
pub const INTERFACE_HERO_SECONDS: &str = "interface.hero_seconds";
/// The hero's time when nothing sets it, in seconds.
pub const DEFAULT_HERO_SECONDS: i64 = 8;
/// The box's time zone as the user chose it ([`valid_time_zone`]): a zone's name
/// (`Region/City`), or empty for automatic (the `tern-timezone` service looks it up). The
/// core keeps it in the store; `tern-host` writes it where that service reads it and asks it
/// to apply it at once.
pub const INTERFACE_TIME_ZONE: &str = "interface.time_zone";
/// A time zone's name is at most this long (as `tern-timezone` takes it).
pub const MAX_TIME_ZONE: usize = 64;
/// Whether the box waits for the network at start (up to 10 s) before the shares are
/// mounted: on by default. The box's own unit goes by a marker file, not by the store:
/// `tern-host` writes it (absent: wait; present: don't) and the setting follows it at start.
/// It takes effect at the box's next start.
pub const NETWORK_WAIT_AT_BOOT: &str = "network.wait_at_boot";
/// Whether the box sleeps when the TV is switched off (docs/decisions/0024-suspend-with-the-tv.md):
/// on by default; off and not to be changed where it can't sleep ([`Prefs::with_suspend`]).
pub const POWER_SUSPEND_WITH_CEC: &str = "power.suspend_with_cec";
/// The library's TMDB key (docs/decisions/0013-the-library.md, section 3): an API key (v3,
/// 32 hexadecimal digits) or a read access token (v4, a JWT); a secret.
pub const LIBRARY_TMDB_KEY: &str = "library.tmdb_key";
/// The library's MDBList key (ratings, a later step); a secret.
pub const LIBRARY_MDBLIST_KEY: &str = "library.mdblist_key";
/// OpenSubtitles.com's app key, which searching for subtitles online needs
/// (docs/decisions/0021-subtitles-found-online.md); a secret.
pub const LIBRARY_OPENSUBTITLES_KEY: &str = "library.opensubtitles_key";
/// The name of the optional account there; never in the journal.
pub const LIBRARY_OPENSUBTITLES_USER: &str = "library.opensubtitles_user";
/// Its password ([`valid_password`]); a secret, nothing of it shown.
pub const LIBRARY_OPENSUBTITLES_PASSWORD: &str = "library.opensubtitles_password";
/// The language of titles, overviews and pictures, as TMDB takes it (`en-US`, `de-DE`, `fr`).
pub const LIBRARY_LANGUAGE: &str = "library.language";
/// TMDB's adult titles in its search answers: off by default.
pub const LIBRARY_ADULT: &str = "library.adult";
/// The size backdrops are fetched at: one of [`BACKDROP_SIZES`] ([`BackdropSize`]).
pub const LIBRARY_BACKDROP_SIZE: &str = "library.backdrop_size";
/// The picture cache's size, in MB: the least recently used pictures go past it.
pub const LIBRARY_PICTURE_CACHE: &str = "library.picture_cache_mb";
/// The picture cache's size when nothing sets it, in MB.
pub const DEFAULT_PICTURE_CACHE_MB: u64 = 2048;
/// The score Explore's "Top rated" lists are ordered by: one of [`RATING_SOURCES`]
/// ([`RatingSource`]).
pub const EXPLORE_TOP_RATED_BY: &str = "explore.top_rated_by";
/// The country Explore's lists are what is available in ([`TextRule::Region`]): two letters
/// (ISO 3166-1, `JP`), or empty for automatic (the library's language's country, else the
/// time zone's, else [`DEFAULT_EXPLORE_REGION`]; `tern-host` works it out).
pub const EXPLORE_REGION: &str = "explore.region";
/// The country Explore falls back to when nothing names one.
pub const DEFAULT_EXPLORE_REGION: &str = "US";
/// Whether Explore's lists hold only titles first made in English: on by default.
pub const EXPLORE_ENGLISH_ONLY: &str = "explore.english_only";
/// The order a UI's full list of films was last shown in, as the UI packs it (0 at first:
/// tern-api's `settings` says how): kept for the UI, read by nothing in the core.
pub const UI_SORT_FILMS: &str = "ui.sort.films";
/// The same for the shows' list.
pub const UI_SORT_SHOWS: &str = "ui.sort.shows";
/// Whether the box is set up (docs/decisions/0017-phone-setup-first-boot-and-ssh.md, point
/// 3): off on a new box, where a UI shows its first-boot wizard; on a box that had settings or
/// media sources before this version first started ([`Prefs::first_start`]). On no settings
/// page.
pub const SETUP_DONE: &str = "setup.done";

/// Where the user's Radarr answers ([`TextRule::ArrUrl`]): empty, off
/// (docs/decisions/0015-requests-to-radarr-and-sonarr.md).
pub const RADARR_URL: &str = "radarr.url";
/// Radarr's API key; a secret, cleared when [`RADARR_URL`] moves to another server.
pub const RADARR_API_KEY: &str = "radarr.api_key";
/// The quality profile a film is added with, by its name ([`TextRule::Plain`]); empty: the
/// instance's first.
pub const RADARR_QUALITY_PROFILE: &str = "radarr.quality_profile";
/// The root folder a film is added under, by its path ([`TextRule::Plain`]); empty: the
/// instance's first.
pub const RADARR_ROOT_FOLDER: &str = "radarr.root_folder";
/// Whether Radarr searches for a film as it is added: on by default.
pub const RADARR_SEARCH_ON_ADD: &str = "radarr.search_on_add";
/// The same five for Sonarr (shows).
pub const SONARR_URL: &str = "sonarr.url";
pub const SONARR_API_KEY: &str = "sonarr.api_key";
pub const SONARR_QUALITY_PROFILE: &str = "sonarr.quality_profile";
pub const SONARR_ROOT_FOLDER: &str = "sonarr.root_folder";
pub const SONARR_SEARCH_ON_ADD: &str = "sonarr.search_on_add";

/// The library's language when nothing sets it.
pub const DEFAULT_LIBRARY_LANGUAGE: &str = "en-US";
/// The languages offered for `library.language`, as TMDB takes them.
pub const LIBRARY_LANGUAGES: [&str; 16] = [
    "en-US", "en-GB", "de-DE", "fr-FR", "es-ES", "it-IT", "nl-NL", "pt-PT", "pt-BR", "sv-SE",
    "da-DK", "nb-NO", "fi-FI", "pl-PL", "ja-JP", "ko-KR",
];
/// The countries offered for `explore.region` after the empty one (automatic): those of
/// [`LIBRARY_LANGUAGES`].
pub const EXPLORE_REGIONS: [&str; 16] = [
    "US", "GB", "DE", "FR", "ES", "IT", "NL", "PT", "BR", "SE", "DK", "NO", "FI", "PL", "JP", "KR",
];
/// A key's text: printable ASCII without spaces, at most this long.
pub const MAX_SECRET: usize = 1024;
/// A key shows its last 4 characters only when it has at least this many (fewer would give
/// away too much of a short one).
pub const SECRET_SHOWN_FROM: usize = 12;

/// Whether `v` can be a time zone's name as `tern-timezone` takes it: empty (automatic), or
/// 1 to [`MAX_TIME_ZONE`] of `A-Z a-z 0-9 _ + - /`, not starting or ending with `/` and with
/// no empty part (`//`); no `.`, so no `..` either. Whether the system has the zone is for the
/// caller to check (the zone's file under the zoneinfo folder).
pub fn valid_time_zone(v: &str) -> bool {
    v.is_empty()
        || (v.len() <= MAX_TIME_ZONE
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'/'))
            && !v.starts_with('/')
            && !v.ends_with('/')
            && !v.contains("//"))
}

/// `ll` or `ll-CC` (ISO 639-1 and ISO 3166-1), as TMDB takes a language, in its canonical
/// case (`en-US`); none for anything else.
pub fn parse_locale(v: &str) -> Option<String> {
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

/// A country as `explore.region` keeps it: empty (automatic), or two ASCII letters (ISO
/// 3166-1 alpha-2) in upper case, from any case and with spaces around trimmed; none for
/// anything else.
pub fn parse_region(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() {
        return Some(String::new());
    }
    (v.len() == 2 && v.bytes().all(|b| b.is_ascii_alphabetic())).then(|| v.to_ascii_uppercase())
}

/// The API key's setting that goes with Radarr's or Sonarr's URL setting `key`.
fn arr_key_of(key: &str) -> Option<&'static str> {
    match key {
        RADARR_URL => Some(RADARR_API_KEY),
        SONARR_URL => Some(SONARR_API_KEY),
        _ => None,
    }
}

/// Whether `v` can be a key: printable ASCII, no spaces, at most [`MAX_SECRET`]; empty is
/// "no key".
pub fn valid_secret(v: &str) -> bool {
    v.len() <= MAX_SECRET && v.bytes().all(|b| b.is_ascii_graphic())
}

/// The longest password taken, in characters.
pub const MAX_PASSWORD: usize = 200;

/// Whether `v` can be a password: any text on one line without control characters, no space at
/// either end (the store keeps none), at most [`MAX_PASSWORD`] characters; empty is none.
pub fn valid_password(v: &str) -> bool {
    v.chars().count() <= MAX_PASSWORD && v.trim() == v && !v.chars().any(char::is_control)
}

/// What a UI is shown of a key: whether it is set and its last 4 characters (empty when it
/// isn't set or is shorter than [`SECRET_SHOWN_FROM`]).
pub fn secret_shown(key: Option<&str>) -> (bool, String) {
    match key.filter(|k| !k.is_empty()) {
        None => (false, String::new()),
        Some(k) if k.len() < SECRET_SHOWN_FROM || !k.is_ascii() => (true, String::new()),
        Some(k) => (true, k[k.len() - 4..].to_string()),
    }
}

/// The backdrop sizes, as the store writes them ([`BackdropSize`]).
pub const BACKDROP_SIZES: [&str; 4] = ["720p", "1080p", "4k", "original"];

/// The size backdrops are fetched at: a screen's width (1280, 1920, 3840 pixels), or the
/// file as it was uploaded (any of those, or between).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackdropSize {
    P720,
    #[default]
    P1080,
    Uhd,
    Original,
}

impl BackdropSize {
    pub const ALL: [BackdropSize; 4] = [
        BackdropSize::P720,
        BackdropSize::P1080,
        BackdropSize::Uhd,
        BackdropSize::Original,
    ];

    /// As the store writes it (one of [`BACKDROP_SIZES`]).
    pub fn text(self) -> &'static str {
        match self {
            BackdropSize::P720 => BACKDROP_SIZES[0],
            BackdropSize::P1080 => BACKDROP_SIZES[1],
            BackdropSize::Uhd => BACKDROP_SIZES[2],
            BackdropSize::Original => BACKDROP_SIZES[3],
        }
    }

    /// From the store's words, in any case.
    pub fn parse(v: &str) -> Option<BackdropSize> {
        let v = v.trim();
        BackdropSize::ALL
            .into_iter()
            .find(|b| b.text().eq_ignore_ascii_case(v))
    }
}

/// How a UI draws the ratings' marks, as the store writes it: in colour (the default), or in
/// one colour.
pub const RATINGS_ICONS: [&str; 2] = ["colour", "mono"];

/// The rating sources, as the store writes them ([`RatingSource`]).
pub const RATING_SOURCES: [&str; 3] = ["imdb", "rt_critics", "rt_audience"];

/// A score the library keeps (from MDBList): IMDb's users', Rotten Tomatoes' critics', Rotten
/// Tomatoes' audience's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RatingSource {
    #[default]
    Imdb,
    RtCritics,
    RtAudience,
}

impl RatingSource {
    pub const ALL: [RatingSource; 3] = [
        RatingSource::Imdb,
        RatingSource::RtCritics,
        RatingSource::RtAudience,
    ];

    /// As the store writes it (one of [`RATING_SOURCES`]).
    pub fn text(self) -> &'static str {
        match self {
            RatingSource::Imdb => RATING_SOURCES[0],
            RatingSource::RtCritics => RATING_SOURCES[1],
            RatingSource::RtAudience => RATING_SOURCES[2],
        }
    }

    /// From the store's words, in any case.
    pub fn parse(v: &str) -> Option<RatingSource> {
        let v = v.trim();
        RatingSource::ALL
            .into_iter()
            .find(|s| s.text().eq_ignore_ascii_case(v))
    }
}

/// What the library takes from the settings (`tern-host` hands it to the library's threads
/// at start and at each change). Its `Debug` never shows a key.
#[derive(Clone, PartialEq, Eq)]
pub struct LibraryPrefs {
    pub tmdb_key: Option<String>,
    pub mdblist_key: Option<String>,
    /// `en-US`, `fr`: TMDB's `language`.
    pub language: String,
    pub adult: bool,
    /// The size backdrops are fetched at.
    pub backdrop: BackdropSize,
    /// The picture cache's size, in bytes.
    pub picture_cache_bytes: u64,
    /// The score Explore's "Top rated" lists are ordered by.
    pub top_rated_by: RatingSource,
    /// The country Explore's lists are what is available in, as set: two upper-case letters,
    /// or empty for automatic (`tern-host` works it out).
    pub explore_region: String,
    /// Explore's lists hold only titles first made in English.
    pub english_only: bool,
    /// An episode's end offers the next, and its title sequence can be skipped
    /// ([`PLAYER_UP_NEXT`], [`PLAYER_SKIP_INTRO`]): IntroDB's data is fetched only while one
    /// of them is on.
    pub up_next: bool,
    pub skip_intro: bool,
}

impl std::fmt::Debug for LibraryPrefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |k: &Option<String>| if k.is_some() { "set" } else { "not set" };
        f.debug_struct("LibraryPrefs")
            .field("tmdb_key", &set(&self.tmdb_key))
            .field("mdblist_key", &set(&self.mdblist_key))
            .field("language", &self.language)
            .field("adult", &self.adult)
            .field("backdrop", &self.backdrop)
            .field("picture_cache_bytes", &self.picture_cache_bytes)
            .field("top_rated_by", &self.top_rated_by)
            .field("explore_region", &self.explore_region)
            .field("english_only", &self.english_only)
            .field("up_next", &self.up_next)
            .field("skip_intro", &self.skip_intro)
            .finish()
    }
}

impl Default for LibraryPrefs {
    fn default() -> LibraryPrefs {
        LibraryPrefs {
            tmdb_key: None,
            mdblist_key: None,
            language: DEFAULT_LIBRARY_LANGUAGE.into(),
            adult: false,
            backdrop: BackdropSize::default(),
            picture_cache_bytes: DEFAULT_PICTURE_CACHE_MB << 20,
            top_rated_by: RatingSource::default(),
            explore_region: String::new(),
            english_only: true,
            up_next: true,
            skip_intro: true,
        }
    }
}

/// What the search for subtitles online takes from the settings. Its `Debug` never shows a key,
/// a name or a password.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OnlineSubtitles {
    /// The app key; none: no search.
    pub key: Option<String>,
    /// The account's name and password, when both are set.
    pub account: Option<(String, String)>,
    /// The user's languages, ISO 639-2/T, earliest first, each once: the subtitles' then the
    /// audio's.
    pub languages: Vec<String>,
}

impl std::fmt::Debug for OnlineSubtitles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set = |on: bool| if on { "set" } else { "not set" };
        f.debug_struct("OnlineSubtitles")
            .field("key", &set(self.key.is_some()))
            .field("account", &set(self.account.is_some()))
            .field("languages", &self.languages)
            .finish()
    }
}

/// The languages offered for the language settings, as ISO 639-2/T codes: `any` first, then
/// the rest in the order to offer them.
pub const LANGUAGES: [&str; 37] = [
    "any", "ara", "bul", "zho", "hrv", "ces", "dan", "nld", "eng", "fin", "fra", "deu", "ell",
    "heb", "hin", "hun", "isl", "ind", "ita", "jpn", "kor", "msa", "nor", "fas", "pol", "por",
    "ron", "rus", "srp", "slk", "slv", "spa", "swe", "tha", "tur", "ukr", "vie",
];

/// The CEC device types, as the store writes them.
pub const CEC_TYPES: [&str; 2] = ["playback", "recording"];

/// A chapter step's choices in a file without chapters, in minutes, as the store writes them.
/// The store may hold other minutes (1 to [`MAX_SKIP_MINUTES`], written by hand): they apply,
/// and show as they are.
pub const SKIPS_WITHOUT_CHAPTERS: [&str; 6] = ["1", "2", "5", "10", "15", "30"];
pub const MAX_SKIP_MINUTES: u64 = 120;

/// Such a step from the store's words.
fn parse_skip(v: &str) -> Option<Duration> {
    let minutes = v.trim().parse::<u64>().ok()?;
    (1..=MAX_SKIP_MINUTES)
        .contains(&minutes)
        .then(|| Duration::from_secs(minutes * 60))
}

/// The steps offered for [`PLAYER_SKIP_STEPS`], in seconds as the store writes them (back is
/// negative), from the longest back to the longest on. `tern_api::settings::SKIP_STEPS` is this
/// list (a test of `tern-host`'s compares the two).
pub const SKIP_STEPS: [&str; 26] = [
    "-3600", "-1800", "-900", "-600", "-300", "-180", "-120", "-60", "-45", "-30", "-15", "-10",
    "-5", "5", "10", "15", "30", "45", "60", "120", "180", "300", "600", "900", "1800", "3600",
];
/// Those of [`SKIP_STEPS`] on by default.
pub const SKIP_STEPS_ON: [&str; 2] = ["-10", "10"];
/// What the store holds with every step off: a word, since an empty value of the image's counts
/// for none ([`Prefs::tidy`]).
pub const NO_SKIP_STEPS: &str = "none";

/// The steps that are on from the store's words, in [`SKIP_STEPS`]' order; none when any of them
/// isn't one of those (the value isn't used then, whatever else it names).
fn parse_skip_steps(v: &str) -> Option<Vec<&'static str>> {
    if v.trim().eq_ignore_ascii_case(NO_SKIP_STEPS) {
        return Some(Vec::new());
    }
    let given: Vec<&str> = v.split(',').map(str::trim).collect();
    given.iter().all(|g| SKIP_STEPS.contains(g)).then(|| {
        let on = SKIP_STEPS.into_iter().filter(|s| given.contains(s));
        on.collect()
    })
}

/// The keep-alive's choices, as the store writes them: off, the most minutes one pause keeps
/// the audio running, always. The store may hold other minutes (1 to 600, written by hand):
/// they apply, and show as they are.
pub const KEEP_ALIVE: [&str; 7] = ["off", "1", "5", "15", "30", "60", "always"];

/// A keep-alive as the store writes it.
fn keep_alive_text(k: KeepAlive) -> String {
    match k {
        KeepAlive::Off => "off".into(),
        KeepAlive::Minutes(m) => m.to_string(),
        KeepAlive::Always => "always".into(),
    }
}

/// The idle fills, as the store writes them (the values `TERN_AUDIO_IDLE_TRUEHD` takes):
/// empty MAT frames, IEC 61937 pause bursts, or zeros. A store of an image before `mat`
/// holds one of the other two, which load as they were.
pub const IDLE_FILLS: [&str; 3] = ["mat", "pause", "zeros"];

/// An idle fill as the store writes it.
pub fn idle_fill_text(f: IdleFill) -> &'static str {
    match f {
        IdleFill::PauseBursts => "pause",
        IdleFill::Zeros => "zeros",
        IdleFill::EmptyMat => "mat",
    }
}

/// An idle fill from the store's words (as `TERN_AUDIO_IDLE_TRUEHD` reads them: any case).
pub fn parse_idle_fill(v: &str) -> Option<IdleFill> {
    match v.trim().to_ascii_lowercase().as_str() {
        "pause" => Some(IdleFill::PauseBursts),
        "zeros" => Some(IdleFill::Zeros),
        "mat" => Some(IdleFill::EmptyMat),
        _ => None,
    }
}

/// Decoded audio's idle fills, as the store writes them (the values `TERN_AUDIO_IDLE_PCM`
/// takes): low-level noise, or zeros.
pub const PCM_IDLES: [&str; 2] = ["noise", "zeros"];

/// Decoded audio's idle fill as the store writes it.
pub fn pcm_idle_text(i: PcmIdle) -> &'static str {
    match i {
        PcmIdle::Noise => "noise",
        PcmIdle::Zeros => "zeros",
    }
}

/// Decoded audio's idle fill from the store's words (as `TERN_AUDIO_IDLE_PCM` reads them: any
/// case).
pub fn parse_pcm_idle(v: &str) -> Option<PcmIdle> {
    match v.trim().to_ascii_lowercase().as_str() {
        "noise" => Some(PcmIdle::Noise),
        "zeros" => Some(PcmIdle::Zeros),
        _ => None,
    }
}

/// An Auto group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Video,
    Audio,
}

impl Group {
    pub const ALL: [Group; 2] = [Group::Video, Group::Audio];

    pub fn auto_key(self) -> &'static str {
        match self {
            Group::Video => VIDEO_AUTO,
            Group::Audio => AUDIO_AUTO,
        }
    }
}

/// When a change takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    /// At once (the screen's mode, a UI's look).
    Now,
    /// At the next file played.
    NextPlayback,
    /// When the program starts again.
    NextStart,
}

/// A number's unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Milliseconds,
    Percent,
    Megabytes,
    Seconds,
}

/// What a text setting takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRule {
    /// A language preference (`language::parse_preferences`), kept in its canonical form.
    Languages,
    /// A language as TMDB takes it ([`parse_locale`]), kept in its canonical case.
    Locale,
    /// A time zone's name ([`valid_time_zone`]); empty for automatic.
    TimeZone,
    /// A country ([`parse_region`]): two letters, kept in upper case; empty for automatic.
    Region,
    /// A Radarr's or a Sonarr's URL ([`arr_url_text`]); empty for off.
    ArrUrl,
    /// Plain text ([`valid_plain`]), kept trimmed; empty for the default.
    Plain,
}

/// What a setting is and what it can take now (stored values).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Switch,
    /// One of `options`; the value may be none of them (empty: none).
    Choice {
        options: Vec<String>,
    },
    Number {
        min: i64,
        max: i64,
        step: i64,
        unit: Unit,
    },
    /// Text by its rule; `suggestions` the values offered.
    Text {
        rule: TextRule,
        suggestions: Vec<String>,
    },
    /// A switch for each item: the allowed modes, the skips' steps.
    List {
        items: Vec<String>,
    },
    /// Read from the TV.
    Info,
    /// A key: set with [`Value::Text`], shown only as [`Value::Secret`].
    Secret,
}

/// A setting's value, as stored.
///
/// Its `Debug` never shows a text's characters, nor a key's last 4 (a key is set as
/// [`Value::Text`]; a value doesn't know its setting's kind): `Text(<5 characters>)`.
#[derive(Clone, PartialEq, Eq)]
pub enum Value {
    Switch(bool),
    Choice(String),
    Number(i64),
    Text(String),
    /// Each item and whether it is on, in the list's order.
    List(Vec<(String, bool)>),
    /// The channels the TV's audio lists; none when nothing was ever detected.
    Info(Option<i64>),
    /// A key as shown: whether it is set, its last 4 characters ([`secret_shown`]).
    Secret {
        set: bool,
        last4: String,
    },
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Switch(on) => f.debug_tuple("Switch").field(on).finish(),
            Value::Choice(c) => f.debug_tuple("Choice").field(c).finish(),
            Value::Number(n) => f.debug_tuple("Number").field(n).finish(),
            Value::Text(t) => write!(f, "Text(<{} characters>)", t.chars().count()),
            Value::List(items) => f.debug_tuple("List").field(items).finish(),
            Value::Info(channels) => f.debug_tuple("Info").field(channels).finish(),
            Value::Secret { set, .. } => f
                .debug_struct("Secret")
                .field("set", set)
                .finish_non_exhaustive(),
        }
    }
}

/// Whether a setting can be changed, and if not why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lock {
    Open,
    /// Its group's Auto is on.
    Auto,
    /// A `TERN_*` variable sets it, to this value.
    Fixed {
        variable: &'static str,
        value: String,
    },
    /// Information only, or a switch for what this box can't do ([`Prefs::with_suspend`]).
    Info,
}

/// Where the values shown for an Auto group come from (the sink's name, possibly empty).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detection {
    /// A TV this run.
    Live(String),
    /// The store's cache from an earlier run: no TV now.
    Cached(String),
    /// Nothing ever: the built-in defaults.
    None,
}

/// One of Tern's settings as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub key: &'static str,
    pub kind: Kind,
    pub group: Option<Group>,
    pub value: Value,
    /// A member's value as Auto has it (the detection's, else the default); none outside
    /// the groups.
    pub auto: Option<Value>,
    pub lock: Lock,
    /// None for information.
    pub applies: Option<Applies>,
}

/// Why a change was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not one of the settings (an Auto group's switch is [`Prefs::set_auto`]'s).
    UnknownKey,
    /// A value of another kind.
    WrongKind,
    OutOfRange {
        min: i64,
        max: i64,
    },
    /// Not one of a choice's options, or of a list's items.
    NotAnOption,
    /// A text its rule doesn't take.
    Invalid,
    /// Valid, but could not be applied (a file could not be written).
    Failed,
    Fixed(&'static str),
    Auto(Group),
    ReadOnly,
}

/// The shape of a setting, fixed: what [`Kind`] it has and how its value is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Switch,
    Choice,
    /// min, max, step, unit.
    Number(i64, i64, i64, Unit),
    Text(TextRule),
    /// The allowed modes, from the TV; the store keeps those switched off
    /// ([`VIDEO_MODES_OFF`]).
    List,
    /// The skips' steps ([`SKIP_STEPS`]); the store keeps those that are on, under the
    /// setting's own key.
    Steps,
    Info,
    /// A key: the store's value, else the keys file's; never shown.
    Secret,
    /// A password: as a key, with other characters taken ([`valid_password`]) and not even its
    /// last ones shown.
    Password,
}

/// One of Tern's settings: its key, what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Def {
    key: &'static str,
    /// The Auto group it belongs to; the group's switch itself has its group too.
    group: Option<Group>,
    shape: Shape,
    /// The variable that fixes it when set.
    env: Option<&'static str>,
    applies: Option<Applies>,
}

const fn def(
    key: &'static str,
    group: Option<Group>,
    shape: Shape,
    env: Option<&'static str>,
    applies: Option<Applies>,
) -> Def {
    Def {
        key,
        group,
        shape,
        env,
        applies,
    }
}

const VIDEO: Option<Group> = Some(Group::Video);
const AUDIO: Option<Group> = Some(Group::Audio);
const NEXT: Option<Applies> = Some(Applies::NextPlayback);

/// Tern's settings, the Auto groups' switches among them, in their order.
const DEFS: [Def; 63] = [
    def(VIDEO_AUTO, VIDEO, Shape::Switch, None, NEXT),
    def(
        VIDEO_RESOLUTION,
        VIDEO,
        Shape::Choice,
        None,
        Some(Applies::Now),
    ),
    def(
        VIDEO_REFRESH,
        VIDEO,
        Shape::Choice,
        None,
        Some(Applies::Now),
    ),
    def(VIDEO_MODES, VIDEO, Shape::List, None, NEXT),
    def(VIDEO_HDR10, VIDEO, Shape::Switch, Some("TERN_HDR"), NEXT),
    def(VIDEO_HLG, VIDEO, Shape::Switch, Some("TERN_HDR"), NEXT),
    def(
        VIDEO_ADJUST_REFRESH,
        VIDEO,
        Shape::Switch,
        Some("TERN_MODE_SWITCH"),
        NEXT,
    ),
    def(
        VIDEO_MATCH_RESOLUTION,
        VIDEO,
        Shape::Switch,
        Some("TERN_MATCH_RESOLUTION"),
        NEXT,
    ),
    def(
        VIDEO_SETTLE,
        None,
        Shape::Number(0, 10_000, 500, Unit::Milliseconds),
        Some("TERN_SETTLE_MS"),
        NEXT,
    ),
    def(AUDIO_AUTO, AUDIO, Shape::Switch, None, NEXT),
    def(
        AUDIO_PASSTHROUGH,
        AUDIO,
        Shape::Switch,
        Some("TERN_PASSTHROUGH"),
        NEXT,
    ),
    def(
        "audio.ac3",
        AUDIO,
        Shape::Switch,
        Some("TERN_PASSTHROUGH"),
        NEXT,
    ),
    def(
        "audio.eac3",
        AUDIO,
        Shape::Switch,
        Some("TERN_PASSTHROUGH"),
        NEXT,
    ),
    def(
        "audio.truehd",
        AUDIO,
        Shape::Switch,
        Some("TERN_PASSTHROUGH"),
        NEXT,
    ),
    def(
        "audio.dts",
        AUDIO,
        Shape::Switch,
        Some("TERN_PASSTHROUGH"),
        NEXT,
    ),
    def(
        "audio.dtshd",
        AUDIO,
        Shape::Switch,
        Some("TERN_PASSTHROUGH"),
        NEXT,
    ),
    def(AUDIO_CHANNELS, AUDIO, Shape::Info, None, None),
    def(
        AUDIO_OFFSET,
        None,
        Shape::Number(-1000, 1000, 25, Unit::Milliseconds),
        Some("TERN_AUDIO_OFFSET_MS"),
        NEXT,
    ),
    // not an Auto group's: what the sink says doesn't bear on it
    def(
        AUDIO_KEEP_ALIVE,
        None,
        Shape::Choice,
        Some("TERN_AUDIO_KEEPALIVE"),
        NEXT,
    ),
    // nor these: the sink's capabilities don't say which fill a sound system stays on with
    def(
        AUDIO_IDLE_PCM,
        None,
        Shape::Choice,
        Some("TERN_AUDIO_IDLE_PCM"),
        NEXT,
    ),
    def(
        AUDIO_IDLE_TRUEHD,
        None,
        Shape::Choice,
        Some("TERN_AUDIO_IDLE_TRUEHD"),
        NEXT,
    ),
    def(
        CEC_DEVICE_TYPE,
        None,
        Shape::Choice,
        Some("TERN_CEC_DEVICE_TYPE"),
        Some(Applies::NextStart),
    ),
    def(
        POWER_SUSPEND_WITH_CEC,
        None,
        Shape::Switch,
        None,
        Some(Applies::Now),
    ),
    def(
        PLAYER_LANGUAGE,
        None,
        Shape::Text(TextRule::Languages),
        Some("TERN_AUDIO_LANG"),
        NEXT,
    ),
    def(
        PLAYER_SUBTITLES,
        None,
        Shape::Choice,
        Some("TERN_SUBTITLES"),
        NEXT,
    ),
    def(
        PLAYER_SUBTITLE_LANGUAGE,
        None,
        Shape::Text(TextRule::Languages),
        Some("TERN_SUB_LANG"),
        NEXT,
    ),
    def(
        PLAYER_SKIP_WITHOUT_CHAPTERS,
        None,
        Shape::Choice,
        None,
        NEXT,
    ),
    // the UI's own skipping: it follows a change at once
    def(
        PLAYER_SKIP_STEPS,
        None,
        Shape::Steps,
        None,
        Some(Applies::Now),
    ),
    def(
        PLAYER_SKIP_DELAY,
        None,
        Shape::Number(0, 3000, 250, Unit::Milliseconds),
        None,
        Some(Applies::Now),
    ),
    def(PLAYER_UP_NEXT, None, Shape::Switch, None, NEXT),
    def(PLAYER_SKIP_INTRO, None, Shape::Switch, None, NEXT),
    // a UI's look: a front end that draws glass takes a change at once
    def(
        UI_GLASS_FROST,
        None,
        Shape::Number(0, 100, 10, Unit::Percent),
        Some("TERN_UI_GLASS_FROST"),
        Some(Applies::Now),
    ),
    def(
        UI_GLASS_BLUR,
        None,
        Shape::Switch,
        Some("TERN_UI_GLASS_BLUR"),
        Some(Applies::Now),
    ),
    def(
        UI_DEBUG_OVERLAY,
        None,
        Shape::Switch,
        Some("TERN_UI_DEBUG_OVERLAY"),
        Some(Applies::Now),
    ),
    def(
        UI_RATINGS_ICONS,
        None,
        Shape::Choice,
        None,
        Some(Applies::Now),
    ),
    def(
        INTERFACE_HERO_SECONDS,
        None,
        Shape::Number(4, 30, 1, Unit::Seconds),
        None,
        Some(Applies::Now),
    ),
    // applied at once by tern-host (the zone's file written, tern-timezone asked)
    def(
        INTERFACE_TIME_ZONE,
        None,
        Shape::Text(TextRule::TimeZone),
        None,
        Some(Applies::Now),
    ),
    // kept by tern-host in the marker the box's unit reads at its next start
    def(
        NETWORK_WAIT_AT_BOOT,
        None,
        Shape::Switch,
        None,
        Some(Applies::NextStart),
    ),
    // the library's (docs/decisions/0013-the-library.md): taken at once by its threads; no
    // variable fixes a key (a fixed setting shows its value)
    def(
        LIBRARY_TMDB_KEY,
        None,
        Shape::Secret,
        None,
        Some(Applies::Now),
    ),
    def(
        LIBRARY_MDBLIST_KEY,
        None,
        Shape::Secret,
        None,
        Some(Applies::Now),
    ),
    // the subtitles found online (docs/decisions/0021-subtitles-found-online.md)
    def(
        LIBRARY_OPENSUBTITLES_KEY,
        None,
        Shape::Secret,
        None,
        Some(Applies::Now),
    ),
    def(
        LIBRARY_OPENSUBTITLES_USER,
        None,
        Shape::Text(TextRule::Plain),
        None,
        Some(Applies::Now),
    ),
    def(
        LIBRARY_OPENSUBTITLES_PASSWORD,
        None,
        Shape::Password,
        None,
        Some(Applies::Now),
    ),
    // Explore's (docs/decisions/0013-the-library.md), beside MDBList's key whose scores it
    // orders by: its "Top rated" lists asked again in the new order
    def(
        EXPLORE_TOP_RATED_BY,
        None,
        Shape::Choice,
        None,
        Some(Applies::Now),
    ),
    // what Explore's lists hold: what is available in a country, English titles only;
    // every list asked again
    def(
        EXPLORE_REGION,
        None,
        Shape::Text(TextRule::Region),
        None,
        Some(Applies::Now),
    ),
    def(
        EXPLORE_ENGLISH_ONLY,
        None,
        Shape::Switch,
        None,
        Some(Applies::Now),
    ),
    def(
        LIBRARY_LANGUAGE,
        None,
        Shape::Text(TextRule::Locale),
        None,
        Some(Applies::Now),
    ),
    def(LIBRARY_ADULT, None, Shape::Switch, None, Some(Applies::Now)),
    def(
        LIBRARY_BACKDROP_SIZE,
        None,
        Shape::Choice,
        None,
        Some(Applies::Now),
    ),
    def(
        LIBRARY_PICTURE_CACHE,
        None,
        Shape::Number(64, 16_384, 64, Unit::Megabytes),
        None,
        Some(Applies::Now),
    ),
    // the requests to the user's Radarr and Sonarr
    // (docs/decisions/0015-requests-to-radarr-and-sonarr.md): taken at once by their thread
    def(
        RADARR_URL,
        None,
        Shape::Text(TextRule::ArrUrl),
        None,
        Some(Applies::Now),
    ),
    def(
        RADARR_API_KEY,
        None,
        Shape::Secret,
        None,
        Some(Applies::Now),
    ),
    def(
        RADARR_QUALITY_PROFILE,
        None,
        Shape::Text(TextRule::Plain),
        None,
        Some(Applies::Now),
    ),
    def(
        RADARR_ROOT_FOLDER,
        None,
        Shape::Text(TextRule::Plain),
        None,
        Some(Applies::Now),
    ),
    def(
        RADARR_SEARCH_ON_ADD,
        None,
        Shape::Switch,
        None,
        Some(Applies::Now),
    ),
    def(
        SONARR_URL,
        None,
        Shape::Text(TextRule::ArrUrl),
        None,
        Some(Applies::Now),
    ),
    def(
        SONARR_API_KEY,
        None,
        Shape::Secret,
        None,
        Some(Applies::Now),
    ),
    def(
        SONARR_QUALITY_PROFILE,
        None,
        Shape::Text(TextRule::Plain),
        None,
        Some(Applies::Now),
    ),
    def(
        SONARR_ROOT_FOLDER,
        None,
        Shape::Text(TextRule::Plain),
        None,
        Some(Applies::Now),
    ),
    def(
        SONARR_SEARCH_ON_ADD,
        None,
        Shape::Switch,
        None,
        Some(Applies::Now),
    ),
    // a UI's own memory of its full lists' order: packed, on no settings page (the unit says
    // nothing)
    def(
        UI_SORT_FILMS,
        None,
        Shape::Number(0, 255, 1, Unit::Percent),
        None,
        Some(Applies::Now),
    ),
    def(
        UI_SORT_SHOWS,
        None,
        Shape::Number(0, 255, 1, Unit::Percent),
        None,
        Some(Applies::Now),
    ),
    // whether the box is set up: switched by the setup's requests, on no settings page
    def(SETUP_DONE, None, Shape::Switch, None, Some(Applies::Now)),
];

fn def_of(key: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.key == key)
}

/// Whether the def is an Auto group's own switch.
fn is_auto_switch(d: &Def) -> bool {
    d.group.is_some_and(|g| g.auto_key() == d.key)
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
    /// The image's keys file: the library's keys under the store's.
    keys: Store,
    /// The system's time zones, offered for [`INTERFACE_TIME_ZONE`]
    /// ([`Prefs::with_time_zones`]).
    time_zones: Vec<String>,
    /// Whether the box can sleep ([`Prefs::with_suspend`]).
    can_suspend: bool,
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
            .any(|k| k.eq_ignore_ascii_case(value.trim()));
    }
    let (_, warnings) = Settings::from_lookup(|n| (n == var).then(|| value.to_string()));
    warnings.is_empty()
}

/// A language preference's canonical form: `spa,eng`, or `any` for none; the value as it is
/// when it isn't one.
fn canonical_languages(value: &str) -> String {
    match language::parse_preferences(value) {
        Ok(list) if list.is_empty() => "any".into(),
        Ok(list) => list.join(","),
        Err(_) => value.to_string(),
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
            keys: Store::new(),
            time_zones: Vec::new(),
            can_suspend: true,
            live: None,
            ui_outcome: None,
        };
        let mut warnings = Vec::new();
        for (name, file) in [("image defaults", &prefs.image), ("store", &prefs.store)] {
            for (key, value) in file.entries() {
                // a key of no setting (a mode's switch written by hand, `video.mode.…`, among
                // them) is an unknown one, kept and not used
                let Some(d) = def_of(key) else { continue };
                if !prefs.value_ok(key, value) {
                    // a key's text is never echoed, even one it doesn't take ("Bearer …"), nor
                    // an instance's URL or an account's name
                    let hidden = matches!(
                        d.shape,
                        Shape::Secret | Shape::Password | Shape::Text(TextRule::ArrUrl)
                    ) || d.key == LIBRARY_OPENSUBTITLES_USER;
                    let shown = if hidden { "<hidden>" } else { value };
                    warnings.push(format!(
                        "settings {name}: {key}={shown} is not a value it takes; ignored"
                    ));
                }
            }
        }
        (prefs, warnings)
    }

    /// With the image's keys file (`store::KEYS_PATH`): its values for the library's keys
    /// ([`Shape::Secret`], [`Shape::Password`]) under the store's; anything else in it is not used.
    pub fn with_keys(mut self, keys: Store) -> Prefs {
        self.keys = keys;
        self
    }

    /// With the system's time zones (as `tern-host` lists them from the zoneinfo folder,
    /// sorted): offered for [`INTERFACE_TIME_ZONE`] after the empty one (automatic). None
    /// by default.
    pub fn with_time_zones(mut self, zones: Vec<String>) -> Prefs {
        self.time_zones = zones;
        self
    }

    /// The defaults alone: no environment, no files.
    pub fn defaults() -> Prefs {
        Prefs::new(Settings::default(), &|_| None, Store::new(), Store::new()).0
    }

    fn value_ok(&self, key: &str, value: &str) -> bool {
        let Some(d) = def_of(key) else {
            return true;
        };
        match (d.shape, key) {
            (Shape::Switch, _) => parse_bool(value).is_some(),
            (Shape::Number(min, max, ..), _) => value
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
            (_, PLAYER_SKIP_WITHOUT_CHAPTERS) => parse_skip(value).is_some(),
            (Shape::Steps, _) => parse_skip_steps(value).is_some(),
            (_, CEC_DEVICE_TYPE) => CEC_TYPES.contains(&value.trim()),
            (_, AUDIO_KEEP_ALIVE) => KeepAlive::parse(value).is_some(),
            (_, AUDIO_IDLE_PCM) => parse_pcm_idle(value).is_some(),
            (_, AUDIO_IDLE_TRUEHD) => parse_idle_fill(value).is_some(),
            (_, LIBRARY_BACKDROP_SIZE) => BackdropSize::parse(value).is_some(),
            (_, UI_RATINGS_ICONS) => RATINGS_ICONS.contains(&value.trim()),
            (_, EXPLORE_TOP_RATED_BY) => RatingSource::parse(value).is_some(),
            (Shape::Secret, _) => valid_secret(value),
            (Shape::Password, _) => valid_password(value),
            (Shape::Text(TextRule::Locale), _) => parse_locale(value).is_some(),
            (Shape::Text(TextRule::TimeZone), _) => valid_time_zone(value.trim()),
            (Shape::Text(TextRule::Region), _) => parse_region(value).is_some(),
            (Shape::Text(TextRule::ArrUrl), _) => arr_url_text(value).is_some(),
            (Shape::Text(TextRule::Plain), _) => valid_plain(value.trim()),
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

    /// A key's value: the store's (empty: none, whatever the keys file says), else the keys
    /// file's; never shown or logged.
    fn secret(&self, key: &str) -> Option<&str> {
        [&self.store, &self.keys]
            .into_iter()
            .filter_map(|s| s.get(key))
            .find(|v| self.value_ok(key, v))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    }

    /// The time zone the user chose: the files', else empty (automatic).
    pub fn time_zone(&self) -> String {
        self.layered(INTERFACE_TIME_ZONE)
            .map_or(String::new(), |v| v.trim().to_string())
    }

    /// With whether the kernel can suspend the box to memory (taken for so until told): where
    /// it can't, [`POWER_SUSPEND_WITH_CEC`] is off and can't be changed, whatever the store
    /// holds (it is kept).
    pub fn with_suspend(mut self, can: bool) -> Prefs {
        self.can_suspend = can;
        self
    }

    /// Whether the box sleeps when the TV is switched off ([`POWER_SUSPEND_WITH_CEC`]).
    pub fn suspend_with_cec(&self) -> bool {
        self.bool_value(POWER_SUSPEND_WITH_CEC)
    }

    /// Whether the box waits for the network at start ([`NETWORK_WAIT_AT_BOOT`]).
    pub fn network_wait_at_boot(&self) -> bool {
        self.bool_value(NETWORK_WAIT_AT_BOOT)
    }

    /// The country Explore's lists are of as set: the files', else empty (automatic).
    pub fn explore_region(&self) -> String {
        self.layered(EXPLORE_REGION)
            .and_then(parse_region)
            .unwrap_or_default()
    }

    /// The library's language: the files', else [`DEFAULT_LIBRARY_LANGUAGE`].
    fn library_language(&self) -> String {
        self.layered(LIBRARY_LANGUAGE)
            .and_then(parse_locale)
            .unwrap_or_else(|| DEFAULT_LIBRARY_LANGUAGE.into())
    }

    /// The size backdrops are fetched at: the files', else 1080p.
    pub fn backdrop_size(&self) -> BackdropSize {
        self.layered(LIBRARY_BACKDROP_SIZE)
            .and_then(BackdropSize::parse)
            .unwrap_or_default()
    }

    /// The score Explore's "Top rated" lists are ordered by: the files', else IMDb's.
    pub fn top_rated_by(&self) -> RatingSource {
        self.layered(EXPLORE_TOP_RATED_BY)
            .and_then(RatingSource::parse)
            .unwrap_or_default()
    }

    /// How a UI draws the ratings' marks: the files', else `colour`.
    pub fn ratings_icons(&self) -> &'static str {
        let v = self.layered(UI_RATINGS_ICONS).map(str::trim);
        RATINGS_ICONS
            .into_iter()
            .find(|o| Some(*o) == v)
            .unwrap_or(RATINGS_ICONS[0])
    }

    /// A text setting's value as kept ([`TextRule::ArrUrl`], [`TextRule::Plain`]): the
    /// files', else empty.
    fn plain_text(&self, key: &str) -> String {
        let Some(v) = self.layered(key) else {
            return String::new();
        };
        match def_of(key).map(|d| d.shape) {
            Some(Shape::Text(TextRule::ArrUrl)) => arr_url_text(v).unwrap_or_default(),
            _ => v.trim().to_string(),
        }
    }

    /// What the requests to Radarr and Sonarr take from the settings.
    pub fn arr(&self) -> ArrPrefs {
        let instance = |url, key, profile, folder, search| ArrInstance {
            url: ArrUrl::parse(&self.plain_text(url)),
            api_key: self.secret(key).map(str::to_string),
            quality_profile: self.plain_text(profile),
            root_folder: self.plain_text(folder),
            search_on_add: self.bool_value(search),
        };
        ArrPrefs {
            radarr: instance(
                RADARR_URL,
                RADARR_API_KEY,
                RADARR_QUALITY_PROFILE,
                RADARR_ROOT_FOLDER,
                RADARR_SEARCH_ON_ADD,
            ),
            sonarr: instance(
                SONARR_URL,
                SONARR_API_KEY,
                SONARR_QUALITY_PROFILE,
                SONARR_ROOT_FOLDER,
                SONARR_SEARCH_ON_ADD,
            ),
        }
    }

    /// What the library takes from the settings.
    pub fn library(&self) -> LibraryPrefs {
        let mb = u64::try_from(self.number_value(LIBRARY_PICTURE_CACHE))
            .unwrap_or(DEFAULT_PICTURE_CACHE_MB);
        LibraryPrefs {
            tmdb_key: self.secret(LIBRARY_TMDB_KEY).map(str::to_string),
            mdblist_key: self.secret(LIBRARY_MDBLIST_KEY).map(str::to_string),
            language: self.library_language(),
            adult: self.bool_value(LIBRARY_ADULT),
            backdrop: self.backdrop_size(),
            picture_cache_bytes: mb << 20,
            top_rated_by: self.top_rated_by(),
            explore_region: self.explore_region(),
            english_only: self.bool_value(EXPLORE_ENGLISH_ONLY),
            up_next: self.bool_value(PLAYER_UP_NEXT),
            skip_intro: self.bool_value(PLAYER_SKIP_INTRO),
        }
    }

    /// What the search for subtitles online takes from the settings.
    pub fn online_subtitles(&self) -> OnlineSubtitles {
        let user = self.plain_text(LIBRARY_OPENSUBTITLES_USER);
        let password = self.secret(LIBRARY_OPENSUBTITLES_PASSWORD);
        let mut languages = Vec::new();
        for value in [self.subtitle_language_value(), self.language_value()] {
            for code in language::parse_preferences(&value).unwrap_or_default() {
                if !languages.contains(&code) {
                    languages.push(code);
                }
            }
        }
        OnlineSubtitles {
            key: self.secret(LIBRARY_OPENSUBTITLES_KEY).map(str::to_string),
            account: password
                .filter(|_| !user.is_empty())
                .map(|p| (user.clone(), p.to_string())),
            languages,
        }
    }

    /// The variable fixing `key`, if one does.
    pub fn fixed_by(&self, key: &str) -> Option<&'static str> {
        let var = def_of(key)?.env?;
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

    /// Where the detection comes from, with the sink's name (empty when it has none).
    pub fn detection(&self) -> Detection {
        match (&self.live, Detected::from_store(&self.store)) {
            (Some(d), _) => Detection::Live(d.sink.clone()),
            (None, Some(d)) => Detection::Cached(d.sink),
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

    /// This version's first start, if the store has no [`SETUP_DONE`] yet (ADR-0017, point
    /// 3): the box is set up when it had settings of its own (anything in the store) or
    /// media sources of its own (`had_sources`: the box's list exists), else not. Kept either
    /// way, so a later start doesn't take what is set during the wizard for an older box's
    /// settings. Whether the store changed (then it is saved).
    pub fn first_start(&mut self, had_sources: bool) -> bool {
        if self.store.get(SETUP_DONE).is_some() {
            return false;
        }
        let had = had_sources || self.store.entries().next().is_some();
        self.store.set(SETUP_DONE, on_off(had))
    }

    /// Whether the box is set up ([`SETUP_DONE`]).
    pub fn setup_done(&self) -> bool {
        self.bool_value(SETUP_DONE)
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
            (LIBRARY_ADULT | UI_DEBUG_OVERLAY | SETUP_DONE, _) => false,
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
            UI_GLASS_BLUR => b.ui_glass_blur,
            UI_DEBUG_OVERLAY => b.ui_debug_overlay,
            AUDIO_PASSTHROUGH => !b.passthrough.is_empty(),
            k if k.starts_with("audio.") => b.passes(&k["audio.".len()..]),
            _ => false,
        }
    }

    /// A switch's value.
    pub fn bool_value(&self, key: &str) -> bool {
        let Some(d) = def_of(key) else {
            return false;
        };
        if key == VIDEO_AUTO || key == AUDIO_AUTO {
            return self.auto(d.group.unwrap_or(Group::Video));
        }
        if self.fixed_by(key).is_some() {
            return self.base_bool(key);
        }
        if key == POWER_SUSPEND_WITH_CEC && !self.can_suspend {
            return false;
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
            UI_GLASS_FROST => i64::from(self.base.ui_glass_frost),
            LIBRARY_PICTURE_CACHE => DEFAULT_PICTURE_CACHE_MB as i64,
            INTERFACE_HERO_SECONDS => DEFAULT_HERO_SECONDS,
            PLAYER_SKIP_DELAY => DEFAULT_SKIP_DELAY_MS,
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

    /// The UI mode the settings ask for: `None` while Auto is on (the display takes Auto's
    /// mode, `tern_core::mode::auto_ui_index`: the TV's best up to 1080p60), else the
    /// Resolution and Refresh rate as set (a part not set: Auto's). The display takes it as
    /// it is (`tern_display`'s `Display::set_ui_mode`): a mode the connected TV doesn't list
    /// falls back there to Auto's mode, and [`Prefs::ui_mode_applied`] brings the outcome
    /// back.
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

    /// Auto's resolution and rate: the best the TV offers up to 1920x1080 at 60 Hz
    /// ([`crate::mode::auto_ui_key`]), as the display picks it from the same modes.
    fn auto_mode(d: Option<&Detected>) -> Option<((u16, u16), u32)> {
        let k = d.and_then(|d| crate::mode::auto_ui_key(&d.modes, d.preferred))?;
        Some(((k.width, k.height), k.millihertz))
    }

    /// The resolution and rate shown: Auto's or the files'.
    fn ui_choice(&self, d: Option<&Detected>) -> Option<((u16, u16), u32)> {
        let auto = Self::auto_mode(d);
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

    /// How long a pause keeps the audio running: the variable's when it fixes it, else the
    /// files' when usable, else the default.
    fn keep_alive(&self) -> KeepAlive {
        if self.fixed_by(AUDIO_KEEP_ALIVE).is_none()
            && let Some(k) = self.layered(AUDIO_KEEP_ALIVE).and_then(KeepAlive::parse)
        {
            return k;
        }
        self.base.audio_keep_alive
    }

    /// What kept-alive decoded audio carries while paused: the variable's when it fixes it,
    /// else the files' when usable, else the default.
    fn idle_pcm(&self) -> PcmIdle {
        if self.fixed_by(AUDIO_IDLE_PCM).is_none()
            && let Some(i) = self.layered(AUDIO_IDLE_PCM).and_then(parse_pcm_idle)
        {
            return i;
        }
        self.base.audio_idle_pcm
    }

    /// What a kept-alive TrueHD stream carries while paused: the variable's when it fixes it,
    /// else the files' when usable, else the default.
    fn idle_truehd(&self) -> IdleFill {
        if self.fixed_by(AUDIO_IDLE_TRUEHD).is_none()
            && let Some(f) = self.layered(AUDIO_IDLE_TRUEHD).and_then(parse_idle_fill)
        {
            return f;
        }
        self.base.audio_idle_truehd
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

    /// How far a chapter step goes in a file without chapters: the files' when usable, else
    /// the default.
    fn step_without_chapters(&self) -> Duration {
        self.layered(PLAYER_SKIP_WITHOUT_CHAPTERS)
            .and_then(parse_skip)
            .unwrap_or(self.base.step_without_chapters)
    }

    /// The skips' steps that are on, in [`SKIP_STEPS`]' order: the files' when usable, else the
    /// default.
    fn skip_steps(&self) -> Vec<&'static str> {
        self.layered(PLAYER_SKIP_STEPS)
            .and_then(parse_skip_steps)
            .unwrap_or_else(|| SKIP_STEPS_ON.to_vec())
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
        s.step_without_chapters = self.step_without_chapters();
        if self.fixed_by(AUDIO_OFFSET).is_none() {
            s.audio_offset_us = self.number_value(AUDIO_OFFSET) * 1000;
        }
        if self.fixed_by(VIDEO_SETTLE).is_none() {
            s.settle = Duration::from_millis(self.number_value(VIDEO_SETTLE).max(0) as u64);
        }
        if self.fixed_by(AUDIO_KEEP_ALIVE).is_none() {
            s.audio_keep_alive = self.keep_alive();
        }
        if self.fixed_by(UI_GLASS_FROST).is_none() {
            s.ui_glass_frost = u8::try_from(self.number_value(UI_GLASS_FROST).clamp(0, 100))
                .unwrap_or(self.base.ui_glass_frost);
        }
        if self.fixed_by(UI_GLASS_BLUR).is_none() {
            s.ui_glass_blur = self.bool_value(UI_GLASS_BLUR);
        }
        if self.fixed_by(UI_DEBUG_OVERLAY).is_none() {
            s.ui_debug_overlay = self.bool_value(UI_DEBUG_OVERLAY);
        }
        if self.fixed_by(AUDIO_IDLE_PCM).is_none() {
            s.audio_idle_pcm = self.idle_pcm();
        }
        if self.fixed_by(AUDIO_IDLE_TRUEHD).is_none() {
            s.audio_idle_truehd = self.idle_truehd();
        }
        s.ui_mode = self.ui_mode();
        s
    }

    /// One line for the journal: each of Tern's settings, its value and where it comes from.
    pub fn describe(&self) -> String {
        journal::describe(self)
    }

    // --- the settings as a UI sees them ---

    /// Every setting, in order (each Auto group's members together; the groups' own switches
    /// are [`Prefs::auto`]'s).
    pub fn all(&self) -> Vec<Setting> {
        let detected = self.detected();
        DEFS.iter()
            .filter(|d| !is_auto_switch(d))
            .map(|d| self.setting_of(d, detected.as_ref()))
            .collect()
    }

    /// The setting under `key`; none for an unknown key or an Auto group's switch.
    pub fn setting(&self, key: &str) -> Option<Setting> {
        let d = def_of(key).filter(|d| !is_auto_switch(d))?;
        Some(self.setting_of(d, self.detected().as_ref()))
    }

    fn lock_of(&self, d: &Def) -> Lock {
        if d.shape == Shape::Info || (d.key == POWER_SUSPEND_WITH_CEC && !self.can_suspend) {
            return Lock::Info;
        }
        if let Some(variable) = self.fixed_by(d.key) {
            return Lock::Fixed {
                variable,
                value: self.fixed_value(variable).unwrap_or_default().to_string(),
            };
        }
        match d.group {
            Some(g) if d.key != g.auto_key() && self.auto(g) => Lock::Auto,
            _ => Lock::Open,
        }
    }

    fn setting_of(&self, d: &Def, detected: Option<&Detected>) -> Setting {
        let (kind, value) = self.kind_and_value(d, detected);
        let member = d.group.is_some() && !is_auto_switch(d);
        Setting {
            key: d.key,
            kind,
            group: d.group,
            value,
            auto: member.then(|| self.auto_value(d, detected)),
            lock: self.lock_of(d),
            applies: d.applies,
        }
    }

    /// What Auto gives a member: the detection's value, else the default.
    fn auto_value(&self, d: &Def, detected: Option<&Detected>) -> Value {
        let auto = Self::auto_mode(detected);
        match (d.shape, d.key) {
            (Shape::Switch, key) => Value::Switch(self.auto_bool(key, detected)),
            (_, VIDEO_RESOLUTION) => {
                Value::Choice(auto.map_or(String::new(), |((w, h), _)| format!("{w}x{h}")))
            }
            (_, VIDEO_REFRESH) => Value::Choice(auto.map_or(String::new(), |(_, r)| {
                ModeKey {
                    width: 0,
                    height: 0,
                    millihertz: r,
                }
                .rate_text()
            })),
            (Shape::List, _) => Value::List(
                detected
                    .map(|d| d.modes.iter().map(|k| (k.to_string(), true)).collect())
                    .unwrap_or_default(),
            ),
            (Shape::Info, _) => Value::Info(detected.map(|d| i64::from(d.channels))),
            _ => self.kind_and_value(d, detected).1,
        }
    }

    fn kind_and_value(&self, d: &Def, detected: Option<&Detected>) -> (Kind, Value) {
        match d.shape {
            Shape::Switch => (Kind::Switch, Value::Switch(self.bool_value(d.key))),
            Shape::Number(min, max, step, unit) => (
                Kind::Number {
                    min,
                    max,
                    step,
                    unit,
                },
                Value::Number(self.number_value(d.key)),
            ),
            Shape::Info => (
                Kind::Info,
                Value::Info(detected.map(|d| i64::from(d.channels))),
            ),
            Shape::List => {
                let modes = self.modes();
                (
                    Kind::List {
                        items: modes.iter().map(|(k, _)| k.to_string()).collect(),
                    },
                    Value::List(modes.iter().map(|(k, on)| (k.to_string(), *on)).collect()),
                )
            }
            Shape::Steps => {
                let on = self.skip_steps();
                let steps = SKIP_STEPS.iter();
                (
                    Kind::List {
                        items: SKIP_STEPS.map(str::to_string).to_vec(),
                    },
                    Value::List(steps.map(|s| (s.to_string(), on.contains(s))).collect()),
                )
            }
            Shape::Secret => {
                let (set, last4) = secret_shown(self.secret(d.key));
                (Kind::Secret, Value::Secret { set, last4 })
            }
            Shape::Password => {
                let set = self.secret(d.key).is_some();
                let last4 = String::new();
                (Kind::Secret, Value::Secret { set, last4 })
            }
            Shape::Text(TextRule::Locale) => (
                Kind::Text {
                    rule: TextRule::Locale,
                    suggestions: LIBRARY_LANGUAGES.iter().map(|l| l.to_string()).collect(),
                },
                Value::Text(self.library_language()),
            ),
            // the empty name first: automatic, so a UI without text entry can go back to it
            Shape::Text(TextRule::TimeZone) => (
                Kind::Text {
                    rule: TextRule::TimeZone,
                    suggestions: std::iter::once(String::new())
                        .chain(self.time_zones.iter().cloned())
                        .collect(),
                },
                Value::Text(self.time_zone()),
            ),
            // the empty one first: automatic
            Shape::Text(TextRule::Region) => (
                Kind::Text {
                    rule: TextRule::Region,
                    suggestions: std::iter::once("")
                        .chain(EXPLORE_REGIONS)
                        .map(str::to_string)
                        .collect(),
                },
                Value::Text(self.explore_region()),
            ),
            // nothing to suggest: an instance's URL and names are the user's
            Shape::Text(rule @ (TextRule::ArrUrl | TextRule::Plain)) => (
                Kind::Text {
                    rule,
                    suggestions: Vec::new(),
                },
                Value::Text(self.plain_text(d.key)),
            ),
            Shape::Text(rule) => {
                let value = match d.key {
                    PLAYER_SUBTITLE_LANGUAGE => self.subtitle_language_value(),
                    _ => self.language_value(),
                };
                (
                    Kind::Text {
                        rule,
                        suggestions: LANGUAGES.iter().map(|l| l.to_string()).collect(),
                    },
                    Value::Text(canonical_languages(&value)),
                )
            }
            Shape::Choice => {
                let (options, value) = self.choice(d.key, detected);
                (Kind::Choice { options }, Value::Choice(value))
            }
        }
    }

    /// A choice's options and its value, as stored.
    fn choice(&self, key: &str, detected: Option<&Detected>) -> (Vec<String>, String) {
        match key {
            VIDEO_RESOLUTION | VIDEO_REFRESH => {
                let chosen = self.ui_choice(detected);
                let Some(d) = detected else {
                    let value = chosen.map_or(String::new(), |((w, h), r)| {
                        if key == VIDEO_RESOLUTION {
                            format!("{w}x{h}")
                        } else {
                            ModeKey {
                                width: w,
                                height: h,
                                millihertz: r,
                            }
                            .rate_text()
                        }
                    });
                    return (Vec::new(), value);
                };
                if key == VIDEO_RESOLUTION {
                    let mut sizes: Vec<String> = Vec::new();
                    for k in &d.modes {
                        let size = k.size_text();
                        if !sizes.contains(&size) {
                            sizes.push(size);
                        }
                    }
                    let current = chosen.map_or(String::new(), |((w, h), _)| format!("{w}x{h}"));
                    (sizes, current)
                } else {
                    let size = chosen.map(|c| c.0);
                    let options = d
                        .modes
                        .iter()
                        .filter(|k| Some((k.width, k.height)) == size)
                        .map(|k| k.rate_text())
                        .collect();
                    let current = self
                        .ui_mode()
                        .or_else(|| {
                            chosen.map(|((w, h), r)| ModeKey {
                                width: w,
                                height: h,
                                millihertz: r,
                            })
                        })
                        .map_or(String::new(), |k| k.rate_text());
                    (options, current)
                }
            }
            PLAYER_SUBTITLES => (
                SubtitleMode::ALL
                    .iter()
                    .map(|m| m.name().to_string())
                    .collect(),
                self.subtitle_mode().name().to_string(),
            ),
            PLAYER_SKIP_WITHOUT_CHAPTERS => (
                SKIPS_WITHOUT_CHAPTERS
                    .iter()
                    .map(|k| k.to_string())
                    .collect(),
                (self.step_without_chapters().as_secs() / 60).to_string(),
            ),
            CEC_DEVICE_TYPE => (
                CEC_TYPES.iter().map(|k| k.to_string()).collect(),
                self.cec_device_type(),
            ),
            AUDIO_KEEP_ALIVE => (
                KEEP_ALIVE.iter().map(|k| k.to_string()).collect(),
                keep_alive_text(self.keep_alive()),
            ),
            AUDIO_IDLE_PCM => (
                PCM_IDLES.iter().map(|k| k.to_string()).collect(),
                pcm_idle_text(self.idle_pcm()).to_string(),
            ),
            AUDIO_IDLE_TRUEHD => (
                IDLE_FILLS.iter().map(|k| k.to_string()).collect(),
                idle_fill_text(self.idle_truehd()).to_string(),
            ),
            LIBRARY_BACKDROP_SIZE => (
                BACKDROP_SIZES.iter().map(|k| k.to_string()).collect(),
                self.backdrop_size().text().to_string(),
            ),
            UI_RATINGS_ICONS => (
                RATINGS_ICONS.iter().map(|k| k.to_string()).collect(),
                self.ratings_icons().to_string(),
            ),
            EXPLORE_TOP_RATED_BY => (
                RATING_SOURCES.iter().map(|k| k.to_string()).collect(),
                self.top_rated_by().text().to_string(),
            ),
            _ => (Vec::new(), String::new()),
        }
    }

    // --- changes ---

    /// The setting under `key`, if it can be changed now; else why not.
    fn open(&self, key: &str) -> Result<(&'static Def, Setting), Refusal> {
        let setting = self.setting(key).ok_or(Refusal::UnknownKey)?;
        let d = def_of(key).ok_or(Refusal::UnknownKey)?;
        match setting.lock {
            Lock::Open => Ok((d, setting)),
            Lock::Auto => Err(Refusal::Auto(d.group.unwrap_or(Group::Video))),
            Lock::Fixed { variable, .. } => Err(Refusal::Fixed(variable)),
            Lock::Info => Err(Refusal::ReadOnly),
        }
    }

    /// Gives a setting a value. `Ok(true)`: the store changed (save it); `Ok(false)`: it
    /// already held it.
    pub fn set(&mut self, key: &str, value: &Value) -> Result<bool, Refusal> {
        let (d, setting) = self.open(key)?;
        match (&setting.kind, value) {
            (Kind::Switch, Value::Switch(on)) => Ok(self.store.set(d.key, on_off(*on))),
            (Kind::Choice { options }, Value::Choice(v)) => {
                if options.contains(v) {
                    Ok(self.pick(d.key, v))
                } else {
                    Err(Refusal::NotAnOption)
                }
            }
            (Kind::Number { min, max, .. }, Value::Number(n)) => {
                if (*min..=*max).contains(n) {
                    Ok(self.store.set(d.key, &n.to_string()))
                } else {
                    Err(Refusal::OutOfRange {
                        min: *min,
                        max: *max,
                    })
                }
            }
            (Kind::Secret, Value::Text(t)) => {
                // (a password's own spaces count: one at an end is refused, not dropped)
                let t = if d.shape == Shape::Password {
                    t
                } else {
                    t.trim()
                };
                if self.value_ok(d.key, t) {
                    Ok(self.store.set(d.key, t))
                } else {
                    Err(Refusal::Invalid)
                }
            }
            (
                Kind::Text {
                    rule: TextRule::Locale,
                    ..
                },
                Value::Text(t),
            ) => match parse_locale(t) {
                Some(l) => Ok(self.store.set(d.key, &l)),
                None => Err(Refusal::Invalid),
            },
            (
                Kind::Text {
                    rule: TextRule::TimeZone,
                    ..
                },
                Value::Text(t),
            ) => {
                let t = t.trim();
                if valid_time_zone(t) {
                    Ok(self.store.set(d.key, t))
                } else {
                    Err(Refusal::Invalid)
                }
            }
            (
                Kind::Text {
                    rule: TextRule::Region,
                    ..
                },
                Value::Text(t),
            ) => match parse_region(t) {
                Some(r) => Ok(self.store.set(d.key, &r)),
                None => Err(Refusal::Invalid),
            },
            (
                Kind::Text {
                    rule: TextRule::ArrUrl,
                    ..
                },
                Value::Text(t),
            ) => match arr_url_text(t) {
                Some(u) => {
                    let before = self.arr_url(d.key);
                    let changed = self.store.set(d.key, &u);
                    Ok(self.arr_key_follows(d.key, before.as_ref()) || changed)
                }
                None => Err(Refusal::Invalid),
            },
            (
                Kind::Text {
                    rule: TextRule::Plain,
                    ..
                },
                Value::Text(t),
            ) => {
                let t = t.trim();
                if valid_plain(t) && crate::store::valid_value(t) {
                    Ok(self.store.set(d.key, t))
                } else {
                    Err(Refusal::Invalid)
                }
            }
            (Kind::Text { .. }, Value::Text(t)) => {
                let text = canonical_languages(t);
                if self.value_ok(d.key, &text) && crate::store::valid_value(&text) {
                    Ok(self.store.set(d.key, &text))
                } else {
                    Err(Refusal::Invalid)
                }
            }
            (Kind::List { items }, Value::List(given)) if d.shape == Shape::Steps => {
                if given.iter().any(|(item, _)| !items.contains(item)) {
                    return Err(Refusal::NotAnOption);
                }
                Ok(self.set_skip_steps(given))
            }
            (Kind::List { items }, Value::List(given)) => {
                let mut modes = Vec::new();
                for (item, on) in given {
                    let mode = ModeKey::parse(item)
                        .filter(|_| items.contains(item))
                        .ok_or(Refusal::NotAnOption)?;
                    modes.push((mode, *on));
                }
                Ok(self.set_modes(&modes))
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
            ) => Err(Refusal::WrongKind),
        }
    }

    /// Back to the default: the user's value removed from the store (the image's, else the
    /// built-in or detected one governs). `Ok(true)`: the store changed.
    pub fn reset(&mut self, key: &str) -> Result<bool, Refusal> {
        let (d, _) = self.open(key)?;
        let stored = if d.key == VIDEO_MODES {
            VIDEO_MODES_OFF
        } else {
            d.key
        };
        let before = self.arr_url(d.key);
        let changed = self.store.remove(stored);
        Ok(self.arr_key_follows(d.key, before.as_ref()) || changed)
    }

    /// Radarr's or Sonarr's URL setting under `key` as it stands (none: off, or not one).
    fn arr_url(&self, key: &str) -> Option<ArrUrl> {
        arr_key_of(key)?;
        ArrUrl::parse(&self.plain_text(key))
    }

    /// After a change of the URL setting `key`: its instance's API key cleared (an empty
    /// value in the store, over the keys file's) when the URL was `before` and now names
    /// another server or none ([`ArrUrl::same_server`]), so a kept key is never sent to a
    /// new host; the user gives it again. A key given with no URL is kept for the one set
    /// next. Whether the store changed.
    fn arr_key_follows(&mut self, key: &str, before: Option<&ArrUrl>) -> bool {
        let (Some(api), Some(before)) = (arr_key_of(key), before) else {
            return false;
        };
        let moved = !self
            .arr_url(key)
            .is_some_and(|after| after.same_server(before));
        moved && self.secret(api).is_some() && self.store.set(api, "")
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

    /// Modes allowed or not; the others keep their state (another TV's among them).
    fn set_modes(&mut self, modes: &[(ModeKey, bool)]) -> bool {
        let mut off = self.modes_off();
        let before = off.clone();
        for (mode, allowed) in modes {
            off.retain(|k| k != mode);
            if !allowed {
                off.push(*mode);
            }
        }
        off.sort();
        if off == before && self.store.get(VIDEO_MODES_OFF).is_some() {
            return false;
        }
        let text: Vec<String> = off.iter().map(|k| k.to_string()).collect();
        self.store.set(VIDEO_MODES_OFF, &text.join(","))
    }

    /// The skips' steps switched as `given`; the others keep their state.
    fn set_skip_steps(&mut self, given: &[(String, bool)]) -> bool {
        let before = self.skip_steps();
        let on: Vec<&str> = SKIP_STEPS
            .into_iter()
            .filter(|s| {
                let asked = given.iter().find(|(item, _)| item == s);
                asked.map_or(before.contains(s), |(_, on)| *on)
            })
            .collect();
        let text = match on.is_empty() {
            true => NO_SKIP_STEPS.to_string(),
            false => on.join(","),
        };
        self.store.set(PLAYER_SKIP_STEPS, &text)
    }

    /// Auto on or off. Off writes the values shown into the store, as the members' own;
    /// on removes them (and detection governs again). Returns whether the store changed;
    /// nothing changes when the group already is so.
    pub fn set_auto(&mut self, group: Group, on: bool) -> bool {
        if self.auto(group) == on {
            return false;
        }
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
            match d.shape {
                Shape::Switch => values.push((d.key, on_off(self.bool_value(d.key)).into())),
                Shape::Choice => {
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
                Shape::List => values.push((VIDEO_MODES_OFF, String::new())),
                Shape::Number(..)
                | Shape::Text(_)
                | Shape::Steps
                | Shape::Info
                | Shape::Secret
                | Shape::Password => {}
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
