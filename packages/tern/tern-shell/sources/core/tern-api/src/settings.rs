// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings: the core's settings as a UI shows them, and how a UI changes them
//! (docs/decisions/0010-settings-store-and-auto.md). The core owns them: it loads and saves
//! them (the store on the box's own card, never a share), detects what the TV takes, gives the
//! player its settings before each file and the display its UI mode at once. A UI only shows
//! them and asks for changes.
//!
//! # What a UI gets
//!
//! A [`Snapshot`]: every setting the core has ([`Setting`]: its stable key, its kind with what
//! it can take, the Auto group it is in, its value, what Auto gives it, whether it can be
//! changed now and why not, when a change applies), the two Auto groups' switches
//! ([`GroupState`]), where the detected values come from ([`Detection`]), and the UI mode
//! the settings ask the display for with the display's answer. A UI can show every setting
//! from it without knowing any key in advance; the words (labels, places, notes, how a value
//! reads) are all the UI's.
//!
//! The Auto groups, as ADR-0010 has them: while a group's Auto is on, its members are locked
//! ([`Lock::Auto`]) and their value is the detected one (`value == auto`); a UI shows them
//! greyed with those values. Switching Auto off ([`SettingsRequest::Auto`]) keeps the same
//! values, now the user's ([`Lock::Open`]), changed one by one; switching it on again drops
//! them, and the detected values govern again.
//!
//! A member fixed by configuration is the exception, Auto on or off: its `lock` is
//! [`Lock::Fixed`] (which wins over [`Lock::Auto`]), its `value` is the variable's, and its
//! `auto` is still what Auto would give it, which may differ from `value`. The group's switch
//! changes neither its value nor its lock.
//!
//! # Changing them
//!
//! A UI asks with a [`SettingsRequest`] under an id of its own minting ([`SettingsId`], a new
//! one each time). Every request is answered once, under its id: [`SettingsEvent::Changed`]
//! (`by` the id) when it changed something, [`SettingsEvent::Unchanged`] when the setting
//! already was so, [`SettingsEvent::Refused`] with the reason ([`Refusal`]) when it can't be
//! done; never silence. The core also sends [`SettingsEvent::Changed`] (`by: None`) when
//! something of its own changes them: a TV connected or gone, the display's answer about the
//! UI mode. Each `Changed` carries the whole snapshot as it is now, and what differs from the
//! last one ([`Change`], from [`changes`]).
//!
//! Values cross as the store writes them: a switch as a `bool`, a number as an `i64` in its
//! unit, a choice and a text as their stored text (`3840x2160`, `23.976`, `forced`, `spa,eng`),
//! a list as its items (`3840x2160@23.976`) each on or off.
//!
//! # A UI's look
//!
//! Settings for how a UI looks are the core's like the others (stored, fixed by a variable,
//! the same requests), and apply at once ([`Applies::Now`]): a UI that draws them reads the
//! value from [`crate::ui::Start::settings`], follows it through
//! [`SettingsEvent::Changed`] (a [`Change::Value`] under its key) and sets it with
//! [`SettingsRequest::Set`]. A UI that doesn't draw them may show them or not.
//! - `ui.glass_frost`: how frosted glass is, in percent ([`Unit::Percent`], 0 to 100 by 10):
//!   100 the most frosted, 0 almost clear; 30 by default (`TERN_UI_GLASS_FROST` fixes it).
//! - `ui.glass_blur`: Background blur, a [`Kind::Switch`], on by default: off, glass is drawn
//!   with no blur of what is behind it (`TERN_UI_GLASS_BLUR` fixes it).
//! - `ui.debug_overlay`: Debug overlay, a [`Kind::Switch`], off by default: on, a UI draws
//!   what it shows for debugging (its choice) (`TERN_UI_DEBUG_OVERLAY` fixes it).
//! - `ui.ratings.icons`: how a UI draws the ratings' marks, a [`Kind::Choice`] of `colour`
//!   (the default) and `mono` (one colour); read by nothing in the core.
//! - `interface.hero_seconds`: how long a UI's hero (Home's one title shown large) stays
//!   before the next, in **seconds**: a [`Kind::Number`], 4 to 30 by 1, 8 by default; read by
//!   nothing in the core. Its `unit` is [`Unit::Seconds`].
//!
//! # Skipping in a video
//!
//! What a UI's back and on keys do while a file plays; the core keeps the two, the UI follows
//! them ([`Applies::Now`]) and asks for the seek they come to
//! ([`crate::playback::PlaybackRequest::SeekBy`]):
//! - `player.skip_steps`: a [`Kind::List`] of [`SKIP_STEPS`], in whole seconds with their sign
//!   (`-10`, `10`; back is negative), from the longest back to the longest on; `-10` and `10`
//!   on by default. Each press goes to the next longer step that is on; past the longest, each
//!   adds it once more. None on in a direction: that key does nothing.
//! - `player.skip_delay`: how long after the last press the seek is made, in milliseconds: a
//!   [`Kind::Number`], 0 to 3000 by 250, 750 by default; 0: each press seeks at once.
//!
//! # The box's
//!
//! - `interface.time_zone`: the box's time zone, [`TextRule::TimeZone`]: empty (the default)
//!   for automatic (looked up from where the box is), else a zone's name (`Europe/Paris`).
//!   Its suggestions are the empty name first, then the system's zones, sorted. Applies at
//!   once ([`Applies::Now`]): the core checks the system has the zone, keeps it where the
//!   box's time-zone service reads it and asks that service to set it, at every set or
//!   reset (the zone shown, picked again, is applied again); a name its rule doesn't take
//!   or a zone the system lacks is refused [`Refusal::Invalid`], a choice the core can't
//!   keep (its file can't be written) [`Refusal::Failed`]. Clocks follow within about
//!   20 s. At start the setting shows the choice the box has (the service's file): a zone
//!   named there that the system has, else automatic.
//! - `network.wait_at_boot`: whether the box waits for the network at start (up to 10 s)
//!   before the network shares are mounted, a [`Kind::Switch`], on by default. Applies at the
//!   box's next start ([`Applies::NextStart`]): the core keeps it in a marker file the box's
//!   own unit reads at boot, at every set or reset (the value shown, picked again, is written
//!   again); a marker the core can't write or remove is refused [`Refusal::Failed`] and the
//!   setting stays as it was. At start the setting shows what the marker says.
//! - `power.suspend_with_cec`: whether the box sleeps when the TV is switched off
//!   ([`crate::power`], "Sleep"), a [`Kind::Switch`], on by default, applied at once (a sleep
//!   about to come is called off). Where the kernel can't suspend the box to memory it is off
//!   and [`Lock::ReadOnly`], and a set is refused [`Refusal::ReadOnly`]: a UI shows it as not
//!   available.
//!
//! # A UI's memory
//!
//! - `ui.sort.films`, `ui.sort.shows`: the order a UI's full list of films, of shows, was
//!   last shown in, kept across restarts for the UI and read by nothing else; on no settings
//!   page. A number, 0 to 255 (0 by default): its low three bits the order's place in
//!   [`crate::library::Sort`] (Title 0, Year 1, DateAdded 2, Rating 3, Runtime 4), and from
//!   bit 3 up one bit an order (in the same places), set when that order is shown reversed
//!   from the core's own direction.
//!
//! # Set up
//!
//! - `setup.done`: whether the box is set up, a [`Kind::Switch`], off on a new box; on no
//!   settings page ([`is_memory`]). A UI shows its first-boot wizard while it is off; the
//!   setup's requests (`crate::setup`) switch it.
//!
//! # Up next
//!
//! (docs/decisions/0022-up-next-and-skip-intro.md) Both a [`Kind::Switch`], on by default, from
//! the next file on:
//! - `player.up_next`: an episode's end offers the next one, and plays it.
//! - `player.skip_intro`: a button skips an episode's title sequence, where it is known.
//!
//! # The library's
//!
//! (docs/decisions/0013-the-library.md) All apply at once:
//! - `library.tmdb_key`, `library.mdblist_key`: the services' keys, [`Kind::Secret`]. A UI never
//!   gets a key back: its value is [`Value::Secret`] (set or not, and its last 4 characters
//!   when it is long enough to spare them). A UI sets one with [`SettingsRequest::Set`] and
//!   [`Value::Text`] (the key; empty for none, which also hides the image's); `Reset` goes back
//!   to the image's key, if it carries one. A UI shows a key masked, and never logs it.
//! - `library.opensubtitles_key`: OpenSubtitles.com's app key, which searching for subtitles
//!   online needs ([`crate::subtitles`]; docs/decisions/0021-subtitles-found-online.md), a
//!   [`Kind::Secret`] as those are.
//! - `library.opensubtitles_user`, `library.opensubtitles_password`: an account with it,
//!   optional, both or neither: it raises how many subtitles a day it gives. The name is a
//!   text ([`TextRule::Plain`], empty for none); the password a [`Kind::Secret`] whose
//!   [`Value::Secret`] never has its last characters: any text without control characters or a
//!   space at either end, at most 200 characters.
//! - `library.language`: TMDB's language for titles, overviews and pictures
//!   ([`TextRule::Locale`], `en-US` by default).
//! - `library.adult`: TMDB's adult titles in its answers (off by default).
//! - `library.backdrop_size`: the size backdrops are fetched at, a [`Kind::Choice`] of
//!   `720p`, `1080p` (the default), `4k` (1280, 1920 and 3840 pixels wide) and `original` (the
//!   file as it was uploaded to TMDB: 1280 to 3840 wide). A change fetches every title's
//!   backdrop again at the new size, in the background.
//! - `library.picture_cache_mb`: the picture cache's size ([`Unit::Megabytes`], 2048 by
//!   default).
//! - `explore.top_rated_by`: the score Explore's "Top rated" lists are ordered by, a
//!   [`Kind::Choice`] of `imdb` (the default), `rt_critics` and `rt_audience`
//!   ([`crate::library::RatingSource`]). A change says every "Top rated" list changed
//!   (`LibraryEvent::ExploreChanged`), each fetched again in the new order when asked.
//! - `explore.region`: the country whose streaming services, rentals and shops Explore's
//!   lists are what is available in, [`TextRule::Region`]: empty (the default) for
//!   automatic: the country of `library.language` (`ja-JP`: JP), else the country of the
//!   box's time zone, else `US`. Its suggestions are the empty one first, then the countries
//!   of the library's languages.
//! - `explore.english_only`: Explore's lists hold only titles first made in English, a
//!   [`Kind::Switch`], on by default (films and shows alike; search is not filtered).
//!   A change of either says every Explore list changed (`LibraryEvent::ExploreChanged`),
//!   each fetched again when asked.
//!
//! # Requests
//!
//! (docs/decisions/0015-requests-to-radarr-and-sonarr.md) The user's own Radarr (films) and
//! Sonarr (shows), which a title not in the library is asked of
//! (`LibraryRequest::RequestTitle`). All apply at once; nothing to suggest.
//! - `radarr.url`, `sonarr.url`: where each answers, [`TextRule::ArrUrl`]
//!   (`http://192.0.2.10:7878`, `https://media.example.test/sonarr`); empty (the default):
//!   off. A UI shows it to the user as kept, and never logs it.
//! - `radarr.api_key`, `sonarr.api_key`: each one's API key (its Settings, General), a
//!   [`Kind::Secret`] as the library's keys are. A key belongs to its server: when the URL
//!   moves to another scheme, host or port, or is cleared, the core clears the key (a
//!   [`SettingsEvent::Changed`] says so), and the user gives it again; a kept key is never
//!   sent to a new host. A key given while no URL is set waits for the next one.
//! - `radarr.quality_profile`, `sonarr.quality_profile`: the quality profile a title is added
//!   with, by its name as the instance shows it ([`TextRule::Plain`], any case); empty (the
//!   default): the instance's first.
//! - `radarr.root_folder`, `sonarr.root_folder`: the root folder a title is added under, by
//!   its path as the instance shows it ([`TextRule::Plain`]); empty (the default): the
//!   instance's first.
//! - `radarr.search_on_add`, `sonarr.search_on_add`: the instance starts searching for the
//!   title as it is added, a [`Kind::Switch`], on by default; off, it is only added (and
//!   monitored).
//!
//! Whether each answers with its URL and key: `LibraryRequest::ArrStatus`. The profiles and
//! folders an instance offers, for a pick list when the user edits one of those two settings:
//! `LibraryRequest::ArrChoices` (the setting still takes the name or path chosen).

use crate::display::{Mode, UiModeOutcome};

/// The settings' fake, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// A setting's stable key: the name the store keeps it under (`audio.dts`,
/// `player.subtitles`). Keys don't change between versions; a UI may know some (to place them,
/// or to pin a value) and still show any other.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SettingKey(String);

impl SettingKey {
    pub fn new(key: impl Into<String>) -> SettingKey {
        SettingKey(key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SettingKey {
    fn from(key: &str) -> SettingKey {
        SettingKey::new(key)
    }
}

/// An Auto group: settings that follow what the TV (or the sound system) says while its Auto
/// switch is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AutoGroup {
    /// The display: the UI mode, the modes allowed, HDR output, matching the video.
    Video,
    /// The audio formats passed through, and the sink's channels.
    Audio,
}

impl AutoGroup {
    pub const ALL: [AutoGroup; 2] = [AutoGroup::Video, AutoGroup::Audio];
}

/// A number's unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unit {
    Milliseconds,
    /// A share in percent, 0 to 100 (a UI's look: `ui.glass_frost`).
    Percent,
    /// Megabytes (2^20 bytes; the picture cache's size).
    Megabytes,
    /// Whole seconds (how long the hero stays: `interface.hero_seconds`).
    Seconds,
}

/// What a text setting takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextRule {
    /// Languages, earliest first, separated by commas: ISO 639-2 codes (`deu` or `ger`) or
    /// ISO 639-1 (`de`), any case; `any` (or nothing) for no preference. The core keeps the
    /// ISO 639-2/T form (`spa,eng`) and shows the value so.
    Languages,
    /// A language as TMDB takes it: ISO 639-1, with an ISO 3166-1 region or not (`en-US`,
    /// `fr`), any case; kept and shown in its canonical case (`en-US`).
    Locale,
    /// A time zone's name as the system has it (`Europe/Paris`, `UTC`): at most 64 of
    /// `A-Z a-z 0-9 _ + - /`, no leading or trailing `/`, no empty part; empty for automatic.
    /// Kept trimmed.
    TimeZone,
    /// A country as ISO 3166-1 has it, two letters (`JP`), any case; kept and shown in upper
    /// case. Empty for automatic.
    Region,
    /// Where a Radarr or a Sonarr answers: empty for off, else `http://` or `https://`, a
    /// host (a DNS name, an IPv4 address, or an IPv6 one in brackets), an optional `:port`
    /// and an optional base path (`/radarr`: segments of `A-Z a-z 0-9 - . _ ~`); no user name
    /// or password, query or fragment, no space; at most 200 characters, all ASCII. Kept as
    /// typed less a trailing `/` (the scheme in lower case).
    ArrUrl,
    /// Plain text: at most 200 characters, no control or format character; kept trimmed.
    /// Empty for the default the setting names.
    Plain,
}

/// What a setting is, and what it can take now (the options of a mode choice come from the
/// TV, so they change with it).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// On or off ([`Value::Switch`]).
    Switch,
    /// One of `options`, as the store writes them, in the order to offer them
    /// ([`Value::Choice`]). The value may be none of them (a mode the TV connected doesn't
    /// list, or none at all: empty).
    Choice { options: Vec<String> },
    /// A whole number from `min` to `max`, by `step` ([`Value::Number`]).
    Number {
        min: i64,
        max: i64,
        step: i64,
        unit: Unit,
    },
    /// Text by its rule ([`Value::Text`]); `suggestions` are values to offer, as the store
    /// writes them (a UI without text entry offers these as a choice).
    Text {
        rule: TextRule,
        suggestions: Vec<String>,
    },
    /// A switch for each of `items`, as the store writes them ([`Value::List`]): the display
    /// modes allowed, one for each progressive mode the TV lists; the skips' steps
    /// ([`SKIP_STEPS`]).
    List { items: Vec<String> },
    /// Read from the TV: nothing to set ([`Value::Info`]).
    Info,
    /// A key a UI may set but never read ([`Value::Secret`]; set with [`Value::Text`]: the
    /// module's comment, "The library's").
    Secret,
}

/// The steps `player.skip_steps` offers, in seconds as its items are written: 5 s to an hour,
/// back and on.
pub const SKIP_STEPS: [&str; 26] = [
    "-3600", "-1800", "-900", "-600", "-300", "-180", "-120", "-60", "-45", "-30", "-15", "-10",
    "-5", "5", "10", "15", "30", "45", "60", "120", "180", "300", "600", "900", "1800", "3600",
];
/// Those of [`SKIP_STEPS`] on by default.
pub const SKIP_STEPS_ON: [&str; 2] = ["-10", "10"];

/// One of a list's items, switched on or off.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ListItem {
    pub item: String,
    pub on: bool,
}

/// A setting's value, of its kind.
///
/// Its `Debug` never shows a text's characters, nor a key's last 4: a key is set as
/// [`Value::Text`], and a value doesn't know its setting's kind, so no text is printed (`Text(<5
/// characters>)`), and a log line or a panic's message built from a value, a request or an
/// event can't carry a key.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Value {
    Switch(bool),
    /// The stored text; empty for none (a mode choice with nothing detected and nothing set:
    /// the TV's own).
    Choice(String),
    Number(i64),
    Text(String),
    /// Every item, in the list's order. To change one, send them all with that one changed:
    /// items not given keep their state.
    List(Vec<ListItem>),
    /// What the TV said (the most channels its audio lists, 0 for no audio block); none when
    /// nothing was ever detected.
    Info(Option<i64>),
    /// A key as a UI sees it: whether one is set, and its last 4 characters (empty when it
    /// isn't set or is shorter than 12: a short key isn't given away so).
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

/// Whether a setting can be changed now, and if not why.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Lock {
    /// It can be changed.
    Open,
    /// Its Auto group's switch is on: the value is the detected one.
    Auto,
    /// Fixed by configuration: a `TERN_*` variable set for the program (a test's override)
    /// gives it, with this value as set.
    Fixed { variable: String, value: String },
    /// Information read from the TV; or, for a switch, something this box can't do
    /// (`power.suspend_with_cec` where the kernel can't suspend it), which is off.
    ReadOnly,
}

/// When a change takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Applies {
    /// At once (the UI mode; a UI's look, which a UI follows from [`SettingsEvent::Changed`]).
    Now,
    /// From the next file played.
    NextFile,
    /// When the program starts again (`network.wait_at_boot`: when the box does).
    NextStart,
}

/// One of the core's settings, as it is now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Setting {
    pub key: SettingKey,
    pub kind: Kind,
    /// The Auto group it is a member of.
    pub group: Option<AutoGroup>,
    pub value: Value,
    /// A member's value as Auto has it: what the TV said (this run's, else the last one's),
    /// else the core's default. Equal to `value` while the group's Auto is on, unless the
    /// member is fixed by configuration ([`Lock::Fixed`], which wins: `value` is then the
    /// variable's); none outside the Auto groups.
    pub auto: Option<Value>,
    pub lock: Lock,
    /// When a change takes effect; none for information.
    pub applies: Option<Applies>,
}

/// An Auto group's switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GroupState {
    pub group: AutoGroup,
    /// On: the group's members follow the detection.
    pub auto: bool,
}

/// Where the Auto groups' detected values come from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Detection {
    /// A TV connected in this run; `sink` is its name from its EDID (empty when it has none).
    Live { sink: String },
    /// No TV now: the last one detected, in an earlier run or before it went.
    Cached { sink: String },
    /// Nothing ever: the core's defaults.
    Nothing,
}

/// The settings as they are now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Snapshot {
    /// Every setting, in the core's order (each Auto group's members together).
    pub settings: Vec<Setting>,
    /// The Auto groups' switches.
    pub groups: Vec<GroupState>,
    pub detection: Detection,
    /// The UI mode the settings ask the display for; none while the Video group's Auto is on
    /// (Auto's mode: the TV's best up to 1080p60).
    pub ui_mode: Option<Mode>,
    /// What the display last made of it; none before its first answer.
    pub ui_mode_outcome: Option<UiModeOutcome>,
}

/// Whether `key` is a UI's own memory ("A UI's memory", above) or `setup.done` (whether the
/// box is set up: `crate::setup`): kept by the core, on no settings page.
pub fn is_memory(key: &str) -> bool {
    key.starts_with("ui.sort.") || key == crate::setup::SETUP_DONE
}

impl Snapshot {
    /// The settings a page shows: all but a UI's memory ([`is_memory`]).
    #[must_use]
    pub fn pages(mut self) -> Snapshot {
        self.settings.retain(|s| !is_memory(s.key.as_str()));
        self
    }

    /// The setting under `key`.
    pub fn get(&self, key: &str) -> Option<&Setting> {
        self.settings.iter().find(|s| s.key.as_str() == key)
    }

    /// Whether `group`'s Auto is on (a group the snapshot lacks: on, the core's default).
    pub fn auto(&self, group: AutoGroup) -> bool {
        self.groups
            .iter()
            .find(|g| g.group == group)
            .is_none_or(|g| g.auto)
    }
}

/// A settings request's id, minted by the UI (a new one each time: a counter will do); the
/// core answers under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SettingsId(pub u64);

/// What a UI asks of the settings. Each is answered once, under its id (the module's
/// comment).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SettingsRequest {
    /// Give the setting this value (of its kind).
    Set {
        id: SettingsId,
        key: SettingKey,
        value: Value,
    },
    /// Switch an Auto group on or off. Off keeps the values its members show, as the
    /// user's; on drops them, and the detection governs again.
    Auto {
        id: SettingsId,
        group: AutoGroup,
        on: bool,
    },
    /// Back to the default: the user's value dropped, so the image's default, else the
    /// core's (for a member of a group whose Auto is off: the detected value).
    Reset { id: SettingsId, key: SettingKey },
}

impl SettingsRequest {
    pub fn id(&self) -> SettingsId {
        match self {
            SettingsRequest::Set { id, .. }
            | SettingsRequest::Auto { id, .. }
            | SettingsRequest::Reset { id, .. } => *id,
        }
    }
}

/// Why a request was refused.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// No setting has this key (an Auto group's switch is not a setting: see
    /// [`SettingsRequest::Auto`]).
    UnknownKey,
    /// A value of another kind than the setting's.
    WrongKind,
    /// A number outside the setting's range.
    OutOfRange { min: i64, max: i64 },
    /// A choice's value that isn't one of its options, or a list's item it doesn't have.
    NotAnOption,
    /// A text its rule doesn't take.
    Invalid,
    /// The change was valid but could not be applied (a file could not be written).
    Failed,
    /// Fixed by configuration (a `TERN_*` variable): it can't be changed while that is set.
    Fixed { variable: String },
    /// Its Auto group's switch is on: switch it off first.
    Auto { group: AutoGroup },
    /// Nothing to set: information, or a switch for something this box can't do
    /// ([`Lock::ReadOnly`]).
    ReadOnly,
    /// The core never saw the request: [`crate::ui::REQUESTS`] of the UI's requests were
    /// waiting for it already (more asked at once than it takes between two passes, or a loop
    /// that isn't taking them), and the link refused it. Nothing was done; ask again
    /// ([`crate::playback::Refusal::Backlog`]).
    Backlog,
}

/// What changed between two snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// A setting's value.
    Value(SettingKey),
    /// Whether a setting can be changed (its lock).
    Lock(SettingKey),
    /// What a setting can take (a mode choice's options, the modes listed), or the setting
    /// itself appeared or went.
    Options(SettingKey),
    /// An Auto group's switch.
    Auto(AutoGroup),
    /// The detection: where the detected values come from, or what they are.
    Detection,
    /// The UI mode asked for, or the display's answer about it.
    UiMode,
}

/// What the core tells a UI about the settings.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SettingsEvent {
    /// The settings changed: by the request `by`, or by the core itself (`None`: a TV
    /// connected or gone, the display's answer). `settings` is the whole snapshot now;
    /// `changes` what differs from the one before.
    Changed {
        by: Option<SettingsId>,
        changes: Vec<Change>,
        settings: Snapshot,
    },
    /// The request changed nothing: the setting already was so.
    Unchanged { id: SettingsId },
    /// The request was refused, and why; nothing changed.
    Refused { id: SettingsId, refusal: Refusal },
}

/// What differs from `before` to `after`, in a fixed order: the Auto groups, then each
/// setting in `after`'s order (then any that went), then the detection, then the UI mode.
/// Empty when they are equal.
pub fn changes(before: &Snapshot, after: &Snapshot) -> Vec<Change> {
    let mut out = Vec::new();
    for g in &after.groups {
        if before.auto(g.group) != g.auto {
            out.push(Change::Auto(g.group));
        }
    }
    let mut detected = before.detection != after.detection;
    for s in &after.settings {
        let Some(old) = before.get(s.key.as_str()) else {
            out.push(Change::Options(s.key.clone()));
            continue;
        };
        if old.kind != s.kind || old.group != s.group || old.applies != s.applies {
            out.push(Change::Options(s.key.clone()));
        }
        if old.value != s.value {
            out.push(Change::Value(s.key.clone()));
        }
        if old.lock != s.lock {
            out.push(Change::Lock(s.key.clone()));
        }
        detected |= old.auto != s.auto;
    }
    for s in &before.settings {
        if after.get(s.key.as_str()).is_none() {
            out.push(Change::Options(s.key.clone()));
        }
    }
    if detected {
        out.push(Change::Detection);
    }
    if before.ui_mode != after.ui_mode || before.ui_mode_outcome != after.ui_mode_outcome {
        out.push(Change::UiMode);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn switch(key: &str, on: bool, lock: Lock) -> Setting {
        Setting {
            key: key.into(),
            kind: Kind::Switch,
            group: Some(AutoGroup::Audio),
            value: Value::Switch(on),
            auto: Some(Value::Switch(on)),
            lock,
            applies: Some(Applies::NextFile),
        }
    }

    fn snapshot(settings: Vec<Setting>, audio_auto: bool) -> Snapshot {
        Snapshot {
            settings,
            groups: vec![
                GroupState {
                    group: AutoGroup::Video,
                    auto: true,
                },
                GroupState {
                    group: AutoGroup::Audio,
                    auto: audio_auto,
                },
            ],
            detection: Detection::Nothing,
            ui_mode: None,
            ui_mode_outcome: None,
        }
    }

    #[test]
    fn a_snapshot_finds_settings_by_key_and_groups_by_name() {
        let s = snapshot(vec![switch("audio.dts", false, Lock::Auto)], false);
        assert_eq!(
            s.get("audio.dts").map(|s| &s.value),
            Some(&Value::Switch(false))
        );
        assert!(s.get("audio.ac3").is_none());
        assert!(s.auto(AutoGroup::Video) && !s.auto(AutoGroup::Audio));
        let none = Snapshot {
            groups: Vec::new(),
            ..s.clone()
        };
        assert!(none.auto(AutoGroup::Audio), "the core's default");
        let r = SettingsRequest::Reset {
            id: SettingsId(4),
            key: "audio.dts".into(),
        };
        assert_eq!(r.id(), SettingsId(4));
    }

    /// No `Debug` of a value, a request or an event shows a key: neither one being set (a
    /// text) nor the last 4 characters a UI may show.
    #[test]
    fn debug_never_shows_a_key() {
        let key = "Bearer eyJhbGciOiJIUzI1NiJ9.invented-test-token";
        let set = SettingsRequest::Set {
            id: SettingsId(7),
            key: "library.tmdb_key".into(),
            value: Value::Text(key.into()),
        };
        let shown = Value::Secret {
            set: true,
            last4: "oken".into(),
        };
        let setting = Setting {
            key: "library.tmdb_key".into(),
            kind: Kind::Secret,
            group: None,
            value: shown.clone(),
            auto: None,
            lock: Lock::Open,
            applies: Some(Applies::Now),
        };
        for text in [
            format!("{set:?}"),
            format!("{set:#?}"),
            format!("{:?}", Value::Text(key.into())),
            format!("{shown:?}"),
            format!("{setting:?}"),
        ] {
            for part in ["Bearer", "eyJ", "invented", "token", "oken"] {
                assert!(!text.contains(part), "{part} in a Debug");
            }
        }
        assert_eq!(
            format!("{set:?}"),
            "Set { id: SettingsId(7), key: SettingKey(\"library.tmdb_key\"), \
             value: Text(<47 characters>) }"
        );
        assert_eq!(format!("{shown:?}"), "Secret { set: true, .. }");
        // the other kinds as derived
        assert_eq!(format!("{:?}", Value::Number(-3)), "Number(-3)");
        assert_eq!(
            format!("{:?}", Value::Choice("forced".into())),
            "Choice(\"forced\")"
        );
    }

    /// Changes come in a fixed order and name exactly what differs.
    #[test]
    fn changes_name_what_differs_in_order() {
        let before = snapshot(
            vec![
                switch("audio.ac3", true, Lock::Auto),
                switch("audio.dts", false, Lock::Auto),
            ],
            true,
        );
        assert!(changes(&before, &before).is_empty());
        // Auto off: both unlocked; DTS on by hand
        let mut after = snapshot(
            vec![
                switch("audio.ac3", true, Lock::Open),
                switch("audio.dts", true, Lock::Open),
            ],
            false,
        );
        after.settings[1].auto = Some(Value::Switch(false));
        assert_eq!(
            changes(&before, &after),
            [
                Change::Auto(AutoGroup::Audio),
                Change::Lock("audio.ac3".into()),
                Change::Value("audio.dts".into()),
                Change::Lock("audio.dts".into()),
            ]
        );
        // a TV: the detection and what Auto gives
        let mut tv = before.clone();
        tv.detection = Detection::Live {
            sink: "Example TV".into(),
        };
        assert_eq!(changes(&before, &tv), [Change::Detection]);
        let mut auto = before.clone();
        auto.settings[0].auto = Some(Value::Switch(false));
        assert_eq!(changes(&before, &auto), [Change::Detection]);
        // the display's answer, and a setting's options
        let mut ui = before.clone();
        ui.ui_mode_outcome = Some(UiModeOutcome::Auto);
        assert_eq!(changes(&before, &ui), [Change::UiMode]);
        let mut options = before.clone();
        options.settings[0].kind = Kind::Choice {
            options: vec!["a".into()],
        };
        assert_eq!(
            changes(&before, &options),
            [Change::Options("audio.ac3".into())]
        );
        // a setting that appears or goes
        let mut fewer = before.clone();
        fewer.settings.pop();
        assert_eq!(
            changes(&before, &fewer),
            [Change::Options("audio.dts".into())]
        );
        assert_eq!(
            changes(&fewer, &before),
            [Change::Options("audio.dts".into())]
        );
    }
}
