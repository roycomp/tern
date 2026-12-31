// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The page's words for the core's settings, as the fake core's settings give them. The
//! values and their rules are the core's tests (`tern_core::prefs`, some under the same
//! names as these).

use super::*;
use crate::settings::Catalogue;
use tern_api::fake::{FakeSettings, FakeTv};
use tern_api::settings::{SettingsId, SettingsRequest};

fn mode(text: &str) -> Mode {
    Mode::parse(text).expect("a mode")
}

/// A 4K HDR TV with a Dolby-only sound system.
fn test_tv() -> FakeTv {
    FakeTv {
        sink: "Test TV".into(),
        modes: [
            "3840x2160@60.000",
            "3840x2160@23.976",
            "1920x1080@60.000",
            "1920x1080@50.000",
            "1920x1080@23.976",
        ]
        .iter()
        .map(|m| mode(m))
        .collect(),
        preferred: Some(mode("3840x2160@60.000")),
        pq: true,
        hlg: true,
        formats: vec!["ac3".into(), "eac3".into(), "truehd".into()],
        channels: 8,
    }
}

fn connected() -> FakeSettings {
    let mut s = FakeSettings::new();
    s.connect(test_tv());
    s
}

fn ask(s: &mut FakeSettings, request: SettingsRequest) {
    let id = request.id();
    let answer = s.request(&request);
    assert!(
        !matches!(answer, tern_api::settings::SettingsEvent::Refused { .. }),
        "{id:?}: {answer:?}"
    );
}

fn auto(s: &mut FakeSettings, group: AutoGroup, on: bool) {
    ask(
        s,
        SettingsRequest::Auto {
            id: SettingsId(1),
            group,
            on,
        },
    );
}

fn set(s: &mut FakeSettings, key: &str, value: Value) {
    ask(
        s,
        SettingsRequest::Set {
            id: SettingsId(1),
            key: key.into(),
            value,
        },
    );
}

/// A setting's value and note as its row shows them.
fn words(snap: &Snapshot, key: &str) -> (String, String) {
    let s = snap.get(key).expect("a setting");
    (value(s, snap), note(s, snap))
}

fn note_of(snap: &Snapshot, key: &str) -> String {
    words(snap, key).1
}

fn value_of(snap: &Snapshot, key: &str) -> String {
    words(snap, key).0
}

#[test]
fn the_ui_mode_goes_to_the_display_and_its_outcome_to_the_page() {
    let mut s = connected();
    auto(&mut s, AutoGroup::Video, false);
    let uhd = mode("3840x2160@60.000");
    let hd = mode("1920x1080@60.000");
    // Auto off copied Auto's 1080p60; above it only by hand
    assert_eq!(s.snapshot().ui_mode, Some(hd));
    set(
        &mut s,
        "video.resolution",
        Value::Choice("3840x2160".into()),
    );
    assert_eq!(s.snapshot().ui_mode, Some(uhd));
    assert_eq!(
        note_of(&s.snapshot(), "video.resolution"),
        "Applies at once"
    );
    // the display: shown as chosen
    s.ui_mode_applied(UiModeOutcome::Applied(uhd));
    assert_eq!(
        note_of(&s.snapshot(), "video.refresh_rate"),
        "Applies at once"
    );
    // a TV without it: the page says what the screen uses
    s.ui_mode_applied(UiModeOutcome::NotOffered {
        wanted: uhd,
        used: Some(hd),
    });
    let note = note_of(&s.snapshot(), "video.resolution");
    assert_eq!(
        note,
        "This TV doesn't offer 3840×2160 @ 60 Hz: the screen uses Auto's mode, 1920×1080 @ 60 Hz"
    );
    s.ui_mode_applied(UiModeOutcome::NotOffered {
        wanted: uhd,
        used: None,
    });
    assert!(note_of(&s.snapshot(), "video.resolution").ends_with("uses Auto's mode"));
    // a refusal: the same
    s.ui_mode_applied(UiModeOutcome::Refused {
        wanted: uhd,
        kept: Some(hd),
    });
    let note = note_of(&s.snapshot(), "video.refresh_rate");
    assert_eq!(
        note,
        "The switch to 3840×2160 @ 60 Hz failed: the screen stays in 1920×1080 @ 60 Hz"
    );
    // a new choice: the old outcome no longer speaks for it
    set(
        &mut s,
        "video.resolution",
        Value::Choice("1920x1080".into()),
    );
    assert_eq!(
        note_of(&s.snapshot(), "video.resolution"),
        "Applies at once"
    );
    // with the refresh rate not adjusted, resolution matching says what it still does
    assert_eq!(
        note_of(&s.snapshot(), "video.match_resolution"),
        "Applies from the next video"
    );
    set(&mut s, "video.adjust_refresh_rate", Value::Switch(false));
    let note = note_of(&s.snapshot(), "video.match_resolution");
    assert_eq!(
        note,
        "Applies from the next video; with the refresh rate not adjusted, at the screen's rate"
    );
}

#[test]
fn with_nothing_detected_the_defaults_are_todays() {
    let snap = FakeSettings::new().snapshot();
    assert_eq!(
        note_of(&snap, "video.hdr10"),
        "Set by Auto: no TV detected yet, so Tern's default"
    );
    assert_eq!(value_of(&snap, "video.modes"), "Not detected yet");
    assert_eq!(value_of(&snap, "video.resolution"), "Best up to 1080p60");
    assert_eq!(value_of(&snap, "video.refresh_rate"), "Best up to 1080p60");
    assert_eq!(value_of(&snap, "audio.channels"), "Not detected yet");
    assert_eq!(note_of(&snap, "audio.channels"), "No TV detected yet");
    assert_eq!(value_of(&snap, "video.refresh_change_delay_ms"), "2.0 s");
    assert_eq!(value_of(&snap, "audio.offset_ms"), "0 ms");
    assert_eq!(value_of(&snap, "audio.keep_alive"), "Always");
    assert_eq!(value_of(&snap, "audio.idle_pcm"), "Low-volume noise");
    assert_eq!(value_of(&snap, "audio.idle_truehd"), "Empty TrueHD frames");
    assert_eq!(value_of(&snap, "ui.glass_frost"), "30 %");
    assert_eq!(value_of(&snap, "cec.device_type"), "Playback device");
    assert_eq!(value_of(&snap, "player.audio_language"), "Any");
    assert_eq!(value_of(&snap, "player.subtitles"), "Off");
    assert_eq!(
        value_of(&snap, "player.subtitle_language"),
        "None (the audio's)"
    );
    assert_eq!(heading_detail(&snap.detection), "no TV detected yet");
}

#[test]
fn auto_off_keeps_the_values_and_makes_them_editable() {
    let mut s = connected();
    assert_eq!(value_of(&s.snapshot(), "audio.dts"), "Off");
    auto(&mut s, AutoGroup::Audio, false);
    let snap = s.snapshot();
    assert_eq!(value_of(&snap, "audio.dts"), "Off", "the same value");
    assert_eq!(
        note_of(&snap, "audio.dts"),
        "Applies from the next video; off: decoded and sent as PCM"
    );
    assert_eq!(
        note_of(&snap, "audio.dtshd"),
        "Applies from the next video; off: decoded to PCM, or its DTS core when PCM would lose more"
    );
    assert_eq!(
        note_of(&snap, "audio.passthrough"),
        "Applies from the next video; off: every track is decoded and sent as PCM"
    );
    assert_eq!(note_of(&snap, "audio.channels"), "Read from Test TV");
    assert_eq!(value_of(&snap, "audio.channels"), "8");
}

#[test]
fn video_auto_off_copies_the_mode_and_the_switches() {
    let mut s = connected();
    auto(&mut s, AutoGroup::Video, false);
    set(
        &mut s,
        "video.resolution",
        Value::Choice("1920x1080".into()),
    );
    let snap = s.snapshot();
    let refresh = snap.get("video.refresh_rate").expect("a setting");
    let Kind::Choice { options } = &refresh.kind else {
        panic!("a choice")
    };
    let labels: Vec<String> = options
        .iter()
        .map(|o| option_label("video.refresh_rate", o))
        .collect();
    assert_eq!(labels, ["60 Hz", "50 Hz", "23.976 Hz"]);
    assert_eq!(value_of(&snap, "video.resolution"), "1920×1080");
    assert_eq!(value_of(&snap, "video.refresh_rate"), "60 Hz");
    assert_eq!(value_of(&snap, "video.modes"), "All 5");
    set(
        &mut s,
        "video.modes",
        Value::List(vec![tern_api::settings::ListItem {
            item: "1920x1080@23.976".into(),
            on: false,
        }]),
    );
    assert_eq!(value_of(&s.snapshot(), "video.modes"), "4 of 5");
    assert_eq!(
        item_label("video.modes", "1920x1080@23.976"),
        "1920×1080 @ 23.976 Hz"
    );
    assert_eq!(rate_label(59_940), "59.94 Hz");
    assert_eq!(rate_label(100_000), "100 Hz");
}

/// What the core sends for a setting a variable fixes (the fake core has no environment, so
/// the lock is put on its setting here).
#[test]
fn an_environment_variable_wins_and_shows_as_fixed() {
    let mut snap = connected().snapshot();
    let fix = |snap: &mut Snapshot, key: &str, variable: &str, value: &str, v: Value| {
        let s = snap
            .settings
            .iter_mut()
            .find(|s| s.key.as_str() == key)
            .expect("a setting");
        s.lock = Lock::Fixed {
            variable: variable.into(),
            value: value.into(),
        };
        s.value = v;
    };
    fix(
        &mut snap,
        "audio.dts",
        "TERN_PASSTHROUGH",
        "ac3,dts",
        Value::Switch(true),
    );
    fix(
        &mut snap,
        "video.hdr10",
        "TERN_HDR",
        "off",
        Value::Switch(false),
    );
    fix(
        &mut snap,
        "player.audio_language",
        "TERN_AUDIO_LANG",
        "spa,eng",
        Value::Text("spa,eng".into()),
    );
    fix(
        &mut snap,
        "cec.device_type",
        "TERN_CEC_DEVICE_TYPE",
        "Recording",
        Value::Choice("recording".into()),
    );
    fix(
        &mut snap,
        "video.hlg",
        "TERN_HDR",
        "Force",
        Value::Switch(true),
    );
    assert_eq!(
        words(&snap, "audio.dts"),
        (
            "On".into(),
            "Fixed by configuration: TERN_PASSTHROUGH".into()
        )
    );
    assert_eq!(value_of(&snap, "video.hdr10"), "Off");
    assert_eq!(value_of(&snap, "player.audio_language"), "Spanish, English");
    assert_eq!(value_of(&snap, "cec.device_type"), "Recording device");
    // forced HDR says so
    assert_eq!(value_of(&snap, "video.hlg"), "On (forced)");
    // and the row can't be changed: greyed
    let rows = crate::settings::rows(
        &crate::settings::Place::View {
            section: "System".into(),
            category: "Audio".into(),
        },
        &snap,
        Catalogue::builtin(),
    );
    let dts = rows.iter().find(|r| r.label == "DTS").expect("DTS");
    assert_eq!(dts.style, crate::settings::Style::Greyed);
}

/// Sleeping with the TV: a switch, or a line that says the box can't.
#[test]
fn a_box_that_can_t_sleep_says_so() {
    let key = "power.suspend_with_cec";
    let snap = FakeSettings::new().snapshot();
    assert_eq!(
        words(&snap, key),
        (
            "On".into(),
            "Applies at once; the box sleeps when the TV is switched off, and wakes with it".into()
        )
    );
    let snap = FakeSettings::new().without_suspend().snapshot();
    assert_eq!(
        words(&snap, key),
        ("Off".into(), "This box can't sleep".into())
    );
}

/// Keep audio device alive: on the Audio page after the Auto group (at the margin, open while
/// the group's members are greyed by Auto), its value in minutes, Off or Always, and the
/// line every audio setting has on when a change applies.
#[test]
fn keep_alive_reads_in_minutes_and_stays_open_under_auto() {
    let mut s = connected();
    let snap = s.snapshot();
    assert_eq!(
        words(&snap, "audio.keep_alive"),
        (
            "Always".into(),
            "Applies from the next video; keeps the sound system locked through pauses and seeks"
                .into()
        )
    );
    let Some(Setting {
        kind: Kind::Choice { options },
        ..
    }) = snap.get("audio.keep_alive")
    else {
        panic!("a choice")
    };
    let labels: Vec<String> = options
        .iter()
        .map(|o| option_label("audio.keep_alive", o))
        .collect();
    assert_eq!(
        labels,
        [
            "Off",
            "1 minute",
            "5 minutes",
            "15 minutes",
            "30 minutes",
            "60 minutes",
            "Always"
        ]
    );
    // minutes the store holds that aren't offered (written by hand) read the same way
    assert_eq!(option_label("audio.keep_alive", "45"), "45 minutes");
    // its row: after the Auto group's members, not indented, open while they are greyed
    let rows = crate::settings::rows(
        &crate::settings::Place::View {
            section: "System".into(),
            category: "Audio".into(),
        },
        &snap,
        Catalogue::builtin(),
    );
    let at = |label: &str| rows.iter().position(|r| r.label == label);
    let keep = at("Keep audio device alive").expect("its row");
    assert_eq!(
        at("Audio offset (positive: the picture later)"),
        Some(keep - 1)
    );
    assert!(at("Channels").is_some_and(|c| c < keep));
    assert_eq!(at("Idle signal for PCM"), Some(keep + 1));
    assert_eq!(at("Idle signal for TrueHD"), Some(keep + 2));
    assert_eq!(at("Inactive"), Some(keep + 3));
    assert!(!rows[keep].indent);
    assert_eq!(rows[keep].style, crate::settings::Style::Normal);
    let dts = &rows[at("DTS").expect("DTS")];
    assert_eq!(
        (dts.indent, dts.style),
        (true, crate::settings::Style::Greyed)
    );
    // Kodi's row for it shows once, as Tern's: not among the inactive
    assert_eq!(
        rows.iter()
            .filter(|r| r.label == "Keep audio device alive")
            .count(),
        1
    );
    // set by hand, and fixed by configuration
    set(&mut s, "audio.keep_alive", Value::Choice("15".into()));
    assert_eq!(value_of(&s.snapshot(), "audio.keep_alive"), "15 minutes");
    set(&mut s, "audio.keep_alive", Value::Choice("1".into()));
    assert_eq!(value_of(&s.snapshot(), "audio.keep_alive"), "1 minute");
    let mut snap = s.snapshot();
    if let Some(k) = snap
        .settings
        .iter_mut()
        .find(|k| k.key.as_str() == "audio.keep_alive")
    {
        k.lock = Lock::Fixed {
            variable: "TERN_AUDIO_KEEPALIVE".into(),
            value: "off".into(),
        };
        k.value = Value::Choice("off".into());
    }
    assert_eq!(
        words(&snap, "audio.keep_alive"),
        (
            "Off".into(),
            "Fixed by configuration: TERN_AUDIO_KEEPALIVE".into()
        )
    );
}

/// The rows on the Audio page from Keep audio device alive: the two idle signals, at the
/// margin and open under Auto.
fn idle_rows(snap: &Snapshot) -> Vec<crate::settings::Row> {
    let rows = crate::settings::rows(
        &crate::settings::Place::View {
            section: "System".into(),
            category: "Audio".into(),
        },
        snap,
        Catalogue::builtin(),
    );
    let keep = rows
        .iter()
        .position(|r| r.label == "Keep audio device alive")
        .expect("keep-alive's row");
    rows[keep..keep + 3].to_vec()
}

/// Idle signal for PCM: on the Audio page right after Keep audio device alive (at the margin,
/// open under Auto), Low-volume noise or Silence, the line on when a change applies and what
/// the noise is; with keep-alive Off the line says it is unused then.
#[test]
fn the_pcm_idle_signal_reads_as_low_volume_noise_or_silence() {
    let mut s = connected();
    let snap = s.snapshot();
    assert_eq!(
        words(&snap, "audio.idle_pcm"),
        (
            "Low-volume noise".into(),
            "Applies from the next video; noise: a hiss too quiet to hear, so the sound system \
             never sees silence"
                .into()
        )
    );
    let Some(Setting {
        kind: Kind::Choice { options },
        ..
    }) = snap.get("audio.idle_pcm")
    else {
        panic!("a choice")
    };
    let labels: Vec<String> = options
        .iter()
        .map(|o| option_label("audio.idle_pcm", o))
        .collect();
    assert_eq!(labels, ["Low-volume noise", "Silence"]);
    // its row: right after keep-alive's, then TrueHD's; not indented, open
    let rows = idle_rows(&snap);
    let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Keep audio device alive",
            "Idle signal for PCM",
            "Idle signal for TrueHD"
        ]
    );
    assert!(!rows[1].indent);
    assert_eq!(rows[1].style, crate::settings::Style::Normal);
    assert_eq!(rows[1].value, "Low-volume noise");
    // set by hand
    set(&mut s, "audio.idle_pcm", Value::Choice("zeros".into()));
    assert_eq!(value_of(&s.snapshot(), "audio.idle_pcm"), "Silence");
    // keep-alive off: the same row, a line saying it isn't used then
    set(&mut s, "audio.keep_alive", Value::Choice("off".into()));
    assert_eq!(
        words(&s.snapshot(), "audio.idle_pcm"),
        (
            "Silence".into(),
            "Applies from the next video; unused while Keep audio device alive is Off".into()
        )
    );
    // fixed by configuration
    let mut snap = s.snapshot();
    if let Some(k) = snap
        .settings
        .iter_mut()
        .find(|k| k.key.as_str() == "audio.idle_pcm")
    {
        k.lock = Lock::Fixed {
            variable: "TERN_AUDIO_IDLE_PCM".into(),
            value: "noise".into(),
        };
        k.value = Value::Choice("noise".into());
    }
    assert_eq!(
        words(&snap, "audio.idle_pcm"),
        (
            "Low-volume noise".into(),
            "Fixed by configuration: TERN_AUDIO_IDLE_PCM".into()
        )
    );
}

/// Idle signal for TrueHD: on the Audio page after Idle signal for PCM (at the margin, open
/// under Auto), Empty TrueHD frames, Pause bursts or Silence, the line on when a change
/// applies and what it is; with keep-alive Off the line says it is unused then.
#[test]
fn the_truehd_idle_signal_reads_as_empty_frames_pause_bursts_or_silence() {
    let mut s = connected();
    let snap = s.snapshot();
    assert_eq!(
        words(&snap, "audio.idle_truehd"),
        (
            "Empty TrueHD frames".into(),
            "Applies from the next video; what the link carries while TrueHD is paused or seeking"
                .into()
        )
    );
    let Some(Setting {
        kind: Kind::Choice { options },
        ..
    }) = snap.get("audio.idle_truehd")
    else {
        panic!("a choice")
    };
    let labels: Vec<String> = options
        .iter()
        .map(|o| option_label("audio.idle_truehd", o))
        .collect();
    assert_eq!(labels, ["Empty TrueHD frames", "Pause bursts", "Silence"]);
    // its row: after PCM's, not indented, open while the group's members are greyed
    let rows = idle_rows(&snap);
    assert_eq!(rows[2].label, "Idle signal for TrueHD");
    assert!(!rows[2].indent);
    assert_eq!(rows[2].style, crate::settings::Style::Normal);
    assert_eq!(rows[2].value, "Empty TrueHD frames");
    // set by hand: each of the three
    for (option, label) in [
        ("pause", "Pause bursts"),
        ("zeros", "Silence"),
        ("mat", "Empty TrueHD frames"),
    ] {
        set(&mut s, "audio.idle_truehd", Value::Choice(option.into()));
        assert_eq!(value_of(&s.snapshot(), "audio.idle_truehd"), label);
    }
    // keep-alive off: the same row, a line saying it isn't used then
    set(&mut s, "audio.keep_alive", Value::Choice("off".into()));
    assert_eq!(
        words(&s.snapshot(), "audio.idle_truehd"),
        (
            "Empty TrueHD frames".into(),
            "Applies from the next video; unused while Keep audio device alive is Off".into()
        )
    );
    // fixed by configuration
    let mut snap = s.snapshot();
    if let Some(k) = snap
        .settings
        .iter_mut()
        .find(|k| k.key.as_str() == "audio.idle_truehd")
    {
        k.lock = Lock::Fixed {
            variable: "TERN_AUDIO_IDLE_TRUEHD".into(),
            value: "pause".into(),
        };
        k.value = Value::Choice("pause".into());
    }
    assert_eq!(
        words(&snap, "audio.idle_truehd"),
        (
            "Pause bursts".into(),
            "Fixed by configuration: TERN_AUDIO_IDLE_TRUEHD".into()
        )
    );
}

/// Frosted glass: a percentage, its line saying it is for the interfaces that draw glass and
/// does nothing here; fixed by configuration as the others.
#[test]
fn the_glass_frost_reads_as_a_percentage_with_no_effect_here() {
    let mut s = connected();
    let (shown, line) = words(&s.snapshot(), "ui.glass_frost");
    assert_eq!(shown, "30 %");
    assert_eq!(
        line,
        "For interfaces that draw glass (100: the most frosted); no effect in this text one"
    );
    assert!(line.chars().count() <= 108, "{line}");
    assert_eq!(place("ui.glass_frost"), ("Interface", "Skin"));
    assert_eq!(label("ui.glass_frost"), "Frosted glass");
    set(&mut s, "ui.glass_frost", Value::Number(0));
    assert_eq!(value_of(&s.snapshot(), "ui.glass_frost"), "0 %");
    let mut snap = s.snapshot();
    if let Some(k) = snap
        .settings
        .iter_mut()
        .find(|k| k.key.as_str() == "ui.glass_frost")
    {
        k.lock = Lock::Fixed {
            variable: "TERN_UI_GLASS_FROST".into(),
            value: "70".into(),
        };
        k.value = Value::Number(70);
    }
    assert_eq!(
        words(&snap, "ui.glass_frost"),
        (
            "70 %".into(),
            "Fixed by configuration: TERN_UI_GLASS_FROST".into()
        )
    );
    // a percentage the page doesn't name reads by its unit too
    let mut other = snap.get("ui.glass_frost").cloned().expect("the setting");
    other.key = "ui.other".into();
    assert_eq!(value(&other, &snap), "70 %");
}

/// Background blur and the debug overlay: switches under Interface › Skin beside Frosted
/// glass, on and off by default, each line saying it does nothing here.
#[test]
fn the_glass_blur_and_the_debug_overlay_are_switches_with_no_effect_here() {
    let mut s = connected();
    let snap = s.snapshot();
    assert_eq!(
        words(&snap, "ui.glass_blur"),
        (
            "On".into(),
            "For interfaces that draw glass (off: no blur behind it); no effect in this text one"
                .into()
        )
    );
    assert_eq!(
        words(&snap, "ui.debug_overlay"),
        (
            "Off".into(),
            "For interfaces with a debug overlay; no effect in this text one".into()
        )
    );
    for key in ["ui.glass_blur", "ui.debug_overlay"] {
        assert!(words(&snap, key).1.chars().count() <= 108, "{key}");
        assert_eq!(place(key), ("Interface", "Skin"));
    }
    assert_eq!(label("ui.glass_blur"), "Background blur");
    assert_eq!(label("ui.debug_overlay"), "Debug overlay");
    set(&mut s, "ui.glass_blur", Value::Switch(false));
    set(&mut s, "ui.debug_overlay", Value::Switch(true));
    let snap = s.snapshot();
    assert_eq!(value_of(&snap, "ui.glass_blur"), "Off");
    assert_eq!(value_of(&snap, "ui.debug_overlay"), "On");
}

/// The skips' steps and delay: under Player › Videos, the steps that are on by name while they
/// are few, else how many; no wait is None.
#[test]
fn the_skip_steps_and_delay_read_in_plain_words() {
    let mut s = connected();
    let snap = s.snapshot();
    let line = "For interfaces that skip step by step; no effect in this text one";
    assert_eq!(
        words(&snap, "player.skip_steps"),
        ("10 s back, 10 s forward".into(), line.into())
    );
    assert_eq!(
        words(&snap, "player.skip_delay"),
        ("750 ms".into(), line.into())
    );
    for key in ["player.skip_steps", "player.skip_delay"] {
        assert_eq!(place(key), ("Player", "Videos"));
    }
    let labels: Vec<String> = ["-3600", "-90", "-60", "-5", "45", "300", "1800", "x", "0"]
        .iter()
        .map(|i| item_label("player.skip_steps", i))
        .collect();
    assert_eq!(
        labels,
        [
            "1 h back",
            "90 s back",
            "1 min back",
            "5 s back",
            "45 s forward",
            "5 min forward",
            "30 min forward",
            "x",
            "0"
        ]
    );
    let steps = |s: &mut FakeSettings, on: bool, items: &[&str]| {
        let items = items.iter().map(|i| tern_api::settings::ListItem {
            item: i.to_string(),
            on,
        });
        set(s, "player.skip_steps", Value::List(items.collect()));
        value_of(&s.snapshot(), "player.skip_steps")
    };
    assert_eq!(
        steps(&mut s, true, &["-60", "600"]),
        "1 min back, 10 s back, 10 s forward, 10 min forward"
    );
    assert_eq!(steps(&mut s, true, &["30"]), "5 of 26");
    let all = tern_api::settings::SKIP_STEPS;
    assert_eq!(steps(&mut s, true, &all), "All 26");
    assert_eq!(steps(&mut s, false, &all), "None");
    set(&mut s, "player.skip_delay", Value::Number(0));
    assert_eq!(value_of(&s.snapshot(), "player.skip_delay"), "None");
    set(&mut s, "player.skip_delay", Value::Number(1250));
    assert_eq!(value_of(&s.snapshot(), "player.skip_delay"), "1250 ms");
}

/// Every line the idle rows show fits the 1080p screen, a full one (108 glyphs at ×2).
#[test]
fn the_idle_rows_lines_fit_the_screen() {
    let mut s = connected();
    let mut lines = Vec::new();
    for keep in ["always", "off"] {
        set(&mut s, "audio.keep_alive", Value::Choice(keep.into()));
        let snap = s.snapshot();
        for key in ["audio.idle_pcm", "audio.idle_truehd"] {
            lines.push(words(&snap, key).1);
        }
    }
    for line in lines {
        assert!(line.chars().count() <= 108, "{line}");
    }
}

#[test]
fn the_last_detection_stands_in_marked_until_a_tv_comes() {
    let mut s = connected();
    assert_eq!(
        note_of(&s.snapshot(), "audio.dts"),
        "Set by Auto from Test TV"
    );
    assert_eq!(heading_detail(&s.snapshot().detection), "from Test TV");
    s.disconnect();
    let snap = s.snapshot();
    assert_eq!(
        note_of(&snap, "audio.dts"),
        "Set by Auto: last detected from Test TV (no TV now)"
    );
    assert_eq!(
        heading_detail(&snap.detection),
        "last detected from Test TV · no TV now"
    );
    assert_eq!(
        note_of(&snap, "audio.channels"),
        "Last read from Test TV (no TV now)"
    );
    // a TV with no name
    let mut s = FakeSettings::new();
    s.connect(FakeTv {
        sink: String::new(),
        ..test_tv()
    });
    assert_eq!(
        note_of(&s.snapshot(), "audio.dts"),
        "Set by Auto from the TV"
    );
}

#[test]
fn every_setting_has_a_place_the_catalogue_has_or_in_network() {
    let c = Catalogue::builtin();
    let snap = connected().snapshot().pages();
    // every setting the core sends has its place and label here
    assert_eq!(snap.settings.len(), PAGE.len());
    for s in &snap.settings {
        let e = find(s.key.as_str()).unwrap_or_else(|| panic!("{} has no place", s.key.as_str()));
        assert!(
            e.section == "Network" || c.categories(e.section).contains(&e.category),
            "{} › {}",
            e.section,
            e.category
        );
    }
    // every row the catalogue gives to Tern names one of its settings or an Auto switch
    for r in &c.rows {
        if let Some(key) = &r.tern {
            let auto = key == "video.auto" || key == "audio.auto";
            assert!(auto || snap.get(key).is_some(), "{key}");
        }
    }
    // in the order the core sends them, the Video group first under its heading
    let rows = crate::settings::rows(
        &crate::settings::Place::View {
            section: "System".into(),
            category: "Display".into(),
        },
        &snap,
        c,
    );
    assert_eq!(rows[1].label, "Video");
    assert_eq!(rows[2].label, "Auto (from the TV)");
    assert_eq!(rows[3].label, "Resolution");
    let tern: Vec<&str> = rows
        .iter()
        .take_while(|r| r.label != "Inactive")
        .map(|r| r.label.as_str())
        .collect();
    assert_eq!(tern.last(), Some(&"Delay after a refresh rate change"));
    // a setting this page doesn't know still shows, under its key
    assert_eq!(place("cache.example"), OTHER);
    assert_eq!(label("cache.example"), "cache.example");
}

#[test]
fn the_library_s_keys_show_masked_and_its_settings_in_media_library() {
    let mut s = connected();
    let snap = s.snapshot();
    assert_eq!(value_of(&snap, "library.tmdb_key"), "Not set");
    assert!(note_of(&snap, "library.tmdb_key").contains("never shown in full"));
    // a key set (as a keyboard interface would): only its last characters show
    set(
        &mut s,
        "library.tmdb_key",
        Value::Text("0123456789abcdef0123456789abwxyz".into()),
    );
    let snap = s.snapshot();
    assert_eq!(value_of(&snap, "library.tmdb_key"), "Set (…wxyz)");
    assert_eq!(value_of(&snap, "library.language"), "en-US");
    assert_eq!(value_of(&snap, "library.adult"), "Off");
    assert_eq!(value_of(&snap, "library.picture_cache_mb"), "2048 MB");
    for key in [
        "library.tmdb_key",
        "library.mdblist_key",
        "library.language",
        "library.adult",
        "library.backdrop_size",
        "library.picture_cache_mb",
    ] {
        assert_eq!(place(key), ("Media", "Library"), "{key}");
    }
    // the backdrops' size: 1080p by default, four sizes worded
    assert_eq!(value_of(&snap, "library.backdrop_size"), "1080p");
    assert!(note_of(&snap, "library.backdrop_size").contains("fetched again"));
    let words: Vec<String> = ["720p", "1080p", "4k", "original"]
        .iter()
        .map(|o| option_label("library.backdrop_size", o))
        .collect();
    assert_eq!(words, ["720p", "1080p", "4K", "Original"]);
    // nothing on the page names the key
    for setting in &snap.settings {
        assert!(!value(setting, &snap).contains("0123456789"));
        assert!(!note(setting, &snap).contains("0123456789"));
    }
}
