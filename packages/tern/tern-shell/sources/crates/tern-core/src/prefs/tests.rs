// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::collections::HashMap;

use super::*;
use crate::edid::{Edid, SinkHdr};
use crate::iec61937::Sad;
use crate::mode::{ModeTiming, TYPE_PREFERRED};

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

fn prefs_with(env: &[(&str, &str)], image: &str, store: &str) -> (Prefs, Vec<String>) {
    let map: HashMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let lookup = |n: &str| map.get(n).cloned();
    let (base, _) = Settings::from_lookup(lookup);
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

fn item(p: &Prefs, key: &str) -> Item {
    p.item_for(key).expect("a setting")
}

#[test]
fn a_dolby_only_sink_gets_dolby_passed_through_and_no_dts() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let s = p.settings();
    assert_eq!(s.passthrough, ["ac3", "eac3", "truehd"]);
    assert!(!s.passes("dts") && !s.passes("dtshd"));
    assert_eq!(item(&p, "audio.dts").value, "Off");
    assert_eq!(item(&p, "audio.dts").lock, Lock::Auto);
    assert_eq!(item(&p, AUDIO_PASSTHROUGH).value, "On");
    assert_eq!(item(&p, AUDIO_CHANNELS).value, "8");
    assert_eq!(item(&p, AUDIO_CHANNELS).lock, Lock::Info);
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
    assert_eq!(item(&p, AUDIO_PASSTHROUGH).value, "Off");
}

#[test]
fn a_tv_without_pq_gets_hdr_off() {
    let mut p = prefs();
    p.sink_detected(detect(&tv_modes(), &edid(false, sads_dolby())));
    let s = p.settings();
    assert!(!s.hdr10_output && !s.hlg_output);
    assert_eq!(item(&p, VIDEO_HDR10).value, "Off");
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

/// The UI mode as stored goes to the display, which says what became of it; the page's
/// Resolution and Refresh rate rows show a fallback or a refusal.
#[test]
fn the_ui_mode_goes_to_the_display_and_its_outcome_to_the_page() {
    use crate::mode::UiModeOutcome;
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    assert_eq!(p.settings().ui_mode, None, "Auto: the TV's preferred mode");
    assert_eq!(p.edit(VIDEO_AUTO, Edit::Toggle), Ok(true));
    let uhd = ModeKey::parse("3840x2160@60.000").expect("a key");
    assert_eq!(p.ui_mode(), Some(uhd));
    assert_eq!(p.settings().ui_mode, Some(uhd));
    assert_eq!(item(&p, VIDEO_RESOLUTION).note, "Applies at once");
    // the display: shown as chosen
    p.ui_mode_applied(UiModeOutcome::Applied(uhd));
    assert_eq!(item(&p, VIDEO_REFRESH).note, "Applies at once");
    // a TV without it: the stored choice stays, the page says what the screen uses
    let hd = ModeKey::parse("1920x1080@60.000").expect("a key");
    p.ui_mode_applied(UiModeOutcome::NotOffered {
        wanted: uhd,
        used: Some(hd),
    });
    assert_eq!(p.store().get(VIDEO_RESOLUTION), Some("3840x2160"));
    assert_eq!(p.ui_mode(), Some(uhd));
    let note = item(&p, VIDEO_RESOLUTION).note;
    assert!(
        note.starts_with("This TV doesn't offer 3840×2160") && note.contains("1920×1080"),
        "{note}"
    );
    // a refusal: the same
    p.ui_mode_applied(UiModeOutcome::Refused {
        wanted: uhd,
        kept: Some(hd),
    });
    let note = item(&p, VIDEO_REFRESH).note;
    assert!(
        note.starts_with("The switch to 3840×2160") && note.contains("failed"),
        "{note}"
    );
    assert_eq!(p.store().get(VIDEO_REFRESH), Some("60.000"));
    // a new choice: the old outcome no longer speaks for it
    assert_eq!(p.edit(VIDEO_RESOLUTION, Edit::Step(1)), Ok(true));
    assert_eq!(item(&p, VIDEO_RESOLUTION).note, "Applies at once");
    // with the refresh rate not adjusted, resolution matching says what it still does
    assert_eq!(p.edit(VIDEO_ADJUST_REFRESH, Edit::Toggle), Ok(true));
    assert!(!p.settings().mode_switch && p.settings().match_resolution);
    let note = item(&p, VIDEO_MATCH_RESOLUTION).note;
    assert!(note.contains("at the screen's rate"), "{note}");
}

#[test]
fn with_nothing_detected_the_defaults_are_todays() {
    let p = prefs();
    let s = p.settings();
    let d = Settings::default();
    assert_eq!(s, d, "no TV, no files, no environment: the old defaults");
    assert_eq!(p.detection(), Detection::None);
    assert!(item(&p, VIDEO_HDR10).note.contains("no TV detected yet"));
    assert_eq!(item(&p, VIDEO_MODES).value, "Not detected yet");
    assert_eq!(item(&p, VIDEO_RESOLUTION).value, "The TV's preferred");
}

#[test]
fn auto_off_keeps_the_values_and_makes_them_editable() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    let before = p.settings();
    assert_eq!(
        p.edit("audio.dts", Edit::Toggle),
        Err(item(&p, "audio.dts").note),
        "greyed while Auto is on"
    );
    assert_eq!(p.edit(AUDIO_AUTO, Edit::Toggle), Ok(true));
    assert!(!p.auto(Group::Audio));
    assert_eq!(p.settings(), before, "the same values, now the user's");
    assert_eq!(p.store().get("audio.dts"), Some("off"));
    assert_eq!(p.store().get("audio.truehd"), Some("on"));
    assert_eq!(p.store().get(AUDIO_PASSTHROUGH), Some("on"));
    assert_eq!(item(&p, "audio.dts").lock, Lock::Open);
    assert_eq!(
        item(&p, "audio.dts").note,
        "Applies from the next video; off: decoded and sent as PCM"
    );
    assert_eq!(
        item(&p, "audio.dtshd").note,
        "Applies from the next video; off: decoded to PCM, or its DTS core when PCM would lose more"
    );
    assert_eq!(item(&p, AUDIO_CHANNELS).lock, Lock::Info);
    // one by one
    assert_eq!(p.edit("audio.dts", Edit::Toggle), Ok(true));
    assert!(p.settings().passes("dts"));
    // a new TV doesn't change them while Auto is off
    p.sink_detected(detect(&tv_modes(), &edid(true, Vec::new())));
    assert!(p.settings().passes("dts") && p.settings().passes("truehd"));
    // Auto on: detection again, the manual values gone from the store
    assert_eq!(p.edit(AUDIO_AUTO, Edit::Toggle), Ok(true));
    assert!(p.settings().passthrough.is_empty());
    assert_eq!(p.store().get("audio.dts"), None);
    // off again copies afresh: the edit to DTS is not back
    p.sink_detected(hdr_dolby());
    assert_eq!(p.edit(AUDIO_AUTO, Edit::Toggle), Ok(true));
    assert!(!p.settings().passes("dts"));
}

#[test]
fn video_auto_off_copies_the_mode_and_the_switches() {
    let mut p = prefs();
    p.sink_detected(hdr_dolby());
    assert_eq!(p.edit(VIDEO_AUTO, Edit::Toggle), Ok(true));
    assert_eq!(p.store().get(VIDEO_RESOLUTION), Some("3840x2160"));
    assert_eq!(p.store().get(VIDEO_REFRESH), Some("60.000"));
    assert_eq!(p.store().get(VIDEO_HDR10), Some("on"));
    assert_eq!(p.store().get(VIDEO_MODES_OFF), Some(""));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("3840x2160@60.000")
    );
    // the resolution steps to 1080p, whose rates are offered; 60 stays
    assert_eq!(p.edit(VIDEO_RESOLUTION, Edit::Step(1)), Ok(true));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("1920x1080@60.000")
    );
    let Control::Choice { options, current } = item(&p, VIDEO_REFRESH).control else {
        panic!("a choice")
    };
    let labels: Vec<&str> = options.iter().map(|(_, l)| l.as_str()).collect();
    assert_eq!(labels, ["60 Hz", "50 Hz", "23.976 Hz"]);
    assert_eq!(current, Some(0));
    assert_eq!(p.edit(VIDEO_REFRESH, Edit::Pick("50.000".into())), Ok(true));
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("1920x1080@50.000")
    );
    assert!(p.edit(VIDEO_REFRESH, Edit::Pick("75.000".into())).is_err());
    // back to 2160p: 50 Hz isn't there, so its preferred rate
    assert_eq!(
        p.edit(VIDEO_RESOLUTION, Edit::Pick("3840x2160".into())),
        Ok(true)
    );
    assert_eq!(
        p.ui_mode().map(|k| k.to_string()).as_deref(),
        Some("3840x2160@60.000")
    );
    // a mode switched off reaches the mode choice
    let key = format!("{VIDEO_MODE_PREFIX}1920x1080@23.976");
    assert_eq!(item(&p, &key).value, "On");
    assert_eq!(p.edit(&key, Edit::Toggle), Ok(true));
    assert_eq!(item(&p, &key).value, "Off");
    assert_eq!(
        p.settings().modes_off,
        [ModeKey::parse("1920x1080@23.976").expect("a key")]
    );
    assert_eq!(item(&p, VIDEO_MODES).value, "4 of 5");
    assert_eq!(p.store().get(VIDEO_MODES_OFF), Some("1920x1080@23.976"));
    // the switches
    assert_eq!(p.edit(VIDEO_MATCH_RESOLUTION, Edit::Step(-1)), Ok(true));
    assert!(!p.settings().match_resolution);
    // Auto on: everything detected again, the modes all allowed
    assert_eq!(p.edit(VIDEO_AUTO, Edit::Toggle), Ok(true));
    let s = p.settings();
    assert!(s.modes_off.is_empty() && s.match_resolution);
    assert_eq!(item(&p, &key).lock, Lock::Auto);
    assert!(p.edit(&key, Edit::Toggle).is_err());
}

#[test]
fn an_environment_variable_wins_and_shows_as_fixed() {
    let (mut p, w) = prefs_with(
        &[
            ("TERN_PASSTHROUGH", "ac3,dts"),
            ("TERN_HDR", "off"),
            ("TERN_AUDIO_LANG", "spa,eng"),
            ("TERN_CEC_DEVICE_TYPE", "Recording"),
            ("TERN_MODE_SWITCH", "maybe"), // not a value it takes: not fixed
        ],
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
        assert!(matches!(item(&p, key).lock, Lock::Fixed(_)), "{key}");
    }
    let dts = item(&p, "audio.dts");
    assert_eq!(dts.lock, Lock::Fixed("TERN_PASSTHROUGH"));
    assert_eq!(dts.value, "On");
    assert_eq!(dts.note, "Fixed by configuration: TERN_PASSTHROUGH");
    assert_eq!(item(&p, VIDEO_HDR10).value, "Off");
    assert_eq!(item(&p, PLAYER_LANGUAGE).value, "Spanish, English");
    assert_eq!(item(&p, CEC_DEVICE_TYPE).value, "Recording device");
    assert!(p.edit("audio.dts", Edit::Toggle).is_err());
    assert!(p.edit(PLAYER_LANGUAGE, Edit::Step(1)).is_err());
    assert_eq!(item(&p, VIDEO_ADJUST_REFRESH).lock, Lock::Open);
    // forced HDR says so
    let (p, _) = prefs_with(&[("TERN_HDR", "force")], "", "");
    assert_eq!(item(&p, VIDEO_HDR10).value, "On (forced)");
    assert_eq!(p.settings().hdr, HdrPolicy::Force);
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
    assert!(
        item(&p, "audio.dts")
            .note
            .contains("last detected from Test TV")
    );
    let Line::Heading { detail, .. } = &p.lines("System", "Audio")[0] else {
        panic!("the group's heading first")
    };
    assert_eq!(detail, "last detected from Test TV · no TV now");
    // the TV comes: live again
    p.sink_detected(hdr_dolby());
    assert_eq!(p.detection(), Detection::Live("Test TV".into()));
    assert_eq!(item(&p, "audio.dts").note, "Set by Auto from Test TV");
    // and goes: the same values, marked as the last detection
    assert!(p.sink_lost());
    assert!(!p.sink_lost());
    assert_eq!(p.detection(), Detection::Cached("Test TV".into()));
    assert_eq!(p.settings().passthrough, ["ac3", "eac3", "truehd"]);
}

#[test]
fn a_mode_switch_written_by_hand_is_an_unknown_key() {
    let key = format!("{VIDEO_MODE_PREFIX}1920x1080@23.976");
    let (p, w) = prefs_with(&[], "", &format!("{key}=off\n"));
    assert!(w.is_empty(), "{w:?}");
    assert!(
        p.settings().modes_off.is_empty(),
        "the store keeps video.modes_off"
    );
    assert!(p.store_text().contains(&key), "kept");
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
    assert_eq!(item(&p, AUDIO_OFFSET).value, "-25 ms");
    // Auto on by the user: the image's member values no longer count
    assert_eq!(p.edit(AUDIO_AUTO, Edit::Toggle), Ok(true));
    assert!(p.settings().passes("dts"));
}

#[test]
fn choices_and_numbers_step_within_their_range() {
    let mut p = prefs();
    assert_eq!(item(&p, PLAYER_LANGUAGE).value, "Any");
    assert_eq!(p.edit(PLAYER_LANGUAGE, Edit::Step(1)), Ok(true));
    assert_eq!(p.settings().audio_languages, ["ara"]);
    assert_eq!(p.edit(PLAYER_LANGUAGE, Edit::Step(-1)), Ok(true));
    assert_eq!(
        p.edit(PLAYER_LANGUAGE, Edit::Step(-1)),
        Ok(false),
        "at the first"
    );
    assert!(p.settings().audio_languages.is_empty());
    assert_eq!(p.edit(AUDIO_OFFSET, Edit::Step(1)), Ok(true));
    assert_eq!(item(&p, AUDIO_OFFSET).value, "+25 ms");
    assert_eq!(p.settings().audio_offset_us, 25_000);
    for _ in 0..100 {
        let _ = p.edit(AUDIO_OFFSET, Edit::Step(1));
    }
    assert_eq!(p.settings().audio_offset_us, 1_000_000, "clamped");
    assert_eq!(item(&p, VIDEO_SETTLE).value, "2.0 s");
    assert_eq!(p.edit(VIDEO_SETTLE, Edit::Step(-1)), Ok(true));
    assert_eq!(p.settings().settle, Duration::from_millis(1500));
    assert_eq!(p.edit(CEC_DEVICE_TYPE, Edit::Step(1)), Ok(true));
    assert_eq!(p.cec_device_type(), "recording");
    assert_eq!(
        item(&p, CEC_DEVICE_TYPE).note,
        "Applies when Tern starts again"
    );
    assert!(p.edit(AUDIO_CHANNELS, Edit::Toggle).is_err(), "information");
    assert!(p.edit("no.such", Edit::Toggle).is_err());
}

#[test]
fn every_setting_has_a_place_the_catalogue_has() {
    let c = catalogue::Catalogue::builtin();
    for (section, category) in Prefs::places() {
        assert!(
            c.categories(section).contains(&category),
            "{section} › {category}"
        );
    }
    // every row the catalogue gives to Tern names one of its settings
    for r in &c.rows {
        if let Some(key) = &r.tern {
            assert!(def(key).is_some(), "{key}");
        }
    }
    let p = prefs();
    let lines = p.lines("System", "Display");
    assert!(matches!(&lines[0], Line::Heading { label, .. } if label == "Video"));
    let keys: Vec<&str> = lines
        .iter()
        .filter_map(|l| match l {
            Line::Item(i) => Some(i.key.as_str()),
            Line::Heading { .. } => None,
        })
        .collect();
    assert_eq!(keys[0], VIDEO_AUTO);
    assert_eq!(keys.last(), Some(&VIDEO_SETTLE));
    assert!(p.describe().contains("audio.dts=Off (auto)"));
}

#[test]
fn subtitle_settings_from_the_store_the_page_and_the_environment() {
    use crate::subtitle::SubtitleMode;
    // defaults: forced only, no language of their own
    let mut p = prefs();
    assert_eq!(item(&p, PLAYER_SUBTITLES).value, "Forced only");
    assert_eq!(
        item(&p, PLAYER_SUBTITLE_LANGUAGE).value,
        "None (the audio's)"
    );
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::ForcedOnly);
    assert!(p.settings().subtitle_languages.is_empty());
    // stepped on the page: into the store
    assert_eq!(p.edit(PLAYER_SUBTITLES, Edit::Step(1)), Ok(true));
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::On);
    assert_eq!(
        p.edit(PLAYER_SUBTITLES, Edit::Step(1)),
        Ok(false),
        "the last"
    );
    assert_eq!(
        p.edit(PLAYER_SUBTITLE_LANGUAGE, Edit::Pick("deu".into())),
        Ok(true)
    );
    assert_eq!(p.settings().subtitle_languages, ["deu"]);
    assert!(p.store_text().contains("player.subtitles=on"));
    assert!(p.store_text().contains("player.subtitle_language=deu"));
    // from a store; bad values are not taken
    let (p, _) = prefs_with(
        &[],
        "",
        "player.subtitles=off\nplayer.subtitle_language=fr,en\n",
    );
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::Off);
    assert_eq!(p.settings().subtitle_languages, ["fra", "eng"]);
    let (p, _) = prefs_with(
        &[],
        "",
        "player.subtitles=sometimes\nplayer.subtitle_language=xx\n",
    );
    assert_eq!(p.settings().subtitle_mode, SubtitleMode::ForcedOnly);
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
        item(&p, PLAYER_SUBTITLES).lock,
        Lock::Fixed("TERN_SUBTITLES")
    );
    assert_eq!(
        item(&p, PLAYER_SUBTITLE_LANGUAGE).lock,
        Lock::Fixed("TERN_SUB_LANG")
    );
}
