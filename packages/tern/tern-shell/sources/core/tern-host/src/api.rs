// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The core's side of the boundary (`tern_api`): the core's own types turned into the API's,
//! and the API's into the core's. `tern-api` depends on nothing of the core's, so this is the
//! one place the two meet. Every match is on the core's enums without a wildcard, so a new
//! key, kind or failure in the core fails this crate's build until the API has it too. The
//! tests take every core value from one table per type, which makes both their list and a
//! wildcard-free match of it: a value the core adds stops the tests' build until it has a
//! row, and the row's values are then converted and checked.
//!
//! Clippy holds it: no catch-all arm over any enum in this module, the core's or the API's
//! (`wildcard_enum_match_arm`, forbidden here, so no `allow` below can undo it;
//! core/tern-core/tests/layering.rs fails the tests without this line).
#![forbid(clippy::wildcard_enum_match_arm)]

pub(crate) mod library;

use std::path::{Path, PathBuf};

use tern_api::CoreEvent;
use tern_api::browse::{self as api_browse, BrowseEvent, EntryKind, ListId};
use tern_api::display as api_display;
use tern_api::input::{InputEvent, Key as ApiKey, KeyState as ApiKeyState};
use tern_api::playback::status as api_status;
use tern_api::playback::tracks as api_tracks;
use tern_api::playback::{self as api_playback, ChapterStep as ApiChapterStep};
use tern_api::settings as api_settings;
use tern_api::tv::TvEvent;
use tern_core::audio;
use tern_core::browse;
use tern_core::chapters::{self, ChapterStep};
use tern_core::colour;
use tern_core::event::Event;
use tern_core::hdr;
use tern_core::iec61937::Codec;
use tern_core::key::{Key, KeyState};
use tern_core::language;
use tern_core::mode::ModeMatch;
use tern_core::mode::{ModeKey, UiModeOutcome};
use tern_core::pcm;
use tern_core::prefs;
use tern_core::status;
use tern_core::subtitle;

/// An input event: a key, or what the TV did; none for a digit key above 9, which the input
/// never sends and the API can't hold.
pub(crate) fn event(e: &Event) -> Option<CoreEvent> {
    Some(match *e {
        Event::Key { key: k, state } => InputEvent::key(key(k)?, key_state(state)).into(),
        Event::TvStandby => TvEvent::Standby.into(),
        Event::TvOn => TvEvent::On.into(),
        Event::SourceSelected => TvEvent::SourceSelected.into(),
        Event::SourceLost => TvEvent::SourceLost.into(),
    })
}

/// The key in the API's terms; none for a digit above 9.
pub(crate) fn key(k: Key) -> Option<ApiKey> {
    Some(match k {
        Key::Up => ApiKey::Up,
        Key::Down => ApiKey::Down,
        Key::Left => ApiKey::Left,
        Key::Right => ApiKey::Right,
        Key::Select => ApiKey::Select,
        Key::Back => ApiKey::Back,
        Key::Play => ApiKey::Play,
        Key::Pause => ApiKey::Pause,
        Key::PlayPause => ApiKey::PlayPause,
        Key::Stop => ApiKey::Stop,
        Key::FastForward => ApiKey::FastForward,
        Key::Rewind => ApiKey::Rewind,
        Key::SkipForward => ApiKey::SkipForward,
        Key::SkipBackward => ApiKey::SkipBackward,
        Key::Number(n) => return ApiKey::number(n),
        Key::Red => ApiKey::Red,
        Key::Green => ApiKey::Green,
        Key::Yellow => ApiKey::Yellow,
        Key::Blue => ApiKey::Blue,
        Key::ChannelUp => ApiKey::ChannelUp,
        Key::ChannelDown => ApiKey::ChannelDown,
        Key::PageUp => ApiKey::PageUp,
        Key::PageDown => ApiKey::PageDown,
        Key::Menu => ApiKey::Menu,
        Key::Info => ApiKey::Info,
        Key::Subtitle => ApiKey::Subtitle,
        Key::Audio => ApiKey::Audio,
        Key::Exit => ApiKey::Exit,
        Key::Power => ApiKey::Power,
    })
}

fn key_state(s: KeyState) -> ApiKeyState {
    match s {
        KeyState::Pressed => ApiKeyState::Pressed,
        KeyState::Repeated => ApiKeyState::Repeated,
        KeyState::Released => ApiKeyState::Released,
    }
}

pub(crate) fn chapter_step(s: ApiChapterStep) -> ChapterStep {
    match s {
        ApiChapterStep::Next => ChapterStep::Next,
        ApiChapterStep::Previous => ChapterStep::Previous,
    }
}

pub(crate) fn root(r: &browse::Root) -> api_browse::Root {
    api_browse::Root {
        kind: match r.kind {
            browse::RootKind::Shares => api_browse::RootKind::Shares,
            browse::RootKind::Videos => api_browse::RootKind::Videos,
            browse::RootKind::Usb => api_browse::RootKind::Usb,
        },
        path: r.path.clone(),
    }
}

/// `dir`'s listing as a UI gets it, one event for each request it answers (`ids`): each
/// entry's path made of the name's bytes, cut as the core cut it (`browse::MAX_ENTRIES`, the
/// API's bound too), or the failure. Turned once, taking the core's entries by value.
pub(crate) fn listed(ids: &[ListId], dir: PathBuf, listing: browse::Listing) -> Vec<CoreEvent> {
    let listing = match listing {
        Ok(listed) => {
            let entries = listed.entries.into_iter().map(|e| entry(&dir, e)).collect();
            Ok(api_browse::Listing::new(entries, listed.truncated))
        }
        Err(e) => Err(list_error(e)),
    };
    let Some((&last, rest)) = ids.split_last() else {
        return Vec::new();
    };
    let mut out: Vec<CoreEvent> = rest
        .iter()
        .map(|&id| {
            let (dir, listing) = (dir.clone(), listing.clone());
            BrowseEvent::Listed { id, dir, listing }.into()
        })
        .collect();
    out.push(
        BrowseEvent::Listed {
            id: last,
            dir,
            listing,
        }
        .into(),
    );
    out
}

/// An entry in the API's terms: its path the folder's and the name's bytes; its name the
/// core's (the same lossy form as `api_browse::Entry::new` makes).
fn entry(dir: &Path, e: browse::Entry) -> api_browse::Entry {
    let kind = if e.is_dir {
        EntryKind::Folder
    } else {
        EntryKind::Video
    };
    api_browse::Entry {
        path: dir.join(&e.file_name),
        name: e.name,
        kind,
    }
}

pub(crate) fn list_error(e: browse::ListError) -> api_browse::ListError {
    use api_browse::ListErrorKind as Api;
    use browse::ListErrorKind as Core;
    let place = match e.place {
        browse::Place::Local => api_browse::Place::Local,
        browse::Place::Shares => api_browse::Place::Shares,
        browse::Place::Share => api_browse::Place::Share,
        browse::Place::InShare => api_browse::Place::InShare,
    };
    let kind = match e.kind {
        Core::NoShares => Api::NoShares,
        Core::NotFound => Api::NotFound,
        Core::NotMounted => Api::NotMounted,
        Core::Unreachable { errno } => Api::Unreachable { errno },
        Core::Permission { errno } => Api::Permission { errno },
        Core::NotADirectory => Api::NotADirectory,
        Core::Other { errno } => Api::Other { errno },
        Core::TimedOut { after } => Api::TimedOut { after },
        Core::StillWaiting => Api::StillWaiting,
        Core::Busy { waiting } => Api::Busy { waiting },
        Core::NoThread { errno } => Api::NoThread { errno },
    };
    api_browse::ListError { place, kind }
}

// --- the settings ---

pub(crate) fn mode(k: ModeKey) -> api_display::Mode {
    api_display::Mode {
        width: k.width,
        height: k.height,
        millihertz: k.millihertz,
    }
}

pub(crate) fn ui_mode_outcome(o: UiModeOutcome) -> api_display::UiModeOutcome {
    use api_display::UiModeOutcome as Api;
    match o {
        UiModeOutcome::Auto => Api::Auto,
        UiModeOutcome::Applied(k) => Api::Applied(mode(k)),
        UiModeOutcome::NotOffered { wanted, used } => Api::NotOffered {
            wanted: mode(wanted),
            used: used.map(mode),
        },
        UiModeOutcome::Refused { wanted, kept } => Api::Refused {
            wanted: mode(wanted),
            kept: kept.map(mode),
        },
    }
}

pub(crate) fn auto_group(g: prefs::Group) -> api_settings::AutoGroup {
    match g {
        prefs::Group::Video => api_settings::AutoGroup::Video,
        prefs::Group::Audio => api_settings::AutoGroup::Audio,
    }
}

pub(crate) fn group(g: api_settings::AutoGroup) -> prefs::Group {
    match g {
        api_settings::AutoGroup::Video => prefs::Group::Video,
        api_settings::AutoGroup::Audio => prefs::Group::Audio,
    }
}

fn kind(k: prefs::Kind) -> api_settings::Kind {
    use api_settings::Kind as Api;
    match k {
        prefs::Kind::Switch => Api::Switch,
        prefs::Kind::Choice { options } => Api::Choice { options },
        prefs::Kind::Number {
            min,
            max,
            step,
            unit,
        } => Api::Number {
            min,
            max,
            step,
            unit: match unit {
                prefs::Unit::Milliseconds => api_settings::Unit::Milliseconds,
                prefs::Unit::Percent => api_settings::Unit::Percent,
                prefs::Unit::Megabytes => api_settings::Unit::Megabytes,
                prefs::Unit::Seconds => api_settings::Unit::Seconds,
            },
        },
        prefs::Kind::Text { rule, suggestions } => Api::Text {
            rule: match rule {
                prefs::TextRule::Languages => api_settings::TextRule::Languages,
                prefs::TextRule::Locale => api_settings::TextRule::Locale,
                prefs::TextRule::TimeZone => api_settings::TextRule::TimeZone,
                prefs::TextRule::Region => api_settings::TextRule::Region,
                prefs::TextRule::ArrUrl => api_settings::TextRule::ArrUrl,
                prefs::TextRule::Plain => api_settings::TextRule::Plain,
            },
            suggestions,
        },
        prefs::Kind::List { items } => Api::List { items },
        prefs::Kind::Info => Api::Info,
        prefs::Kind::Secret => Api::Secret,
    }
}

pub(crate) fn value(v: prefs::Value) -> api_settings::Value {
    use api_settings::Value as Api;
    match v {
        prefs::Value::Switch(on) => Api::Switch(on),
        prefs::Value::Choice(c) => Api::Choice(c),
        prefs::Value::Number(n) => Api::Number(n),
        prefs::Value::Text(t) => Api::Text(t),
        prefs::Value::List(items) => Api::List(
            items
                .into_iter()
                .map(|(item, on)| api_settings::ListItem { item, on })
                .collect(),
        ),
        prefs::Value::Info(n) => Api::Info(n),
        prefs::Value::Secret { set, last4 } => Api::Secret { set, last4 },
    }
}

/// A value a UI gives, in the core's terms.
pub(crate) fn core_value(v: &api_settings::Value) -> prefs::Value {
    use api_settings::Value as Api;
    match v {
        Api::Switch(on) => prefs::Value::Switch(*on),
        Api::Choice(c) => prefs::Value::Choice(c.clone()),
        Api::Number(n) => prefs::Value::Number(*n),
        Api::Text(t) => prefs::Value::Text(t.clone()),
        Api::List(items) => {
            prefs::Value::List(items.iter().map(|i| (i.item.clone(), i.on)).collect())
        }
        Api::Info(n) => prefs::Value::Info(*n),
        Api::Secret { set, last4 } => prefs::Value::Secret {
            set: *set,
            last4: last4.clone(),
        },
    }
}

fn lock(l: prefs::Lock) -> api_settings::Lock {
    use api_settings::Lock as Api;
    match l {
        prefs::Lock::Open => Api::Open,
        prefs::Lock::Auto => Api::Auto,
        prefs::Lock::Fixed { variable, value } => Api::Fixed {
            variable: variable.to_string(),
            value,
        },
        prefs::Lock::Info => Api::ReadOnly,
    }
}

fn applies(a: prefs::Applies) -> api_settings::Applies {
    match a {
        prefs::Applies::Now => api_settings::Applies::Now,
        prefs::Applies::NextPlayback => api_settings::Applies::NextFile,
        prefs::Applies::NextStart => api_settings::Applies::NextStart,
    }
}

pub(crate) fn setting(s: prefs::Setting) -> api_settings::Setting {
    api_settings::Setting {
        key: api_settings::SettingKey::new(s.key),
        kind: kind(s.kind),
        group: s.group.map(auto_group),
        value: value(s.value),
        auto: s.auto.map(value),
        lock: lock(s.lock),
        applies: s.applies.map(applies),
    }
}

fn detection(d: prefs::Detection) -> api_settings::Detection {
    use api_settings::Detection as Api;
    match d {
        prefs::Detection::Live(sink) => Api::Live { sink },
        prefs::Detection::Cached(sink) => Api::Cached { sink },
        prefs::Detection::None => Api::Nothing,
    }
}

/// The settings as a UI sees them.
pub(crate) fn snapshot(p: &prefs::Prefs) -> api_settings::Snapshot {
    api_settings::Snapshot {
        settings: p.all().into_iter().map(setting).collect(),
        groups: prefs::Group::ALL
            .iter()
            .map(|&g| api_settings::GroupState {
                group: auto_group(g),
                auto: p.auto(g),
            })
            .collect(),
        detection: detection(p.detection()),
        ui_mode: p.ui_mode().map(mode),
        ui_mode_outcome: p.ui_mode_outcome().map(ui_mode_outcome),
    }
}

pub(crate) fn refusal(r: prefs::Refusal) -> api_settings::Refusal {
    use api_settings::Refusal as Api;
    match r {
        prefs::Refusal::UnknownKey => Api::UnknownKey,
        prefs::Refusal::WrongKind => Api::WrongKind,
        prefs::Refusal::OutOfRange { min, max } => Api::OutOfRange { min, max },
        prefs::Refusal::NotAnOption => Api::NotAnOption,
        prefs::Refusal::Invalid => Api::Invalid,
        prefs::Refusal::Failed => Api::Failed,
        prefs::Refusal::Fixed(variable) => Api::Fixed {
            variable: variable.to_string(),
        },
        prefs::Refusal::Auto(g) => Api::Auto {
            group: auto_group(g),
        },
        prefs::Refusal::ReadOnly => Api::ReadOnly,
    }
}

/// A failure of the player's (or the stand-in's), without its words: what failed and the
/// system's error number.
pub(crate) fn failure(f: &status::Failure) -> api_playback::Failure {
    api_playback::Failure {
        kind: failure_kind(f.kind),
        errno: f.errno,
    }
}

fn failure_kind(k: status::FailureKind) -> api_playback::FailureKind {
    use api_playback::FailureKind as Api;
    use status::FailureKind as K;
    match k {
        K::NotFound => Api::NotFound,
        K::Unreadable => Api::Unreadable,
        K::NotMedia => Api::NotMedia,
        K::NoVideo => Api::NoVideo,
        K::VideoUnsupported => Api::VideoUnsupported,
        K::ModeRefused => Api::ModeRefused,
        K::AudioSink => Api::AudioSink,
        K::Decoder => Api::Decoder,
        K::Display => Api::Display,
        K::Stalled => Api::Stalled,
        K::LeftBehind => Api::LeftBehind,
        K::NoDisplay => Api::NoDisplay,
        K::NoPlayer => Api::NoPlayer,
        K::Internal => Api::Internal,
    }
}

pub(crate) fn fallback(f: status::Fallback) -> api_playback::Fallback {
    use api_playback::Fallback as Api;
    match f {
        status::Fallback::Silent => Api::Silent,
        status::Fallback::Sdr => Api::Sdr,
        status::Fallback::UiMode => Api::UiMode,
    }
}

/// Why the player didn't take a command, as a refusal of the request.
pub(crate) fn dropped(d: status::Dropped) -> api_playback::Refusal {
    match d {
        status::Dropped::Busy => api_playback::Refusal::Busy,
        status::Dropped::Stopped => api_playback::Refusal::NoPlayer,
    }
}

// --- the status and the tracks (step 9) ---

/// A rate the core gives as `(num, den)`.
fn rational((num, den): (u64, u64)) -> Option<api_status::Rational> {
    api_status::Rational::new(num, den)
}

pub(crate) fn dynamic(d: status::Dynamic) -> api_status::Dynamic {
    match d {
        status::Dynamic::Sdr => api_status::Dynamic::Sdr,
        status::Dynamic::Hdr10 => api_status::Dynamic::Hdr10,
        status::Dynamic::Hlg => api_status::Dynamic::Hlg,
    }
}

/// What the file is, from the status once the player has read it (its video known); none
/// before.
pub(crate) fn media(st: &status::PlayerStatus) -> Option<api_status::Media> {
    let v = st.video.as_ref()?;
    Some(api_status::Media {
        duration: (!st.duration.is_zero()).then_some(st.duration),
        video: api_status::VideoStream {
            codec: v.codec.clone(),
            width: v.width,
            height: v.height,
            bit_depth: v.bit_depth,
            frame_rate: rational((u64::from(v.frame_rate.0), u64::from(v.frame_rate.1))),
            dynamic: dynamic(v.dynamic),
            dolby_vision: v
                .dolby_vision
                .map(|(profile, compatibility)| api_status::DolbyVision {
                    profile,
                    compatibility,
                }),
            colour: api_status::VideoColour {
                tagged: colour_tags(v.colour),
                assumed: colour_tags(v.assumed_colour),
            },
        },
        chapters: st
            .chapters
            .iter()
            .map(|c| api_status::Chapter {
                start: c.start,
                title: c.title.clone(),
            })
            .collect(),
        step_without_chapters: st.step_without_chapters,
        audio: st.audio_list.iter().map(audio_track).collect(),
        subtitles: st.subtitle_list.iter().map(subtitle_track).collect(),
    })
}

fn primaries(p: colour::Primaries) -> api_status::Primaries {
    use api_status::Primaries as A;
    use colour::Primaries as C;
    match p {
        C::Unspecified => A::Unspecified,
        C::Bt709 => A::Bt709,
        C::Bt470M => A::Bt470M,
        C::Bt470Bg => A::Bt470Bg,
        C::Smpte170M => A::Smpte170M,
        C::Smpte240M => A::Smpte240M,
        C::Film => A::Film,
        C::Bt2020 => A::Bt2020,
        C::Smpte428 => A::Smpte428,
        C::DciP3 => A::DciP3,
        C::DisplayP3 => A::DisplayP3,
        C::Ebu3213 => A::Ebu3213,
        C::Other(n) => A::Other(n),
    }
}

fn transfer(t: colour::Transfer) -> api_status::Transfer {
    use api_status::Transfer as A;
    use colour::Transfer as C;
    match t {
        C::Unspecified => A::Unspecified,
        C::Bt709 => A::Bt709,
        C::Bt470M => A::Bt470M,
        C::Bt470Bg => A::Bt470Bg,
        C::Smpte170M => A::Smpte170M,
        C::Smpte240M => A::Smpte240M,
        C::Linear => A::Linear,
        C::Log100 => A::Log100,
        C::Log316 => A::Log316,
        C::Iec61966_2_4 => A::Iec61966_2_4,
        C::Bt1361 => A::Bt1361,
        C::Iec61966_2_1 => A::Iec61966_2_1,
        C::Bt2020_10 => A::Bt2020_10,
        C::Bt2020_12 => A::Bt2020_12,
        C::Pq => A::Pq,
        C::Smpte428 => A::Smpte428,
        C::Hlg => A::Hlg,
        C::Other(n) => A::Other(n),
    }
}

fn matrix(m: colour::Matrix) -> api_status::Matrix {
    use api_status::Matrix as A;
    use colour::Matrix as C;
    match m {
        C::Rgb => A::Rgb,
        C::Bt709 => A::Bt709,
        C::Unspecified => A::Unspecified,
        C::Fcc => A::Fcc,
        C::Bt470Bg => A::Bt470Bg,
        C::Smpte170M => A::Smpte170M,
        C::Smpte240M => A::Smpte240M,
        C::YCgCo => A::YCgCo,
        C::Bt2020Ncl => A::Bt2020Ncl,
        C::Bt2020Cl => A::Bt2020Cl,
        C::Smpte2085 => A::Smpte2085,
        C::ChromaDerivedNcl => A::ChromaDerivedNcl,
        C::ChromaDerivedCl => A::ChromaDerivedCl,
        C::ICtCp => A::ICtCp,
        C::Other(n) => A::Other(n),
    }
}

fn colour_range(r: colour::Range) -> api_status::ColourRange {
    match r {
        colour::Range::Unspecified => api_status::ColourRange::Unspecified,
        colour::Range::Limited => api_status::ColourRange::Limited,
        colour::Range::Full => api_status::ColourRange::Full,
    }
}

pub(crate) fn colour_tags(t: colour::ColourTags) -> api_status::ColourTags {
    api_status::ColourTags {
        primaries: primaries(t.primaries),
        transfer: transfer(t.transfer),
        matrix: matrix(t.matrix),
        range: colour_range(t.range),
    }
}

/// A track's id: its stream index.
pub(crate) fn track_id(index: usize) -> api_tracks::TrackId {
    api_tracks::TrackId(u32::try_from(index).unwrap_or(u32::MAX))
}

/// A track id as the player's stream index.
pub(crate) fn stream_index(id: api_tracks::TrackId) -> usize {
    usize::try_from(id.0).unwrap_or(usize::MAX)
}

pub(crate) fn bitstream(c: Codec) -> api_tracks::Bitstream {
    match c {
        Codec::Ac3 => api_tracks::Bitstream::Ac3,
        Codec::Eac3 => api_tracks::Bitstream::Eac3,
        Codec::TrueHd => api_tracks::Bitstream::TrueHd,
        Codec::Dts => api_tracks::Bitstream::Dts,
        Codec::DtsHd { hd_ma: true } => api_tracks::Bitstream::DtsHdMa,
        Codec::DtsHd { hd_ma: false } => api_tracks::Bitstream::DtsHdHra,
    }
}

pub(crate) fn layout(l: pcm::Layout) -> api_tracks::Layout {
    api_tracks::Layout {
        main: l.main,
        lfe: l.lfe,
    }
}

fn downmix(d: pcm::Downmix) -> api_tracks::Downmix {
    api_tracks::Downmix {
        from: layout(d.from),
        to: layout(d.to),
    }
}

fn not_passed(n: audio::NotPassed) -> api_tracks::NotPassed {
    match n {
        audio::NotPassed::AllOff => api_tracks::NotPassed::AllOff,
        audio::NotPassed::FormatOff => api_tracks::NotPassed::FormatOff,
        audio::NotPassed::NoLinkRate => api_tracks::NotPassed::NoLinkRate,
        audio::NotPassed::NotListed => api_tracks::NotPassed::NotListed,
        audio::NotPassed::DriverRefuses { rate, channels } => {
            api_tracks::NotPassed::DriverRefuses { rate, channels }
        }
    }
}

fn pass_refusal(r: audio::PassRefusal) -> api_tracks::PassRefusal {
    api_tracks::PassRefusal {
        why: not_passed(r.why),
        core: r.core.map(not_passed),
    }
}

fn not_decoded(n: audio::NotDecoded) -> api_tracks::NotDecoded {
    match n {
        audio::NotDecoded::NoDecoder => api_tracks::NotDecoded::NoDecoder,
        audio::NotDecoded::NoChannelsOrRate => api_tracks::NotDecoded::NoChannelsOrRate,
        audio::NotDecoded::TooManyChannels { max } => {
            api_tracks::NotDecoded::TooManyChannels { max }
        }
    }
}

pub(crate) fn playable(p: audio::Playable) -> api_tracks::Playable {
    match p {
        audio::Playable::Passthrough { wire, not_whole } => api_tracks::Playable::Passthrough {
            format: bitstream(wire.codec),
            not_whole: not_whole.map(not_passed),
        },
        audio::Playable::Decoded { not_passed } => api_tracks::Playable::Decoded {
            not_passed: not_passed.map(pass_refusal),
        },
        audio::Playable::No {
            not_passed,
            not_decoded: nd,
        } => api_tracks::Playable::No {
            not_passed: not_passed.map(pass_refusal),
            not_decoded: not_decoded(nd),
        },
    }
}

fn audio_track(t: &status::AudioTrackInfo) -> api_tracks::AudioTrack {
    let s = &t.stream;
    api_tracks::AudioTrack {
        id: track_id(s.index),
        codec: s.name.clone(),
        bitstream: s.codec.map(bitstream),
        atmos: s.atmos,
        channels: s.channels,
        layout: (s.channels > 0).then(|| layout(pcm::source_layout_of(&s.layout()))),
        rate: (s.rate > 0).then_some(s.rate),
        language: s.language.clone(),
        language_code: language::canonical(&s.language),
        title: s.title.clone(),
        flags: api_tracks::TrackFlags {
            default: s.default,
            forced: false,
            hearing_impaired: s.hearing_impaired,
            visual_impaired: s.visual_impaired,
            // the core's rule, which its choice passes such tracks over by
            commentary: s.is_commentary(),
            descriptions: s.is_descriptions(),
        },
        playable: playable(t.playable),
    }
}

/// The file's subtitle tracks as the player has them now.
pub(crate) fn subtitle_tracks(st: &status::PlayerStatus) -> Vec<api_tracks::SubtitleTrack> {
    st.subtitle_list.iter().map(subtitle_track).collect()
}

fn subtitle_track(s: &subtitle::SubtitleStream) -> api_tracks::SubtitleTrack {
    api_tracks::SubtitleTrack {
        id: track_id(s.index),
        codec: s.name.clone(),
        pictures: s.bitmap(),
        forced_pictures: s.has_forced_pictures(),
        language: s.language.clone(),
        language_code: language::canonical(&s.language),
        title: s.title.clone(),
        flags: api_tracks::TrackFlags {
            default: s.default,
            forced: s.forced,
            hearing_impaired: s.hearing_impaired,
            visual_impaired: false,
            commentary: false,
            descriptions: false,
        },
        origin: match (s.online, s.external) {
            (true, _) => api_tracks::SubtitleOrigin::Online,
            (false, true) => api_tracks::SubtitleOrigin::Beside,
            (false, false) => api_tracks::SubtitleOrigin::Stream,
        },
        playable: s.decodable,
    }
}

fn threading(t: status::Threading) -> api_status::Threading {
    match t {
        status::Threading::Frame => api_status::Threading::Frame,
        status::Threading::Slice => api_status::Threading::Slice,
        status::Threading::Unknown => api_status::Threading::Unknown,
    }
}

fn conversion(c: status::Conversion) -> api_status::Conversion {
    match c {
        status::Conversion::Copied => api_status::Conversion::Copied,
        status::Conversion::Converted => api_status::Conversion::Converted,
    }
}

pub(crate) fn decoding(d: &status::Decoding) -> api_status::Decoding {
    match d {
        status::Decoding::Hardware => api_status::Decoding::Hardware,
        status::Decoding::Software(s) => {
            api_status::Decoding::Software(api_status::SoftwareDecoding {
                decoder: s.decoder.clone(),
                threads: s.threads,
                threading: threading(s.threading),
                conversion: s.conversion.map(conversion),
                deinterlacing: s.deinterlacing,
            })
        }
    }
}

fn output_mode(m: status::OutputMode) -> api_status::OutputMode {
    api_status::OutputMode {
        width: m.width,
        height: m.height,
        refresh: m.refresh.and_then(rational),
        interlaced: m.interlaced,
    }
}

/// How the mode was chosen: its refresh against the frame rate and its size.
pub(crate) fn mode_match(m: ModeMatch, adjusting: bool) -> api_status::ModeMatch {
    use api_status::{RateMatch as R, SizeMatch as S};
    let (rate, size) = match m {
        ModeMatch::Exact => (R::Exact, S::Ui),
        ModeMatch::Multiple(n) => (R::Multiple(n), S::Ui),
        ModeMatch::OtherSize => (R::Exact, S::Other),
        ModeMatch::OtherSizeMultiple(n) => (R::Multiple(n), S::Other),
        ModeMatch::ContentSize => (R::Exact, S::Content),
        ModeMatch::ContentSizeMultiple(n) => (R::Multiple(n), S::Content),
        ModeMatch::SizeOnly => (R::None, S::Content),
        ModeMatch::None => (R::None, S::Ui),
    };
    api_status::ModeMatch {
        rate,
        size,
        adjusting,
    }
}

fn eotf(e: hdr::Eotf) -> api_status::Eotf {
    match e {
        hdr::Eotf::Sdr => api_status::Eotf::Sdr,
        hdr::Eotf::HdrGamma => api_status::Eotf::HdrGamma,
        hdr::Eotf::Pq => api_status::Eotf::Pq,
        hdr::Eotf::Hlg => api_status::Eotf::Hlg,
    }
}

fn sdr_reason(r: status::SdrReason) -> api_status::SdrReason {
    match r {
        status::SdrReason::Off => api_status::SdrReason::Off,
        status::SdrReason::NoHdrProperty => api_status::SdrReason::NoHdrProperty,
        status::SdrReason::NoHdrBlock => api_status::SdrReason::NoHdrBlock,
        status::SdrReason::NoPq => api_status::SdrReason::NoPq,
        status::SdrReason::NoHlg => api_status::SdrReason::NoHlg,
        status::SdrReason::Refused => api_status::SdrReason::Refused,
    }
}

pub(crate) fn output(o: &status::OutputInfo) -> api_status::Output {
    api_status::Output {
        mode: output_mode(o.mode),
        asked: output_mode(o.asked),
        matched: mode_match(o.matched, o.adjusting),
        dynamic: dynamic(o.dynamic),
        asked_dynamic: dynamic(o.asked_dynamic),
        max_bpc: o.max_bpc.filter(|&b| b > 0),
        colorimetry: o.colorimetry.clone().filter(|c| !c.is_empty()),
        // the driver doesn't say (yet)
        encoding: None,
        metadata: o.metadata.map(hdr_metadata),
        sdr: o.sdr.map(sdr_reason),
    }
}

/// HDR static metadata as the API gives it.
pub(crate) fn hdr_metadata(h: hdr::HdrMetadata) -> api_status::HdrMetadata {
    api_status::HdrMetadata {
        eotf: eotf(h.eotf),
        primaries: h.primaries,
        white_point: h.white_point,
        max_luminance: h.max_mastering_luminance,
        min_luminance: h.min_mastering_luminance,
        max_cll: h.max_cll,
        max_fall: h.max_fall,
    }
}

fn chosen_by(by_request: bool) -> api_tracks::ChosenBy {
    if by_request {
        api_tracks::ChosenBy::Request
    } else {
        api_tracks::ChosenBy::Core
    }
}

fn delivery(d: status::AudioDelivery) -> api_tracks::Delivery {
    match d {
        status::AudioDelivery::Passthrough(w) => api_tracks::Delivery::Passthrough {
            format: bitstream(w.codec),
            rate: w.rate,
            channels: w.channels,
            hbr: w.hbr(),
        },
        status::AudioDelivery::Decoded {
            rate,
            channels,
            downmix: d,
        } => api_tracks::Delivery::Decoded {
            rate,
            channels,
            downmix: d.map(downmix),
        },
    }
}

pub(crate) fn audio_state(a: &status::AudioInfo) -> api_tracks::AudioState {
    api_tracks::AudioState {
        track: a.track.map(track_id),
        delivery: a.delivery.map(delivery),
        failed: a.failed.map(|errno| api_tracks::OutputFailure { errno }),
        chosen_by: chosen_by(a.by_request),
    }
}

fn forced_track(t: subtitle::SubtitleTrack) -> api_tracks::ForcedTrack {
    api_tracks::ForcedTrack {
        track: track_id(t.index),
        pictures_only: t.forced_only,
    }
}

fn subtitle_failure(f: status::SubtitleFailure) -> api_tracks::SubtitleFailure {
    match f {
        status::SubtitleFailure::Opening => api_tracks::SubtitleFailure::Opening,
        status::SubtitleFailure::Change => api_tracks::SubtitleFailure::Change,
    }
}

pub(crate) fn subtitle_state(s: &status::SubtitleInfo) -> api_tracks::SubtitleState {
    api_tracks::SubtitleState {
        selection: match s.selection {
            subtitle::Selection::Off => api_tracks::SubtitleSelection::Off,
            subtitle::Selection::Forced(t) => {
                api_tracks::SubtitleSelection::Forced(t.map(forced_track))
            }
            subtitle::Selection::Stream(i) => api_tracks::SubtitleSelection::Track(track_id(i)),
        },
        failed: s.failed.map(subtitle_failure),
        chosen_by: chosen_by(s.by_request),
    }
}

pub(crate) fn subtitle_mode(m: api_tracks::SubtitleMode) -> subtitle::SubtitleMode {
    match m {
        api_tracks::SubtitleMode::Off => subtitle::SubtitleMode::Off,
        api_tracks::SubtitleMode::ForcedOnly => subtitle::SubtitleMode::ForcedOnly,
        api_tracks::SubtitleMode::On => subtitle::SubtitleMode::On,
    }
}

pub(crate) fn track_refusal(r: status::TrackRefusal) -> api_playback::Refusal {
    match r {
        status::TrackRefusal::NoSuchTrack => api_playback::Refusal::NoSuchTrack,
        status::TrackRefusal::NotPlayable => api_playback::Refusal::NotPlayable,
    }
}

fn counters(c: &status::Counters) -> api_status::Counters {
    api_status::Counters {
        shown: c.shown,
        dropped: c.dropped,
        dropped_decoding: c.dropped_decoding,
        dropped_in_jumps: c.dropped_in_jumps,
        repeated: c.repeated,
        late: c.late,
        corrupt: c.corrupt,
        decode_errors: c.decode_errors,
        audio_underruns: c.audio_underruns,
    }
}

/// The progress of a session in `state`, asked at `now` (the loop's clock): from the status
/// when it is about the session's file (`theirs`), stamped with the time the player took its
/// position, else nothing counted yet, at `now`.
pub(crate) fn progress(
    st: &status::PlayerStatus,
    theirs: bool,
    state: api_status::PlayState,
    now: std::time::Duration,
) -> api_status::Progress {
    let at = |taken: Option<std::time::Duration>| {
        api_status::Monotonic::from_duration(taken.unwrap_or(now))
    };
    if !theirs {
        return api_status::Progress {
            state,
            position: std::time::Duration::ZERO,
            at: at(None),
            advancing: false,
            chapter: None,
            counters: api_status::Counters::default(),
            av_offset_micros: 0,
        };
    }
    api_status::Progress {
        state,
        position: st.position,
        at: at(st.position_at),
        // the clock ran when the position was taken, and the session plays
        advancing: st.advancing && state == api_status::PlayState::Playing,
        chapter: chapters::usable(&st.chapters)
            .then(|| chapters::current(&st.chapters, st.position))
            .flatten()
            .and_then(|c| u32::try_from(c).ok()),
        counters: counters(&st.counters),
        av_offset_micros: st.av_offset_micros,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::fmt::Debug;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::time::Duration;
    use tern_api::fake::FakeCore;
    use tern_api::input::KeyEvent;

    /// Every value of a type of the core's that crosses, from one table of
    /// `pattern => [values]` rows. The rows make a `match` with no wildcard, so a variant the
    /// core adds stops this test's build until it has a row; each row's values must be of its
    /// pattern, so a row can't be written without one. Gives the values, every row's.
    macro_rules! every {
        ($ty:ty { $($pat:pat => [$($val:expr),+ $(,)?]),+ $(,)? }) => {{
            fn named(v: &$ty) {
                match v {
                    $($pat => {})+
                }
            }
            let mut all: Vec<$ty> = Vec::new();
            $(
                for v in [$($val),+] {
                    assert!(matches!(&v, $pat), "{v:?} is not of its row");
                    named(&v);
                    all.push(v);
                }
            )+
            all
        }};
    }

    /// The core's keys, each digit on its own (as the API's `Key::ALL`).
    fn core_keys() -> Vec<Key> {
        every!(Key {
            Key::Up => [Key::Up],
            Key::Down => [Key::Down],
            Key::Left => [Key::Left],
            Key::Right => [Key::Right],
            Key::Select => [Key::Select],
            Key::Back => [Key::Back],
            Key::Play => [Key::Play],
            Key::Pause => [Key::Pause],
            Key::PlayPause => [Key::PlayPause],
            Key::Stop => [Key::Stop],
            Key::FastForward => [Key::FastForward],
            Key::Rewind => [Key::Rewind],
            Key::SkipForward => [Key::SkipForward],
            Key::SkipBackward => [Key::SkipBackward],
            Key::Number(_) => [
                Key::Number(0),
                Key::Number(1),
                Key::Number(2),
                Key::Number(3),
                Key::Number(4),
                Key::Number(5),
                Key::Number(6),
                Key::Number(7),
                Key::Number(8),
                Key::Number(9),
            ],
            Key::Red => [Key::Red],
            Key::Green => [Key::Green],
            Key::Yellow => [Key::Yellow],
            Key::Blue => [Key::Blue],
            Key::ChannelUp => [Key::ChannelUp],
            Key::ChannelDown => [Key::ChannelDown],
            Key::PageUp => [Key::PageUp],
            Key::PageDown => [Key::PageDown],
            Key::Menu => [Key::Menu],
            Key::Info => [Key::Info],
            Key::Subtitle => [Key::Subtitle],
            Key::Audio => [Key::Audio],
            Key::Exit => [Key::Exit],
            Key::Power => [Key::Power],
        })
    }

    fn states() -> Vec<KeyState> {
        every!(KeyState {
            KeyState::Pressed => [KeyState::Pressed],
            KeyState::Repeated => [KeyState::Repeated],
            KeyState::Released => [KeyState::Released],
        })
    }

    fn events() -> Vec<Event> {
        every!(Event {
            Event::Key { .. } => [
                Event::Key {
                    key: Key::Select,
                    state: KeyState::Pressed
                },
                Event::Key {
                    key: Key::Number(7),
                    state: KeyState::Released
                },
            ],
            Event::TvStandby => [Event::TvStandby],
            Event::TvOn => [Event::TvOn],
            Event::SourceSelected => [Event::SourceSelected],
            Event::SourceLost => [Event::SourceLost],
        })
    }

    fn root_kinds() -> Vec<browse::RootKind> {
        use browse::RootKind as R;
        every!(R {
            R::Shares => [R::Shares],
            R::Videos => [R::Videos],
            R::Usb => [R::Usb],
        })
    }

    fn places() -> Vec<browse::Place> {
        use browse::Place as P;
        every!(P {
            P::Local => [P::Local],
            P::Shares => [P::Shares],
            P::Share => [P::Share],
            P::InShare => [P::InShare],
        })
    }

    fn kinds() -> Vec<browse::ListErrorKind> {
        use browse::ListErrorKind as K;
        every!(K {
            K::NoShares => [K::NoShares],
            K::NotFound => [K::NotFound],
            K::NotMounted => [K::NotMounted],
            K::Unreachable { .. } => [K::Unreachable {
                errno: libc::EHOSTUNREACH
            }],
            K::Permission { .. } => [K::Permission {
                errno: libc::EACCES
            }],
            K::NotADirectory => [K::NotADirectory],
            K::Other { .. } => [K::Other { errno: libc::EIO }],
            K::TimedOut { .. } => [K::TimedOut {
                after: Duration::from_secs(10)
            }],
            K::StillWaiting => [K::StillWaiting],
            K::Busy { .. } => [K::Busy { waiting: 4 }],
            K::NoThread { .. } => [K::NoThread {
                errno: libc::EAGAIN
            }],
        })
    }

    /// The API's chapter steps, which cross the other way.
    fn steps() -> Vec<ApiChapterStep> {
        every!(ApiChapterStep {
            ApiChapterStep::Next => [ApiChapterStep::Next],
            ApiChapterStep::Previous => [ApiChapterStep::Previous],
        })
    }

    /// `convert` takes every value of `values`, and no two to the same.
    fn each_distinct<T: Copy + Debug, U: PartialEq + Debug>(
        values: &[T],
        convert: impl Fn(T) -> Option<U>,
    ) -> Vec<U> {
        let mut out: Vec<U> = Vec::new();
        for &v in values {
            let Some(crossed) = convert(v) else {
                panic!("{v:?} doesn't cross");
            };
            assert!(!out.contains(&crossed), "{v:?} crosses as another");
            out.push(crossed);
        }
        out
    }

    #[test]
    fn every_core_value_converts() {
        let keys = core_keys();
        let crossed: HashSet<ApiKey> = each_distinct(&keys, key).into_iter().collect();
        let all: HashSet<ApiKey> = ApiKey::ALL.into_iter().collect();
        assert_eq!(crossed, all, "the API holds every key the core sends");
        // a digit the API can't hold is dropped, not made another key
        assert_eq!(key(Key::Number(10)), None);
        assert_eq!(
            event(&Event::Key {
                key: Key::Number(10),
                state: KeyState::Pressed
            }),
            None
        );

        let crossed = each_distinct(&states(), |s| Some(key_state(s)));
        assert_eq!(crossed, ApiKeyState::ALL);

        each_distinct(&events(), |e| event(&e));

        each_distinct(&root_kinds(), |kind| {
            Some(
                root(&browse::Root {
                    kind,
                    path: PathBuf::from("/x"),
                })
                .kind,
            )
        });

        let errors: Vec<browse::ListError> = places()
            .into_iter()
            .flat_map(|place| {
                kinds()
                    .into_iter()
                    .map(move |kind| browse::ListError { place, kind })
            })
            .collect();
        each_distinct(&errors, |e| Some(list_error(e)));

        each_distinct(&steps(), |s| Some(chapter_step(s)));

        // and the listing's bound, the same on both sides
        assert_eq!(browse::MAX_ENTRIES, api_browse::MAX_ENTRIES);
    }

    /// `convert` takes every value of `values`, and no two to the same (for owned values).
    fn each_crosses<T: Clone + Debug, U: PartialEq + Debug>(
        values: &[T],
        convert: impl Fn(T) -> U,
    ) -> Vec<U> {
        let mut out: Vec<U> = Vec::new();
        for v in values {
            let crossed = convert(v.clone());
            assert!(!out.contains(&crossed), "{v:?} crosses as another");
            out.push(crossed);
        }
        out
    }

    fn groups() -> Vec<prefs::Group> {
        use prefs::Group as G;
        every!(G {
            G::Video => [G::Video],
            G::Audio => [G::Audio],
        })
    }

    fn setting_kinds() -> Vec<prefs::Kind> {
        use prefs::Kind as K;
        every!(K {
            K::Switch => [K::Switch],
            K::Choice { .. } => [K::Choice {
                options: vec!["on".into()]
            }],
            K::Number {
                unit: prefs::Unit::Milliseconds,
                ..
            } => [K::Number {
                min: -1,
                max: 1,
                step: 1,
                unit: prefs::Unit::Milliseconds
            }],
            K::Number {
                unit: prefs::Unit::Percent,
                ..
            } => [K::Number {
                min: 0,
                max: 100,
                step: 10,
                unit: prefs::Unit::Percent
            }],
            K::Text {
                rule: prefs::TextRule::Languages,
                ..
            } => [K::Text {
                rule: prefs::TextRule::Languages,
                suggestions: vec!["any".into()]
            }],
            K::Text {
                rule: prefs::TextRule::Locale,
                ..
            } => [K::Text {
                rule: prefs::TextRule::Locale,
                suggestions: vec!["en-US".into()]
            }],
            K::Text {
                rule: prefs::TextRule::TimeZone,
                ..
            } => [K::Text {
                rule: prefs::TextRule::TimeZone,
                suggestions: vec![String::new(), "Europe/Paris".into()]
            }],
            K::Text {
                rule: prefs::TextRule::Region,
                ..
            } => [K::Text {
                rule: prefs::TextRule::Region,
                suggestions: vec![String::new(), "JP".into()]
            }],
            K::Text {
                rule: prefs::TextRule::ArrUrl,
                ..
            } => [K::Text {
                rule: prefs::TextRule::ArrUrl,
                suggestions: Vec::new()
            }],
            K::Text {
                rule: prefs::TextRule::Plain,
                ..
            } => [K::Text {
                rule: prefs::TextRule::Plain,
                suggestions: Vec::new()
            }],
            K::Number {
                unit: prefs::Unit::Megabytes,
                ..
            } => [K::Number {
                min: 64,
                max: 16384,
                step: 64,
                unit: prefs::Unit::Megabytes
            }],
            K::Number {
                unit: prefs::Unit::Seconds,
                ..
            } => [K::Number {
                min: 4,
                max: 30,
                step: 1,
                unit: prefs::Unit::Seconds
            }],
            K::Secret => [K::Secret],
            K::List { .. } => [K::List {
                items: vec!["1920x1080@60.000".into()]
            }],
            K::Info => [K::Info],
        })
    }

    fn setting_values() -> Vec<prefs::Value> {
        use prefs::Value as V;
        every!(V {
            V::Switch(_) => [V::Switch(true), V::Switch(false)],
            V::Choice(_) => [V::Choice("forced".into())],
            V::Number(_) => [V::Number(-25)],
            V::Text(_) => [V::Text("spa,eng".into())],
            V::List(_) => [V::List(vec![("1920x1080@60.000".into(), false)])],
            V::Info(_) => [V::Info(Some(8)), V::Info(None)],
            V::Secret { .. } => [
                V::Secret {
                    set: true,
                    last4: "wxyz".into()
                },
                V::Secret {
                    set: false,
                    last4: String::new()
                }
            ],
        })
    }

    fn locks() -> Vec<prefs::Lock> {
        use prefs::Lock as L;
        every!(L {
            L::Open => [L::Open],
            L::Auto => [L::Auto],
            L::Fixed { .. } => [L::Fixed {
                variable: "TERN_HDR",
                value: "force".into()
            }],
            L::Info => [L::Info],
        })
    }

    fn applies_all() -> Vec<prefs::Applies> {
        use prefs::Applies as A;
        every!(A {
            A::Now => [A::Now],
            A::NextPlayback => [A::NextPlayback],
            A::NextStart => [A::NextStart],
        })
    }

    fn refusals() -> Vec<prefs::Refusal> {
        use prefs::Refusal as R;
        every!(R {
            R::UnknownKey => [R::UnknownKey],
            R::WrongKind => [R::WrongKind],
            R::OutOfRange { .. } => [R::OutOfRange { min: 0, max: 10 }],
            R::NotAnOption => [R::NotAnOption],
            R::Invalid => [R::Invalid],
            R::Failed => [R::Failed],
            R::Fixed(_) => [R::Fixed("TERN_SUBTITLES")],
            R::Auto(_) => [R::Auto(prefs::Group::Video), R::Auto(prefs::Group::Audio)],
            R::ReadOnly => [R::ReadOnly],
        })
    }

    fn detections() -> Vec<prefs::Detection> {
        use prefs::Detection as D;
        every!(D {
            D::Live(_) => [D::Live("A TV".into()), D::Live(String::new())],
            D::Cached(_) => [D::Cached("A TV".into())],
            D::None => [D::None],
        })
    }

    fn outcomes() -> Vec<UiModeOutcome> {
        use UiModeOutcome as O;
        let uhd = ModeKey::parse("3840x2160@23.976").expect("a mode");
        let hd = ModeKey::parse("1920x1080@60").expect("a mode");
        every!(O {
            O::Auto => [O::Auto],
            O::Applied(_) => [O::Applied(uhd)],
            O::NotOffered { .. } => [
                O::NotOffered {
                    wanted: uhd,
                    used: Some(hd)
                },
                O::NotOffered {
                    wanted: uhd,
                    used: None
                },
            ],
            O::Refused { .. } => [
                O::Refused {
                    wanted: uhd,
                    kept: Some(hd)
                },
                O::Refused {
                    wanted: uhd,
                    kept: None
                },
            ],
        })
    }

    /// Every settings value of the core's crosses as itself, a value a UI gives comes back
    /// as the core's, and a snapshot carries every setting with its state.
    #[test]
    fn every_settings_value_converts() {
        let crossed = each_crosses(&groups(), auto_group);
        assert_eq!(crossed, api_settings::AutoGroup::ALL);
        for g in groups() {
            assert_eq!(group(auto_group(g)), g);
        }
        each_crosses(&setting_kinds(), kind);
        for v in setting_values() {
            assert_eq!(core_value(&value(v.clone())), v, "{v:?}");
        }
        each_crosses(&setting_values(), value);
        each_crosses(&locks(), lock);
        assert_eq!(
            lock(prefs::Lock::Fixed {
                variable: "TERN_HDR",
                value: "force".into()
            }),
            api_settings::Lock::Fixed {
                variable: "TERN_HDR".into(),
                value: "force".into()
            }
        );
        each_crosses(&applies_all(), applies);
        each_crosses(&refusals(), refusal);
        each_crosses(&detections(), detection);
        let crossed = each_crosses(&outcomes(), ui_mode_outcome);
        assert_eq!(
            crossed[1],
            api_display::UiModeOutcome::Applied(api_display::Mode {
                width: 3840,
                height: 2160,
                millihertz: 23_976
            })
        );
        // a mode's text the same on both sides
        for o in outcomes() {
            if let UiModeOutcome::Applied(k) = o {
                assert_eq!(mode(k).text(), k.to_string());
            }
        }
        // a snapshot: every setting of the core, in order, with its group's Auto
        let p = prefs::Prefs::defaults();
        let snap = snapshot(&p);
        let keys: Vec<&str> = snap.settings.iter().map(|s| s.key.as_str()).collect();
        let core: Vec<&str> = p.all().iter().map(|s| s.key).collect();
        assert_eq!(keys, core);
        assert!(snap.groups.iter().all(|g| g.auto));
        assert_eq!(snap.detection, api_settings::Detection::Nothing);
    }

    #[test]
    fn every_key_and_event_crosses_as_itself() {
        // the same key by its meaning: the core's log name, the API's identifier
        for k in core_keys() {
            let api = key(k).map(ApiKey::name);
            let core = k.name().to_lowercase().replace([' ', '/'], "-");
            assert_eq!(api, Some(core.as_str()), "{k:?}");
        }
        for (state, api) in states().into_iter().zip(ApiKeyState::ALL) {
            assert_eq!(
                event(&Event::Key {
                    key: Key::Select,
                    state
                }),
                Some(CoreEvent::Input(InputEvent::Key(KeyEvent {
                    key: ApiKey::Select,
                    state: api
                })))
            );
        }
        assert_eq!(event(&Event::TvStandby), Some(TvEvent::Standby.into()));
        assert_eq!(event(&Event::TvOn), Some(TvEvent::On.into()));
        assert_eq!(
            event(&Event::SourceSelected),
            Some(TvEvent::SourceSelected.into())
        );
        assert_eq!(event(&Event::SourceLost), Some(TvEvent::SourceLost.into()));
        assert_eq!(chapter_step(ApiChapterStep::Next), ChapterStep::Next);
        assert_eq!(
            chapter_step(ApiChapterStep::Previous),
            ChapterStep::Previous
        );
    }

    #[test]
    fn the_fake_core_offers_the_core_s_places() {
        let roots: Vec<api_browse::Root> = browse::default_roots().iter().map(root).collect();
        assert_eq!(roots, FakeCore::roots());
    }

    #[test]
    fn the_boundary_places_a_folder_as_the_core_does() {
        let shares = std::path::Path::new("/storage/network");
        for dir in [
            "/storage/network",
            "/storage/network/films",
            "/storage/network/films/2024",
            "/storage/networks",
            "/storage/videos",
            "/",
        ] {
            let dir = std::path::Path::new(dir);
            let core = browse::Place::of(dir, shares);
            let api = api_browse::Place::of(dir, shares);
            assert_eq!(format!("{api:?}"), format!("{core:?}"), "{}", dir.display());
        }
    }

    #[test]
    fn a_failure_keeps_its_kind_place_and_number() {
        for kind in kinds() {
            for place in places() {
                let core = browse::ListError { place, kind };
                let api = list_error(core);
                // the same names, and the same number (ENOENT, ENOTDIR are libc's too)
                assert_eq!(format!("{api:?}"), format!("{core:?}"));
                assert_eq!(api.kind.errno(), core.kind.errno(), "{kind:?}");
            }
        }
    }

    /// The one listing a `listed` gives, with its id.
    fn one(events: Vec<CoreEvent>) -> (ListId, PathBuf, api_browse::Listing) {
        match <[CoreEvent; 1]>::try_from(events) {
            Ok(
                [
                    CoreEvent::Browse(BrowseEvent::Listed {
                        id,
                        dir,
                        listing: Ok(listing),
                    }),
                ],
            ) => (id, dir, listing),
            other => panic!("one listing: {other:?}"),
        }
    }

    #[test]
    fn a_listing_crosses_capped_with_its_names_bytes() {
        let dir = PathBuf::from("/storage/videos");
        let film = OsString::from_vec(b"caf\xe9.mkv".to_vec());
        let core = vec![
            browse::Entry::new("Films", true),
            browse::Entry::new(film.clone(), false),
        ];
        let (id, listed_dir, listing) = one(listed(&[ListId(3)], dir.clone(), Ok(core.into())));
        assert_eq!((id, listed_dir), (ListId(3), dir.clone()));
        assert!(!listing.truncated());
        let got: Vec<(&str, &[u8], EntryKind)> = listing
            .entries()
            .iter()
            .map(|e| (e.name.as_str(), e.path.as_os_str().as_bytes(), e.kind))
            .collect();
        assert_eq!(
            got,
            [
                ("Films", &b"/storage/videos/Films"[..], EntryKind::Folder),
                (
                    "caf\u{fffd}.mkv",
                    &b"/storage/videos/caf\xe9.mkv"[..],
                    EntryKind::Video
                ),
            ]
        );
        // the core's name is the one the API would make
        let made = api_browse::Entry::new(&dir, &film, EntryKind::Video);
        assert_eq!(listing.entries()[1], made);
        // a folder the core cut: as it was cut, and said so
        let cut = browse::Listed {
            entries: (0..3)
                .map(|i| browse::Entry::new(format!("{i}.mkv"), false))
                .collect(),
            truncated: true,
            partial: false,
        };
        let (_, _, listing) = one(listed(&[ListId(4)], dir.clone(), Ok(cut)));
        assert_eq!((listing.len(), listing.truncated()), (3, true));
        // more than the bound (not from the core, which stops there): cut here too
        let many: Vec<browse::Entry> = (0..browse::MAX_ENTRIES + 5)
            .map(|i| browse::Entry::new(format!("{i}.mkv"), false))
            .collect();
        let (_, _, listing) = one(listed(&[ListId(5)], dir.clone(), Ok(many.into())));
        assert_eq!(
            (listing.len(), listing.truncated()),
            (api_browse::MAX_ENTRIES, true)
        );
        assert_eq!(listing.entries()[0].name, "0.mkv");
        // a failure, with its folder
        let failed = browse::ListError {
            place: browse::Place::Share,
            kind: browse::ListErrorKind::NotMounted,
        };
        assert_eq!(
            listed(&[ListId(6)], dir.clone(), Err(failed)),
            [BrowseEvent::Listed {
                id: ListId(6),
                dir,
                listing: Err(list_error(failed))
            }
            .into()]
        );
    }

    #[test]
    fn one_listing_answers_every_id_that_asked() {
        let dir = PathBuf::from("/storage/network/films");
        let entries = || Ok(vec![browse::Entry::new("a.mkv", false)].into());
        assert!(
            listed(&[], dir.clone(), entries()).is_empty(),
            "asked by none"
        );
        let answers = listed(&[ListId(1), ListId(2)], dir.clone(), entries());
        let ids: Vec<Option<ListId>> = answers.iter().map(tern_api::fake::listed_id).collect();
        assert_eq!(ids, [Some(ListId(1)), Some(ListId(2))]);
        // the same answer under each id
        let [first, second] = answers.as_slice() else {
            panic!("two answers")
        };
        let strip = |e: &CoreEvent| match e {
            CoreEvent::Browse(BrowseEvent::Listed { dir, listing, .. }) => {
                Some((dir.clone(), listing.clone()))
            }
            CoreEvent::Input(_)
            | CoreEvent::Tv(_)
            | CoreEvent::Settings(_)
            | CoreEvent::Playback(_)
            | CoreEvent::Power(_)
            | CoreEvent::Library(_)
            | CoreEvent::Sources(_)
            | CoreEvent::Setup(_)
            | CoreEvent::Backup(_)
            | CoreEvent::Subtitles(_) => None,
        };
        assert_eq!(strip(first), strip(second));
    }

    fn failure_kinds() -> Vec<status::FailureKind> {
        use status::FailureKind as K;
        every!(K {
            K::NotFound => [K::NotFound],
            K::Unreadable => [K::Unreadable],
            K::NotMedia => [K::NotMedia],
            K::NoVideo => [K::NoVideo],
            K::VideoUnsupported => [K::VideoUnsupported],
            K::ModeRefused => [K::ModeRefused],
            K::AudioSink => [K::AudioSink],
            K::Decoder => [K::Decoder],
            K::Display => [K::Display],
            K::Stalled => [K::Stalled],
            K::LeftBehind => [K::LeftBehind],
            K::NoDisplay => [K::NoDisplay],
            K::NoPlayer => [K::NoPlayer],
            K::Internal => [K::Internal],
        })
    }

    fn fallbacks() -> Vec<status::Fallback> {
        use status::Fallback as F;
        every!(F {
            F::Silent => [F::Silent],
            F::Sdr => [F::Sdr],
            F::UiMode => [F::UiMode],
        })
    }

    fn drops() -> Vec<status::Dropped> {
        use status::Dropped as D;
        every!(D {
            D::Busy => [D::Busy],
            D::Stopped => [D::Stopped],
        })
    }

    /// Every failure kind, fallback and drop of the core's crosses as one of the API's, each
    /// its own; a failure keeps its number and leaves its words behind.
    #[test]
    fn every_playback_value_converts() {
        each_distinct(&failure_kinds(), |k| Some(failure_kind(k)));
        each_distinct(&fallbacks(), |f| Some(fallback(f)));
        each_distinct(&drops(), |d| Some(dropped(d)));
        for kind in failure_kinds() {
            let f = status::Failure::new(kind, Some(libc::EIO), "words");
            assert_eq!(
                failure(&f),
                api_playback::Failure {
                    kind: failure_kind(kind),
                    errno: Some(libc::EIO)
                }
            );
        }
    }

    fn codecs() -> Vec<Codec> {
        every!(Codec {
            Codec::Ac3 => [Codec::Ac3],
            Codec::Eac3 => [Codec::Eac3],
            Codec::TrueHd => [Codec::TrueHd],
            Codec::Dts => [Codec::Dts],
            Codec::DtsHd { .. } => [Codec::DtsHd { hd_ma: true }, Codec::DtsHd { hd_ma: false }],
        })
    }

    fn not_passeds() -> Vec<audio::NotPassed> {
        use audio::NotPassed as N;
        every!(N {
            N::AllOff => [N::AllOff],
            N::FormatOff => [N::FormatOff],
            N::NoLinkRate => [N::NoLinkRate],
            N::NotListed => [N::NotListed],
            N::DriverRefuses { .. } => [N::DriverRefuses {
                rate: 192_000,
                channels: 8
            }],
        })
    }

    fn not_decodeds() -> Vec<audio::NotDecoded> {
        use audio::NotDecoded as N;
        every!(N {
            N::NoDecoder => [N::NoDecoder],
            N::NoChannelsOrRate => [N::NoChannelsOrRate],
            N::TooManyChannels { .. } => [N::TooManyChannels { max: 16 }],
        })
    }

    fn mode_matches() -> Vec<ModeMatch> {
        use ModeMatch as M;
        every!(M {
            M::Exact => [M::Exact],
            M::Multiple(_) => [M::Multiple(2), M::Multiple(5)],
            M::OtherSize => [M::OtherSize],
            M::OtherSizeMultiple(_) => [M::OtherSizeMultiple(2)],
            M::ContentSize => [M::ContentSize],
            M::ContentSizeMultiple(_) => [M::ContentSizeMultiple(2)],
            M::SizeOnly => [M::SizeOnly],
            M::None => [M::None],
        })
    }

    fn all_primaries() -> Vec<colour::Primaries> {
        use colour::Primaries as C;
        every!(C {
            C::Unspecified => [C::Unspecified],
            C::Bt709 => [C::Bt709],
            C::Bt470M => [C::Bt470M],
            C::Bt470Bg => [C::Bt470Bg],
            C::Smpte170M => [C::Smpte170M],
            C::Smpte240M => [C::Smpte240M],
            C::Film => [C::Film],
            C::Bt2020 => [C::Bt2020],
            C::Smpte428 => [C::Smpte428],
            C::DciP3 => [C::DciP3],
            C::DisplayP3 => [C::DisplayP3],
            C::Ebu3213 => [C::Ebu3213],
            C::Other(_) => [C::Other(3), C::Other(200)],
        })
    }

    fn transfers() -> Vec<colour::Transfer> {
        use colour::Transfer as C;
        every!(C {
            C::Unspecified => [C::Unspecified],
            C::Bt709 => [C::Bt709],
            C::Bt470M => [C::Bt470M],
            C::Bt470Bg => [C::Bt470Bg],
            C::Smpte170M => [C::Smpte170M],
            C::Smpte240M => [C::Smpte240M],
            C::Linear => [C::Linear],
            C::Log100 => [C::Log100],
            C::Log316 => [C::Log316],
            C::Iec61966_2_4 => [C::Iec61966_2_4],
            C::Bt1361 => [C::Bt1361],
            C::Iec61966_2_1 => [C::Iec61966_2_1],
            C::Bt2020_10 => [C::Bt2020_10],
            C::Bt2020_12 => [C::Bt2020_12],
            C::Pq => [C::Pq],
            C::Smpte428 => [C::Smpte428],
            C::Hlg => [C::Hlg],
            C::Other(_) => [C::Other(0), C::Other(3)],
        })
    }

    fn matrices() -> Vec<colour::Matrix> {
        use colour::Matrix as C;
        every!(C {
            C::Rgb => [C::Rgb],
            C::Bt709 => [C::Bt709],
            C::Unspecified => [C::Unspecified],
            C::Fcc => [C::Fcc],
            C::Bt470Bg => [C::Bt470Bg],
            C::Smpte170M => [C::Smpte170M],
            C::Smpte240M => [C::Smpte240M],
            C::YCgCo => [C::YCgCo],
            C::Bt2020Ncl => [C::Bt2020Ncl],
            C::Bt2020Cl => [C::Bt2020Cl],
            C::Smpte2085 => [C::Smpte2085],
            C::ChromaDerivedNcl => [C::ChromaDerivedNcl],
            C::ChromaDerivedCl => [C::ChromaDerivedCl],
            C::ICtCp => [C::ICtCp],
            C::Other(_) => [C::Other(3), C::Other(u8::MAX)],
        })
    }

    fn ranges() -> Vec<colour::Range> {
        use colour::Range as C;
        every!(C {
            C::Unspecified => [C::Unspecified],
            C::Limited => [C::Limited],
            C::Full => [C::Full],
        })
    }

    fn sdr_reasons() -> Vec<status::SdrReason> {
        use status::SdrReason as R;
        every!(R {
            R::Off => [R::Off],
            R::NoHdrProperty => [R::NoHdrProperty],
            R::NoHdrBlock => [R::NoHdrBlock],
            R::NoPq => [R::NoPq],
            R::NoHlg => [R::NoHlg],
            R::Refused => [R::Refused],
        })
    }

    fn eotfs() -> Vec<hdr::Eotf> {
        use hdr::Eotf as E;
        every!(E {
            E::Sdr => [E::Sdr],
            E::HdrGamma => [E::HdrGamma],
            E::Pq => [E::Pq],
            E::Hlg => [E::Hlg],
        })
    }

    fn dynamics() -> Vec<status::Dynamic> {
        use status::Dynamic as D;
        every!(D {
            D::Sdr => [D::Sdr],
            D::Hdr10 => [D::Hdr10],
            D::Hlg => [D::Hlg],
        })
    }

    fn threadings() -> Vec<status::Threading> {
        use status::Threading as T;
        every!(T {
            T::Frame => [T::Frame],
            T::Slice => [T::Slice],
            T::Unknown => [T::Unknown],
        })
    }

    fn subtitle_failures() -> Vec<status::SubtitleFailure> {
        use status::SubtitleFailure as F;
        every!(F {
            F::Opening => [F::Opening],
            F::Change => [F::Change],
        })
    }

    fn conversions() -> Vec<status::Conversion> {
        use status::Conversion as C;
        every!(C {
            C::Copied => [C::Copied],
            C::Converted => [C::Converted],
        })
    }

    fn track_refusals() -> Vec<status::TrackRefusal> {
        use status::TrackRefusal as R;
        every!(R {
            R::NoSuchTrack => [R::NoSuchTrack],
            R::NotPlayable => [R::NotPlayable],
        })
    }

    /// The API's subtitle modes, which cross the other way.
    fn subtitle_modes() -> Vec<api_tracks::SubtitleMode> {
        use api_tracks::SubtitleMode as M;
        every!(M {
            M::Off => [M::Off],
            M::ForcedOnly => [M::ForcedOnly],
            M::On => [M::On],
        })
    }

    fn selections() -> Vec<subtitle::Selection> {
        use subtitle::{Selection as S, SubtitleTrack as T};
        every!(S {
            S::Off => [S::Off],
            S::Forced(_) => [
                S::Forced(None),
                S::Forced(Some(T {
                    index: 3,
                    forced_only: false
                })),
                S::Forced(Some(T {
                    index: 3,
                    forced_only: true
                })),
            ],
            S::Stream(_) => [S::Stream(3), S::Stream(4)],
        })
    }

    fn deliveries() -> Vec<status::AudioDelivery> {
        use status::AudioDelivery as D;
        let wire = |codec| {
            D::Passthrough(
                tern_core::iec61937::wire_format(codec, 48_000).expect("a wire format at 48 kHz"),
            )
        };
        let mix = pcm::Downmix {
            from: pcm::Layout { main: 5, lfe: 1 },
            to: pcm::Layout { main: 2, lfe: 0 },
        };
        every!(D {
            D::Passthrough(_) => [
                wire(Codec::Ac3),
                wire(Codec::Eac3),
                wire(Codec::TrueHd),
                wire(Codec::Dts),
                wire(Codec::DtsHd { hd_ma: true }),
                wire(Codec::DtsHd { hd_ma: false }),
            ],
            D::Decoded { .. } => [
                D::Decoded {
                    rate: 48_000,
                    channels: 6,
                    downmix: None
                },
                D::Decoded {
                    rate: 48_000,
                    channels: 2,
                    downmix: Some(mix)
                },
            ],
        })
    }

    /// Every value of the status and the tracks crosses as one of the API's, each its own
    /// (ADR-0011's step 9); the subtitle modes cross the other way; a delivery keeps its
    /// format, rate, channels and downmix.
    #[test]
    fn every_status_and_track_value_converts() {
        let formats = each_distinct(&codecs(), |c| Some(bitstream(c)));
        assert_eq!(formats.len(), 6, "each of the API's bitstreams");
        each_distinct(&not_passeds(), |n| Some(not_passed(n)));
        each_distinct(&not_decodeds(), |n| Some(not_decoded(n)));
        let mut matched = Vec::new();
        for adjusting in [true, false] {
            for m in mode_matches() {
                let crossed = mode_match(m, adjusting);
                assert!(!matched.contains(&crossed), "{m:?} crosses as another");
                assert_eq!(crossed.adjusting, adjusting);
                matched.push(crossed);
            }
        }
        each_distinct(&sdr_reasons(), |r| Some(sdr_reason(r)));
        each_distinct(&all_primaries(), |c| Some(primaries(c)));
        each_distinct(&transfers(), |c| Some(transfer(c)));
        each_distinct(&matrices(), |c| Some(matrix(c)));
        each_distinct(&ranges(), |c| Some(colour_range(c)));
        // "unspecified" crosses as itself, not as a value
        let untagged = colour_tags(colour::ColourTags::default());
        assert_eq!(
            (
                untagged.primaries,
                untagged.transfer,
                untagged.matrix,
                untagged.range
            ),
            (
                api_status::Primaries::Unspecified,
                api_status::Transfer::Unspecified,
                api_status::Matrix::Unspecified,
                api_status::ColourRange::Unspecified
            )
        );
        each_distinct(&eotfs(), |e| Some(eotf(e)));
        each_distinct(&dynamics(), |d| Some(dynamic(d)));
        each_distinct(&threadings(), |t| Some(threading(t)));
        each_distinct(&subtitle_failures(), |f| Some(subtitle_failure(f)));
        each_distinct(&conversions(), |c| Some(conversion(c)));
        each_distinct(&track_refusals(), |r| Some(track_refusal(r)));
        each_distinct(&subtitle_modes(), |m| Some(subtitle_mode(m)));
        each_distinct(&selections(), |selection| {
            Some(
                subtitle_state(&status::SubtitleInfo {
                    selection,
                    failed: None,
                    by_request: true,
                })
                .selection,
            )
        });
        let crossed = each_distinct(&deliveries(), |d| Some(delivery(d)));
        assert!(crossed.contains(&api_tracks::Delivery::Passthrough {
            format: api_tracks::Bitstream::TrueHd,
            rate: 192_000,
            channels: 8,
            hbr: true
        }));
        assert!(crossed.contains(&api_tracks::Delivery::Decoded {
            rate: 48_000,
            channels: 2,
            downmix: Some(api_tracks::Downmix {
                from: api_tracks::Layout { main: 5, lfe: 1 },
                to: api_tracks::Layout { main: 2, lfe: 0 },
            })
        }));
        // each way a track plays, or not
        let refusal = audio::PassRefusal {
            why: audio::NotPassed::NotListed,
            core: Some(audio::NotPassed::NoLinkRate),
        };
        let wire = tern_core::iec61937::wire_format(Codec::Dts, 48_000);
        let playables: Vec<audio::Playable> = [
            wire.map(|wire| audio::Playable::Passthrough {
                wire,
                not_whole: Some(audio::NotPassed::FormatOff),
            }),
            Some(audio::Playable::Decoded {
                not_passed: Some(refusal),
            }),
            Some(audio::Playable::No {
                not_passed: None,
                not_decoded: audio::NotDecoded::NoDecoder,
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        assert_eq!(playables.len(), 3);
        for p in playables {
            let crossed = playable(p);
            let same = match (p, crossed) {
                (
                    audio::Playable::Passthrough { not_whole, .. },
                    api_tracks::Playable::Passthrough {
                        format,
                        not_whole: theirs,
                    },
                ) => format == api_tracks::Bitstream::Dts && theirs == not_whole.map(not_passed),
                (
                    audio::Playable::Decoded { not_passed: n },
                    api_tracks::Playable::Decoded { not_passed: theirs },
                ) => theirs == n.map(pass_refusal),
                (
                    audio::Playable::No { not_decoded: n, .. },
                    api_tracks::Playable::No {
                        not_decoded: theirs,
                        ..
                    },
                ) => theirs == not_decoded(n),
                (
                    audio::Playable::Passthrough { .. }
                    | audio::Playable::Decoded { .. }
                    | audio::Playable::No { .. },
                    api_tracks::Playable::Passthrough { .. }
                    | api_tracks::Playable::Decoded { .. }
                    | api_tracks::Playable::No { .. },
                ) => false,
            };
            assert!(same, "{p:?} crossed as {crossed:?}");
        }
        // an id is the stream's index, both ways
        for i in [0, 1, 7, 4096] {
            assert_eq!(stream_index(track_id(i)), i);
        }
    }

    /// A track's flags are the core's rule (its choice passes such tracks over by the same
    /// title words), its language comes with the code the core's settings match it by, and a
    /// rate the file doesn't give is none.
    #[test]
    fn a_track_crosses_with_the_core_s_flags_and_language_code() {
        let track = |title: &str, language: &str, rate| {
            audio_track(&status::AudioTrackInfo {
                stream: audio::AudioStream {
                    index: 2,
                    name: "ac3".into(),
                    codec: Some(Codec::Ac3),
                    rate,
                    channels: 2,
                    language: language.into(),
                    title: title.into(),
                    ..audio::AudioStream::default()
                },
                playable: audio::Playable::No {
                    not_passed: None,
                    not_decoded: audio::NotDecoded::NoDecoder,
                },
            })
        };
        let t = track("Descriptive Audio", "ger", 48_000);
        assert_eq!(
            (t.flags.descriptions, t.flags.commentary),
            (true, false),
            "{t:?}"
        );
        assert_eq!(
            (t.language.as_str(), t.language_code.as_deref(), t.rate),
            ("ger", Some("deu"), Some(48_000))
        );
        let t = track("Description", "", 0);
        assert!(!t.flags.descriptions, "not a title the core passes over");
        assert_eq!((t.language_code, t.rate), (None, None));
        let t = track("Commentary", "en-US", 44_100);
        assert!(t.flags.commentary && !t.flags.descriptions);
        assert_eq!(t.language_code.as_deref(), Some("eng"));
        let sub = subtitle::SubtitleStream {
            index: 5,
            name: "subrip".into(),
            language: "fr".into(),
            ..subtitle::SubtitleStream::default()
        };
        assert_eq!(subtitle_track(&sub).language_code.as_deref(), Some("fra"));
        let und = subtitle::SubtitleStream {
            language: "und".into(),
            ..sub
        };
        assert_eq!(
            (
                subtitle_track(&und).language.as_str(),
                subtitle_track(&und).language_code
            ),
            ("und", None)
        );
    }

    /// What the file is crosses once its video is known; its progress counts only once the
    /// status is about its file, its chapter only when the file's chapters are usable.
    #[test]
    fn the_media_and_the_progress_cross_from_the_status() {
        let mut st = status::PlayerStatus::default();
        assert_eq!(media(&st), None, "nothing read yet");
        st.video = Some(status::VideoInfo {
            codec: "hevc".into(),
            width: 3840,
            height: 2160,
            bit_depth: 10,
            frame_rate: (24000, 1001),
            dynamic: status::Dynamic::Hdr10,
            dolby_vision: Some((8, 1)),
            colour: colour::ColourTags::from_codes(9, 16, 2, 1),
            assumed_colour: colour::ColourTags::assumed(3840, 2160, 10, true),
            ..status::VideoInfo::default()
        });
        st.duration = Duration::from_secs(3600);
        st.position = Duration::from_secs(1300);
        st.chapters = (0..3)
            .map(|i| tern_core::chapters::Chapter {
                start: Duration::from_secs(i * 600),
                title: format!("Part {i}"),
            })
            .collect();
        st.counters.shown = 42;
        st.av_offset_micros = -1800;
        let m = media(&st).expect("the video is known");
        assert_eq!(m.duration, Some(Duration::from_secs(3600)));
        assert_eq!(m.video.frame_rate, api_status::Rational::new(24000, 1001));
        assert_eq!(
            m.video.dolby_vision,
            Some(api_status::DolbyVision {
                profile: 8,
                compatibility: 1
            })
        );
        let c = m.video.colour;
        assert_eq!(
            (c.tagged.transfer, c.tagged.matrix, c.assumed.matrix),
            (
                api_status::Transfer::Pq,
                api_status::Matrix::Unspecified,
                api_status::Matrix::Bt2020Ncl
            ),
            "the file's tags, unspecified kept, and what the core assumes"
        );
        assert_eq!(m.chapters.len(), 3);
        assert_eq!(m.chapters[2].title, "Part 2");
        let now = Duration::from_secs(5);
        // nothing taken yet: stamped with the time asked, not moving
        let p = progress(&st, true, api_status::PlayState::Playing, now);
        assert_eq!(
            (p.at, p.advancing),
            (api_status::Monotonic::from_duration(now), false)
        );
        let taken = Duration::from_millis(4_830);
        st.position_at = Some(taken);
        st.advancing = true;
        let p = progress(&st, true, api_status::PlayState::Playing, now);
        assert_eq!(
            (
                p.position,
                p.chapter,
                p.counters.shown,
                p.av_offset_micros,
                p.at,
                p.advancing
            ),
            (
                st.position,
                Some(2),
                42,
                -1800,
                api_status::Monotonic::from_duration(taken),
                true
            ),
            "stamped with the time the player took the position"
        );
        assert_eq!(
            p.position_at(api_status::Monotonic::from_duration(now), m.duration),
            st.position + (now - taken)
        );
        let opening = progress(&st, false, api_status::PlayState::Opening, now);
        assert_eq!(
            (
                opening.position,
                opening.chapter,
                opening.counters.shown,
                opening.at,
                opening.advancing
            ),
            (
                Duration::ZERO,
                None,
                0,
                api_status::Monotonic::from_duration(now),
                false
            ),
            "another file's status counts nothing"
        );
        st.chapters = st.chapters[..1].into();
        let p = progress(&st, true, api_status::PlayState::Paused, now);
        assert_eq!(p.chapter, None, "one chapter is none to step through");
        assert!(
            !p.advancing,
            "a paused session doesn't move, whatever the clock did"
        );
    }
}
