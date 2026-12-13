// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The core's side of the boundary (`tern_api`): the core's own types turned into the API's,
//! and the API's into the core's. `tern-api` depends on nothing of the core's, so this is the
//! one place the two meet. Every match is on the core's enums without a wildcard, so a new
//! key, kind or failure in the core fails this crate's build until the API has it too. The
//! tests take every core value from one table per type, which makes both their list and a
//! wildcard-free match of it: a value the core adds stops the tests' build until it has a
//! row, and the row's values are then converted and checked.

use std::path::{Path, PathBuf};

use tern_api::CoreEvent;
use tern_api::browse::{self as api_browse, BrowseEvent, EntryKind, ListId};
use tern_api::display as api_display;
use tern_api::input::{InputEvent, Key as ApiKey, KeyState as ApiKeyState};
use tern_api::playback::{self as api_playback, ChapterStep as ApiChapterStep};
use tern_api::settings as api_settings;
use tern_api::tv::TvEvent;
use tern_core::browse;
use tern_core::chapters::ChapterStep;
use tern_core::event::Event;
use tern_core::key::{Key, KeyState};
use tern_core::mode::{ModeKey, UiModeOutcome};
use tern_core::prefs;
use tern_core::status;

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
            },
        },
        prefs::Kind::Text { rule, suggestions } => Api::Text {
            rule: match rule {
                prefs::TextRule::Languages => api_settings::TextRule::Languages,
            },
            suggestions,
        },
        prefs::Kind::List { items } => Api::List { items },
        prefs::Kind::Info => Api::Info,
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
            K::Number { .. } => [K::Number {
                min: -1,
                max: 1,
                step: 1,
                unit: prefs::Unit::Milliseconds
            }],
            K::Text { .. } => [K::Text {
                rule: prefs::TextRule::Languages,
                suggestions: vec!["any".into()]
            }],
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
            | CoreEvent::Playback(_) => None,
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
}
