// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings' lifecycle in the core: what each change saves, gives the display and tells a
//! UI, and the API's fake settings held to the core's (a UI's tests run against the fake).

use super::*;
use tern_api::display::Mode;
use tern_api::fake::{FakeSettings, FakeTv};
use tern_api::settings::{AutoGroup, Change, ListItem, Refusal, SKIP_STEPS, SettingKey, Value};
use tern_core::prefs::Formats;
use tern_core::store::Store;

/// A 4K HDR TV with a Dolby-only sound system, for the core and for the fake.
const MODES: [&str; 6] = [
    "3840x2160@60.000",
    "3840x2160@23.976",
    "1920x1080@60.000",
    "1920x1080@50.000",
    "1920x1080@23.976",
    "1280x720@60.000",
];

fn detected() -> Detected {
    let modes: Vec<ModeKey> = MODES.iter().filter_map(|m| ModeKey::parse(m)).collect();
    Detected {
        sink: "Test TV".into(),
        preferred: modes.first().copied(),
        modes,
        pq: true,
        hlg: true,
        formats: Formats {
            ac3: true,
            eac3: true,
            truehd: true,
            ..Formats::default()
        },
        channels: 8,
    }
}

fn fake_tv() -> FakeTv {
    let modes: Vec<Mode> = MODES.iter().filter_map(|m| Mode::parse(m)).collect();
    FakeTv {
        sink: "Test TV".into(),
        preferred: modes.first().copied(),
        modes,
        pq: true,
        hlg: true,
        formats: vec!["ac3".into(), "eac3".into(), "truehd".into()],
        channels: 8,
    }
}

fn keeper() -> Keeper {
    Keeper::new(Prefs::defaults())
}

fn set(id: u64, key: &str, value: Value) -> SettingsRequest {
    SettingsRequest::Set {
        id: SettingsId(id),
        key: SettingKey::new(key),
        value,
    }
}

fn auto(id: u64, group: AutoGroup, on: bool) -> SettingsRequest {
    SettingsRequest::Auto {
        id: SettingsId(id),
        group,
        on,
    }
}

fn reset(id: u64, key: &str) -> SettingsRequest {
    SettingsRequest::Reset {
        id: SettingsId(id),
        key: SettingKey::new(key),
    }
}

fn mode(text: &str) -> ModeKey {
    ModeKey::parse(text).expect("a mode")
}

/// Each change saves the store once, with its new text; a request that changes nothing
/// saves nothing and is answered all the same, once, under its id.
#[test]
fn a_change_is_saved_once_and_answered_once() {
    let mut k = keeper();
    k.sink_detected(detected());
    let out = k.request(&auto(1, AutoGroup::Audio, false));
    let text = out.save.expect("saved");
    assert!(text.contains("audio.auto=off") && text.contains("audio.dts=off"));
    let Some(SettingsEvent::Changed { by, changes, .. }) = out.event else {
        panic!("a change")
    };
    assert_eq!(by, Some(SettingsId(1)));
    assert!(changes.contains(&Change::Auto(AutoGroup::Audio)));
    assert!(changes.contains(&Change::Lock("audio.dts".into())));
    // the same again: nothing saved, answered as unchanged
    let out = k.request(&auto(2, AutoGroup::Audio, false));
    assert_eq!(
        out,
        Outcome {
            event: Some(SettingsEvent::Unchanged { id: SettingsId(2) }),
            ..Outcome::default()
        }
    );
    // one setting: one save, the value's change only
    let out = k.request(&set(3, "audio.dts", Value::Switch(true)));
    assert!(out.save.is_some_and(|t| t.contains("audio.dts=on")));
    let Some(SettingsEvent::Changed { by, changes, .. }) = out.event else {
        panic!("a change")
    };
    assert_eq!(
        (by, changes),
        (Some(SettingsId(3)), vec![Change::Value("audio.dts".into())])
    );
    assert_eq!(
        k.request(&set(4, "audio.dts", Value::Switch(true))),
        Outcome {
            event: Some(SettingsEvent::Unchanged { id: SettingsId(4) }),
            ..Outcome::default()
        }
    );
    // a reset: back to the value Auto had, saved
    let out = k.request(&reset(5, "audio.dts"));
    assert!(
        out.save
            .is_some_and(|t| !t.lines().any(|l| l.starts_with("audio.dts=")))
    );
    assert_eq!(
        k.snapshot().get("audio.dts").map(|s| &s.value),
        Some(&Value::Switch(false))
    );
}

/// A refusal says why, saves nothing and changes nothing.
#[test]
fn a_refusal_is_answered_and_changes_nothing() {
    let mut k = keeper();
    let before = k.snapshot();
    let cases = [
        (set(1, "no.such", Value::Switch(true)), Refusal::UnknownKey),
        (
            set(2, "video.auto", Value::Switch(false)),
            Refusal::UnknownKey,
        ),
        (
            set(3, "audio.offset_ms", Value::Text("5".into())),
            Refusal::WrongKind,
        ),
        (
            set(4, "audio.offset_ms", Value::Number(-1001)),
            Refusal::OutOfRange {
                min: -1000,
                max: 1000,
            },
        ),
        (
            set(5, "player.subtitles", Value::Choice("always".into())),
            Refusal::NotAnOption,
        ),
        (
            set(6, "player.audio_language", Value::Text("español".into())),
            Refusal::Invalid,
        ),
        (
            set(7, "audio.dts", Value::Switch(true)),
            Refusal::Auto {
                group: AutoGroup::Audio,
            },
        ),
        (
            set(8, "audio.channels", Value::Info(Some(2))),
            Refusal::ReadOnly,
        ),
        (
            reset(9, "video.hdr10"),
            Refusal::Auto {
                group: AutoGroup::Video,
            },
        ),
    ];
    for (request, refusal) in cases {
        let id = request.id();
        assert_eq!(
            k.request(&request),
            Outcome {
                event: Some(SettingsEvent::Refused { id, refusal }),
                ..Outcome::default()
            }
        );
    }
    assert_eq!(k.snapshot(), before);
    // fixed by configuration
    let lookup = |n: &str| (n == "TERN_SUBTITLES").then(|| "on".to_string());
    let (base, _) = Settings::from_lookup(lookup);
    let (prefs, _) = Prefs::new(base, &lookup, Store::new(), Store::new());
    let mut k = Keeper::new(prefs);
    let out = k.request(&set(1, "player.subtitles", Value::Choice("off".into())));
    assert_eq!(
        out.event,
        Some(SettingsEvent::Refused {
            id: SettingsId(1),
            refusal: Refusal::Fixed {
                variable: "TERN_SUBTITLES".into()
            }
        })
    );
}

/// The player gets a file's settings before its open only when they changed since it was
/// last given them; a new player gets the current ones.
#[test]
fn a_file_s_settings_are_given_before_its_open_when_they_changed() {
    let mut k = keeper();
    assert_eq!(k.for_open(), None, "the player was made with these");
    k.sink_detected(detected());
    assert_eq!(k.for_open(), None, "the TV agrees with the defaults");
    k.request(&auto(1, AutoGroup::Audio, false));
    k.request(&set(2, "audio.passthrough", Value::Switch(false)));
    let s = k.for_open().expect("changed");
    assert!(s.passthrough.is_empty());
    assert_eq!(k.for_open(), None, "given: not again");
    k.request(&set(3, "audio.offset_ms", Value::Number(50)));
    assert_eq!(k.for_open().map(|s| s.audio_offset_us), Some(50_000));
    // a new player: the settings as they are now
    assert_eq!(k.reconfigure(), k.prefs().settings());
    assert_eq!(k.for_open(), None);
}

/// Settings the player's queue didn't take are given again with the next open, even
/// unchanged; once taken, not again.
#[test]
fn settings_the_player_did_not_take_are_given_again() {
    let mut k = keeper();
    k.request(&set(1, "audio.offset_ms", Value::Number(50)));
    let s = k.for_open().expect("changed");
    k.not_given();
    assert_eq!(k.for_open(), Some(s), "again");
    assert_eq!(k.for_open(), None, "taken");
    k.reconfigure();
    k.not_given();
    assert_eq!(
        k.for_open(),
        Some(k.prefs().settings()),
        "a new player's too"
    );
}

/// Each connection detects again: the Auto groups follow the TV, its cache is saved when
/// it changed, a UI is told; the same TV again changes nothing. The TV going leaves the last
/// detection, marked as such.
#[test]
fn each_connection_detects_again() {
    let mut k = keeper();
    let out = k.sink_detected(detected());
    assert!(out.save.is_some_and(|t| t.contains("cache.sink=Test TV")));
    let Some(SettingsEvent::Changed {
        by: None,
        changes,
        settings,
    }) = out.event
    else {
        panic!("a change by the core")
    };
    assert!(changes.contains(&Change::Detection));
    assert!(changes.contains(&Change::Options("video.resolution".into())));
    assert_eq!(
        settings.detection,
        tern_api::settings::Detection::Live {
            sink: "Test TV".into()
        }
    );
    assert_eq!(out.ui_mode, None, "Auto: no mode to give");
    assert_eq!(
        k.sink_detected(detected()),
        Outcome::default(),
        "the same TV"
    );
    // another TV, without HDR or Dolby: the groups follow it
    let mut other = detected();
    other.sink = "Other TV".into();
    other.pq = false;
    other.hlg = false;
    other.formats = Formats::default();
    let out = k.sink_detected(other);
    assert!(out.save.is_some());
    assert_eq!(
        k.snapshot().get("video.hdr10").map(|s| &s.value),
        Some(&Value::Switch(false))
    );
    assert!(k.prefs().settings().passthrough.is_empty());
    // gone: no save, the detection marked as the last
    let out = k.sink_lost();
    assert_eq!(out.save, None);
    let Some(SettingsEvent::Changed { changes, .. }) = out.event else {
        panic!("a change")
    };
    assert!(changes.contains(&Change::Detection));
    assert_eq!(k.sink_lost(), Outcome::default());
}

/// The TV going gives the display no mode, even when the settings' choice now reads
/// differently (as before step 6): with no TV there is none to set.
#[test]
fn the_tv_going_gives_the_display_no_mode() {
    // Auto off with no size of the user's: the mode is Auto's (up to 1080p60) while it is there
    let (prefs, _) = Prefs::new(
        Settings::default(),
        &|_: &str| None,
        Store::new(),
        Store::parse(b"video.auto=off\n").0,
    );
    let mut k = Keeper::new(prefs);
    // a TV whose detection the store can't cache (a name it can't hold): nothing stands in
    let mut tv = detected();
    tv.sink = "Test\u{7}TV".into();
    let out = k.sink_detected(tv);
    assert_eq!(out.save, None, "no cache");
    assert_eq!(out.ui_mode, Some(Some(mode("1920x1080@60.000"))));
    let out = k.sink_lost();
    assert_eq!(k.prefs().ui_mode(), None, "it reads differently now");
    assert_eq!(out.ui_mode, None, "but the display isn't told");
    assert!(out.event.is_some(), "the UI is");
    assert_eq!(k.ui_mode(), Some(mode("1920x1080@60.000")));
    // the display's answer gives no mode either
    let out = k.ui_mode_applied(UiModeOutcome::Applied(mode("1920x1080@60.000")));
    assert_eq!(out.ui_mode, None);
    // the next detection gives it again only if it differs from the one given
    assert_eq!(k.sink_detected(detected()).ui_mode, None);
}

/// The UI mode goes to the display when the settings' choice changes, and only then.
#[test]
fn the_ui_mode_is_given_when_the_choice_changes() {
    let mut k = keeper();
    assert_eq!(k.ui_mode(), None);
    assert_eq!(k.sink_detected(detected()).ui_mode, None, "Auto: no wish");
    // Auto off: its mode, up to 1080p60 (the TV prefers 2160p60), copied
    let hd = mode("1920x1080@60");
    let out = k.request(&auto(1, AutoGroup::Video, false));
    assert!(out.save.is_some());
    assert_eq!(out.ui_mode, Some(Some(hd)));
    let uhd = mode("3840x2160@60");
    let out = k.request(&set(
        2,
        "video.resolution",
        Value::Choice("3840x2160".into()),
    ));
    assert!(out.save.is_some());
    assert_eq!(out.ui_mode, Some(Some(uhd)));
    // the display's refusal changes nothing to give; a UI is told of it
    let out = k.ui_mode_applied(UiModeOutcome::Refused {
        wanted: uhd,
        kept: Some(hd),
    });
    assert_eq!(out.ui_mode, None);
    let Some(SettingsEvent::Changed {
        changes, settings, ..
    }) = out.event
    else {
        panic!("a change")
    };
    assert_eq!(changes, [Change::UiMode]);
    assert!(matches!(
        settings.ui_mode_outcome,
        Some(tern_api::display::UiModeOutcome::Refused { .. })
    ));
    // the same TV again: nothing new
    assert_eq!(k.sink_detected(detected()).ui_mode, None);
    assert_eq!(k.ui_mode(), Some(uhd));
    // Auto on: Auto's mode, the display's
    let out = k.request(&auto(3, AutoGroup::Video, true));
    assert_eq!(out.ui_mode, Some(None));
}

/// Keep audio device alive, through the core's whole cycle: in the snapshot (a choice of its
/// own, open with the Audio group's Auto on), set by a request and saved, loaded again from
/// what was saved, given to the player with the next file's settings and not before; a value
/// it doesn't take, or of another kind, refused with nothing saved.
#[test]
fn keep_alive_goes_from_the_page_to_the_store_and_the_next_file() {
    use tern_core::settings::KeepAlive;
    let mut k = keeper();
    k.sink_detected(detected());
    let s = k.snapshot();
    let keep = s.get("audio.keep_alive").expect("the setting");
    assert_eq!(
        keep.kind,
        tern_api::settings::Kind::Choice {
            options: ["off", "1", "5", "15", "30", "60", "always"]
                .map(String::from)
                .to_vec()
        }
    );
    assert_eq!(
        (
            &keep.value,
            keep.group,
            &keep.auto,
            &keep.lock,
            keep.applies
        ),
        (
            &Value::Choice("always".into()),
            None,
            &None,
            &tern_api::settings::Lock::Open,
            Some(tern_api::settings::Applies::NextFile)
        )
    );
    assert!(s.auto(AutoGroup::Audio), "open while Auto is on");
    assert_eq!(k.for_open(), None, "the player has Always already");
    // set: saved once, told, given with the next open only
    let out = k.request(&set(1, "audio.keep_alive", Value::Choice("off".into())));
    let text = out.save.expect("saved");
    assert!(text.lines().any(|l| l == "audio.keep_alive=off"), "{text}");
    let Some(SettingsEvent::Changed { by, changes, .. }) = out.event else {
        panic!("a change")
    };
    assert_eq!(
        (by, changes),
        (
            Some(SettingsId(1)),
            vec![Change::Value("audio.keep_alive".into())]
        )
    );
    assert_eq!(
        k.for_open().map(|s| s.audio_keep_alive),
        Some(KeepAlive::Off)
    );
    assert_eq!(k.for_open(), None, "given once");
    // refused: no save, nothing changed
    let before = k.snapshot();
    for (r, refusal) in [
        (
            set(2, "audio.keep_alive", Value::Choice("45".into())),
            Refusal::NotAnOption,
        ),
        (
            set(3, "audio.keep_alive", Value::Choice(String::new())),
            Refusal::NotAnOption,
        ),
        (
            set(4, "audio.keep_alive", Value::Number(15)),
            Refusal::WrongKind,
        ),
        (
            set(5, "audio.keep_alive", Value::Switch(true)),
            Refusal::WrongKind,
        ),
    ] {
        let id = r.id();
        assert_eq!(
            k.request(&r),
            Outcome {
                event: Some(SettingsEvent::Refused { id, refusal }),
                ..Outcome::default()
            }
        );
    }
    assert_eq!(k.snapshot(), before);
    // the program started again on the saved store: the value holds, and the player is made
    // with it
    let (prefs, warnings) = Prefs::new(
        Settings::default(),
        &|_: &str| None,
        Store::new(),
        Store::parse(text.as_bytes()).0,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot().get("audio.keep_alive").map(|s| &s.value),
        Some(&Value::Choice("off".into()))
    );
    assert_eq!(k.prefs().settings().audio_keep_alive, KeepAlive::Off);
    // the variable wins over the store, and the page can't change it
    let lookup = |n: &str| (n == "TERN_AUDIO_KEEPALIVE").then(|| "always".to_string());
    let (base, _) = Settings::from_lookup(lookup);
    let (prefs, _) = Prefs::new(base, &lookup, Store::new(), Store::parse(text.as_bytes()).0);
    let mut k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot()
            .get("audio.keep_alive")
            .map(|s| (&s.value, &s.lock)),
        Some((
            &Value::Choice("always".into()),
            &tern_api::settings::Lock::Fixed {
                variable: "TERN_AUDIO_KEEPALIVE".into(),
                value: "always".into()
            }
        ))
    );
    assert_eq!(k.prefs().settings().audio_keep_alive, KeepAlive::Always);
    assert_eq!(
        k.request(&set(6, "audio.keep_alive", Value::Choice("5".into())))
            .event,
        Some(SettingsEvent::Refused {
            id: SettingsId(6),
            refusal: Refusal::Fixed {
                variable: "TERN_AUDIO_KEEPALIVE".into()
            }
        })
    );
}

/// Idle signal for TrueHD, through the core's whole cycle: in the snapshot (a choice of its
/// own, empty MAT frames, open with the Audio group's Auto on), set by a request and saved, loaded
/// again from what was saved, given to the player with the next file's settings and not
/// before (the other formats' idle fill untouched); a value it doesn't take refused with
/// nothing saved; the variable fixing it.
#[test]
fn the_truehd_idle_signal_goes_from_the_page_to_the_store_and_the_next_file() {
    use tern_core::settings::IdleFill;
    let mut k = keeper();
    k.sink_detected(detected());
    let s = k.snapshot();
    let idle = s.get("audio.idle_truehd").expect("the setting");
    assert_eq!(
        idle.kind,
        tern_api::settings::Kind::Choice {
            options: ["mat", "pause", "zeros"].map(String::from).to_vec()
        }
    );
    assert_eq!(
        (
            &idle.value,
            idle.group,
            &idle.auto,
            &idle.lock,
            idle.applies
        ),
        (
            &Value::Choice("mat".into()),
            None,
            &None,
            &tern_api::settings::Lock::Open,
            Some(tern_api::settings::Applies::NextFile)
        )
    );
    assert!(s.auto(AutoGroup::Audio), "open while Auto is on");
    assert_eq!(
        k.for_open(),
        None,
        "the player has empty MAT frames already"
    );
    // set: saved once, told, given with the next open only
    let out = k.request(&set(1, "audio.idle_truehd", Value::Choice("zeros".into())));
    let text = out.save.expect("saved");
    assert!(
        text.lines().any(|l| l == "audio.idle_truehd=zeros"),
        "{text}"
    );
    let Some(SettingsEvent::Changed { by, changes, .. }) = out.event else {
        panic!("a change")
    };
    assert_eq!(
        (by, changes),
        (
            Some(SettingsId(1)),
            vec![Change::Value("audio.idle_truehd".into())]
        )
    );
    assert_eq!(
        k.for_open().map(|s| (s.audio_idle_truehd, s.audio_idle)),
        Some((IdleFill::Zeros, IdleFill::PauseBursts))
    );
    assert_eq!(k.for_open(), None, "given once");
    // refused: no save, nothing changed
    let before = k.snapshot();
    for (r, refusal) in [
        (
            set(2, "audio.idle_truehd", Value::Choice("silence".into())),
            Refusal::NotAnOption,
        ),
        (
            set(3, "audio.idle_truehd", Value::Switch(false)),
            Refusal::WrongKind,
        ),
    ] {
        let id = r.id();
        assert_eq!(
            k.request(&r),
            Outcome {
                event: Some(SettingsEvent::Refused { id, refusal }),
                ..Outcome::default()
            }
        );
    }
    assert_eq!(k.snapshot(), before);
    // the program started again on the saved store: the value holds, and the player is made
    // with it
    let (prefs, warnings) = Prefs::new(
        Settings::default(),
        &|_: &str| None,
        Store::new(),
        Store::parse(text.as_bytes()).0,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot().get("audio.idle_truehd").map(|s| &s.value),
        Some(&Value::Choice("zeros".into()))
    );
    assert_eq!(k.prefs().settings().audio_idle_truehd, IdleFill::Zeros);
    // the variable wins over the store, and the page can't change it
    let lookup = |n: &str| (n == "TERN_AUDIO_IDLE_TRUEHD").then(|| "pause".to_string());
    let (base, _) = Settings::from_lookup(lookup);
    let (prefs, _) = Prefs::new(base, &lookup, Store::new(), Store::parse(text.as_bytes()).0);
    let mut k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot()
            .get("audio.idle_truehd")
            .map(|s| (&s.value, &s.lock)),
        Some((
            &Value::Choice("pause".into()),
            &tern_api::settings::Lock::Fixed {
                variable: "TERN_AUDIO_IDLE_TRUEHD".into(),
                value: "pause".into()
            }
        ))
    );
    assert_eq!(
        k.prefs().settings().audio_idle_truehd,
        IdleFill::PauseBursts
    );
    assert_eq!(
        k.request(&set(4, "audio.idle_truehd", Value::Choice("zeros".into())))
            .event,
        Some(SettingsEvent::Refused {
            id: SettingsId(4),
            refusal: Refusal::Fixed {
                variable: "TERN_AUDIO_IDLE_TRUEHD".into()
            }
        })
    );
}

/// Idle signal for PCM, through the core's whole cycle: in the snapshot (a choice of its own,
/// low-level noise, open with the Audio group's Auto on), set by a request and saved, loaded
/// again from what was saved, given to the player with the next file's settings and not
/// before (the compressed formats' fills untouched); a value it doesn't take refused with
/// nothing saved; the variable fixing it.
#[test]
fn the_pcm_idle_signal_goes_from_the_page_to_the_store_and_the_next_file() {
    use tern_core::settings::{IdleFill, PcmIdle};
    let mut k = keeper();
    k.sink_detected(detected());
    let s = k.snapshot();
    let idle = s.get("audio.idle_pcm").expect("the setting");
    assert_eq!(
        idle.kind,
        tern_api::settings::Kind::Choice {
            options: ["noise", "zeros"].map(String::from).to_vec()
        }
    );
    assert_eq!(
        (
            &idle.value,
            idle.group,
            &idle.auto,
            &idle.lock,
            idle.applies
        ),
        (
            &Value::Choice("noise".into()),
            None,
            &None,
            &tern_api::settings::Lock::Open,
            Some(tern_api::settings::Applies::NextFile)
        )
    );
    assert_eq!(k.for_open(), None, "the player has noise already");
    // set: saved once, told, given with the next open only
    let out = k.request(&set(1, "audio.idle_pcm", Value::Choice("zeros".into())));
    let text = out.save.expect("saved");
    assert!(text.lines().any(|l| l == "audio.idle_pcm=zeros"), "{text}");
    let Some(SettingsEvent::Changed { by, changes, .. }) = out.event else {
        panic!("a change")
    };
    assert_eq!(
        (by, changes),
        (
            Some(SettingsId(1)),
            vec![Change::Value("audio.idle_pcm".into())]
        )
    );
    assert_eq!(
        k.for_open()
            .map(|s| (s.audio_idle_pcm, s.audio_idle_truehd, s.audio_idle)),
        Some((PcmIdle::Zeros, IdleFill::EmptyMat, IdleFill::PauseBursts))
    );
    assert_eq!(k.for_open(), None, "given once");
    // refused: no save, nothing changed
    let before = k.snapshot();
    for (r, refusal) in [
        (
            set(2, "audio.idle_pcm", Value::Choice("pause".into())),
            Refusal::NotAnOption,
        ),
        (
            set(3, "audio.idle_pcm", Value::Switch(false)),
            Refusal::WrongKind,
        ),
    ] {
        let id = r.id();
        assert_eq!(
            k.request(&r),
            Outcome {
                event: Some(SettingsEvent::Refused { id, refusal }),
                ..Outcome::default()
            }
        );
    }
    assert_eq!(k.snapshot(), before);
    // the program started again on the saved store: the value holds
    let (prefs, warnings) = Prefs::new(
        Settings::default(),
        &|_: &str| None,
        Store::new(),
        Store::parse(text.as_bytes()).0,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot().get("audio.idle_pcm").map(|s| &s.value),
        Some(&Value::Choice("zeros".into()))
    );
    assert_eq!(k.prefs().settings().audio_idle_pcm, PcmIdle::Zeros);
    // the variable wins over the store, and the page can't change it
    let lookup = |n: &str| (n == "TERN_AUDIO_IDLE_PCM").then(|| "noise".to_string());
    let (base, _) = Settings::from_lookup(lookup);
    let (prefs, _) = Prefs::new(base, &lookup, Store::new(), Store::parse(text.as_bytes()).0);
    let mut k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot()
            .get("audio.idle_pcm")
            .map(|s| (&s.value, &s.lock)),
        Some((
            &Value::Choice("noise".into()),
            &tern_api::settings::Lock::Fixed {
                variable: "TERN_AUDIO_IDLE_PCM".into(),
                value: "noise".into()
            }
        ))
    );
    assert_eq!(k.prefs().settings().audio_idle_pcm, PcmIdle::Noise);
    assert_eq!(
        k.request(&set(4, "audio.idle_pcm", Value::Choice("zeros".into())))
            .event,
        Some(SettingsEvent::Refused {
            id: SettingsId(4),
            refusal: Refusal::Fixed {
                variable: "TERN_AUDIO_IDLE_PCM".into()
            }
        })
    );
}

/// Frosted glass, a UI's look, through the core's whole cycle: in the snapshot (a percentage
/// of its own, 30, open, at once), set by a request and saved, told to the UI as a change of
/// its value (no UI mode asked of the display), loaded again from what was saved; out of
/// range refused with nothing saved; the variable fixing it.
#[test]
fn the_glass_frost_goes_from_a_ui_to_the_store_and_back_to_it() {
    use tern_api::settings::{Applies, Kind, Lock, Unit};
    let mut k = keeper();
    let s = k.snapshot();
    let frost = s.get("ui.glass_frost").expect("the setting");
    assert_eq!(
        (
            &frost.kind,
            &frost.value,
            frost.group,
            &frost.lock,
            frost.applies
        ),
        (
            &Kind::Number {
                min: 0,
                max: 100,
                step: 10,
                unit: Unit::Percent
            },
            &Value::Number(30),
            None,
            &Lock::Open,
            Some(Applies::Now)
        )
    );
    // set: saved, told, nothing asked of the display
    let out = k.request(&set(1, "ui.glass_frost", Value::Number(70)));
    let text = out.save.expect("saved");
    assert!(text.lines().any(|l| l == "ui.glass_frost=70"), "{text}");
    assert_eq!(out.ui_mode, None);
    let Some(SettingsEvent::Changed {
        by,
        changes,
        settings,
    }) = out.event
    else {
        panic!("a change")
    };
    assert_eq!(
        (by, changes),
        (
            Some(SettingsId(1)),
            vec![Change::Value("ui.glass_frost".into())]
        )
    );
    assert_eq!(
        settings.get("ui.glass_frost").map(|s| &s.value),
        Some(&Value::Number(70))
    );
    assert_eq!(k.prefs().settings().ui_glass_frost, 70);
    // refused: out of range, no save, nothing changed
    let before = k.snapshot();
    assert_eq!(
        k.request(&set(2, "ui.glass_frost", Value::Number(101))),
        Outcome {
            event: Some(SettingsEvent::Refused {
                id: SettingsId(2),
                refusal: Refusal::OutOfRange { min: 0, max: 100 }
            }),
            ..Outcome::default()
        }
    );
    assert_eq!(k.snapshot(), before);
    // the program started again on the saved store: the value holds
    let (prefs, warnings) = Prefs::new(
        Settings::default(),
        &|_: &str| None,
        Store::new(),
        Store::parse(text.as_bytes()).0,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        Keeper::new(prefs)
            .snapshot()
            .get("ui.glass_frost")
            .map(|s| &s.value),
        Some(&Value::Number(70))
    );
    // the variable wins over the store, and a UI can't change it
    let lookup = |n: &str| (n == "TERN_UI_GLASS_FROST").then(|| "20".to_string());
    let (base, _) = Settings::from_lookup(lookup);
    let (prefs, _) = Prefs::new(base, &lookup, Store::new(), Store::parse(text.as_bytes()).0);
    let mut k = Keeper::new(prefs);
    assert_eq!(
        k.snapshot()
            .get("ui.glass_frost")
            .map(|s| (&s.value, &s.lock)),
        Some((
            &Value::Number(20),
            &Lock::Fixed {
                variable: "TERN_UI_GLASS_FROST".into(),
                value: "20".into()
            }
        ))
    );
    assert_eq!(
        k.request(&set(3, "ui.glass_frost", Value::Number(50)))
            .event,
        Some(SettingsEvent::Refused {
            id: SettingsId(3),
            refusal: Refusal::Fixed {
                variable: "TERN_UI_GLASS_FROST".into()
            }
        })
    );
}

/// The API's fake settings, which a UI's tests run against, give what the core gives: the
/// same snapshots and the same answers, from nothing detected through a TV, every kind of
/// change, refusals, the TV going and the display's answer.
#[test]
fn the_fake_core_s_settings_are_the_core_s() {
    let mut k = keeper();
    let mut fake = FakeSettings::new();
    assert_eq!(k.snapshot(), fake.snapshot(), "nothing detected");
    assert_eq!(k.sink_detected(detected()).event, fake.connect(fake_tv()));
    assert_eq!(k.snapshot(), fake.snapshot(), "a TV");
    let item = |item: &str, on| {
        Value::List(vec![ListItem {
            item: item.into(),
            on,
        }])
    };
    let requests = [
        set(1, "audio.dts", Value::Switch(true)),
        auto(2, AutoGroup::Audio, false),
        set(3, "audio.dts", Value::Switch(true)),
        set(4, "audio.passthrough", Value::Switch(false)),
        set(5, "video.modes", item("1920x1080@23.976", false)),
        auto(6, AutoGroup::Video, false),
        set(7, "video.resolution", Value::Choice("1920x1080".into())),
        set(8, "video.refresh_rate", Value::Choice("50.000".into())),
        set(9, "video.refresh_rate", Value::Choice("75.000".into())),
        set(10, "video.resolution", Value::Choice("3840x2160".into())),
        set(11, "video.modes", item("1920x1080@23.976", false)),
        set(12, "video.modes", item("640x480@60.000", false)),
        set(13, "video.hlg", Value::Switch(false)),
        set(14, "audio.offset_ms", Value::Number(50)),
        set(15, "audio.offset_ms", Value::Number(5000)),
        set(16, "video.refresh_change_delay_ms", Value::Number(1500)),
        set(17, "player.subtitles", Value::Choice("on".into())),
        set(18, "player.subtitle_language", Value::Text("deu".into())),
        set(19, "player.audio_language", Value::Text("jpn,eng".into())),
        set(20, "player.audio_language", Value::Text("español".into())),
        set(21, "cec.device_type", Value::Choice("recording".into())),
        set(22, "audio.channels", Value::Info(Some(2))),
        set(23, "no.such", Value::Switch(true)),
        set(24, "audio.offset_ms", Value::Switch(true)),
        reset(25, "audio.offset_ms"),
        reset(26, "video.modes"),
        auto(27, AutoGroup::Audio, true),
        reset(28, "audio.dts"),
        set(29, "audio.keep_alive", Value::Choice("60".into())),
        set(30, "audio.keep_alive", Value::Choice("60".into())),
        set(31, "audio.keep_alive", Value::Choice("45".into())),
        set(32, "audio.keep_alive", Value::Number(15)),
        auto(33, AutoGroup::Audio, false),
        set(34, "audio.keep_alive", Value::Choice("15".into())),
        auto(35, AutoGroup::Audio, true),
        reset(36, "audio.keep_alive"),
        set(37, "audio.idle_truehd", Value::Choice("zeros".into())),
        set(38, "audio.idle_truehd", Value::Choice("zeros".into())),
        set(39, "audio.idle_truehd", Value::Choice("silence".into())),
        set(40, "audio.idle_truehd", Value::Switch(true)),
        auto(41, AutoGroup::Audio, false),
        set(42, "audio.idle_truehd", Value::Choice("pause".into())),
        set(43, "audio.idle_truehd", Value::Choice("zeros".into())),
        auto(44, AutoGroup::Audio, true),
        reset(45, "audio.idle_truehd"),
        set(46, "audio.idle_truehd", Value::Choice("mat".into())),
        set(47, "audio.idle_truehd", Value::Choice("pause".into())),
        set(48, "audio.idle_pcm", Value::Choice("zeros".into())),
        set(49, "audio.idle_pcm", Value::Choice("zeros".into())),
        set(50, "audio.idle_pcm", Value::Choice("pause".into())),
        set(51, "audio.idle_pcm", Value::Switch(true)),
        auto(52, AutoGroup::Audio, false),
        set(53, "audio.idle_pcm", Value::Choice("noise".into())),
        set(54, "audio.idle_pcm", Value::Choice("zeros".into())),
        auto(55, AutoGroup::Audio, true),
        reset(56, "audio.idle_pcm"),
        reset(57, "audio.idle_truehd"),
        set(58, "ui.glass_frost", Value::Number(80)),
        set(59, "ui.glass_frost", Value::Number(80)),
        set(60, "ui.glass_frost", Value::Number(110)),
        set(61, "ui.glass_frost", Value::Choice("80".into())),
        auto(62, AutoGroup::Video, true),
        set(63, "ui.glass_frost", Value::Number(0)),
        reset(64, "ui.glass_frost"),
        set(65, "interface.hero_seconds", Value::Number(12)),
        set(66, "interface.hero_seconds", Value::Number(12)),
        set(67, "interface.hero_seconds", Value::Number(3)),
        set(68, "interface.hero_seconds", Value::Number(31)),
        set(69, "interface.hero_seconds", Value::Text("12".into())),
        reset(70, "interface.hero_seconds"),
        set(
            71,
            "interface.time_zone",
            Value::Text(" Europe/Paris ".into()),
        ),
        set(
            72,
            "interface.time_zone",
            Value::Text("Europe/Paris".into()),
        ),
        set(
            73,
            "interface.time_zone",
            Value::Text("../etc/passwd".into()),
        ),
        set(
            74,
            "interface.time_zone",
            Value::Text("/Europe/Paris".into()),
        ),
        set(75, "interface.time_zone", Value::Choice("UTC".into())),
        set(76, "interface.time_zone", Value::Text(String::new())),
        set(77, "interface.time_zone", Value::Text("UTC".into())),
        reset(78, "interface.time_zone"),
        set(
            79,
            "radarr.url",
            Value::Text(" HTTP://192.0.2.10:7878/radarr/ ".into()),
        ),
        set(80, "radarr.url", Value::Text("192.0.2.10:7878".into())),
        set(
            81,
            "sonarr.url",
            Value::Text("https://[2001:db8::10]:8989".into()),
        ),
        set(
            82,
            "sonarr.url",
            Value::Text("http://a@sonarr.example.test".into()),
        ),
        set(83, "radarr.api_key", Value::Text("0123456789abcdef".into())),
        set(
            84,
            "radarr.quality_profile",
            Value::Text(" HD-1080p ".into()),
        ),
        set(
            85,
            "radarr.root_folder",
            Value::Text("/data/\u{202e}x".into()),
        ),
        set(86, "sonarr.root_folder", Value::Text("D:\\Shows".into())),
        set(87, "radarr.search_on_add", Value::Switch(false)),
        set(88, "radarr.url", Value::Choice("x".into())),
        reset(89, "radarr.url"),
        reset(90, "radarr.api_key"),
        // a key stays with its server: kept for a new base path, cleared for a new port
        set(
            91,
            "radarr.url",
            Value::Text("http://192.0.2.10:7878".into()),
        ),
        set(92, "radarr.api_key", Value::Text("0123456789abcdef".into())),
        set(
            93,
            "radarr.url",
            Value::Text("http://192.0.2.10:7878/r/".into()),
        ),
        set(
            94,
            "radarr.url",
            Value::Text("HTTP://192.0.2.10:7879".into()),
        ),
        set(95, "sonarr.api_key", Value::Text("0123456789abcdef".into())),
        set(
            96,
            "sonarr.url",
            Value::Text("https://SONARR.example.test:443".into()),
        ),
        set(
            97,
            "sonarr.url",
            Value::Text("http://sonarr.example.test".into()),
        ),
        set(
            98,
            "library.opensubtitles_key",
            Value::Text(" app-key-invented ".into()),
        ),
        set(
            99,
            "library.opensubtitles_user",
            Value::Text(" someone ".into()),
        ),
        set(
            100,
            "library.opensubtitles_password",
            Value::Text("in vented-Wörd".into()),
        ),
        set(
            101,
            "library.opensubtitles_password",
            Value::Text(" spaced".into()),
        ),
        set(
            102,
            "library.opensubtitles_password",
            Value::Text("a\tb".into()),
        ),
        set(103, "library.opensubtitles_key", Value::Text("a b".into())),
        set(
            104,
            "library.opensubtitles_password",
            Value::Choice("x".into()),
        ),
        reset(105, "library.opensubtitles_password"),
        set(106, "library.opensubtitles_key", Value::Text(String::new())),
        set(107, "player.skip_steps", item("60", true)),
        set(108, "player.skip_steps", item("60", true)),
        set(109, "player.skip_steps", item("-10", false)),
        set(110, "player.skip_steps", item("7", true)),
        set(111, "player.skip_steps", Value::Text("-10,10".into())),
        set(
            112,
            "player.skip_steps",
            Value::List(
                (SKIP_STEPS.iter().map(|s| ListItem {
                    item: s.to_string(),
                    on: false,
                }))
                .collect(),
            ),
        ),
        set(113, "player.skip_steps", item("-3600", true)),
        reset(114, "player.skip_steps"),
        reset(115, "player.skip_steps"),
        set(116, "player.skip_delay", Value::Number(0)),
        set(117, "player.skip_delay", Value::Number(3000)),
        set(118, "player.skip_delay", Value::Number(3250)),
        set(119, "player.skip_delay", item("10", true)),
        reset(120, "player.skip_delay"),
    ];
    for r in &requests {
        assert_eq!(k.request(r).event, Some(fake.request(r)), "{r:?}");
        assert_eq!(k.snapshot(), fake.snapshot(), "{r:?}");
    }
    assert_eq!(k.sink_lost().event, fake.disconnect());
    assert_eq!(k.snapshot(), fake.snapshot(), "the TV gone");
    let outcome = UiModeOutcome::NotOffered {
        wanted: mode("3840x2160@60"),
        used: Some(mode("1920x1080@60")),
    };
    assert_eq!(
        k.ui_mode_applied(outcome).event,
        fake.ui_mode_applied(api::ui_mode_outcome(outcome))
    );
    assert_eq!(k.sink_detected(detected()).event, fake.connect(fake_tv()));
    assert_eq!(k.snapshot(), fake.snapshot(), "the TV back");
}

/// The time zone is applied before it changes: the applier is given the zone (empty:
/// automatic) at every set or reset, the same zone picked again included (it re-applies it);
/// its refusal is the request's and the setting stays as it was (no save, no change told);
/// its success changes the setting as any.
#[test]
fn the_time_zone_is_applied_before_it_changes_and_a_refusal_keeps_it() {
    let mut k =
        Keeper::new(Prefs::defaults().with_time_zones(vec!["Europe/Paris".into(), "UTC".into()]));
    let suggestions = match &k
        .snapshot()
        .get("interface.time_zone")
        .expect("a zone")
        .kind
    {
        tern_api::settings::Kind::Text { rule, suggestions } => {
            assert_eq!(*rule, tern_api::settings::TextRule::TimeZone);
            suggestions.clone()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(suggestions, ["", "Europe/Paris", "UTC"]);
    let mut asked: Vec<String> = Vec::new();
    let mut refuse = false;
    let request = |k: &mut Keeper, r: &SettingsRequest, refuse: bool, asked: &mut Vec<String>| {
        k.request_with(r, &mut |change| {
            let OnTheBox::TimeZone(zone) = change else {
                panic!("{change:?}")
            };
            asked.push(zone.to_string());
            if refuse {
                Err(tern_core::prefs::Refusal::Invalid)
            } else {
                Ok(())
            }
        })
    };
    let zone = |k: &Keeper| {
        k.snapshot()
            .get("interface.time_zone")
            .map(|s| s.value.clone())
    };
    // set: applied, then changed and saved
    let out = request(
        &mut k,
        &set(1, "interface.time_zone", Value::Text("Europe/Paris".into())),
        refuse,
        &mut asked,
    );
    assert_eq!(asked, ["Europe/Paris"]);
    assert!(
        out.save
            .is_some_and(|t| t.contains("interface.time_zone=Europe/Paris"))
    );
    assert!(matches!(
        out.event,
        Some(SettingsEvent::Changed { by: Some(SettingsId(1)), ref changes, .. })
            if changes == &[Change::Value("interface.time_zone".into())]
    ));
    // the same again: applied again (the box may have lost it), the setting unchanged
    let out = request(
        &mut k,
        &set(2, "interface.time_zone", Value::Text("Europe/Paris".into())),
        refuse,
        &mut asked,
    );
    assert_eq!(asked, ["Europe/Paris", "Europe/Paris"]);
    assert_eq!(out.save, None);
    assert_eq!(
        out.event,
        Some(SettingsEvent::Unchanged { id: SettingsId(2) })
    );
    // a name the rule doesn't take: refused by the settings, never applied
    let out = request(
        &mut k,
        &set(3, "interface.time_zone", Value::Text("../x".into())),
        refuse,
        &mut asked,
    );
    assert_eq!(asked.len(), 2);
    assert_eq!(
        out.event,
        Some(SettingsEvent::Refused {
            id: SettingsId(3),
            refusal: Refusal::Invalid
        })
    );
    // the applier refuses (a zone the system lacks, a file that can't be written): the
    // request is refused, the setting kept, nothing saved
    refuse = true;
    let out = request(
        &mut k,
        &set(4, "interface.time_zone", Value::Text("Asia/Nowhere".into())),
        refuse,
        &mut asked,
    );
    assert_eq!(asked, ["Europe/Paris", "Europe/Paris", "Asia/Nowhere"]);
    assert_eq!(
        out,
        Outcome {
            event: Some(SettingsEvent::Refused {
                id: SettingsId(4),
                refusal: Refusal::Invalid
            }),
            ..Outcome::default()
        }
    );
    assert_eq!(zone(&k), Some(Value::Text("Europe/Paris".into())));
    assert_eq!(k.prefs().time_zone(), "Europe/Paris");
    let out = request(&mut k, &reset(5, "interface.time_zone"), refuse, &mut asked);
    assert_eq!(asked.last().map(String::as_str), Some(""));
    assert!(matches!(out.event, Some(SettingsEvent::Refused { .. })));
    assert_eq!(k.prefs().time_zone(), "Europe/Paris");
    // reset, applied: automatic
    refuse = false;
    let out = request(&mut k, &reset(6, "interface.time_zone"), refuse, &mut asked);
    assert_eq!(asked.last().map(String::as_str), Some(""));
    assert!(out.save.is_some_and(|t| !t.contains("interface.time_zone")));
    assert_eq!(zone(&k), Some(Value::Text(String::new())));
    // automatic picked again, as Settings shows it: applied again
    let n = asked.len();
    let out = request(
        &mut k,
        &set(10, "interface.time_zone", Value::Text(String::new())),
        refuse,
        &mut asked,
    );
    assert_eq!(asked.len(), n + 1);
    assert_eq!(asked.last().map(String::as_str), Some(""));
    assert!(matches!(
        out.event,
        Some(SettingsEvent::Changed { .. } | SettingsEvent::Unchanged { .. })
    ));
    assert_eq!(zone(&k), Some(Value::Text(String::new())));
    // another setting never asks the applier
    let n = asked.len();
    request(
        &mut k,
        &set(7, "interface.hero_seconds", Value::Number(20)),
        true,
        &mut asked,
    );
    request(&mut k, &auto(8, AutoGroup::Video, false), true, &mut asked);
    assert_eq!(asked.len(), n);
    assert_eq!(
        k.snapshot()
            .get("interface.hero_seconds")
            .map(|s| s.value.clone()),
        Some(Value::Number(20))
    );
    // without an applier (`request`): the store only
    let out = k.request(&set(9, "interface.time_zone", Value::Text("UTC".into())));
    assert!(
        out.save
            .is_some_and(|t| t.contains("interface.time_zone=UTC"))
    );
}

/// The network wait is kept on the box before it changes, as the time zone is: the applier is
/// given what the request leaves (on after a reset) at every set or reset, the same value
/// again included; its refusal is the request's and the setting stays as it was.
#[test]
fn the_network_wait_is_applied_before_it_changes_and_a_refusal_keeps_it() {
    let mut k = Keeper::new(Prefs::defaults());
    let mut asked: Vec<OnTheBox<'static>> = Vec::new();
    let request = |k: &mut Keeper, r: &SettingsRequest, refuse: bool, asked: &mut Vec<_>| {
        k.request_with(r, &mut |change| {
            let OnTheBox::NetworkWait(on) = change else {
                panic!("{change:?}")
            };
            asked.push(OnTheBox::NetworkWait(on));
            if refuse {
                Err(tern_core::prefs::Refusal::Failed)
            } else {
                Ok(())
            }
        })
    };
    let wait = |k: &Keeper| {
        k.snapshot()
            .get("network.wait_at_boot")
            .map(|s| s.value.clone())
    };
    assert_eq!(wait(&k), Some(Value::Switch(true)));
    // off: applied, then changed and saved
    let out = request(
        &mut k,
        &set(1, "network.wait_at_boot", Value::Switch(false)),
        false,
        &mut asked,
    );
    assert_eq!(asked, [OnTheBox::NetworkWait(false)]);
    assert!(
        out.save
            .is_some_and(|t| t.contains("network.wait_at_boot=off"))
    );
    assert!(matches!(
        out.event,
        Some(SettingsEvent::Changed { by: Some(SettingsId(1)), ref changes, .. })
            if changes == &[Change::Value("network.wait_at_boot".into())]
    ));
    // off again: applied again, the setting unchanged
    let out = request(
        &mut k,
        &set(2, "network.wait_at_boot", Value::Switch(false)),
        false,
        &mut asked,
    );
    assert_eq!(asked.len(), 2);
    assert_eq!(
        out.event,
        Some(SettingsEvent::Unchanged { id: SettingsId(2) })
    );
    // the applier refuses (a marker that can't be removed): refused, kept, nothing saved
    let out = request(&mut k, &reset(3, "network.wait_at_boot"), true, &mut asked);
    assert_eq!(asked.last(), Some(&OnTheBox::NetworkWait(true)));
    assert_eq!(
        out,
        Outcome {
            event: Some(SettingsEvent::Refused {
                id: SettingsId(3),
                refusal: Refusal::Failed
            }),
            ..Outcome::default()
        }
    );
    assert_eq!(wait(&k), Some(Value::Switch(false)));
    // reset, applied: on, the store's line gone
    let out = request(&mut k, &reset(4, "network.wait_at_boot"), false, &mut asked);
    assert_eq!(asked.last(), Some(&OnTheBox::NetworkWait(true)));
    assert!(
        out.save
            .is_some_and(|t| !t.contains("network.wait_at_boot"))
    );
    assert_eq!(wait(&k), Some(Value::Switch(true)));
    // a wrong kind: refused by the settings, never applied
    let n = asked.len();
    let out = request(
        &mut k,
        &set(5, "network.wait_at_boot", Value::Number(1)),
        false,
        &mut asked,
    );
    assert_eq!(asked.len(), n);
    assert!(matches!(out.event, Some(SettingsEvent::Refused { .. })));
}

/// A backup's settings in place of today's: what is kept on the box applied first, one that is
/// refused undoing the other and changing nothing; saved and told once, as the core's change;
/// what is taken only at the next start said.
#[test]
fn a_backup_s_settings_replace_today_s_or_change_nothing() {
    use tern_core::store::Store;
    let zones = || Prefs::defaults().with_time_zones(vec!["Europe/Paris".into(), "UTC".into()]);
    let mut k = Keeper::new(zones());
    k.request(&set(1, "ui.glass_frost", Value::Number(40)));
    k.request(&set(2, "interface.time_zone", Value::Text("UTC".into())));
    let mut old = Store::new();
    old.set("interface.time_zone", "Europe/Paris");
    old.set("network.wait_at_boot", "off");
    old.set("some.old_setting", "1");
    let before = k.snapshot();
    let mut applied = Vec::new();
    let restore = |k: &mut Keeper, refuse: bool, applied: &mut Vec<String>| {
        k.restore(old.clone(), &mut |change| {
            applied.push(format!("{change:?}"));
            match change {
                OnTheBox::NetworkWait(_) if refuse => Err(tern_core::prefs::Refusal::Invalid),
                _ => Ok(()),
            }
        })
    };
    assert!(restore(&mut k, true, &mut applied).is_err());
    assert_eq!(k.snapshot(), before);
    assert_eq!(applied.len(), 3);
    assert!(
        applied[0].contains("Paris") && applied[2].contains("UTC"),
        "{applied:?}"
    );
    applied.clear();
    let (out, later, tidied) = restore(&mut k, false, &mut applied).expect("restored");
    assert_eq!(applied.len(), 2);
    assert_eq!(tidied.pruned, ["some.old_setting"]);
    assert!(later, "the wait is the next start's");
    let text = out.save.expect("saved");
    assert!(
        text.contains("Europe/Paris")
            && !text.contains("glass_frost")
            && !text.contains("some.old"),
        "{text}"
    );
    assert!(matches!(
        out.event,
        Some(SettingsEvent::Changed { by: None, .. })
    ));
    // the same again: nothing to save, nothing left for the next start
    let (out, later, _) = restore(&mut k, false, &mut applied).expect("restored");
    assert!(out.save.is_none() && out.event.is_none() && !later);
}
