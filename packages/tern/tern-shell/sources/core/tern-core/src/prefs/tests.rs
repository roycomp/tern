// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings' values, layers, locks and changes. How a page words them is the text UI's
//! (its `settings::page` tests, some under the same names as these).

use std::collections::HashMap;

use super::*;
use crate::edid::{Edid, SinkHdr};
use crate::iec61937::Sad;
use crate::mode::{ModeTiming, TYPE_PREFERRED};
use crate::subtitle::SubtitleMode;

fn mode(w: u16, h: u16, clock_khz: u32, htotal: u16, vtotal: u16, preferred: bool) -> ModeTiming {
    ModeTiming {
        clock_khz,
        hdisplay: w,
        vdisplay: h,
        htotal,
        vtotal,
        type_: if preferred { TYPE_PREFERRED } else { 0 },
        ..Default::default()
    }
}

fn tv_modes() -> Vec<ModeTiming> {
    vec![
        mode(3840, 2160, 594000, 4400, 2250, true),  // 60
        mode(3840, 2160, 296703, 5500, 2250, false), // 23.976
        mode(1920, 1080, 148500, 2200, 1125, false), // 60
        mode(1920, 1080, 148500, 2640, 1125, false), // 50
        mode(1920, 1080, 74176, 2750, 1125, false),  // 23.976
    ]
}

fn sads_dolby() -> Vec<Sad> {
    vec![
        Sad::from_bytes([0x09, 0x07, 0x07]), // LPCM 2 ch
        Sad::from_bytes([0x15, 0x07, 0x50]), // AC3 6 ch
        Sad::from_bytes([0x57, 0x06, 0x01]), // E-AC3 8 ch
        Sad::from_bytes([0x67, 0x54, 0x01]), // TrueHD 8 ch
    ]
}

fn edid(pq: bool, sads: Vec<Sad>) -> Edid {
    Edid {
        manufacturer: "TST".into(),
        monitor_name: Some("Test TV".into()),
        hdr: Some(SinkHdr {
            sdr: true,
            pq,
            hlg: pq,
            static_type1: true,
            ..Default::default()
        }),
        sads,
        ..Default::default()
    }
}

/// A 4K HDR TV with a Dolby-only sound system.
fn hdr_dolby() -> Detected {
    detect(&tv_modes(), &edid(true, sads_dolby()))
}

fn lookup(env: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: HashMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |n: &str| map.get(n).cloned()
}

fn prefs_with(env: &[(&str, &str)], image: &str, store: &str) -> (Prefs, Vec<String>) {
    let lookup = lookup(env);
    let (base, _) = Settings::from_lookup(&lookup);
    Prefs::new(
        base,
        &lookup,
        Store::parse(image.as_bytes()).0,
        Store::parse(store.as_bytes()).0,
    )
}

fn prefs() -> Prefs {
    prefs_with(&[], "", "").0
}

fn setting(p: &Prefs, key: &str) -> Setting {
    p.setting(key).expect("a setting")
}

fn value(p: &Prefs, key: &str) -> Value {
    setting(p, key).value
}

fn lock(p: &Prefs, key: &str) -> Lock {
    setting(p, key).lock
}

fn on(v: bool) -> Value {
    Value::Switch(v)
}

fn choice(v: &str) -> Value {
    Value::Choice(v.into())
}

fn key(text: &str) -> ModeKey {
    ModeKey::parse(text).expect("a mode")
}

#[test]
fn a_dolby_only_sink_gets_dolby_passed_through_and_no_dts() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = p.settings();
    assert_eq!(s.passthrough, ["ac3", "eac3", "truehd"]);
    assert!(!s.passes("dts") && !s.passes("dtshd"));
    assert_eq!(value(&p, "audio.dts"), on(false));
    assert_eq!(lock(&p, "audio.dts"), Lock::Auto);
    assert_eq!(value(&p, AUDIO_PASSTHROUGH), on(true));
    assert_eq!(value(&p, AUDIO_CHANNELS), Value::Info(Some(8)));
    assert_eq!(lock(&p, AUDIO_CHANNELS), Lock::Info);
    // a sink with DTS-HD too
    let mut sads = sads_dolby();
    sads.push(Sad::from_bytes([0x3d, 0x07, 0xc0]));
    sads.push(Sad::from_bytes([0x5f, 0x7f, 0x01]));
    p.sink_detected(detect(&tv_modes(), &edid(true, sads)));
    assert_eq!(
        p.settings().passthrough,
        ["ac3", "eac3", "truehd", "dts", "dtshd"]
    );
    // a sink with no bitstream format: passthrough off
    p.sink_detected(detect(&tv_modes(), &edid(true, Vec::new())));
    assert!(p.settings().passthrough.is_empty());
    assert_eq!(value(&p, AUDIO_PASSTHROUGH), on(false));
}

#[test]
fn a_tv_without_pq_gets_hdr_off() {
    let mut p = prefs();
    p.sink_detected(detect(&tv_modes(), &edid(false, sads_dolby())));
    let s = p.settings();
    assert!(!s.hdr10_output && !s.hlg_output);
    assert_eq!(value(&p, VIDEO_HDR10), on(false));
    p.sink_detected(hdr_dolby());
    let s = p.settings();
    assert!(s.hdr10_output && s.hlg_output);
    // the rest of the Video group, as Auto has it
    assert!(s.mode_switch && s.match_resolution && s.modes_off.is_empty());
    assert_eq!(
        p.ui_mode(),
        None,
        "the display's own choice while Auto is on"
    );
}

/// The UI mode as stored goes to the display, which says what became of it; the outcome is
/// kept for the page (whose words are the text UI's test of the same name).
#[test]
fn the_ui_mode_goes_to_the_display_and_its_outcome_to_the_page() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    assert_eq!(
        p.settings().ui_mode,
        None,
        "Auto: the display's, up to 1080p60"
    );
    assert!(p.set_auto(Group::Video, false));
    let hd = key("1920x1080@60.000");
    assert_eq!(
        p.ui_mode(),
        Some(hd),
        "Auto's mode copied, not the preferred 2160p60"
    );
    // with Auto off, anything the TV offers: its 2160p60
    assert_eq!(p.set(VIDEO_RESOLUTION, &choice("3840x2160")), Ok(true));
    let uhd = key("3840x2160@60.000");
    assert_eq!(p.ui_mode(), Some(uhd));
    assert_eq!(p.settings().ui_mode, Some(uhd));
    assert_eq!(setting(&p, VIDEO_RESOLUTION).applies, Some(Applies::Now));
    assert_eq!(setting(&p, VIDEO_REFRESH).applies, Some(Applies::Now));
    p.ui_mode_applied(UiModeOutcome::Applied(uhd));
    assert_eq!(p.ui_mode_outcome(), Some(UiModeOutcome::Applied(uhd)));
    // a TV without it: the stored choice stays
    let not_offered = UiModeOutcome::NotOffered {
        wanted: uhd,
        used: Some(hd),
    };
    p.ui_mode_applied(not_offered);
    assert_eq!(p.store().get(VIDEO_RESOLUTION), Some("3840x2160"));
    assert_eq!(p.ui_mode(), Some(uhd));
    assert_eq!(p.ui_mode_outcome(), Some(not_offered));
    p.ui_mode_applied(UiModeOutcome::Refused {
        wanted: uhd,
        kept: Some(hd),
    });
    assert_eq!(p.store().get(VIDEO_REFRESH), Some("60.000"));
    // a new choice: the mode asked for is another
    assert_eq!(p.set(VIDEO_RESOLUTION, &choice("1920x1080")), Ok(true));
    assert_eq!(p.ui_mode(), Some(hd));
    // with the refresh rate not adjusted, resolution matching stays on
    assert_eq!(p.set(VIDEO_ADJUST_REFRESH, &on(false)), Ok(true));
    assert!(!p.settings().mode_switch && p.settings().match_resolution);
}

#[test]
fn with_nothing_detected_the_defaults_are_todays() {
    let p = prefs();
    let s = p.settings();
    let d = Settings::default();
    assert_eq!(s, d, "no TV, no files, no environment: the old defaults");
    assert_eq!(p.detection(), Detection::None);
    assert_eq!(lock(&p, VIDEO_HDR10), Lock::Auto);
    assert_eq!(value(&p, VIDEO_MODES), Value::List(Vec::new()));
    assert_eq!(value(&p, VIDEO_RESOLUTION), choice(""));
    assert_eq!(value(&p, AUDIO_CHANNELS), Value::Info(None));
    assert_eq!(p.describe(), DEFAULTS_LINE);
}

#[test]
fn auto_off_keeps_the_values_and_makes_them_editable() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let before = p.settings();
    assert_eq!(
        p.set("audio.dts", &on(true)),
        Err(Refusal::Auto(Group::Audio)),
        "greyed while Auto is on"
    );
    assert!(p.set_auto(Group::Audio, false));
    assert!(!p.auto(Group::Audio));
    assert!(!p.set_auto(Group::Audio, false), "already off");
    assert_eq!(p.settings(), before, "the same values, now the user's");
    assert_eq!(p.store().get("audio.dts"), Some("off"));
    assert_eq!(p.store().get("audio.truehd"), Some("on"));
    assert_eq!(p.store().get(AUDIO_PASSTHROUGH), Some("on"));
    assert_eq!(lock(&p, "audio.dts"), Lock::Open);
    assert_eq!(lock(&p, AUDIO_CHANNELS), Lock::Info);
    // what Auto detected stays in sight, beside the user's values
    assert_eq!(setting(&p, "audio.truehd").auto, Some(on(true)));
    // one by one
    assert_eq!(p.set("audio.dts", &on(true)), Ok(true));
    assert_eq!(p.set("audio.dts", &on(true)), Ok(false), "already so");
    assert!(p.settings().passes("dts"));
    // a new TV doesn't change them while Auto is off
    p.sink_detected(detect(&tv_modes(), &edid(true, Vec::new())));
    assert!(p.settings().passes("dts") && p.settings().passes("truehd"));
    assert_eq!(setting(&p, "audio.truehd").auto, Some(on(false)));
    // Auto on: detection again, the manual values gone from the store
    assert!(p.set_auto(Group::Audio, true));
    assert!(p.settings().passthrough.is_empty());
    assert_eq!(p.store().get("audio.dts"), None);
    // off again copies afresh: the edit to DTS is not back
    p.sink_detected(hdr_dolby());
    assert!(p.set_auto(Group::Audio, false));
    assert!(!p.settings().passes("dts"));
}

#[test]
fn video_auto_off_copies_the_mode_and_the_switches() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    assert!(p.set_auto(Group::Video, false));
    // Auto's mode, capped at 1080p60 (the TV prefers 2160p60)
    assert_eq!(p.store().get(VIDEO_RESOLUTION), Some("1920x1080"));
    assert_eq!(p.store().get(VIDEO_REFRESH), Some("60.000"));
    assert_eq!(p.store().get(VIDEO_HDR10), Some("on"));
    assert_eq!(p.store().get(VIDEO_MODES_OFF), Some(""));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("1920x1080@60.000")
    );
    let Kind::Choice { options } = setting(&p, VIDEO_RESOLUTION).kind else {
        panic!("a choice")
    };
    assert_eq!(options, ["3840x2160", "1920x1080"]);
    // by hand, above the cap: 2160p, at its preferred 60
    assert_eq!(p.set(VIDEO_RESOLUTION, &choice("3840x2160")), Ok(true));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("3840x2160@60.000")
    );
    // the resolution goes to 1080p, whose rates are offered; 60 stays
    assert_eq!(p.set(VIDEO_RESOLUTION, &choice("1920x1080")), Ok(true));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("1920x1080@60.000")
    );
    let refresh = setting(&p, VIDEO_REFRESH);
    let Kind::Choice { options } = refresh.kind else {
        panic!("a choice")
    };
    assert_eq!(options, ["60.000", "50.000", "23.976"]);
    assert_eq!(refresh.value, choice("60.000"));
    assert_eq!(p.set(VIDEO_REFRESH, &choice("50.000")), Ok(true));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("1920x1080@50.000")
    );
    assert_eq!(
        p.set(VIDEO_REFRESH, &choice("75.000")),
        Err(Refusal::NotAnOption)
    );
    // back to 2160p: 50 Hz isn't there, so its preferred rate
    assert_eq!(p.set(VIDEO_RESOLUTION, &choice("3840x2160")), Ok(true));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("3840x2160@60.000")
    );
    // a mode switched off reaches the mode choice
    let item = |on| Value::List(vec![("1920x1080@23.976".to_string(), on)]);
    let Value::List(modes) = value(&p, VIDEO_MODES) else {
        panic!("a list")
    };
    assert_eq!(modes.len(), 5);
    assert!(modes.contains(&("1920x1080@23.976".into(), true)));
    assert_eq!(p.set(VIDEO_MODES, &item(false)), Ok(true));
    let Value::List(modes) = value(&p, VIDEO_MODES) else {
        panic!("a list")
    };
    assert!(modes.contains(&("1920x1080@23.976".into(), false)));
    assert_eq!(p.settings().modes_off, [key("1920x1080@23.976")]);
    assert_eq!(modes.iter().filter(|(_, on)| *on).count(), 4);
    assert_eq!(p.store().get(VIDEO_MODES_OFF), Some("1920x1080@23.976"));
    assert_eq!(p.set(VIDEO_MODES, &item(false)), Ok(false), "already off");
    // the switches
    assert_eq!(p.set(VIDEO_MATCH_RESOLUTION, &on(false)), Ok(true));
    assert!(!p.settings().match_resolution);
    // Auto on: everything detected again, the modes all allowed
    assert!(p.set_auto(Group::Video, true));
    let s = p.settings();
    assert!(s.modes_off.is_empty() && s.match_resolution);
    assert_eq!(lock(&p, VIDEO_MODES), Lock::Auto);
    assert_eq!(
        p.set(VIDEO_MODES, &item(true)),
        Err(Refusal::Auto(Group::Video))
    );
}

#[test]
fn an_environment_variable_wins_and_shows_as_fixed() {
    let env = [
        ("TERN_PASSTHROUGH", "ac3,dts"),
        ("TERN_HDR", "off"),
        ("TERN_AUDIO_LANG", "spa,eng"),
        ("TERN_CEC_DEVICE_TYPE", "Recording"),
        ("TERN_MODE_SWITCH", "maybe"), // not a value it takes: not fixed
    ];
    let (mut p, w) = prefs_with(
        &env,
        "",
        "audio.dts=off\nvideo.hdr10=on\nplayer.audio_language=fra\nvideo.auto=off\nvideo.adjust_refresh_rate=off\n",
    );
    assert!(w.is_empty(), "{w:?}");
    p.sink_detected(hdr_dolby());
    let s = p.settings();
    assert_eq!(s.passthrough, ["ac3", "dts"]);
    assert_eq!(s.hdr, HdrPolicy::Off);
    assert_eq!(s.audio_languages, ["spa", "eng"]);
    assert!(
        !s.mode_switch,
        "the store's: the variable's value isn't one it takes"
    );
    assert_eq!(p.cec_device_type(), "recording");
    for key in ["audio.dts", AUDIO_PASSTHROUGH, VIDEO_HDR10, VIDEO_HLG] {
        assert!(matches!(lock(&p, key), Lock::Fixed { .. }), "{key}");
    }
    let dts = setting(&p, "audio.dts");
    assert_eq!(
        dts.lock,
        Lock::Fixed {
            variable: "TERN_PASSTHROUGH",
            value: "ac3,dts".into()
        }
    );
    assert_eq!(dts.value, on(true));
    assert_eq!(value(&p, VIDEO_HDR10), on(false));
    assert_eq!(value(&p, PLAYER_LANGUAGE), Value::Text("spa,eng".into()));
    assert_eq!(value(&p, CEC_DEVICE_TYPE), choice("recording"));
    assert_eq!(
        p.set("audio.dts", &on(false)),
        Err(Refusal::Fixed("TERN_PASSTHROUGH"))
    );
    assert_eq!(
        p.set(PLAYER_LANGUAGE, &Value::Text("eng".into())),
        Err(Refusal::Fixed("TERN_AUDIO_LANG"))
    );
    assert_eq!(lock(&p, VIDEO_ADJUST_REFRESH), Lock::Open);
    assert_eq!(p.describe(), ENV_LINE);
    let (base, _) = Settings::from_lookup(lookup(&env));
    let expected = Settings {
        ui_mode: Some(key("1920x1080@60.000")),
        mode_switch: false,
        ..base
    };
    assert_eq!(s, expected);
    // forced HDR says so: the variable's value goes with the lock
    let (p, _) = prefs_with(&[("TERN_HDR", "force")], "", "");
    assert_eq!(
        lock(&p, VIDEO_HDR10),
        Lock::Fixed {
            variable: "TERN_HDR",
            value: "force".into()
        }
    );
    assert_eq!(p.settings().hdr, HdrPolicy::Force);
    assert_eq!(p.describe(), FORCE_LINE);
}

/// A member fixed by a variable while its group's Auto is on: `Fixed` wins over `Auto`, the
/// value is the variable's, and `auto` still says what Auto would give, which differs here.
/// The group's switch changes neither.
#[test]
fn a_fixed_member_of_an_auto_group_shows_the_variable_s_value() {
    let env = [("TERN_PASSTHROUGH", "ac3,dts"), ("TERN_HDR", "off")];
    let (mut p, w) = prefs_with(&env, "", "");
    assert!(w.is_empty(), "{w:?}");
    p.sink_detected(hdr_dolby());
    assert!(p.auto(Group::Audio) && p.auto(Group::Video));
    let fixed = |variable: &'static str, value: &str| Lock::Fixed {
        variable,
        value: value.into(),
    };
    let check = |p: &Prefs| {
        // the TV takes no DTS: Auto would say off, the variable says on
        let dts = setting(p, "audio.dts");
        assert_eq!(dts.lock, fixed("TERN_PASSTHROUGH", "ac3,dts"));
        assert_eq!(dts.value, on(true));
        assert_eq!(dts.auto, Some(on(false)));
        // the TV takes PQ: Auto would say on, the variable says off
        let hdr = setting(p, VIDEO_HDR10);
        assert_eq!(hdr.lock, fixed("TERN_HDR", "off"));
        assert_eq!(hdr.value, on(false));
        assert_eq!(hdr.auto, Some(on(true)));
        // where both agree the lock still says why it can't be changed
        let ac3 = setting(p, "audio.ac3");
        assert_eq!(ac3.lock, fixed("TERN_PASSTHROUGH", "ac3,dts"));
        assert_eq!((ac3.value, ac3.auto), (on(true), Some(on(true))));
    };
    check(&p);
    // the members not fixed follow the group's switch as usual
    assert_eq!(lock(&p, VIDEO_ADJUST_REFRESH), Lock::Auto);
    assert!(p.set_auto(Group::Audio, false));
    assert!(p.set_auto(Group::Video, false));
    check(&p);
    assert_eq!(lock(&p, VIDEO_ADJUST_REFRESH), Lock::Open);
    assert!(p.set_auto(Group::Audio, true));
    check(&p);
}

#[test]
fn a_corrupt_store_falls_back_cleanly() {
    let mut bytes = b"video.auto=sideways\n\xff\xfe\x00garbage\naudio.offset_ms=99999\n".to_vec();
    bytes.extend_from_slice(b"cache.modes=nonsense\ncache.hdr=pq\n");
    let (store, warning) = Store::parse(&bytes);
    assert!(warning.is_some());
    let (p, w) = Prefs::new(Settings::default(), &|_| None, Store::new(), store);
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(p.auto(Group::Video), "a bad value: the default");
    assert_eq!(p.settings(), Settings::default());
    assert_eq!(
        p.detection(),
        Detection::None,
        "a damaged cache is no cache"
    );
    // the next save writes a clean file, the unknown keys kept
    let text = p.store_text();
    assert!(!text.contains("garbage"));
    assert!(text.contains("cache.hdr=pq"));
}

#[test]
fn the_last_detection_stands_in_marked_until_a_tv_comes() {
    let mut first = prefs();
    assert!(first.sink_detected(hdr_dolby()), "the cache is written");
    assert!(
        !first.sink_detected(hdr_dolby()),
        "the same TV: nothing to save"
    );
    let text = first.store_text();
    // the next start, the TV off
    let (mut p, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(p.detection(), Detection::Cached("Test TV".into()));
    assert_eq!(p.settings().passthrough, ["ac3", "eac3", "truehd"]);
    assert_eq!(lock(&p, "audio.dts"), Lock::Auto);
    assert_eq!(setting(&p, "audio.dts").auto, Some(on(false)));
    // the TV comes: live again
    p.sink_detected(hdr_dolby());
    assert_eq!(p.detection(), Detection::Live("Test TV".into()));
    // and goes: the same values, marked as the last detection
    assert!(p.sink_lost());
    assert!(!p.sink_lost());
    assert_eq!(p.detection(), Detection::Cached("Test TV".into()));
    assert_eq!(p.settings().passthrough, ["ac3", "eac3", "truehd"]);
    // a TV with no name: none given (the words for it are a UI's)
    let mut nameless = hdr_dolby();
    nameless.sink.clear();
    p.sink_detected(nameless);
    assert_eq!(p.detection(), Detection::Live(String::new()));
    assert!(p.describe().starts_with("detected from the TV; "));
}

#[test]
fn a_mode_switch_written_by_hand_is_an_unknown_key() {
    let key = "video.mode.1920x1080@23.976";
    let (p, w) = prefs_with(&[], "", &format!("{key}=off\n"));
    assert!(w.is_empty(), "{w:?}");
    assert!(
        p.settings().modes_off.is_empty(),
        "the store keeps video.modes_off"
    );
    assert!(p.store_text().contains(key), "kept");
    assert!(p.setting(key).is_none());
}

#[test]
fn image_defaults_sit_under_the_store() {
    let (mut p, w) = prefs_with(
        &[],
        "audio.auto=off\naudio.dts=off\nplayer.audio_language=eng\naudio.offset_ms=50\n",
        "audio.offset_ms=-25\n",
    );
    assert!(w.is_empty(), "{w:?}");
    p.sink_detected(detect(
        &tv_modes(),
        &edid(true, vec![Sad::from_bytes([0x3d, 0x07, 0xc0])]),
    ));
    let s = p.settings();
    assert!(
        !s.passes("dts"),
        "Auto off by the image: its value, not the TV's"
    );
    assert_eq!(s.audio_languages, ["eng"]);
    assert_eq!(s.audio_offset_us, -25_000, "the store over the image");
    assert_eq!(value(&p, AUDIO_OFFSET), Value::Number(-25));
    // Auto on by the user: the image's member values no longer count
    assert!(p.set_auto(Group::Audio, true));
    assert!(p.settings().passes("dts"));
    // a reset: the store's value gone, the image's again
    assert_eq!(p.reset(AUDIO_OFFSET), Ok(true));
    assert_eq!(value(&p, AUDIO_OFFSET), Value::Number(50));
    assert_eq!(
        p.reset(AUDIO_OFFSET),
        Ok(false),
        "nothing of the user's left"
    );
}

/// Numbers and choices take values within their range and options; stepping through them
/// is a UI's (the text UI's test of the same name).
#[test]
fn choices_and_numbers_step_within_their_range() {
    let mut p = prefs();
    assert_eq!(value(&p, PLAYER_LANGUAGE), Value::Text("any".into()));
    assert_eq!(p.set(PLAYER_LANGUAGE, &Value::Text("ara".into())), Ok(true));
    assert_eq!(p.settings().audio_languages, ["ara"]);
    assert_eq!(p.set(PLAYER_LANGUAGE, &Value::Text("any".into())), Ok(true));
    assert_eq!(
        p.set(PLAYER_LANGUAGE, &Value::Text("any".into())),
        Ok(false),
        "already so"
    );
    assert!(p.settings().audio_languages.is_empty());
    assert_eq!(p.set(AUDIO_OFFSET, &Value::Number(25)), Ok(true));
    assert_eq!(p.settings().audio_offset_us, 25_000);
    assert_eq!(
        p.set(AUDIO_OFFSET, &Value::Number(1025)),
        Err(Refusal::OutOfRange {
            min: -1000,
            max: 1000
        })
    );
    assert_eq!(p.set(AUDIO_OFFSET, &Value::Number(1000)), Ok(true));
    assert_eq!(p.settings().audio_offset_us, 1_000_000);
    assert_eq!(value(&p, VIDEO_SETTLE), Value::Number(2000));
    assert_eq!(p.set(VIDEO_SETTLE, &Value::Number(1500)), Ok(true));
    assert_eq!(p.settings().settle, Duration::from_millis(1500));
    assert_eq!(p.set(CEC_DEVICE_TYPE, &choice("recording")), Ok(true));
    assert_eq!(p.cec_device_type(), "recording");
    assert_eq!(
        setting(&p, CEC_DEVICE_TYPE).applies,
        Some(Applies::NextStart)
    );
    assert_eq!(
        p.set(AUDIO_CHANNELS, &Value::Info(Some(2))),
        Err(Refusal::ReadOnly),
        "information"
    );
    assert_eq!(p.set("no.such", &on(true)), Err(Refusal::UnknownKey));
}

#[test]
fn subtitle_settings_from_the_store_the_page_and_the_environment() {
    // defaults: off, no language of their own
    let mut p = prefs();
    assert_eq!(value(&p, PLAYER_SUBTITLES), choice("off"));
    assert_eq!(
        value(&p, PLAYER_SUBTITLE_LANGUAGE),
        Value::Text("any".into())
    );
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::Off);
    assert!(p.settings().subtitle_languages.is_empty());
    // set on the page: into the store
    assert_eq!(p.set(PLAYER_SUBTITLES, &choice("on")), Ok(true));
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::On);
    assert_eq!(p.set(PLAYER_SUBTITLES, &choice("on")), Ok(false));
    assert_eq!(
        p.set(PLAYER_SUBTITLE_LANGUAGE, &Value::Text("deu".into())),
        Ok(true)
    );
    assert_eq!(p.settings().subtitle_languages, ["deu"]);
    assert!(p.store_text().contains("player.subtitles=on"));
    assert!(p.store_text().contains("player.subtitle_language=deu"));
    // from a store: a value stored stays, the old default too; bad values are not taken
    let (p, _) = prefs_with(&[], "", "player.subtitles=forced\n");
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::ForcedOnly);
    assert_eq!(value(&p, PLAYER_SUBTITLES), choice("forced"));
    let (p, _) = prefs_with(
        &[],
        "",
        "player.subtitles=on\nplayer.subtitle_language=fr,en\n",
    );
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::On);
    assert_eq!(p.settings().subtitle_languages, ["fra", "eng"]);
    assert_eq!(
        value(&p, PLAYER_SUBTITLE_LANGUAGE),
        Value::Text("fra,eng".into()),
        "in its canonical form"
    );
    let (p, _) = prefs_with(
        &[],
        "",
        "player.subtitles=sometimes\nplayer.subtitle_language=xx\n",
    );
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::Off);
    assert!(p.settings().subtitle_languages.is_empty());
    // a variable fixes them
    let (p, w) = prefs_with(
        &[("TERN_SUBTITLES", "on"), ("TERN_SUB_LANG", "jpn")],
        "",
        "player.subtitles=off\n",
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::On);
    assert_eq!(p.settings().subtitle_languages, ["jpn"]);
    assert_eq!(
        lock(&p, PLAYER_SUBTITLES),
        Lock::Fixed {
            variable: "TERN_SUBTITLES",
            value: "on".into()
        }
    );
    assert_eq!(
        lock(&p, PLAYER_SUBTITLE_LANGUAGE),
        Lock::Fixed {
            variable: "TERN_SUB_LANG",
            value: "jpn".into()
        }
    );
}

// --- new with the core's settings surface (ADR-0011, step 6) ---

/// Every setting is listed once, in order, with a kind its value fits, a group, a lock and
/// when a change applies; the Auto groups' switches are no settings.
#[test]
fn the_schema_names_every_setting_with_its_kind_and_group() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let all = p.all();
    let keys: Vec<&str> = all.iter().map(|s| s.key).collect();
    assert_eq!(
        keys,
        [
            VIDEO_RESOLUTION,
            VIDEO_REFRESH,
            VIDEO_MODES,
            VIDEO_HDR10,
            VIDEO_HLG,
            VIDEO_ADJUST_REFRESH,
            VIDEO_MATCH_RESOLUTION,
            VIDEO_SETTLE,
            AUDIO_PASSTHROUGH,
            "audio.ac3",
            "audio.eac3",
            "audio.truehd",
            "audio.dts",
            "audio.dtshd",
            AUDIO_CHANNELS,
            AUDIO_OFFSET,
            AUDIO_KEEP_ALIVE,
            AUDIO_IDLE_PCM,
            AUDIO_IDLE_TRUEHD,
            CEC_DEVICE_TYPE,
            POWER_SUSPEND_WITH_CEC,
            PLAYER_LANGUAGE,
            PLAYER_SUBTITLES,
            PLAYER_SUBTITLE_LANGUAGE,
            PLAYER_SKIP_WITHOUT_CHAPTERS,
            PLAYER_SKIP_STEPS,
            PLAYER_SKIP_DELAY,
            PLAYER_UP_NEXT,
            PLAYER_SKIP_INTRO,
            UI_GLASS_FROST,
            UI_GLASS_BLUR,
            UI_DEBUG_OVERLAY,
            UI_RATINGS_ICONS,
            INTERFACE_HERO_SECONDS,
            INTERFACE_TIME_ZONE,
            NETWORK_WAIT_AT_BOOT,
            LIBRARY_TMDB_KEY,
            LIBRARY_MDBLIST_KEY,
            LIBRARY_OPENSUBTITLES_KEY,
            LIBRARY_OPENSUBTITLES_USER,
            LIBRARY_OPENSUBTITLES_PASSWORD,
            EXPLORE_TOP_RATED_BY,
            EXPLORE_REGION,
            EXPLORE_ENGLISH_ONLY,
            LIBRARY_LANGUAGE,
            LIBRARY_ADULT,
            LIBRARY_BACKDROP_SIZE,
            LIBRARY_PICTURE_CACHE,
            RADARR_URL,
            RADARR_API_KEY,
            RADARR_QUALITY_PROFILE,
            RADARR_ROOT_FOLDER,
            RADARR_SEARCH_ON_ADD,
            SONARR_URL,
            SONARR_API_KEY,
            SONARR_QUALITY_PROFILE,
            SONARR_ROOT_FOLDER,
            SONARR_SEARCH_ON_ADD,
            UI_SORT_FILMS,
            UI_SORT_SHOWS,
            SETUP_DONE,
        ]
    );
    assert!(p.setting(VIDEO_AUTO).is_none() && p.setting(AUDIO_AUTO).is_none());
    for s in &all {
        let fits = matches!(
            (&s.kind, &s.value),
            (Kind::Switch, Value::Switch(_))
                | (Kind::Choice { .. }, Value::Choice(_))
                | (Kind::Number { .. }, Value::Number(_))
                | (Kind::Text { .. }, Value::Text(_))
                | (Kind::List { .. }, Value::List(_))
                | (Kind::Info, Value::Info(_))
                | (Kind::Secret, Value::Secret { .. })
        );
        assert!(fits, "{}: {:?} {:?}", s.key, s.kind, s.value);
        // the members carry what Auto gives them; the others nothing
        assert_eq!(s.auto.is_some(), s.group.is_some(), "{}", s.key);
        assert_eq!(s.applies.is_none(), s.kind == Kind::Info, "{}", s.key);
        assert_eq!(p.setting(s.key).as_ref(), Some(s));
    }
    assert_eq!(
        setting(&p, AUDIO_OFFSET).kind,
        Kind::Number {
            min: -1000,
            max: 1000,
            step: 25,
            unit: Unit::Milliseconds
        }
    );
    assert_eq!(
        setting(&p, VIDEO_SETTLE).kind,
        Kind::Number {
            min: 0,
            max: 10_000,
            step: 500,
            unit: Unit::Milliseconds
        }
    );
    assert_eq!(
        setting(&p, UI_GLASS_FROST).kind,
        Kind::Number {
            min: 0,
            max: 100,
            step: 10,
            unit: Unit::Percent
        }
    );
    let Kind::Text { rule, suggestions } = setting(&p, PLAYER_LANGUAGE).kind else {
        panic!("a text")
    };
    assert_eq!(rule, TextRule::Languages);
    assert_eq!(suggestions.len(), LANGUAGES.len());
    assert_eq!(suggestions[0], "any");
    assert_eq!(
        setting(&p, PLAYER_SUBTITLES).kind,
        Kind::Choice {
            options: vec!["off".into(), "forced".into(), "on".into()]
        }
    );
    let Kind::List { items } = setting(&p, VIDEO_MODES).kind else {
        panic!("a list")
    };
    assert_eq!(items[0], "3840x2160@60.000");
    // while Auto is on a member shows Auto's value; off, the same value is the user's
    let before = setting(&p, VIDEO_RESOLUTION);
    assert_eq!(before.value, choice("1920x1080"), "Auto: up to 1080p60");
    assert_eq!(before.auto, Some(choice("1920x1080")));
    p.set_auto(Group::Video, false);
    let after = setting(&p, VIDEO_RESOLUTION);
    assert_eq!((after.value, after.lock), (before.value, Lock::Open));
    // every variable a setting is fixed by is one the program reads
    for var in variables() {
        assert!(var.starts_with("TERN_"), "{var}");
    }
}

/// Keep audio device alive: a choice outside the Auto groups, Always by default, kept in
/// the store, given to the player with the next file's settings, fixed by
/// `TERN_AUDIO_KEEPALIVE` when that is set to a value it takes.
#[test]
fn the_skip_without_chapters_is_five_minutes_unless_set() {
    let step = |p: &Prefs| p.settings().step_without_chapters.as_secs();
    let mut p = prefs();
    assert_eq!(value(&p, PLAYER_SKIP_WITHOUT_CHAPTERS), choice("5"));
    assert_eq!(step(&p), 300);
    assert_eq!(p.set(PLAYER_SKIP_WITHOUT_CHAPTERS, &choice("10")), Ok(true));
    assert_eq!(step(&p), 600);
    for bad in ["0", "121", "-5", "5.5", "soon", ""] {
        assert!(p.set(PLAYER_SKIP_WITHOUT_CHAPTERS, &choice(bad)).is_err());
    }
    let text = p.store_text();
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(step(&q), 600);
    // other minutes written by hand apply; no number is said and the default stands
    let (q, _) = prefs_with(&[], "", "player.skip_without_chapters=7");
    assert_eq!(
        (value(&q, PLAYER_SKIP_WITHOUT_CHAPTERS), step(&q)),
        (choice("7"), 420)
    );
    let (q, w) = prefs_with(&[], "", "player.skip_without_chapters=0");
    assert_eq!((w.len(), step(&q)), (1, 300));
}

/// The skips' steps: a switch for each of the 26, 10 s each way on at first; the store keeps
/// those that are on, or that none is, and no line it can't take whole.
#[test]
fn the_skip_steps_are_ten_seconds_each_way_unless_switched() {
    let on = |p: &Prefs| match value(p, PLAYER_SKIP_STEPS) {
        Value::List(all) => {
            assert_eq!(all.len(), 26);
            let on = all.into_iter().filter(|(_, on)| *on);
            on.map(|(step, _)| step).collect::<Vec<_>>()
        }
        other => panic!("{other:?}"),
    };
    let give = |steps: &[(&str, bool)]| {
        Value::List(steps.iter().map(|(s, on)| (s.to_string(), *on)).collect())
    };
    let stored = |p: &Prefs| p.store().get(PLAYER_SKIP_STEPS).map(str::to_string);
    let mut p = prefs();
    let s = setting(&p, PLAYER_SKIP_STEPS);
    let Kind::List { items } = &s.kind else {
        panic!("a list")
    };
    assert_eq!(items[..], SKIP_STEPS);
    assert_eq!(
        (s.group, s.auto, s.lock, s.applies),
        (None, None, Lock::Open, Some(Applies::Now))
    );
    assert_eq!(on(&p), SKIP_STEPS_ON);
    // in order, back to on, each once: what is offered is what it says
    let seconds: Vec<i64> = items.iter().map(|s| s.parse().expect("seconds")).collect();
    assert!(seconds.windows(2).all(|w| w[0] < w[1]) && !seconds.contains(&0));
    assert!(seconds.iter().all(|s| seconds.contains(&-s)));

    // some given: the others stay, and the store's line is in the list's order
    let asked = give(&[("60", true), ("-30", true)]);
    assert_eq!(p.set(PLAYER_SKIP_STEPS, &asked), Ok(true));
    assert_eq!(stored(&p).as_deref(), Some("-30,-10,10,60"));
    assert_eq!(p.set(PLAYER_SKIP_STEPS, &asked), Ok(false), "already so");
    assert_eq!(p.set(PLAYER_SKIP_STEPS, &give(&[("10", false)])), Ok(true));
    assert_eq!(on(&p), ["-30", "-10", "60"]);
    let line = "player.skip_steps=30 s back, 10 s back, 1 min forward (store), ";
    assert!(p.describe().contains(line), "{}", p.describe());
    // one that isn't offered: nothing of it is taken
    let before = p.store_text();
    for bad in ["7", "0", "+5", "-05", "", "none"] {
        let asked = give(&[("5", true), (bad, true)]);
        assert_eq!(
            p.set(PLAYER_SKIP_STEPS, &asked),
            Err(Refusal::NotAnOption),
            "{bad}"
        );
    }
    let text = Value::Text("-10,10".into());
    assert_eq!(p.set(PLAYER_SKIP_STEPS, &text), Err(Refusal::WrongKind));
    assert_eq!(p.store_text(), before);

    // all off: said in a word, and read back so; all on; back to the default
    for (all, line) in [(false, "none".to_string()), (true, SKIP_STEPS.join(","))] {
        let every = SKIP_STEPS.map(|s| (s, all));
        assert_eq!(p.set(PLAYER_SKIP_STEPS, &give(&every)), Ok(true));
        assert_eq!(stored(&p), Some(line));
        let (q, w) = prefs_with(&[], "", &p.store_text());
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(on(&q).len(), if all { 26 } else { 0 });
        assert_eq!(q.describe().contains("player.skip_steps=None ("), !all);
    }
    assert_eq!(p.reset(PLAYER_SKIP_STEPS), Ok(true));
    assert_eq!(
        (stored(&p), on(&p)),
        (None, vec!["-10".into(), "10".into()])
    );

    // by hand: any order, spaces, twice; anything else and the default stands
    let (q, w) = prefs_with(&[], "", "player.skip_steps=30, -5 ,30\n");
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(on(&q), ["-5", "30"]);
    for bad in ["-10,10,7", "ten", "-10,,10", "", "10,none", "10 s"] {
        let (q, w) = prefs_with(&[], "", &format!("player.skip_steps={bad}\n"));
        assert_eq!((w.len(), on(&q).len()), (1, 2), "{bad}");
        assert_eq!(on(&q), SKIP_STEPS_ON, "{bad}");
    }
    // an image may have its own
    let (q, _) = prefs_with(&[], "player.skip_steps=-5,5\n", "");
    assert_eq!(on(&q), ["-5", "5"]);
}

/// The skip delay: 750 ms at first, by 250 up to 3 s, 0 for none.
#[test]
fn the_skip_delay_is_three_quarters_of_a_second_unless_set() {
    let mut p = prefs();
    let s = setting(&p, PLAYER_SKIP_DELAY);
    assert_eq!(
        s.kind,
        Kind::Number {
            min: 0,
            max: 3000,
            step: 250,
            unit: Unit::Milliseconds
        }
    );
    assert_eq!(
        (s.value, s.applies),
        (Value::Number(750), Some(Applies::Now))
    );
    assert_eq!(p.set(PLAYER_SKIP_DELAY, &Value::Number(0)), Ok(true));
    assert!(p.describe().contains("player.skip_delay=None (store), "));
    let (q, w) = prefs_with(&[], "", &p.store_text());
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, PLAYER_SKIP_DELAY), Value::Number(0));
    let refused = Err(Refusal::OutOfRange { min: 0, max: 3000 });
    for bad in [-250, 3250] {
        assert_eq!(p.set(PLAYER_SKIP_DELAY, &Value::Number(bad)), refused);
    }
    assert_eq!(p.reset(PLAYER_SKIP_DELAY), Ok(true));
    assert_eq!(value(&p, PLAYER_SKIP_DELAY), Value::Number(750));
    let (q, w) = prefs_with(&[], "", "player.skip_delay=soon\n");
    assert_eq!(
        (w.len(), value(&q, PLAYER_SKIP_DELAY)),
        (1, Value::Number(750))
    );
}

/// Up next and Skip intro (ADR-0022): switches, on unless the user says otherwise, from the
/// next file on, and handed to the library's threads.
#[test]
fn up_next_and_skip_intro_are_on_unless_switched_off() {
    let of = |p: &Prefs| (p.library().up_next, p.library().skip_intro);
    let mut p = prefs();
    assert_eq!(of(&p), (true, true));
    for key in [PLAYER_UP_NEXT, PLAYER_SKIP_INTRO] {
        let s = setting(&p, key);
        assert_eq!(s.value, Value::Switch(true));
        assert_eq!(s.applies, NEXT);
    }
    assert_eq!(p.set(PLAYER_UP_NEXT, &Value::Switch(false)), Ok(true));
    assert_eq!(of(&p), (false, true));
    assert_eq!(p.set(PLAYER_SKIP_INTRO, &Value::Switch(false)), Ok(true));
    let (mut q, w) = prefs_with(&[], "", &p.store_text());
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(of(&q), (false, false), "kept in the store");
    assert_eq!(q.reset(PLAYER_UP_NEXT), Ok(true));
    assert_eq!(of(&q), (true, false));
}

#[test]
fn keep_alive_is_a_choice_of_its_own_kept_in_the_store() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = setting(&p, AUDIO_KEEP_ALIVE);
    assert_eq!(
        s.kind,
        Kind::Choice {
            options: KEEP_ALIVE.iter().map(|k| k.to_string()).collect()
        }
    );
    assert_eq!(
        (s.value, s.group, s.auto, s.lock, s.applies),
        (
            choice("always"),
            None,
            None,
            Lock::Open,
            Some(Applies::NextPlayback)
        )
    );
    assert_eq!(p.settings().audio_keep_alive, KeepAlive::Always);
    // open whether the Audio group's Auto is on or off, and untouched by its switch
    assert_eq!(p.set(AUDIO_KEEP_ALIVE, &choice("60")), Ok(true));
    assert_eq!(p.set(AUDIO_KEEP_ALIVE, &choice("60")), Ok(false));
    assert!(p.set_auto(Group::Audio, false));
    assert_eq!(lock(&p, AUDIO_KEEP_ALIVE), Lock::Open);
    assert!(p.set_auto(Group::Audio, true));
    assert_eq!(value(&p, AUDIO_KEEP_ALIVE), choice("60"));
    assert_eq!(p.settings().audio_keep_alive, KeepAlive::Minutes(60));
    // saved and loaded again
    let text = p.store_text();
    assert!(text.lines().any(|l| l == "audio.keep_alive=60"), "{text}");
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, AUDIO_KEEP_ALIVE), choice("60"));
    assert_eq!(q.settings().audio_keep_alive, KeepAlive::Minutes(60));
    for (v, k) in [("always", KeepAlive::Always), ("off", KeepAlive::Off)] {
        assert_eq!(p.set(AUDIO_KEEP_ALIVE, &choice(v)), Ok(true));
        assert_eq!(p.settings().audio_keep_alive, k);
    }
    // refused: other minutes, another kind; nothing changes
    let before = p.store_text();
    assert_eq!(
        p.set(AUDIO_KEEP_ALIVE, &choice("45")),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(
        p.set(AUDIO_KEEP_ALIVE, &Value::Number(15)),
        Err(Refusal::WrongKind)
    );
    assert_eq!(p.store_text(), before);
    // reset: the image's value, else the default
    assert_eq!(p.reset(AUDIO_KEEP_ALIVE), Ok(true));
    assert_eq!(value(&p, AUDIO_KEEP_ALIVE), choice("always"));
    let (p, _) = prefs_with(&[], "audio.keep_alive=5\n", "");
    assert_eq!(value(&p, AUDIO_KEEP_ALIVE), choice("5"));
    // minutes written by hand apply and show as they are; a value it doesn't take is ignored
    let (p, w) = prefs_with(&[], "", "audio.keep_alive=45\n");
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&p, AUDIO_KEEP_ALIVE), choice("45"));
    assert_eq!(p.settings().audio_keep_alive, KeepAlive::Minutes(45));
    let (p, w) = prefs_with(&[], "", "audio.keep_alive=never\n");
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(value(&p, AUDIO_KEEP_ALIVE), choice("always"));
    // the variable wins over the store, and fixes the setting
    let (mut p, _) = prefs_with(
        &[("TERN_AUDIO_KEEPALIVE", "off")],
        "",
        "audio.keep_alive=60\n",
    );
    assert_eq!(
        lock(&p, AUDIO_KEEP_ALIVE),
        Lock::Fixed {
            variable: "TERN_AUDIO_KEEPALIVE",
            value: "off".into()
        }
    );
    assert_eq!(value(&p, AUDIO_KEEP_ALIVE), choice("off"));
    assert_eq!(p.settings().audio_keep_alive, KeepAlive::Off);
    assert_eq!(
        p.set(AUDIO_KEEP_ALIVE, &choice("5")),
        Err(Refusal::Fixed("TERN_AUDIO_KEEPALIVE"))
    );
    assert!(
        p.describe()
            .contains("audio.keep_alive=Off (TERN_AUDIO_KEEPALIVE)")
    );
    // a value the variable can't take fixes nothing: the store's applies
    let (p, _) = prefs_with(
        &[("TERN_AUDIO_KEEPALIVE", "9999")],
        "",
        "audio.keep_alive=30\n",
    );
    assert_eq!(lock(&p, AUDIO_KEEP_ALIVE), Lock::Open);
    assert_eq!(p.settings().audio_keep_alive, KeepAlive::Minutes(30));
    assert!(p.describe().contains("audio.keep_alive=30 min (store)"));
}

/// Idle signal for TrueHD: a choice outside the Auto groups, empty MAT frames by default,
/// kept in the store, given to the player with the next file's settings (the TrueHD idle fill
/// only: the other formats' stays), fixed by `TERN_AUDIO_IDLE_TRUEHD` when that is set to a
/// value it takes. A store of the image before `mat` (pause bursts or zeros) loads as it was.
#[test]
fn the_truehd_idle_signal_is_a_choice_of_its_own_kept_in_the_store() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = setting(&p, AUDIO_IDLE_TRUEHD);
    assert_eq!(
        s.kind,
        Kind::Choice {
            options: vec!["mat".into(), "pause".into(), "zeros".into()]
        }
    );
    assert_eq!(
        (s.value, s.group, s.auto, s.lock, s.applies),
        (
            choice("mat"),
            None,
            None,
            Lock::Open,
            Some(Applies::NextPlayback)
        )
    );
    let given = |p: &Prefs| {
        let s = p.settings();
        (s.audio_idle_truehd, s.audio_idle)
    };
    assert_eq!(given(&p), (IdleFill::EmptyMat, IdleFill::PauseBursts));
    // open whether the Audio group's Auto is on or off, and untouched by its switch
    assert_eq!(p.set(AUDIO_IDLE_TRUEHD, &choice("zeros")), Ok(true));
    assert_eq!(p.set(AUDIO_IDLE_TRUEHD, &choice("zeros")), Ok(false));
    assert!(p.set_auto(Group::Audio, false));
    assert_eq!(lock(&p, AUDIO_IDLE_TRUEHD), Lock::Open);
    assert!(p.set_auto(Group::Audio, true));
    assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice("zeros"));
    assert_eq!(given(&p), (IdleFill::Zeros, IdleFill::PauseBursts));
    // saved and loaded again
    let text = p.store_text();
    assert!(
        text.lines().any(|l| l == "audio.idle_truehd=zeros"),
        "{text}"
    );
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, AUDIO_IDLE_TRUEHD), choice("zeros"));
    assert_eq!(given(&q), (IdleFill::Zeros, IdleFill::PauseBursts));
    assert!(q.describe().contains("audio.idle_truehd=Zeros (store)"));
    // pause bursts, and empty MAT frames again
    assert_eq!(p.set(AUDIO_IDLE_TRUEHD, &choice("pause")), Ok(true));
    assert_eq!(given(&p), (IdleFill::PauseBursts, IdleFill::PauseBursts));
    assert_eq!(p.set(AUDIO_IDLE_TRUEHD, &choice("mat")), Ok(true));
    assert_eq!(given(&p), (IdleFill::EmptyMat, IdleFill::PauseBursts));
    assert!(p.store_text().lines().any(|l| l == "audio.idle_truehd=mat"));
    // refused: no such fill, another kind; nothing changes
    let before = p.store_text();
    assert_eq!(
        p.set(AUDIO_IDLE_TRUEHD, &choice("silence")),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(p.set(AUDIO_IDLE_TRUEHD, &on(true)), Err(Refusal::WrongKind));
    assert_eq!(p.store_text(), before);
    // reset: the image's value, else the default
    assert_eq!(p.reset(AUDIO_IDLE_TRUEHD), Ok(true));
    assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice("mat"));
    let (p, _) = prefs_with(&[], "audio.idle_truehd=zeros\n", "");
    assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice("zeros"));
    // a store the image before wrote (pause bursts its default then) loads as it was
    for (stored, fill) in [("pause", IdleFill::PauseBursts), ("zeros", IdleFill::Zeros)] {
        let (p, w) = prefs_with(&[], "", &format!("audio.idle_truehd={stored}\n"));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice(stored));
        assert_eq!(given(&p).0, fill);
    }
    // written by hand in another case it applies, shown as the store writes it; a value it
    // doesn't take is ignored
    let (p, w) = prefs_with(&[], "", "audio.idle_truehd=Zeros\n");
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice("zeros"));
    let (p, w) = prefs_with(&[], "", "audio.idle_truehd=silence\n");
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice("mat"));
    // the variable wins over the store, and fixes the setting
    let (mut p, _) = prefs_with(
        &[("TERN_AUDIO_IDLE_TRUEHD", "zeros")],
        "",
        "audio.idle_truehd=pause\n",
    );
    assert_eq!(
        lock(&p, AUDIO_IDLE_TRUEHD),
        Lock::Fixed {
            variable: "TERN_AUDIO_IDLE_TRUEHD",
            value: "zeros".into()
        }
    );
    assert_eq!(value(&p, AUDIO_IDLE_TRUEHD), choice("zeros"));
    assert_eq!(given(&p), (IdleFill::Zeros, IdleFill::PauseBursts));
    assert_eq!(
        p.set(AUDIO_IDLE_TRUEHD, &choice("pause")),
        Err(Refusal::Fixed("TERN_AUDIO_IDLE_TRUEHD"))
    );
    assert!(
        p.describe()
            .contains("audio.idle_truehd=Zeros (TERN_AUDIO_IDLE_TRUEHD)")
    );
    let (p, _) = prefs_with(&[("TERN_AUDIO_IDLE_TRUEHD", "pause")], "", "");
    assert_eq!(given(&p), (IdleFill::PauseBursts, IdleFill::PauseBursts));
    // a value the variable can't take fixes nothing: the store's applies
    let (p, _) = prefs_with(
        &[("TERN_AUDIO_IDLE_TRUEHD", "silence")],
        "",
        "audio.idle_truehd=zeros\n",
    );
    assert_eq!(lock(&p, AUDIO_IDLE_TRUEHD), Lock::Open);
    assert_eq!(given(&p), (IdleFill::Zeros, IdleFill::PauseBursts));
    // the other formats' idle fill is its own variable's, as before
    let (p, _) = prefs_with(&[("TERN_AUDIO_IDLE", "zeros")], "", "");
    assert_eq!(given(&p), (IdleFill::EmptyMat, IdleFill::Zeros));
    assert_eq!(lock(&p, AUDIO_IDLE_TRUEHD), Lock::Open);
}

/// Idle signal for PCM: a choice outside the Auto groups, low-level noise by default, kept in
/// the store, given to the player with the next file's settings, fixed by
/// `TERN_AUDIO_IDLE_PCM` when that is set to a value it takes; the compressed formats' fills
/// are their own.
#[test]
fn the_pcm_idle_signal_is_a_choice_of_its_own_kept_in_the_store() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = setting(&p, AUDIO_IDLE_PCM);
    assert_eq!(
        s.kind,
        Kind::Choice {
            options: vec!["noise".into(), "zeros".into()]
        }
    );
    assert_eq!(
        (s.value, s.group, s.auto, s.lock, s.applies),
        (
            choice("noise"),
            None,
            None,
            Lock::Open,
            Some(Applies::NextPlayback)
        )
    );
    let given = |p: &Prefs| {
        let s = p.settings();
        (s.audio_idle_pcm, s.audio_idle_truehd, s.audio_idle)
    };
    let others = (IdleFill::EmptyMat, IdleFill::PauseBursts);
    assert_eq!(given(&p), (PcmIdle::Noise, others.0, others.1));
    // open under the Audio group's Auto on or off
    assert_eq!(p.set(AUDIO_IDLE_PCM, &choice("zeros")), Ok(true));
    assert_eq!(p.set(AUDIO_IDLE_PCM, &choice("zeros")), Ok(false));
    assert!(p.set_auto(Group::Audio, false));
    assert_eq!(lock(&p, AUDIO_IDLE_PCM), Lock::Open);
    assert!(p.set_auto(Group::Audio, true));
    assert_eq!(given(&p), (PcmIdle::Zeros, others.0, others.1));
    // saved and loaded again
    let text = p.store_text();
    assert!(text.lines().any(|l| l == "audio.idle_pcm=zeros"), "{text}");
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, AUDIO_IDLE_PCM), choice("zeros"));
    assert!(q.describe().contains("audio.idle_pcm=Zeros (store)"));
    // refused: no such fill, another kind; nothing changes
    let before = p.store_text();
    assert_eq!(
        p.set(AUDIO_IDLE_PCM, &choice("pause")),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(p.set(AUDIO_IDLE_PCM, &on(true)), Err(Refusal::WrongKind));
    assert_eq!(p.store_text(), before);
    // reset: the default
    assert_eq!(p.reset(AUDIO_IDLE_PCM), Ok(true));
    assert_eq!(value(&p, AUDIO_IDLE_PCM), choice("noise"));
    // the image's value; the store's in another case; a value it doesn't take ignored
    let (p, _) = prefs_with(&[], "audio.idle_pcm=zeros\n", "");
    assert_eq!(given(&p).0, PcmIdle::Zeros);
    let (p, w) = prefs_with(&[], "", "audio.idle_pcm=Zeros\n");
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&p, AUDIO_IDLE_PCM), choice("zeros"));
    let (p, w) = prefs_with(&[], "", "audio.idle_pcm=pink\n");
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(value(&p, AUDIO_IDLE_PCM), choice("noise"));
    // the variable wins over the store, and fixes the setting
    let (mut p, _) = prefs_with(
        &[("TERN_AUDIO_IDLE_PCM", "zeros")],
        "",
        "audio.idle_pcm=noise\n",
    );
    assert_eq!(
        lock(&p, AUDIO_IDLE_PCM),
        Lock::Fixed {
            variable: "TERN_AUDIO_IDLE_PCM",
            value: "zeros".into()
        }
    );
    assert_eq!(given(&p), (PcmIdle::Zeros, others.0, others.1));
    assert_eq!(
        p.set(AUDIO_IDLE_PCM, &choice("noise")),
        Err(Refusal::Fixed("TERN_AUDIO_IDLE_PCM"))
    );
    assert!(
        p.describe()
            .contains("audio.idle_pcm=Zeros (TERN_AUDIO_IDLE_PCM)")
    );
    // a value the variable can't take fixes nothing
    let (p, _) = prefs_with(&[("TERN_AUDIO_IDLE_PCM", "pink")], "", "");
    assert_eq!(lock(&p, AUDIO_IDLE_PCM), Lock::Open);
    assert_eq!(given(&p).0, PcmIdle::Noise);
}

/// Each refusal names its reason, and a refused change changes nothing.
#[test]
fn every_refusal_says_why() {
    let (mut p, _) = prefs_with(&[("TERN_SUBTITLES", "on")], "", "");
    p.sink_detected(hdr_dolby());
    let store = p.store_text();
    let cases: [(&str, Value, Refusal); 9] = [
        ("no.such", on(true), Refusal::UnknownKey),
        (VIDEO_AUTO, on(false), Refusal::UnknownKey),
        (AUDIO_OFFSET, on(true), Refusal::WrongKind),
        (
            VIDEO_SETTLE,
            Value::Number(-500),
            Refusal::OutOfRange {
                min: 0,
                max: 10_000,
            },
        ),
        (CEC_DEVICE_TYPE, choice("tuner"), Refusal::NotAnOption),
        (
            PLAYER_LANGUAGE,
            Value::Text("not a language".into()),
            Refusal::Invalid,
        ),
        (
            PLAYER_SUBTITLES,
            choice("off"),
            Refusal::Fixed("TERN_SUBTITLES"),
        ),
        (VIDEO_HDR10, on(false), Refusal::Auto(Group::Video)),
        (AUDIO_CHANNELS, Value::Info(None), Refusal::ReadOnly),
    ];
    for (key, value, refusal) in cases {
        assert_eq!(p.set(key, &value), Err(refusal.clone()), "{key}");
    }
    assert_eq!(p.reset("no.such"), Err(Refusal::UnknownKey));
    assert_eq!(p.reset(VIDEO_HDR10), Err(Refusal::Auto(Group::Video)));
    // a list's item that isn't listed, with the group's Auto off
    p.set_auto(Group::Video, false);
    let store_off = p.store_text();
    assert_eq!(
        p.set(
            VIDEO_MODES,
            &Value::List(vec![("1280x720@60.000".into(), false)])
        ),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(p.store_text(), store_off);
    assert_ne!(store, store_off, "Auto off was a change");
}

/// The journal's line at start and at each TV, as before the settings left the page:
/// word for word.
#[test]
fn the_journal_line_is_unchanged() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    assert_eq!(p.describe(), TV_LINE);
    assert_eq!(p.settings(), Settings::default());
    let (p, w) = prefs_with(
        &[],
        "player.audio_language=fra,deu\nplayer.subtitle_language=fra,deu\n",
        "",
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(p.describe(), IMAGE_LINE);
    let languages = vec!["fra".to_string(), "deu".to_string()];
    assert_eq!(
        p.settings(),
        Settings {
            audio_languages: languages.clone(),
            subtitle_languages: languages,
            ..Settings::default()
        }
    );
}

/// A box updated from a build before ADR-0011's step 6 keeps every value: the store as that
/// code wrote it after these very changes loads into the same settings, line and mode, and
/// the same changes made now write the same file.
#[test]
fn a_store_written_by_today_s_code_keeps_every_value() {
    let edited = Settings {
        ui_mode: Some(key("1920x1080@50.000")),
        hlg_output: false,
        modes_off: vec![key("1920x1080@23.976")],
        passthrough: Vec::new(),
        audio_languages: vec!["jpn".into()],
        subtitle_mode: SubtitleMode::On,
        subtitle_languages: vec!["deu".into()],
        audio_offset_us: 50_000,
        settle: Duration::from_millis(1500),
        ..Settings::default()
    };
    // loaded at start, no TV yet
    let (p, w) = prefs_with(&[], "", STORE_OF_TODAY);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(p.describe(), RELOADED_LINE);
    assert_eq!(p.settings(), edited);
    assert_eq!(p.ui_mode(), Some(key("1920x1080@50.000")));
    assert_eq!(p.store_text(), STORE_OF_TODAY, "saved again unchanged");
    // the same changes, made through the core's requests
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    assert!(p.set_auto(Group::Audio, false));
    let changes: [(&str, Value); 4] = [
        ("audio.dts", on(true)),
        (AUDIO_PASSTHROUGH, on(false)),
        (VIDEO_RESOLUTION, choice("1920x1080")),
        (VIDEO_REFRESH, choice("50.000")),
    ];
    for (i, (key, value)) in changes.iter().enumerate() {
        if i == 2 {
            assert!(p.set_auto(Group::Video, false));
        }
        // Auto off copied its 1920x1080 already
        let stored = *key != VIDEO_RESOLUTION;
        assert_eq!(p.set(key, value), Ok(stored), "{key}");
    }
    let mode_off = Value::List(vec![("1920x1080@23.976".into(), false)]);
    let more: [(&str, Value); 9] = [
        (VIDEO_MODES, mode_off),
        (VIDEO_HLG, on(false)),
        (AUDIO_OFFSET, Value::Number(25)),
        (AUDIO_OFFSET, Value::Number(50)),
        (VIDEO_SETTLE, Value::Number(1500)),
        (PLAYER_SUBTITLES, choice("on")),
        (PLAYER_SUBTITLE_LANGUAGE, Value::Text("deu".into())),
        (PLAYER_LANGUAGE, Value::Text("jpn".into())),
        (CEC_DEVICE_TYPE, choice("recording")),
    ];
    for (key, value) in &more {
        assert_eq!(p.set(key, value), Ok(true), "{key}");
    }
    assert_eq!(p.store_text(), STORE_OF_TODAY);
    assert_eq!(p.describe(), EDITED_LINE);
    assert_eq!(p.settings(), edited);
}

// --- what today's code (before ADR-0011's step 6) wrote and logged ---

const DEFAULTS_LINE: &str = r#"nothing detected yet; video.auto=On (default), video.resolution=Best up to 1080p60 (auto), video.refresh_rate=Best up to 1080p60 (auto), video.modes=Not detected yet (auto), video.hdr10=On (auto), video.hlg=On (auto), video.adjust_refresh_rate=On (auto), video.match_resolution=On (auto), video.refresh_change_delay_ms=2.0 s (default), audio.auto=On (default), audio.passthrough=On (auto), audio.ac3=On (auto), audio.eac3=On (auto), audio.truehd=On (auto), audio.dts=Off (auto), audio.dtshd=Off (auto), audio.channels=Not detected yet (detected), audio.offset_ms=0 ms (default), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Playback device (default), power.suspend_with_cec=On (default), player.audio_language=Any (default), player.subtitles=Off (default), player.subtitle_language=None (the audio's) (default), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
const TV_LINE: &str = r#"detected from Test TV; video.auto=On (default), video.resolution=1920×1080 (auto), video.refresh_rate=60 Hz (auto), video.modes=All 5 (auto), video.hdr10=On (auto), video.hlg=On (auto), video.adjust_refresh_rate=On (auto), video.match_resolution=On (auto), video.refresh_change_delay_ms=2.0 s (default), audio.auto=On (default), audio.passthrough=On (auto), audio.ac3=On (auto), audio.eac3=On (auto), audio.truehd=On (auto), audio.dts=Off (auto), audio.dtshd=Off (auto), audio.channels=8 (detected), audio.offset_ms=0 ms (default), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Playback device (default), power.suspend_with_cec=On (default), player.audio_language=Any (default), player.subtitles=Off (default), player.subtitle_language=None (the audio's) (default), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
const ENV_LINE: &str = r#"detected from Test TV; video.auto=Off (store), video.resolution=1920×1080 (default), video.refresh_rate=60 Hz (default), video.modes=All 5 (default), video.hdr10=Off (TERN_HDR), video.hlg=Off (TERN_HDR), video.adjust_refresh_rate=Off (store), video.match_resolution=On (default), video.refresh_change_delay_ms=2.0 s (default), audio.auto=On (default), audio.passthrough=On (TERN_PASSTHROUGH), audio.ac3=On (TERN_PASSTHROUGH), audio.eac3=Off (TERN_PASSTHROUGH), audio.truehd=Off (TERN_PASSTHROUGH), audio.dts=On (TERN_PASSTHROUGH), audio.dtshd=Off (TERN_PASSTHROUGH), audio.channels=8 (detected), audio.offset_ms=0 ms (default), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Recording device (TERN_CEC_DEVICE_TYPE), power.suspend_with_cec=On (default), player.audio_language=Spanish, English (TERN_AUDIO_LANG), player.subtitles=Off (default), player.subtitle_language=None (the audio's) (default), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
const FORCE_LINE: &str = r#"nothing detected yet; video.auto=On (default), video.resolution=Best up to 1080p60 (auto), video.refresh_rate=Best up to 1080p60 (auto), video.modes=Not detected yet (auto), video.hdr10=On (forced) (TERN_HDR), video.hlg=On (forced) (TERN_HDR), video.adjust_refresh_rate=On (auto), video.match_resolution=On (auto), video.refresh_change_delay_ms=2.0 s (default), audio.auto=On (default), audio.passthrough=On (auto), audio.ac3=On (auto), audio.eac3=On (auto), audio.truehd=On (auto), audio.dts=Off (auto), audio.dtshd=Off (auto), audio.channels=Not detected yet (detected), audio.offset_ms=0 ms (default), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Playback device (default), power.suspend_with_cec=On (default), player.audio_language=Any (default), player.subtitles=Off (default), player.subtitle_language=None (the audio's) (default), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
const IMAGE_LINE: &str = r#"nothing detected yet; video.auto=On (default), video.resolution=Best up to 1080p60 (auto), video.refresh_rate=Best up to 1080p60 (auto), video.modes=Not detected yet (auto), video.hdr10=On (auto), video.hlg=On (auto), video.adjust_refresh_rate=On (auto), video.match_resolution=On (auto), video.refresh_change_delay_ms=2.0 s (default), audio.auto=On (default), audio.passthrough=On (auto), audio.ac3=On (auto), audio.eac3=On (auto), audio.truehd=On (auto), audio.dts=Off (auto), audio.dtshd=Off (auto), audio.channels=Not detected yet (detected), audio.offset_ms=0 ms (default), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Playback device (default), power.suspend_with_cec=On (default), player.audio_language=French, German (image), player.subtitles=Off (default), player.subtitle_language=French, German (image), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
const EDITED_LINE: &str = r#"detected from Test TV; video.auto=Off (store), video.resolution=1920×1080 (store), video.refresh_rate=50 Hz (store), video.modes=4 of 5 (default), video.hdr10=On (store), video.hlg=Off (store), video.adjust_refresh_rate=On (store), video.match_resolution=On (store), video.refresh_change_delay_ms=1.5 s (store), audio.auto=Off (store), audio.passthrough=Off (store), audio.ac3=On (store), audio.eac3=On (store), audio.truehd=On (store), audio.dts=On (store), audio.dtshd=Off (store), audio.channels=8 (detected), audio.offset_ms=+50 ms (store), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Recording device (store), power.suspend_with_cec=On (default), player.audio_language=Japanese (store), player.subtitles=On (store), player.subtitle_language=German (store), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
const RELOADED_LINE: &str = r#"last detected from Test TV (cached); video.auto=Off (store), video.resolution=1920×1080 (store), video.refresh_rate=50 Hz (store), video.modes=4 of 5 (default), video.hdr10=On (store), video.hlg=Off (store), video.adjust_refresh_rate=On (store), video.match_resolution=On (store), video.refresh_change_delay_ms=1.5 s (store), audio.auto=Off (store), audio.passthrough=Off (store), audio.ac3=On (store), audio.eac3=On (store), audio.truehd=On (store), audio.dts=On (store), audio.dtshd=Off (store), audio.channels=8 (detected), audio.offset_ms=+50 ms (store), audio.keep_alive=Always (default), audio.idle_pcm=Low-volume noise (default), audio.idle_truehd=Empty MAT frames (default), cec.device_type=Recording device (store), power.suspend_with_cec=On (default), player.audio_language=Japanese (store), player.subtitles=On (store), player.subtitle_language=German (store), player.skip_without_chapters=5 min (default), player.skip_steps=10 s back, 10 s forward (default), player.skip_delay=750 ms (default), player.up_next=On (default), player.skip_intro=On (default), ui.glass_frost=30 % (default), ui.glass_blur=On (default), ui.debug_overlay=Off (default), ui.ratings.icons=Colour (default), interface.hero_seconds=8 s (default), interface.time_zone=Automatic (default), network.wait_at_boot=On (default), library.tmdb_key=not set (default), library.mdblist_key=not set (default), library.opensubtitles_key=not set (default), library.opensubtitles_user=not set (default), library.opensubtitles_password=not set (default), explore.top_rated_by=IMDb (default), explore.region=Automatic (default), explore.english_only=On (default), library.language=en-US (default), library.adult=Off (default), library.backdrop_size=1080p (default), library.picture_cache_mb=2048 MB (default), radarr.url=off (default), radarr.api_key=not set (default), radarr.quality_profile=the first (default), radarr.root_folder=the first (default), radarr.search_on_add=On (default), sonarr.url=off (default), sonarr.api_key=not set (default), sonarr.quality_profile=the first (default), sonarr.root_folder=the first (default), sonarr.search_on_add=On (default)"#;
/// The store as today's code (before ADR-0011's step 6) wrote it after the edits in
/// `a_store_written_by_today_s_code_keeps_every_value`.
const STORE_OF_TODAY: &str = r#"# Tern's settings, written by tern-shell's settings screen: key=value, one a line.
cache.sink=Test TV
cache.modes=3840x2160@60.000,3840x2160@23.976,1920x1080@60.000,1920x1080@50.000,1920x1080@23.976
cache.preferred=3840x2160@60.000
cache.hdr=pq,hlg
cache.audio=ac3,eac3,truehd
cache.channels=8
audio.passthrough=off
audio.ac3=on
audio.eac3=on
audio.truehd=on
audio.dts=on
audio.dtshd=off
audio.auto=off
video.resolution=1920x1080
video.refresh_rate=50.000
video.modes_off=1920x1080@23.976
video.hdr10=on
video.hlg=off
video.adjust_refresh_rate=on
video.match_resolution=on
video.auto=off
audio.offset_ms=50
video.refresh_change_delay_ms=1500
player.subtitles=on
player.subtitle_language=deu
player.audio_language=jpn
cec.device_type=recording
"#;

/// Frosted glass: a UI's look, a percentage outside the Auto groups, 30 by default, at once;
/// kept in the store, in the settings as `ui_glass_frost`, fixed by `TERN_UI_GLASS_FROST`
/// when that is set to a value it takes; a stored value out of range or not a number is
/// ignored, and the default governs.
#[test]
fn glass_frost_is_a_percentage_of_its_own_kept_in_the_store() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = setting(&p, UI_GLASS_FROST);
    assert_eq!(
        (s.value, s.group, s.auto, s.lock, s.applies),
        (
            Value::Number(30),
            None,
            None,
            Lock::Open,
            Some(Applies::Now)
        )
    );
    assert_eq!(p.settings().ui_glass_frost, 30);
    // open under either group's Auto, by any number in range
    assert_eq!(p.set(UI_GLASS_FROST, &Value::Number(80)), Ok(true));
    assert_eq!(p.set(UI_GLASS_FROST, &Value::Number(80)), Ok(false));
    assert!(p.set_auto(Group::Video, false));
    assert_eq!(lock(&p, UI_GLASS_FROST), Lock::Open);
    assert_eq!(p.settings().ui_glass_frost, 80);
    assert_eq!(p.set(UI_GLASS_FROST, &Value::Number(0)), Ok(true));
    assert_eq!(p.settings().ui_glass_frost, 0);
    assert_eq!(p.set(UI_GLASS_FROST, &Value::Number(100)), Ok(true));
    // saved and loaded again
    let text = p.store_text();
    assert!(text.lines().any(|l| l == "ui.glass_frost=100"), "{text}");
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, UI_GLASS_FROST), Value::Number(100));
    assert!(q.describe().contains("ui.glass_frost=100 % (store)"));
    // refused: out of range, another kind; nothing changes
    let before = p.store_text();
    assert_eq!(
        p.set(UI_GLASS_FROST, &Value::Number(110)),
        Err(Refusal::OutOfRange { min: 0, max: 100 })
    );
    assert_eq!(
        p.set(UI_GLASS_FROST, &Value::Number(-10)),
        Err(Refusal::OutOfRange { min: 0, max: 100 })
    );
    assert_eq!(
        p.set(UI_GLASS_FROST, &choice("50")),
        Err(Refusal::WrongKind)
    );
    assert_eq!(p.store_text(), before);
    // reset: the default
    assert_eq!(p.reset(UI_GLASS_FROST), Ok(true));
    assert_eq!(value(&p, UI_GLASS_FROST), Value::Number(30));
    assert_eq!(p.settings().ui_glass_frost, 30);
    // the image's value; values the store can't hold ignored, with a warning each
    let (p, _) = prefs_with(&[], "ui.glass_frost=20\n", "");
    assert_eq!(p.settings().ui_glass_frost, 20);
    for bad in ["101", "-1", "frosty", "50 %"] {
        let (p, w) = prefs_with(&[], "", &format!("ui.glass_frost={bad}\n"));
        assert_eq!(w.len(), 1, "{bad}: {w:?}");
        assert_eq!(value(&p, UI_GLASS_FROST), Value::Number(30), "{bad}");
        assert_eq!(p.settings().ui_glass_frost, 30, "{bad}");
    }
    // a bad stored value leaves the image's to govern
    let (p, _) = prefs_with(&[], "ui.glass_frost=40\n", "ui.glass_frost=300\n");
    assert_eq!(value(&p, UI_GLASS_FROST), Value::Number(40));
    // the variable wins over the store, and fixes the setting
    let (mut p, _) = prefs_with(&[("TERN_UI_GLASS_FROST", "10")], "", "ui.glass_frost=90\n");
    assert_eq!(
        lock(&p, UI_GLASS_FROST),
        Lock::Fixed {
            variable: "TERN_UI_GLASS_FROST",
            value: "10".into()
        }
    );
    assert_eq!(value(&p, UI_GLASS_FROST), Value::Number(10));
    assert_eq!(p.settings().ui_glass_frost, 10);
    assert_eq!(
        p.set(UI_GLASS_FROST, &Value::Number(50)),
        Err(Refusal::Fixed("TERN_UI_GLASS_FROST"))
    );
    assert!(
        p.describe()
            .contains("ui.glass_frost=10 % (TERN_UI_GLASS_FROST)")
    );
    // a value the variable can't take fixes nothing
    let (p, _) = prefs_with(&[("TERN_UI_GLASS_FROST", "200")], "", "");
    assert_eq!(lock(&p, UI_GLASS_FROST), Lock::Open);
    assert_eq!(p.settings().ui_glass_frost, 30);
}

/// Auto is on in both groups for a fresh store (the built-in default, no image default
/// needed); a stored Off stays Off, whatever the image's defaults say.
#[test]
fn auto_is_on_by_default_and_a_stored_off_stays_off() {
    let p = prefs();
    assert!(p.auto(Group::Video) && p.auto(Group::Audio));
    assert_eq!(value(&p, VIDEO_RESOLUTION), choice(""), "nothing detected");
    assert_eq!(p.ui_mode(), None);
    let off = "video.auto=off\naudio.auto=off\n";
    let (p, w) = prefs_with(&[], "video.auto=on\naudio.auto=on\n", off);
    assert!(w.is_empty(), "{w:?}");
    assert!(!p.auto(Group::Video) && !p.auto(Group::Audio));
    assert!(p.store_text().ends_with(off), "kept as stored");
    // an image saying off is a default too: a fresh store takes it, a stored on wins
    let (p, _) = prefs_with(&[], "video.auto=off\n", "");
    assert!(!p.auto(Group::Video) && p.auto(Group::Audio));
    let (p, _) = prefs_with(&[], "video.auto=off\n", "video.auto=on\n");
    assert!(p.auto(Group::Video));
}

/// The greyed Auto rows show the mode the display takes with Auto on: the TV's best up to
/// 1920x1080 at 60 Hz, never its larger or faster preferred mode.
#[test]
fn auto_s_resolution_and_rate_are_the_best_up_to_1080p60() {
    let shown = |modes: Vec<ModeTiming>| {
        let mut p = prefs();
        p.sink_detected(detect(&modes, &edid(true, sads_dolby())));
        assert_eq!(p.ui_mode(), None, "the display's own choice");
        let s = setting(&p, VIDEO_RESOLUTION);
        assert_eq!(
            (s.lock, s.value.clone()),
            (Lock::Auto, s.auto.clone().expect("auto"))
        );
        (value(&p, VIDEO_RESOLUTION), value(&p, VIDEO_REFRESH))
    };
    // a TV preferring 2160p120, with 1080p120 and 1080p60
    let fast = vec![
        mode(3840, 2160, 1188000, 4400, 2250, true),
        mode(3840, 2160, 594000, 4400, 2250, false),
        mode(1920, 1080, 297000, 2200, 1125, false),
        mode(1920, 1080, 148500, 2200, 1125, false),
    ];
    assert_eq!(shown(fast), (choice("1920x1080"), choice("60.000")));
    // the 4K TV preferring 2160p60
    assert_eq!(shown(tv_modes()), (choice("1920x1080"), choice("60.000")));
    // a TV with only 720p
    let hd_ready = vec![
        mode(1280, 720, 74250, 1980, 750, false),
        mode(1280, 720, 74250, 1650, 750, true),
    ];
    assert_eq!(shown(hd_ready), (choice("1280x720"), choice("60.000")));
    // a TV whose 1080p goes to 50 Hz only: 1080p50, not 720p60
    let fifty = vec![
        mode(1280, 720, 74250, 1650, 750, true),
        mode(1920, 1080, 148500, 2640, 1125, false),
    ];
    assert_eq!(shown(fifty), (choice("1920x1080"), choice("50.000")));
}

// --- the library's settings (docs/decisions/0013-the-library.md, step 2) ---

const TMDB_V3: &str = "0123456789abcdef0123456789abcdef";

/// The keys: the image's keys file under the store, an empty store value clearing it, never
/// shown but as set and the last 4, never in the journal, refused when not a key's text.
#[test]
fn library_keys_are_secrets_layered_over_the_image_s_keys_file() {
    let keys = Store::parse(format!("library.tmdb_key={TMDB_V3}\nvideo.auto=off\n").as_bytes()).0;
    let p = prefs().with_keys(keys.clone());
    assert_eq!(p.library().tmdb_key.as_deref(), Some(TMDB_V3));
    assert_eq!(p.library().mdblist_key, None);
    assert!(p.auto(Group::Video), "the keys file sets nothing but keys");
    assert_eq!(
        value(&p, LIBRARY_TMDB_KEY),
        Value::Secret {
            set: true,
            last4: "cdef".into()
        }
    );
    assert_eq!(
        value(&p, LIBRARY_MDBLIST_KEY),
        Value::Secret {
            set: false,
            last4: String::new()
        }
    );
    assert_eq!(setting(&p, LIBRARY_TMDB_KEY).kind, Kind::Secret);
    assert_eq!(lock(&p, LIBRARY_TMDB_KEY), Lock::Open);
    let line = p.describe();
    assert!(!line.contains(TMDB_V3) && !line.contains("cdef"), "{line}");
    assert!(
        line.contains("library.tmdb_key=set (image's keys)"),
        "{line}"
    );
    assert!(!format!("{:?}", p.library()).contains("cdef"));
    assert!(!format!("{:?}", p.library()).contains("0123"));
    // the store's over the file's; empty: no key at all
    let (p, w) = prefs_with(&[], "", "library.tmdb_key=short-key\n");
    assert!(w.is_empty(), "{w:?}");
    let mut p = p.with_keys(keys);
    assert_eq!(p.library().tmdb_key.as_deref(), Some("short-key"));
    assert_eq!(
        value(&p, LIBRARY_TMDB_KEY),
        Value::Secret {
            set: true,
            last4: String::new()
        },
        "a short key shows nothing of itself"
    );
    assert_eq!(
        p.set(LIBRARY_TMDB_KEY, &Value::Text(String::new())),
        Ok(true)
    );
    assert_eq!(p.library().tmdb_key, None);
    assert_eq!(p.reset(LIBRARY_TMDB_KEY), Ok(true));
    assert_eq!(p.library().tmdb_key.as_deref(), Some(TMDB_V3));
    let token = format!("eyJhbGciOiJIUzI1NiJ9.{}.sig-WXYZ", "a".repeat(40));
    assert_eq!(
        p.set(LIBRARY_TMDB_KEY, &Value::Text(format!(" {token} "))),
        Ok(true)
    );
    assert_eq!(p.library().tmdb_key.as_deref(), Some(token.as_str()));
    assert!(
        p.store_text()
            .contains(&format!("library.tmdb_key={token}\n"))
    );
    for bad in [
        "two words",
        "tab\there",
        "é-not-ascii",
        &"x".repeat(MAX_SECRET + 1),
    ] {
        assert_eq!(
            p.set(LIBRARY_TMDB_KEY, &Value::Text(bad.to_string())),
            Err(Refusal::Invalid),
            "{bad}"
        );
    }
    assert_eq!(
        p.set(
            LIBRARY_TMDB_KEY,
            &Value::Secret {
                set: true,
                last4: String::new()
            }
        ),
        Err(Refusal::WrongKind)
    );
}

/// The subtitles' provider: its key as the library's, an account only with both its parts, the
/// password shown as set and no more, the name in no journal; the languages, the subtitles'
/// first.
#[test]
fn online_subtitles_take_a_key_an_account_and_the_languages() {
    let keys = Store::parse(b"library.opensubtitles_key=invented-app-key-WXYZ\n").0;
    let mut p = prefs().with_keys(keys);
    let on = p.online_subtitles();
    assert_eq!(on.key.as_deref(), Some("invented-app-key-WXYZ"));
    assert_eq!((on.account, on.languages), (None, Vec::<String>::new()));
    assert_eq!(
        value(&p, LIBRARY_OPENSUBTITLES_KEY),
        Value::Secret {
            set: true,
            last4: "WXYZ".into()
        }
    );
    let text = |t: &str| Value::Text(t.into());
    let password = "in vented: pass=WÖRD #1";
    assert_eq!(
        p.set(LIBRARY_OPENSUBTITLES_PASSWORD, &text(password)),
        Ok(true)
    );
    assert_eq!(p.online_subtitles().account, None, "a password alone");
    assert_eq!(
        p.set(LIBRARY_OPENSUBTITLES_USER, &text("some-NAME")),
        Ok(true)
    );
    assert_eq!(
        value(&p, LIBRARY_OPENSUBTITLES_PASSWORD),
        Value::Secret {
            set: true,
            last4: String::new()
        },
        "nothing of a password shows"
    );
    assert_eq!(
        setting(&p, LIBRARY_OPENSUBTITLES_PASSWORD).kind,
        Kind::Secret
    );
    // as the store writes it and reads it back
    let (mut p, w) = prefs_with(&[], "", &p.store_text());
    assert!(w.is_empty(), "{w:?}");
    let account = Some(("some-NAME".to_string(), password.to_string()));
    assert_eq!(p.online_subtitles().account, account);
    for shown in [
        p.describe(),
        format!("{:?}", p.online_subtitles()),
        format!("{p:?}"),
    ] {
        assert!(
            !shown.contains("WÖRD") && !shown.contains("NAME"),
            "{shown}"
        );
    }
    assert!(
        p.describe()
            .contains("library.opensubtitles_user=set (store)")
    );
    for bad in [" a", "a ", "a\tb", "a\nb", &"é".repeat(MAX_PASSWORD + 1)] {
        assert_eq!(
            p.set(LIBRARY_OPENSUBTITLES_PASSWORD, &text(bad)),
            Err(Refusal::Invalid),
            "{bad:?}"
        );
    }
    assert_eq!(p.set(LIBRARY_OPENSUBTITLES_PASSWORD, &text("")), Ok(true));
    assert_eq!(p.online_subtitles().account, None);
    // a value neither takes is warned of without its text
    let long = format!("library.opensubtitles_user={}\n", "NAME".repeat(60));
    let (_, w) = prefs_with(&[], "", &long);
    assert!(w.len() == 1 && !w[0].contains("NAME"), "{w:?}");
    for (subs, audio, all) in [
        ("any", "any", vec![]),
        ("spa", "eng,spa", vec!["spa", "eng"]),
        ("any", "pt,de", vec!["por", "deu"]),
    ] {
        p.set(PLAYER_SUBTITLE_LANGUAGE, &text(subs)).unwrap();
        p.set(PLAYER_LANGUAGE, &text(audio)).unwrap();
        assert_eq!(p.online_subtitles().languages, all);
    }
}

/// A key's text reaches no warning and no `Debug`: one the store holds that isn't a key's
/// text (TMDB's header form pasted whole), one being set, and the prefs holding them.
#[test]
fn a_key_s_text_is_never_echoed_nor_in_a_debug() {
    let pasted = "Bearer eyJhbGciOiJIUzI1NiJ9.invented-SECRET";
    let line = format!("library.tmdb_key={pasted}\nlibrary.mdblist_key=invented-SECRET-2\n");
    for (image, store) in [(line.as_str(), ""), ("", line.as_str())] {
        let (p, w) = prefs_with(&[], image, store);
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(!w[0].contains("SECRET") && !w[0].contains("eyJ"), "{w:?}");
        assert!(w[0].contains("library.tmdb_key=<hidden>"), "{w:?}");
        let keys = Store::parse(line.as_bytes()).0;
        let p = p.with_keys(keys.clone());
        for text in [format!("{p:?}"), format!("{keys:?}")] {
            assert!(!text.contains("SECRET") && !text.contains("eyJ"), "{text}");
        }
    }
    // the warning for another kind still shows the value it ignores
    let (_, w) = prefs_with(&[], "", "ui.glass_frost=frosty\n");
    assert!(w[0].contains("ui.glass_frost=frosty"), "{w:?}");
    let v = Value::Text(pasted.into());
    assert_eq!(format!("{v:?}"), "Text(<43 characters>)");
    let shown = Value::Secret {
        set: true,
        last4: "CRET".into(),
    };
    assert_eq!(format!("{shown:?}"), "Secret { set: true, .. }");
}

/// The language (TMDB's form, canonical case), adult titles (off) and the cache's size.
#[test]
fn library_language_adult_and_cache() {
    let mut p = prefs();
    let lib = p.library();
    assert_eq!(
        (lib.language.as_str(), lib.adult, lib.picture_cache_bytes),
        ("en-US", false, 2048 << 20)
    );
    assert_eq!(value(&p, LIBRARY_LANGUAGE), Value::Text("en-US".into()));
    let Kind::Text { rule, suggestions } = setting(&p, LIBRARY_LANGUAGE).kind else {
        panic!("a text")
    };
    assert_eq!(rule, TextRule::Locale);
    assert_eq!(suggestions[0], "en-US");
    assert_eq!(
        p.set(LIBRARY_LANGUAGE, &Value::Text("de-de".into())),
        Ok(true)
    );
    assert_eq!(p.library().language, "de-DE");
    assert_eq!(p.set(LIBRARY_LANGUAGE, &Value::Text("FR".into())), Ok(true));
    assert_eq!(p.library().language, "fr");
    for bad in ["english", "e-US", "en_US", "en-USA", ""] {
        assert_eq!(
            p.set(LIBRARY_LANGUAGE, &Value::Text(bad.into())),
            Err(Refusal::Invalid),
            "{bad}"
        );
    }
    assert_eq!(p.set(LIBRARY_ADULT, &Value::Switch(true)), Ok(true));
    assert!(p.library().adult);
    assert_eq!(p.set(LIBRARY_PICTURE_CACHE, &Value::Number(256)), Ok(true));
    assert_eq!(p.library().picture_cache_bytes, 256 << 20);
    assert_eq!(
        p.set(LIBRARY_PICTURE_CACHE, &Value::Number(10)),
        Err(Refusal::OutOfRange {
            min: 64,
            max: 16_384
        })
    );
    assert!(p.describe().contains("library.language=fr (store)"));
    assert!(
        p.describe()
            .contains("library.picture_cache_mb=256 MB (store)")
    );
    // backdrops at 1080p unless set otherwise: one of four sizes
    assert_eq!(p.library().backdrop, BackdropSize::P1080);
    let Kind::Choice { options } = setting(&p, LIBRARY_BACKDROP_SIZE).kind else {
        panic!("a choice")
    };
    assert_eq!(options, BACKDROP_SIZES);
    assert_eq!(
        value(&p, LIBRARY_BACKDROP_SIZE),
        Value::Choice("1080p".into())
    );
    assert_eq!(
        p.set(LIBRARY_BACKDROP_SIZE, &Value::Choice("4k".into())),
        Ok(true)
    );
    assert_eq!(p.library().backdrop, BackdropSize::Uhd);
    assert!(p.describe().contains("library.backdrop_size=4K (store)"));
    assert_eq!(
        p.set(LIBRARY_BACKDROP_SIZE, &Value::Choice("8k".into())),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(p.reset(LIBRARY_BACKDROP_SIZE), Ok(true));
    assert_eq!(p.library().backdrop, BackdropSize::P1080);
    for (text, size) in [
        ("720p", BackdropSize::P720),
        (" ORIGINAL ", BackdropSize::Original),
        ("4K", BackdropSize::Uhd),
    ] {
        assert_eq!(BackdropSize::parse(text), Some(size), "{text}");
    }
    assert_eq!(BackdropSize::parse("1440p"), None);
    let (p, w) = prefs_with(&[], "", "library.backdrop_size=huge\n");
    assert_eq!((p.library().backdrop, w.len()), (BackdropSize::P1080, 1));
    // a bad value in a file: the default, and a warning
    let (p, w) = prefs_with(&[], "", "library.language=klingon\n");
    assert_eq!(p.library().language, "en-US");
    assert_eq!(w.len(), 1);
    assert_eq!(parse_locale(" pt-br "), Some("pt-BR".into()));
    assert_eq!(secret_shown(Some("")), (false, String::new()));
}

/// The ratings' marks (`colour` or `mono`, a UI's) and the score Explore's "Top rated" is
/// ordered by (IMDb's by default; the library takes it): choices of their own, kept in the
/// store, applying at once.
#[test]
fn ratings_icons_and_top_rated_by_are_choices_kept_in_the_store() {
    let mut p = prefs();
    let Kind::Choice { options } = setting(&p, UI_RATINGS_ICONS).kind else {
        panic!("a choice")
    };
    assert_eq!(options, RATINGS_ICONS);
    assert_eq!(value(&p, UI_RATINGS_ICONS), Value::Choice("colour".into()));
    assert_eq!(p.ratings_icons(), "colour");
    let Kind::Choice { options } = setting(&p, EXPLORE_TOP_RATED_BY).kind else {
        panic!("a choice")
    };
    assert_eq!(options, RATING_SOURCES);
    assert_eq!(p.library().top_rated_by, RatingSource::Imdb);
    assert_eq!(
        setting(&p, EXPLORE_TOP_RATED_BY).applies,
        Some(Applies::Now)
    );
    assert_eq!(
        p.set(UI_RATINGS_ICONS, &Value::Choice("mono".into())),
        Ok(true)
    );
    assert_eq!(p.ratings_icons(), "mono");
    assert!(p.describe().contains("ui.ratings.icons=One colour (store)"));
    assert_eq!(
        p.set(EXPLORE_TOP_RATED_BY, &Value::Choice("rt_audience".into())),
        Ok(true)
    );
    assert_eq!(p.library().top_rated_by, RatingSource::RtAudience);
    assert!(
        p.describe()
            .contains("explore.top_rated_by=Rotten Tomatoes audience (store)")
    );
    assert!(p.store_text().contains("explore.top_rated_by=rt_audience"));
    assert_eq!(
        p.set(EXPLORE_TOP_RATED_BY, &Value::Choice("metacritic".into())),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(
        p.set(UI_RATINGS_ICONS, &Value::Choice("grey".into())),
        Err(Refusal::NotAnOption)
    );
    assert_eq!(p.reset(EXPLORE_TOP_RATED_BY), Ok(true));
    assert_eq!(p.library().top_rated_by, RatingSource::Imdb);
    for (text, source) in [
        ("imdb", RatingSource::Imdb),
        (" RT_Critics ", RatingSource::RtCritics),
        ("rt_audience", RatingSource::RtAudience),
    ] {
        assert_eq!(RatingSource::parse(text), Some(source), "{text}");
        assert_eq!(RatingSource::parse(source.text()), Some(source));
    }
    // a bad value in a file: the default, and a warning
    let (p, w) = prefs_with(
        &[],
        "",
        "explore.top_rated_by=stars\nui.ratings.icons=gold\n",
    );
    assert_eq!(
        (p.library().top_rated_by, p.ratings_icons(), w.len()),
        (RatingSource::Imdb, "colour", 2)
    );
}

/// Background blur (on) and the debug overlay (off): switches of their own, open under either
/// group's Auto, applying at once, kept in the store, in the settings as `ui_glass_blur` and
/// `ui_debug_overlay`, each fixed by its variable.
#[test]
fn glass_blur_and_debug_overlay_are_switches_kept_in_the_store() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    for (key, default) in [(UI_GLASS_BLUR, true), (UI_DEBUG_OVERLAY, false)] {
        let s = setting(&p, key);
        assert_eq!(
            (s.kind, s.value, s.group, s.auto, s.lock, s.applies),
            (
                Kind::Switch,
                on(default),
                None,
                None,
                Lock::Open,
                Some(Applies::Now)
            ),
            "{key}"
        );
    }
    assert!(p.settings().ui_glass_blur && !p.settings().ui_debug_overlay);
    assert_eq!(p.set(UI_GLASS_BLUR, &on(false)), Ok(true));
    assert_eq!(p.set(UI_GLASS_BLUR, &on(false)), Ok(false));
    assert_eq!(p.set(UI_DEBUG_OVERLAY, &on(true)), Ok(true));
    assert!(p.set_auto(Group::Video, false));
    assert_eq!(lock(&p, UI_GLASS_BLUR), Lock::Open);
    assert!(!p.settings().ui_glass_blur && p.settings().ui_debug_overlay);
    assert_eq!(
        p.set(UI_DEBUG_OVERLAY, &Value::Number(1)),
        Err(Refusal::WrongKind)
    );
    // saved and loaded again
    let text = p.store_text();
    assert!(text.lines().any(|l| l == "ui.glass_blur=off"), "{text}");
    assert!(text.lines().any(|l| l == "ui.debug_overlay=on"), "{text}");
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert!(!q.settings().ui_glass_blur && q.settings().ui_debug_overlay);
    assert!(q.describe().contains("ui.glass_blur=Off (store)"));
    assert!(q.describe().contains("ui.debug_overlay=On (store)"));
    // reset: the defaults
    assert_eq!(p.reset(UI_GLASS_BLUR), Ok(true));
    assert_eq!(p.reset(UI_DEBUG_OVERLAY), Ok(true));
    assert!(p.settings().ui_glass_blur && !p.settings().ui_debug_overlay);
    // the variables win over the store, and fix the settings
    let (mut p, _) = prefs_with(
        &[("TERN_UI_GLASS_BLUR", "0"), ("TERN_UI_DEBUG_OVERLAY", "1")],
        "",
        "ui.glass_blur=on\nui.debug_overlay=off\n",
    );
    assert_eq!(
        lock(&p, UI_GLASS_BLUR),
        Lock::Fixed {
            variable: "TERN_UI_GLASS_BLUR",
            value: "0".into()
        }
    );
    assert_eq!(value(&p, UI_GLASS_BLUR), on(false));
    assert_eq!(value(&p, UI_DEBUG_OVERLAY), on(true));
    assert!(!p.settings().ui_glass_blur && p.settings().ui_debug_overlay);
    assert_eq!(
        p.set(UI_DEBUG_OVERLAY, &on(false)),
        Err(Refusal::Fixed("TERN_UI_DEBUG_OVERLAY"))
    );
    // a value the variable can't take fixes nothing
    let (p, _) = prefs_with(&[("TERN_UI_GLASS_BLUR", "maybe")], "", "");
    assert_eq!(lock(&p, UI_GLASS_BLUR), Lock::Open);
    assert!(p.settings().ui_glass_blur);
}

/// The hero's time: a number of seconds, 4 to 30 by 1, 8 by default, outside the groups,
/// applying at once, kept in the store and loaded again; a value out of range or not a number
/// in a file is ignored with a warning.
#[test]
fn hero_seconds_is_a_number_of_its_own_kept_in_the_store() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = setting(&p, INTERFACE_HERO_SECONDS);
    assert_eq!(
        (s.kind, s.value, s.group, s.auto, s.lock, s.applies),
        (
            Kind::Number {
                min: 4,
                max: 30,
                step: 1,
                unit: Unit::Seconds
            },
            Value::Number(8),
            None,
            None,
            Lock::Open,
            Some(Applies::Now)
        )
    );
    assert_eq!(DEFAULT_HERO_SECONDS, 8);
    assert_eq!(
        p.set(INTERFACE_HERO_SECONDS, &Value::Number(3)),
        Err(Refusal::OutOfRange { min: 4, max: 30 })
    );
    assert_eq!(
        p.set(INTERFACE_HERO_SECONDS, &Value::Number(31)),
        Err(Refusal::OutOfRange { min: 4, max: 30 })
    );
    assert_eq!(
        p.set(INTERFACE_HERO_SECONDS, &Value::Text("12".into())),
        Err(Refusal::WrongKind)
    );
    for n in [4, 30, 12] {
        assert_eq!(p.set(INTERFACE_HERO_SECONDS, &Value::Number(n)), Ok(true));
        assert_eq!(value(&p, INTERFACE_HERO_SECONDS), Value::Number(n));
    }
    assert_eq!(p.set(INTERFACE_HERO_SECONDS, &Value::Number(12)), Ok(false));
    // open under either group's Auto
    assert!(p.set_auto(Group::Video, false));
    assert_eq!(lock(&p, INTERFACE_HERO_SECONDS), Lock::Open);
    assert!(p.describe().contains("interface.hero_seconds=12 s (store)"));
    // saved and loaded again
    let text = p.store_text();
    assert!(
        text.lines().any(|l| l == "interface.hero_seconds=12"),
        "{text}"
    );
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, INTERFACE_HERO_SECONDS), Value::Number(12));
    // the image's default under the store's; reset: the image's, then the core's
    let (mut q, w) = prefs_with(
        &[],
        "interface.hero_seconds=20\n",
        "interface.hero_seconds=6\n",
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(value(&q, INTERFACE_HERO_SECONDS), Value::Number(6));
    assert_eq!(q.reset(INTERFACE_HERO_SECONDS), Ok(true));
    assert_eq!(value(&q, INTERFACE_HERO_SECONDS), Value::Number(20));
    // a bad value in a file: the default, and a warning
    for bad in ["2", "31", "eight", "8.5"] {
        let (q, w) = prefs_with(&[], "", &format!("interface.hero_seconds={bad}\n"));
        assert_eq!(value(&q, INTERFACE_HERO_SECONDS), Value::Number(8), "{bad}");
        assert_eq!(w.len(), 1, "{bad}: {w:?}");
    }
}

/// A time zone's name as `tern-timezone` takes it: empty (automatic), or `Region/City` of
/// `A-Z a-z 0-9 _ + - /`, at most 64 long, no `.` (so no `..`), no leading or trailing `/`,
/// no empty part.
#[test]
fn a_time_zone_s_name_is_checked_by_its_shape() {
    for ok in [
        "",
        "UTC",
        "Europe/Paris",
        "America/Argentina/Buenos_Aires",
        "Etc/GMT+5",
        "Etc/GMT-14",
        "America/Port-au-Prince",
    ] {
        assert!(valid_time_zone(ok), "{ok:?}");
    }
    let long = format!("Region/{}", "a".repeat(MAX_TIME_ZONE));
    for bad in [
        "/etc/passwd",
        "Europe/",
        "Europe//Paris",
        "../../etc/shadow",
        "Europe/../Paris",
        "Europe/Pa ris",
        "Europe/Paris\n",
        "Europe\\Paris",
        "Europe/Zürich",
        ".",
        "/",
        long.as_str(),
    ] {
        assert!(!valid_time_zone(bad), "{bad:?}");
    }
}

/// The time zone: a text by its own rule, outside the groups, applying at once, empty
/// (automatic) by default; offered as the empty name then the system's zones; kept in the
/// store (trimmed), loaded again, reset to automatic; a name its rule doesn't take refused.
#[test]
fn the_time_zone_is_a_text_kept_in_the_store() {
    let mut p = prefs();
    let s = setting(&p, INTERFACE_TIME_ZONE);
    assert_eq!(
        (s.kind, s.value, s.group, s.auto, s.lock, s.applies),
        (
            Kind::Text {
                rule: TextRule::TimeZone,
                suggestions: vec![String::new()],
            },
            Value::Text(String::new()),
            None,
            None,
            Lock::Open,
            Some(Applies::Now)
        ),
        "no zones listed: only automatic offered"
    );
    assert_eq!(p.time_zone(), "");
    assert!(
        p.describe()
            .contains("interface.time_zone=Automatic (default)")
    );
    p = p.with_time_zones(vec!["America/New_York".into(), "Europe/Paris".into()]);
    let Kind::Text { suggestions, .. } = setting(&p, INTERFACE_TIME_ZONE).kind else {
        panic!("a text")
    };
    assert_eq!(suggestions, ["", "America/New_York", "Europe/Paris"]);
    assert_eq!(
        p.set(INTERFACE_TIME_ZONE, &Value::Text(" Europe/Paris ".into())),
        Ok(true)
    );
    assert_eq!(p.time_zone(), "Europe/Paris");
    assert_eq!(
        value(&p, INTERFACE_TIME_ZONE),
        Value::Text("Europe/Paris".into())
    );
    assert_eq!(
        p.set(INTERFACE_TIME_ZONE, &Value::Text("Europe/Paris".into())),
        Ok(false)
    );
    assert!(
        p.describe()
            .contains("interface.time_zone=Europe/Paris (store)")
    );
    // a zone the list doesn't hold is the host's to check (the zone's file): the rule takes it
    assert_eq!(
        p.set(INTERFACE_TIME_ZONE, &Value::Text("Asia/Tokyo".into())),
        Ok(true)
    );
    for bad in ["../../etc/passwd", "/etc/localtime", "Asia/Tokyo\nx=y"] {
        assert_eq!(
            p.set(INTERFACE_TIME_ZONE, &Value::Text(bad.into())),
            Err(Refusal::Invalid),
            "{bad:?}"
        );
    }
    assert_eq!(
        p.set(INTERFACE_TIME_ZONE, &Value::Choice("Asia/Tokyo".into())),
        Err(Refusal::WrongKind)
    );
    assert_eq!(p.time_zone(), "Asia/Tokyo");
    // saved and loaded again
    let text = p.store_text();
    assert!(
        text.lines().any(|l| l == "interface.time_zone=Asia/Tokyo"),
        "{text}"
    );
    let (q, w) = prefs_with(&[], "", &text);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(q.time_zone(), "Asia/Tokyo");
    // empty: automatic, kept as such over an image's zone
    assert_eq!(
        p.set(INTERFACE_TIME_ZONE, &Value::Text("  ".into())),
        Ok(true)
    );
    assert_eq!(p.time_zone(), "");
    let (mut q, w) = prefs_with(
        &[],
        "interface.time_zone=Europe/Paris\n",
        "interface.time_zone=\n",
    );
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(
        q.time_zone(),
        "",
        "the user's automatic over the image's zone"
    );
    assert_eq!(q.reset(INTERFACE_TIME_ZONE), Ok(true));
    assert_eq!(q.time_zone(), "Europe/Paris", "reset: the image's");
    // reset with no image's zone: automatic
    assert_eq!(
        p.set(INTERFACE_TIME_ZONE, &Value::Text("UTC".into())),
        Ok(true)
    );
    assert_eq!(p.reset(INTERFACE_TIME_ZONE), Ok(true));
    assert_eq!(p.time_zone(), "");
    // a bad name in a file: automatic, and a warning
    let (q, w) = prefs_with(&[], "", "interface.time_zone=../../etc/passwd\n");
    assert_eq!((q.time_zone(), w.len()), (String::new(), 1));
}

/// Explore's country: a text by its own rule, empty (automatic) by default, offered as the
/// empty one then the languages' countries, kept in upper case; anything but two letters
/// refused. Its English switch: on by default. Both in what the library takes.
#[test]
fn explore_s_region_and_english_switch() {
    assert_eq!(parse_region(" jp "), Some("JP".into()));
    assert_eq!(parse_region(""), Some(String::new()));
    for bad in ["J", "JPN", "G1", "É", "ja-JP", "U S"] {
        assert_eq!(parse_region(bad), None, "{bad:?}");
    }
    let mut p = prefs();
    let s = setting(&p, EXPLORE_REGION);
    let Kind::Text { rule, suggestions } = s.kind else {
        panic!("a text")
    };
    assert_eq!(rule, TextRule::Region);
    assert_eq!(suggestions[0], "");
    assert_eq!(suggestions[1], "US");
    assert_eq!(suggestions.len(), 1 + EXPLORE_REGIONS.len());
    assert_eq!(
        (s.value, s.lock, s.applies),
        (Value::Text(String::new()), Lock::Open, Some(Applies::Now))
    );
    assert_eq!(value(&p, EXPLORE_ENGLISH_ONLY), Value::Switch(true));
    let lib = p.library();
    assert_eq!((lib.explore_region.as_str(), lib.english_only), ("", true));
    assert_eq!(p.set(EXPLORE_REGION, &Value::Text("de".into())), Ok(true));
    assert_eq!(
        p.set(EXPLORE_REGION, &Value::Text("DEU".into())),
        Err(Refusal::Invalid)
    );
    assert_eq!(p.set(EXPLORE_ENGLISH_ONLY, &Value::Switch(false)), Ok(true));
    let lib = p.library();
    assert_eq!(
        (lib.explore_region.as_str(), lib.english_only),
        ("DE", false)
    );
    assert!(p.describe().contains("explore.region=DE (store)"));
    assert!(p.describe().contains("explore.english_only=Off (store)"));
    let text = p.store_text();
    assert!(text.lines().any(|l| l == "explore.region=DE"), "{text}");
    // a bad one in a file: automatic
    let (q, _) = prefs_with(&[], "", "explore.region=Germany\n");
    assert_eq!(q.explore_region(), "");
    assert_eq!(p.reset(EXPLORE_REGION), Ok(true));
    assert_eq!(p.explore_region(), "");
}

/// The URL of a Radarr or a Sonarr: off when empty, else `http://` or `https://`, a host, a
/// port, a base path; kept as typed less a trailing `/`; everything else refused.
#[test]
fn an_instance_s_url_by_its_rule() {
    for (typed, kept) in [
        ("", ""),
        ("  ", ""),
        ("http://192.0.2.10:7878", "http://192.0.2.10:7878"),
        ("http://192.0.2.10:7878/", "http://192.0.2.10:7878"),
        (
            " HTTPS://radarr.example.test/ ",
            "https://radarr.example.test",
        ),
        (
            "https://media.example.test:8443/radarr/",
            "https://media.example.test:8443/radarr",
        ),
        (
            "http://[2001:db8::10]:8989/sonarr",
            "http://[2001:db8::10]:8989/sonarr",
        ),
        (
            "http://sonarr:8989/a/b_c-d.e~f",
            "http://sonarr:8989/a/b_c-d.e~f",
        ),
    ] {
        assert_eq!(arr_url_text(typed).as_deref(), Some(kept), "{typed:?}");
    }
    for bad in [
        "192.0.2.10:7878",
        "ftp://192.0.2.10",
        "http://",
        "http://user:pass@192.0.2.10:7878",
        "http://192.0.2.10:7878/?apikey=x",
        "http://192.0.2.10:7878/#x",
        "http://192.0.2.10:7878/a b",
        "http://192.0.2.10 :7878",
        "http://192.0.2.10:0",
        "http://192.0.2.10:65536",
        "http://192.0.2.10:+80",
        "http://192.0.2.10:",
        "http://999.0.2.10",
        "http://-radarr.example.test",
        "http://radarr..example.test",
        "http://[2001:db8::zz]:8989",
        "http://2001:db8::10:8989",
        "http://192.0.2.10/../etc",
        "http://192.0.2.10//x",
        "http://192.0.2.10/a%20b",
        "http://192.0.2.10\\x",
        "http://radärr.example.test",
        "http://192.0.2.10/\u{200b}",
        "http://192.0.2.10/a\nb",
    ] {
        assert_eq!(arr_url_text(bad), None, "{bad:?}");
    }
    let long = format!("http://{}.example.test", "a".repeat(190));
    assert!(long.len() > MAX_ARR_URL);
    assert_eq!(arr_url_text(&long), None);
    let u = ArrUrl::parse("https://[2001:db8::10]/sonarr").expect("a URL");
    assert_eq!(
        (u.tls, u.host.as_str(), u.port, u.base.as_str()),
        (true, "2001:db8::10", 443, "/sonarr")
    );
    assert_eq!(u.authority(), "[2001:db8::10]");
    assert_eq!(
        format!("{u:?}"),
        "ArrUrl([2001:db8::10])",
        "never the base path"
    );
    let u = ArrUrl::parse("http://radarr.example.test").expect("a URL");
    assert_eq!(
        (u.port, u.authority().as_str()),
        (80, "radarr.example.test")
    );
}

/// The requests' settings: the URL by its rule, the key a secret, the profile and folder
/// plain text, the search switch on by default; what the requests take; the journal says
/// whether each is set, never what.
#[test]
fn the_requests_settings_and_what_the_requests_take() {
    let mut p = prefs();
    assert_eq!(p.arr(), ArrPrefs::default());
    assert!(p.arr().radarr.search_on_add && p.arr().sonarr.search_on_add);
    for key in [RADARR_URL, SONARR_URL] {
        let s = setting(&p, key);
        assert_eq!(
            s.kind,
            Kind::Text {
                rule: TextRule::ArrUrl,
                suggestions: Vec::new()
            }
        );
        assert_eq!(
            (s.value, s.applies),
            (Value::Text(String::new()), Some(Applies::Now))
        );
    }
    for key in [
        RADARR_QUALITY_PROFILE,
        RADARR_ROOT_FOLDER,
        SONARR_QUALITY_PROFILE,
        SONARR_ROOT_FOLDER,
    ] {
        let s = setting(&p, key);
        assert_eq!(
            s.kind,
            Kind::Text {
                rule: TextRule::Plain,
                suggestions: Vec::new()
            }
        );
    }
    assert_eq!(setting(&p, RADARR_API_KEY).kind, Kind::Secret);
    assert_eq!(value(&p, SONARR_SEARCH_ON_ADD), Value::Switch(true));
    const KEY: &str = "0123456789abcdef0123456789abcdef";
    assert_eq!(
        p.set(RADARR_URL, &Value::Text("http://192.0.2.10:7878/".into())),
        Ok(true)
    );
    assert_eq!(
        p.set(RADARR_URL, &Value::Text("http://192.0.2.10:7878".into())),
        Ok(false),
        "the same, kept less its trailing slash"
    );
    assert_eq!(
        p.set(SONARR_URL, &Value::Text("192.0.2.10:8989".into())),
        Err(Refusal::Invalid)
    );
    assert_eq!(p.set(RADARR_API_KEY, &Value::Text(KEY.into())), Ok(true));
    assert_eq!(
        p.set(RADARR_QUALITY_PROFILE, &Value::Text(" HD-1080p ".into())),
        Ok(true)
    );
    assert_eq!(
        p.set(RADARR_ROOT_FOLDER, &Value::Text("/data/a\u{202e}b".into())),
        Err(Refusal::Invalid)
    );
    assert_eq!(
        p.set(RADARR_ROOT_FOLDER, &Value::Text("x".repeat(MAX_PLAIN + 1))),
        Err(Refusal::Invalid)
    );
    assert_eq!(
        p.set(RADARR_ROOT_FOLDER, &Value::Text("D:\\Films".into())),
        Ok(true)
    );
    assert_eq!(p.set(RADARR_SEARCH_ON_ADD, &Value::Switch(false)), Ok(true));
    assert_eq!(
        value(&p, RADARR_URL),
        Value::Text("http://192.0.2.10:7878".into())
    );
    assert_eq!(
        value(&p, RADARR_API_KEY),
        Value::Secret {
            set: true,
            last4: "cdef".into()
        }
    );
    let radarr = p.arr().radarr;
    assert_eq!(radarr.url, ArrUrl::parse("http://192.0.2.10:7878"));
    assert_eq!(radarr.api_key.as_deref(), Some(KEY));
    assert_eq!(radarr.quality_profile, "HD-1080p");
    assert_eq!(radarr.root_folder, "D:\\Films");
    assert!(!radarr.search_on_add);
    assert_eq!(radarr.endpoint().map(|(_, k)| k), Some(KEY));
    assert_eq!(p.arr().sonarr, ArrInstance::default());
    let shown = format!("{:?}", p.arr());
    for hidden in [KEY, "HD-1080p", "Films"] {
        assert!(!shown.contains(hidden), "{shown}");
    }
    let line = p.describe();
    assert!(line.contains("radarr.url=set (store)"), "{line}");
    assert!(line.contains("radarr.api_key=set (store)"), "{line}");
    assert!(
        line.contains("radarr.quality_profile=set (store)"),
        "{line}"
    );
    assert!(line.contains("sonarr.url=off (default)"), "{line}");
    assert!(
        line.contains("sonarr.root_folder=the first (default)"),
        "{line}"
    );
    for hidden in [KEY, "192.0.2.10", "HD-1080p", "Films"] {
        assert!(!line.contains(hidden), "{line}");
    }
    // a bad URL in a file: off, and a warning that doesn't show it
    let (q, w) = prefs_with(&[], "", "radarr.url=radarr:7878\n");
    assert_eq!((q.arr().radarr.url, w.len()), (None, 1));
    assert!(w[0].contains("radarr.url=<hidden>"), "{w:?}");
    assert_eq!(p.reset(RADARR_URL), Ok(true));
    assert_eq!(p.arr().radarr.url, None);
    assert_eq!(p.arr().radarr.endpoint(), None);
}

/// An instance's key stays with its server: a URL moved to another scheme, host or port (or
/// cleared, or reset) clears the key, the store's and the keys file's alike; a new base path,
/// a host in another case or a key given with no URL keeps it.
#[test]
fn an_arr_key_is_cleared_when_its_address_moves_to_another_server() {
    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const OTHER: &str = "fedcba9876543210fedcba9876543210";
    let url = |p: &mut Prefs, key: &str, u: &str| p.set(key, &Value::Text(u.into()));
    let key_of = |p: &Prefs| p.arr().radarr.api_key;
    let mut p = prefs();
    // a key given first, then the URL: kept
    assert_eq!(p.set(RADARR_API_KEY, &Value::Text(KEY.into())), Ok(true));
    assert_eq!(url(&mut p, RADARR_URL, "http://192.0.2.10:7878"), Ok(true));
    assert_eq!(key_of(&p).as_deref(), Some(KEY));
    // the same server: another base path, the host in capitals, the port typed or not
    assert_eq!(
        url(&mut p, RADARR_URL, "http://192.0.2.10:7878/radarr"),
        Ok(true)
    );
    assert_eq!(key_of(&p).as_deref(), Some(KEY));
    let mut q = prefs();
    q.set(RADARR_API_KEY, &Value::Text(KEY.into()))
        .expect("key");
    url(&mut q, RADARR_URL, "http://Radarr.Example.test").expect("url");
    url(&mut q, RADARR_URL, "http://radarr.example.test:80/").expect("url");
    assert_eq!(key_of(&q).as_deref(), Some(KEY));
    // another host, port or scheme: cleared, and shown as not set
    for moved in [
        "http://192.0.2.11:7878",
        "http://192.0.2.10:7879",
        "https://192.0.2.10:7878",
    ] {
        url(&mut p, RADARR_URL, "http://192.0.2.10:7878").expect("back");
        p.set(RADARR_API_KEY, &Value::Text(KEY.into()))
            .expect("key");
        assert_eq!(url(&mut p, RADARR_URL, moved), Ok(true), "{moved}");
        assert_eq!(key_of(&p), None, "{moved}");
        assert_eq!(
            value(&p, RADARR_API_KEY),
            Value::Secret {
                set: false,
                last4: String::new()
            }
        );
        assert_eq!(p.arr().radarr.endpoint(), None);
    }
    // a key given with the new URL (the setup page's order: the URL, then the key): kept
    url(&mut p, RADARR_URL, "http://192.0.2.10:7878").expect("url");
    url(&mut p, RADARR_URL, "http://192.0.2.12:7878").expect("url");
    p.set(RADARR_API_KEY, &Value::Text(OTHER.into()))
        .expect("key");
    assert_eq!(key_of(&p).as_deref(), Some(OTHER));
    // cleared, or reset to the default (off): the key goes too
    assert_eq!(url(&mut p, RADARR_URL, ""), Ok(true));
    assert_eq!(key_of(&p), None);
    url(&mut p, RADARR_URL, "http://192.0.2.10:7878").expect("url");
    p.set(RADARR_API_KEY, &Value::Text(KEY.into()))
        .expect("key");
    assert_eq!(p.reset(RADARR_URL), Ok(true));
    assert_eq!(key_of(&p), None);
    // Sonarr's the same, and Radarr's untouched by it
    url(&mut p, RADARR_URL, "http://192.0.2.10:7878").expect("url");
    p.set(RADARR_API_KEY, &Value::Text(KEY.into()))
        .expect("key");
    url(&mut p, SONARR_URL, "http://192.0.2.10:8989").expect("url");
    p.set(SONARR_API_KEY, &Value::Text(OTHER.into()))
        .expect("key");
    url(&mut p, SONARR_URL, "http://192.0.2.20:8989").expect("url");
    assert_eq!(p.arr().sonarr.api_key, None);
    assert_eq!(key_of(&p).as_deref(), Some(KEY));
    // a key from the image's keys file is cleared the same way (over it, in the store)
    let keys = Store::parse(format!("radarr.api_key={KEY}\n").as_bytes()).0;
    let mut k = prefs().with_keys(keys);
    url(&mut k, RADARR_URL, "http://192.0.2.10:7878").expect("url");
    assert_eq!(key_of(&k).as_deref(), Some(KEY));
    url(&mut k, RADARR_URL, "http://192.0.2.30:7878").expect("url");
    assert_eq!(key_of(&k), None);
    assert!(k.store_text().contains("radarr.api_key="));
    // a URL refused changes nothing
    url(&mut p, RADARR_URL, "http://192.0.2.10:7878").expect("url");
    assert_eq!(url(&mut p, RADARR_URL, "ftp://x"), Err(Refusal::Invalid));
    assert_eq!(key_of(&p).as_deref(), Some(KEY));
}

/// Waiting for the network at start: a switch, on by default, kept in the store like any
/// (tern-host keeps the box's marker and makes the setting follow it), applied at the next
/// start.
#[test]
fn waiting_for_the_network_is_a_switch_on_by_default() {
    let mut p = Prefs::defaults();
    assert!(p.network_wait_at_boot());
    let s = setting(&p, NETWORK_WAIT_AT_BOOT);
    assert_eq!(
        (s.kind, s.value, s.lock, s.applies),
        (
            Kind::Switch,
            Value::Switch(true),
            Lock::Open,
            Some(Applies::NextStart)
        )
    );
    assert_eq!(p.set(NETWORK_WAIT_AT_BOOT, &Value::Switch(false)), Ok(true));
    assert!(!p.network_wait_at_boot());
    assert!(p.describe().contains("network.wait_at_boot=Off (store)"));
    let text = p.store_text();
    assert!(
        text.lines().any(|l| l == "network.wait_at_boot=off"),
        "{text}"
    );
    assert_eq!(p.reset(NETWORK_WAIT_AT_BOOT), Ok(true));
    assert!(p.network_wait_at_boot());
}

/// Sleeping with the TV (ADR-0024): a switch, on by default; where the kernel can't suspend it
/// is off and can't be changed, and what the store holds is kept for a kernel that can.
#[test]
fn sleeping_with_the_tv_is_a_switch_where_the_box_can_sleep() {
    let mut p = Prefs::defaults();
    assert!(p.suspend_with_cec());
    let s = setting(&p, POWER_SUSPEND_WITH_CEC);
    assert_eq!(
        (s.kind, s.value, s.lock, s.applies),
        (
            Kind::Switch,
            Value::Switch(true),
            Lock::Open,
            Some(Applies::Now)
        )
    );
    assert_eq!(
        p.set(POWER_SUSPEND_WITH_CEC, &Value::Switch(false)),
        Ok(true)
    );
    assert!(!p.suspend_with_cec());
    let text = p.store_text();
    assert!(
        text.lines().any(|l| l == "power.suspend_with_cec=off"),
        "{text}"
    );
    assert_eq!(p.reset(POWER_SUSPEND_WITH_CEC), Ok(true));
    assert!(p.suspend_with_cec());

    assert_eq!(
        p.set(POWER_SUSPEND_WITH_CEC, &Value::Switch(true)),
        Ok(true)
    );
    let mut p = p.with_suspend(false);
    assert!(!p.suspend_with_cec());
    let s = setting(&p, POWER_SUSPEND_WITH_CEC);
    assert_eq!((s.value, s.lock), (Value::Switch(false), Lock::Info));
    assert_eq!(
        p.set(POWER_SUSPEND_WITH_CEC, &Value::Switch(true)),
        Err(Refusal::ReadOnly)
    );
    assert!(
        p.describe()
            .contains("power.suspend_with_cec=Off (this box can't sleep)"),
        "{}",
        p.describe()
    );
    assert!(p.with_suspend(true).suspend_with_cec());
}

/// ADR-0017, point 3: a store without `setup.done` is this version's first start; a box with
/// settings or media sources of its own is set up, a new one isn't, and the answer is kept.
#[test]
fn the_first_start_of_this_version_says_whether_the_box_is_set_up() {
    let (mut new, _) = prefs_with(&[], "", "");
    assert!(!new.setup_done());
    assert!(new.first_start(false));
    assert!(!new.setup_done());
    assert!(new.store_text().lines().any(|l| l == "setup.done=off"));
    // kept: settings made during the wizard don't make it an older box's at the next start
    assert!(new.set(LIBRARY_LANGUAGE, &Value::Text("fr".into())).is_ok());
    assert!(!new.first_start(true));
    assert!(!new.setup_done());

    let (mut old, _) = prefs_with(&[], "", "interface.hero_seconds=12\n");
    assert!(old.first_start(false));
    assert!(old.setup_done());
    let (mut sources, _) = prefs_with(&[], "", "");
    assert!(sources.first_start(true));
    assert!(sources.setup_done());
    // the image's defaults are no settings of the box's
    let (mut image, _) = prefs_with(&[], "library.language=de\n", "");
    assert!(image.first_start(false));
    assert!(!image.setup_done());
    // the wizard's end, and running it again
    assert_eq!(image.set(SETUP_DONE, &Value::Switch(true)), Ok(true));
    assert!(image.setup_done());
    assert!(!image.first_start(false));
    assert!(image.describe().find("setup.done").is_none());
}

/// A backup's store in place of today's: what it names as it was, what it doesn't at its
/// default, what the box is and learnt as it is now.
#[test]
fn a_restored_store_is_the_backup_s_but_for_the_box_s_own() {
    let store = |text: &str| Store::parse(text.as_bytes()).0;
    let prefs =
        |text: &str| Prefs::new(Settings::default(), &|_| None, Store::new(), store(text)).0;
    let then = prefs(
        "# by hand\naudio.auto=off\naudio.dts=on\nsetup.done=on\ncache.sink=old\nsome.old=1\n\
         library.tmdb_key=k\n",
    );
    let kept = then.store_to_back_up();
    assert_eq!(
        kept.to_text(),
        format!(
            "# by hand\naudio.auto=off\naudio.dts=on\nlibrary.tmdb_key=k\n{VERSION_KEY}={VERSION}\n"
        )
    );
    let now = prefs("audio.dts=off\naudio.ac3=off\nsetup.done=off\ncache.sink=new\ncache.hdr=pq\n");
    // one written by hand can't say what the box is either
    let mut backup = kept.clone();
    backup.set("setup.done", "on");
    backup.set("cache.audio", "ac3");
    let (after, done) = now.restored(backup);
    assert_eq!(done, Tidied::default());
    assert_eq!(
        after.store_text(),
        format!(
            "{}setup.done=off\ncache.sink=new\ncache.hdr=pq\n",
            kept.to_text()
        )
    );
    assert_eq!(after.store_to_back_up(), kept);
    assert_eq!(after.store().get("audio.dts"), Some("on"));
    assert!(!after.setup_done());
    assert_eq!(after.store().get("audio.ac3"), None, "its default");
    // detect.rs's names are all of the box
    assert!(
        detect::CACHE
            .into_iter()
            .chain([SETUP_DONE])
            .all(of_the_box)
    );
    assert!(!of_the_box("video.auto"));
}
