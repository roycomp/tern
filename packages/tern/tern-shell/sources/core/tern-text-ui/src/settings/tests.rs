// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings screen against the fake core's settings (`tern_api::fake`), which follow the
//! core's rules: each change a key asks for goes to it as the host would send it.

use super::*;
use tern_api::Request;
use tern_api::display::Mode;
use tern_api::fake::{FakeCore, FakeTv};
use tern_api::settings::{AutoGroup, SettingsEvent};

/// The screen and the fake core it asks.
struct Page {
    nav: Nav,
    core: FakeCore,
    asked: u64,
}

impl Page {
    fn new() -> Page {
        Page {
            nav: Nav::new(),
            core: FakeCore::new(),
            asked: 0,
        }
    }

    /// Keys pressed; each change asked goes to the core. The last key's outcome, and whether
    /// any key changed a setting.
    fn press(&mut self, keys: &[Key]) -> (Outcome, bool) {
        let c = Catalogue::builtin();
        let mut last = Outcome::default();
        let mut changed = false;
        for k in keys {
            let id = SettingsId(self.asked + 1);
            last = self.nav.key(*k, &self.core.settings().pages(), c, id);
            if let Some(r) = &last.request {
                assert_eq!(r.id(), id);
                self.asked += 1;
                self.core.send(Request::Settings(r.clone()));
                for answer in self.core.take_ready() {
                    changed |= matches!(
                        answer,
                        tern_api::CoreEvent::Settings(SettingsEvent::Changed { .. })
                    );
                }
            }
        }
        (last, changed)
    }

    fn focused(&mut self) -> Row {
        let rows = self
            .nav
            .shown(&self.core.settings().pages(), Catalogue::builtin());
        let l = self.nav.levels.last().expect("a level");
        rows[l.focus].clone()
    }

    /// Down to the row labelled `label` in the current list.
    fn go_to(&mut self, label: &str) {
        self.nav.levels.last_mut().expect("a level").focus = 0;
        for _ in 0..600 {
            if self.focused().label == label {
                return;
            }
            self.press(&[Key::Down]);
        }
        panic!("no row {label}");
    }
}

#[test]
fn every_place_is_reached_and_left_by_back() {
    let c = Catalogue::builtin();
    let mut p = Page::new();
    let snap = p.core.settings().pages();
    let sections = sections(c, &snap);
    // the catalogue's 12, and Network
    assert_eq!(sections.len(), 13);
    for (si, s) in sections.iter().enumerate() {
        p.nav.levels[0].focus = si;
        p.press(&[Key::Select]);
        assert_eq!(title(&p.nav.levels), format!("Settings › {s}"));
        let cats = categories(c, &snap, s);
        for (ci, cat) in cats.iter().enumerate() {
            p.nav.levels.last_mut().expect("level").focus = ci;
            p.press(&[Key::Right]);
            let rows = p.nav.shown(&snap, c);
            assert!(!rows.is_empty(), "{s} › {cat}");
            assert!(rows.iter().any(Row::focusable));
            // every row can be reached with Down, and the view scrolls to it
            for _ in 0..rows.len() {
                p.press(&[Key::Down]);
                let l = p.nav.levels.last().expect("level");
                assert!(l.focus >= l.top && l.focus < l.top + SETTINGS_ROWS);
            }
            let last = rows.iter().rposition(Row::focusable).expect("a row");
            assert_eq!(p.nav.levels.last().expect("level").focus, last);
            assert!(!p.press(&[Key::Back]).0.leave);
        }
        assert!(!p.press(&[Key::Back]).0.leave);
    }
    assert!(p.press(&[Key::Back]).0.leave, "out to the list");
}

#[test]
fn a_view_lists_active_then_inactive() {
    let c = Catalogue::builtin();
    let snap = FakeCore::new().settings();
    let rows = rows(
        &Place::View {
            section: "System".into(),
            category: "Audio".into(),
        },
        &snap,
        c,
    );
    assert_eq!(rows[0].label, "Active");
    assert_eq!(rows[1].label, "Audio");
    assert_eq!(rows[1].style, Style::Group);
    assert_eq!(rows[2].label, "Auto (from the TV or sound system)");
    let inactive_at = rows
        .iter()
        .position(|r| r.label == "Inactive")
        .expect("an inactive part");
    assert!(
        rows[..inactive_at]
            .iter()
            .all(|r| r.style != Style::Inactive)
    );
    assert!(
        rows[inactive_at + 1..]
            .iter()
            .all(|r| matches!(r.style, Style::Inactive | Style::Group))
    );
    // Tern's settings once: Kodi's passthrough rows aren't among the inactive
    let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
    assert!(!labels.contains(&"Allow passthrough"));
    assert!(!labels.contains(&"DTS capable receiver"));
    assert!(labels.contains(&"Use DTS Core"));
    assert!(labels.contains(&"Passthrough"));
    let dts = rows.iter().find(|r| r.label == "DTS").expect("DTS");
    assert_eq!(dts.style, Style::Greyed, "Auto is on");
    assert!(dts.indent);
    // the counts: the Auto switch is one of Tern's rows
    let sections = rows_of(&Place::Sections, &snap);
    let system = sections
        .iter()
        .find(|r| r.label == "System")
        .expect("System");
    assert!(system.value.starts_with("23 active · "), "{}", system.value);
    let player = sections
        .iter()
        .find(|r| r.label == "Player")
        .expect("Player");
    assert!(player.value.starts_with("8 active · "), "{}", player.value);
}

fn rows_of(place: &Place, snap: &Snapshot) -> Vec<Row> {
    rows(place, snap, Catalogue::builtin())
}

#[test]
fn switches_choices_and_the_auto_switch() {
    let mut p = Page::new();
    p.core.connect(FakeTv {
        sink: "Test TV".into(),
        modes: vec![Mode::parse("1920x1080@60").expect("a mode")],
        preferred: None,
        pq: true,
        hlg: false,
        formats: vec!["ac3".into()],
        channels: 6,
    });
    p.go_to("System");
    p.press(&[Key::Select]);
    p.go_to("Audio");
    p.press(&[Key::Select]);
    // the Auto switch is the first row the focus takes
    assert_eq!(p.focused().label, "Auto (from the TV or sound system)");
    p.go_to("DTS");
    assert_eq!(p.focused().value, "Off");
    let (out, changed) = p.press(&[Key::Select]);
    assert!(out.request.is_none() && !changed, "greyed: nothing asked");
    assert_eq!(p.focused().note, "Set by Auto from Test TV");
    p.go_to("Auto (from the TV or sound system)");
    let (out, changed) = p.press(&[Key::Select]);
    assert!(
        matches!(
            out.request,
            Some(SettingsRequest::Auto {
                group: AutoGroup::Audio,
                on: false,
                ..
            })
        ) && changed
    );
    assert!(!p.core.settings().auto(AutoGroup::Audio));
    p.go_to("DTS");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "On");
    // a choice opens its options; OK picks one and comes back
    p.press(&[Key::Back, Key::Back]);
    p.go_to("Player");
    p.press(&[Key::Select]);
    p.go_to("Language");
    p.press(&[Key::Select]);
    p.go_to("Preferred audio language");
    p.press(&[Key::Select]);
    assert_eq!(
        title(&p.nav.levels),
        "Settings › Player › Language › Preferred audio language"
    );
    assert_eq!(p.focused().value, "Current");
    assert!(p.press(&[Key::Down, Key::Down, Key::Select]).1);
    assert_eq!(title(&p.nav.levels), "Settings › Player › Language");
    assert_eq!(p.focused().value, "Bulgarian");
    assert_eq!(
        p.core
            .settings()
            .get("player.audio_language")
            .map(|s| &s.value),
        Some(&Value::Text("bul".into()))
    );
    // the allowed modes open from the Video group, greyed while Auto is on
    p.press(&[Key::Back, Key::Back]);
    p.go_to("System");
    p.press(&[Key::Select]);
    p.go_to("Display");
    p.press(&[Key::Select]);
    p.go_to("Allowed modes");
    p.press(&[Key::Select]);
    assert_eq!(
        title(&p.nav.levels),
        "Settings › System › Display › Allowed modes"
    );
    let row = p.focused();
    assert_eq!(
        (row.label.as_str(), row.style),
        ("1920×1080 @ 60 Hz", Style::Greyed)
    );
    assert!(!p.press(&[Key::Select]).1);
    p.press(&[Key::Back]);
    p.go_to("Auto (from the TV)");
    assert!(p.press(&[Key::Select]).1);
    assert!(!p.core.settings().auto(AutoGroup::Video));
    p.go_to("Allowed modes");
    p.press(&[Key::Select]);
    assert!(p.press(&[Key::Select]).1);
    assert_eq!(p.focused().value, "Off");
    let Some(Value::List(items)) = p
        .core
        .settings()
        .get("video.modes")
        .map(|s| s.value.clone())
    else {
        panic!("a list")
    };
    assert_eq!(items.iter().filter(|i| !i.on).count(), 1);
}

/// Left and Right step a number within its range, a choice along its options, and a
/// language along the core's suggestions; every change goes to the core, which keeps it.
#[test]
fn choices_and_numbers_step_within_their_range() {
    let mut p = Page::new();
    p.go_to("Player");
    p.press(&[Key::Select]);
    p.go_to("Language");
    p.press(&[Key::Select]);
    p.go_to("Preferred audio language");
    assert_eq!(p.focused().value, "Any");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "Arabic");
    assert!(p.press(&[Key::Left]).1);
    let (out, changed) = p.press(&[Key::Left]);
    assert!(
        out.request.is_some() && !changed,
        "at the first: asked, nothing new"
    );
    assert_eq!(p.focused().value, "Any");
    p.go_to("Subtitles");
    assert_eq!(p.focused().value, "Off");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "Forced only");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "On");
    assert!(!p.press(&[Key::Right]).1, "the last");
    p.go_to("Preferred subtitle language");
    assert_eq!(p.focused().value, "None (the audio's)");
    p.press(&[Key::Back, Key::Back]);
    p.go_to("System");
    p.press(&[Key::Select]);
    p.go_to("Audio");
    p.press(&[Key::Select]);
    p.go_to("Audio offset (positive: the picture later)");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "+25 ms");
    for _ in 0..100 {
        p.press(&[Key::Right]);
    }
    assert_eq!(p.focused().value, "+1000 ms", "clamped");
    // keep-alive: along its choices while the Audio group's Auto is on, and OK lists them
    assert!(p.core.settings().auto(AutoGroup::Audio));
    p.go_to("Keep audio device alive");
    assert_eq!(p.focused().value, "Always");
    assert!(!p.press(&[Key::Right]).1, "the last");
    assert!(p.press(&[Key::Left]).1);
    assert_eq!(p.focused().value, "60 minutes");
    assert!(p.press(&[Key::Left, Key::Left]).1);
    assert_eq!(p.focused().value, "15 minutes");
    p.press(&[Key::Select]);
    assert_eq!(
        title(&p.nav.levels),
        "Settings › System › Audio › Keep audio device alive"
    );
    assert_eq!(p.focused().label, "15 minutes");
    assert!(p.press(&[Key::Down, Key::Down, Key::Down, Key::Select]).1);
    assert_eq!(p.focused().value, "Always");
    assert_eq!(
        p.core.settings().get("audio.keep_alive").map(|s| &s.value),
        Some(&Value::Choice("always".into()))
    );
    // PCM's idle signal: the row below, its two choices, OK lists them
    p.press(&[Key::Down]);
    assert_eq!(p.focused().label, "Idle signal for PCM");
    assert_eq!(p.focused().value, "Low-volume noise");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "Silence");
    assert!(!p.press(&[Key::Right]).1, "the last");
    p.press(&[Key::Select]);
    assert_eq!(
        title(&p.nav.levels),
        "Settings › System › Audio › Idle signal for PCM"
    );
    assert_eq!(p.focused().label, "Silence");
    assert!(p.press(&[Key::Up, Key::Select]).1);
    assert_eq!(p.focused().value, "Low-volume noise");
    assert_eq!(
        p.core.settings().get("audio.idle_pcm").map(|s| &s.value),
        Some(&Value::Choice("noise".into()))
    );
    // TrueHD's idle signal: the row below that, its three choices, OK lists them
    p.press(&[Key::Down]);
    assert_eq!(p.focused().label, "Idle signal for TrueHD");
    assert_eq!(p.focused().value, "Empty TrueHD frames");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "Pause bursts");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "Silence");
    assert!(!p.press(&[Key::Right]).1, "the last");
    p.press(&[Key::Select]);
    assert_eq!(
        title(&p.nav.levels),
        "Settings › System › Audio › Idle signal for TrueHD"
    );
    assert_eq!(p.focused().label, "Silence");
    assert!(p.press(&[Key::Up, Key::Up, Key::Select]).1);
    assert_eq!(p.focused().value, "Empty TrueHD frames");
    assert_eq!(
        p.core.settings().get("audio.idle_truehd").map(|s| &s.value),
        Some(&Value::Choice("mat".into()))
    );
    p.go_to("Channels");
    let (out, _) = p.press(&[Key::Right]);
    assert!(out.request.is_none(), "information");
    p.press(&[Key::Back]);
    p.go_to("Display");
    p.press(&[Key::Select]);
    p.go_to("Delay after a refresh rate change");
    assert_eq!(p.focused().value, "2.0 s");
    assert!(p.press(&[Key::Left]).1);
    assert_eq!(p.focused().value, "1.5 s");
    p.press(&[Key::Back]);
    p.go_to("Input");
    p.press(&[Key::Select]);
    p.go_to("CEC device type");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "Recording device");
    assert_eq!(p.focused().note, "Applies when Tern starts again");
}

/// The skips' steps open as the allowed modes do, a switch each; the delay steps by 250 ms.
/// Kodi's rows for them, and those of discs, music and pictures, aren't there.
#[test]
fn the_skip_steps_are_switched_in_a_list_of_their_own() {
    let mut p = Page::new();
    p.go_to("Player");
    p.press(&[Key::Select]);
    let snap = p.core.settings().pages();
    assert_eq!(
        categories(Catalogue::builtin(), &snap, "Player"),
        ["Videos", "Language", "Subtitles", "Advanced"]
    );
    p.go_to("Videos");
    p.press(&[Key::Select]);
    p.go_to("Skip steps");
    assert_eq!(p.focused().value, "10 s back, 10 s forward");
    assert!(!p.press(&[Key::Right]).1, "a list isn't stepped");
    p.press(&[Key::Select]);
    assert_eq!(
        title(&p.nav.levels),
        "Settings › Player › Videos › Skip steps"
    );
    let snap = p.core.settings().pages();
    let rows = p.nav.shown(&snap, Catalogue::builtin());
    assert_eq!(rows.len(), 26);
    assert_eq!(rows.iter().filter(|r| r.value == "On").count(), 2);
    assert_eq!(p.focused().label, "1 h back");
    p.go_to("10 s back");
    assert_eq!(p.focused().value, "On");
    assert!(p.press(&[Key::Select]).1);
    assert_eq!(p.focused().value, "Off");
    p.go_to("30 s forward");
    assert!(p.press(&[Key::Select]).1);
    assert!(!p.press(&[Key::Back]).0.leave);
    assert_eq!(p.focused().value, "10 s forward, 30 s forward");
    p.press(&[Key::Down]);
    assert_eq!(p.focused().label, "Skip delay");
    assert!(p.press(&[Key::Left, Key::Left, Key::Left]).1);
    assert_eq!(p.focused().value, "None");
    assert!(!p.press(&[Key::Left]).1, "the least");
    let rows = rows_of(
        &Place::View {
            section: "Player".into(),
            category: "Videos".into(),
        },
        &p.core.settings(),
    );
    for label in ["Skip steps", "Skip delay"] {
        assert_eq!(rows.iter().filter(|r| r.label == label).count(), 1);
    }
}

/// Frosted glass, then Background blur, Debug overlay and Rating icons: Tern's rows under
/// Interface › Skin,
/// above Kodi's look and feel; the glass 30 % by default, Left and Right step it by 10 within 0
/// to 100, each change kept by the core.
#[test]
fn the_glass_frost_steps_by_ten_under_interface_skin() {
    let rows = rows_of(
        &Place::View {
            section: "Interface".into(),
            category: "Skin".into(),
        },
        &FakeCore::new().settings(),
    );
    let labels: Vec<&str> = rows.iter().take(7).map(|r| r.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Active",
            "Frosted glass",
            "Background blur",
            "Debug overlay",
            "Rating icons",
            "Featured title changes every",
            "Inactive"
        ]
    );
    assert_eq!(rows[5].value, "8 s");
    assert_eq!(rows[4].value, "Colour");
    assert_eq!(
        (rows[1].value.as_str(), rows[1].style, rows[1].indent),
        ("30 %", Style::Normal, false)
    );
    let mut p = Page::new();
    p.go_to("Interface");
    p.press(&[Key::Select]);
    p.go_to("Skin");
    p.press(&[Key::Select]);
    p.go_to("Frosted glass");
    assert!(p.press(&[Key::Right]).1);
    assert_eq!(p.focused().value, "40 %");
    for _ in 0..10 {
        p.press(&[Key::Right]);
    }
    assert_eq!(p.focused().value, "100 %", "clamped");
    assert!(!p.press(&[Key::Right]).1, "the most");
    for _ in 0..12 {
        p.press(&[Key::Left]);
    }
    assert_eq!(p.focused().value, "0 %", "clamped");
    assert_eq!(
        p.core.settings().get("ui.glass_frost").map(|s| &s.value),
        Some(&Value::Number(0))
    );
    // Back leaves it as everywhere
    assert!(!p.press(&[Key::Back]).0.leave);
    assert_eq!(title(&p.nav.levels), "Settings › Interface");
}

#[test]
fn libreelecs_sections_hold_no_active_setting() {
    let core = FakeCore::new();
    let snap = &core.settings().pages();
    let all = sections(Catalogue::builtin(), snap);
    let network = all.iter().position(|s| s == "Network");
    let first = all.iter().position(|s| s.starts_with(LIBREELEC));
    assert!(network.is_some() && network < first, "{all:?}");
    assert_eq!(tern_count(snap, "Network", None), 1);
    for section in all.iter().filter(|s| s.starts_with(LIBREELEC)) {
        assert_eq!(tern_count(snap, section, None), 0, "{section}");
    }
}
