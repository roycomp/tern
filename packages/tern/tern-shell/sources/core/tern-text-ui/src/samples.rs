// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Fixed scenes of the screens, made through the model as a person would reach them: for
//! the reference-image tests and for `examples/render_screens.rs`, which writes them as PNG
//! files to look at.

use std::path::PathBuf;
use std::time::Duration;

use tern_core::browse::{Entry, default_roots};
use tern_core::event::Event;
use tern_core::key::{Key, KeyState};
use tern_core::mode::ModeKey;
use tern_core::prefs::{Detected, Formats};
use tern_core::status::{PlayerControl, PlayerStatus};

use crate::app::App;
use crate::fake::{FakePlayer, OPEN_TIME};
use crate::view::View;

/// What is behind the UI plane in a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behind {
    /// Nothing plays: black.
    Black,
    /// A stand-in for the video.
    Video,
}

pub struct Scene {
    pub name: &'static str,
    pub view: View,
    pub behind: Behind,
}

fn press(app: &mut App, player: &mut FakePlayer, key: Key, now: Duration) -> Vec<PathBuf> {
    let status = player.status();
    let commands = app.handle_event(
        &Event::Key {
            key,
            state: KeyState::Pressed,
        },
        &status,
        now,
    );
    let lists = crate::apply(commands, player);
    app.update(&player.status(), now);
    lists
}

fn entry(name: &str, is_dir: bool) -> Entry {
    Entry {
        name: name.to_string(),
        is_dir,
    }
}

/// A 4K HDR TV with a Dolby-only sound system, as a connection finds it.
pub fn sample_tv() -> Detected {
    let modes = [
        "3840x2160@60",
        "3840x2160@59.94",
        "3840x2160@50",
        "3840x2160@24",
        "3840x2160@23.976",
        "1920x1080@60",
        "1920x1080@50",
        "1920x1080@24",
        "1920x1080@23.976",
        "1280x720@60",
    ];
    let modes: Vec<ModeKey> = modes.iter().filter_map(|m| ModeKey::parse(m)).collect();
    Detected {
        sink: "Example TV".into(),
        preferred: modes.first().copied(),
        modes,
        pq: true,
        hlg: true,
        formats: Formats {
            ac3: true,
            eac3: true,
            truehd: true,
            dts: false,
            dtshd: false,
        },
        channels: 8,
    }
}

/// Down to the row labelled `label` in the settings' current list (at most 40 rows).
fn settings_to(app: &mut App, player: &mut FakePlayer, label: &str, now: Duration) {
    for _ in 0..40 {
        let View::Settings(v) = View::build(app, &player.status(), now) else {
            return;
        };
        if v.rows.iter().any(|r| r.focused && r.label == label) {
            return;
        }
        press(app, player, Key::Down, now);
    }
}

/// The settings: Player › Language (Tern's setting, then the inactive ones), and System ›
/// Audio with Auto on (DTS greyed, as the TV says) and off (DTS switched on by hand).
pub fn settings_scenes() -> Vec<Scene> {
    let now = Duration::from_secs(1000);
    let mut app = App::new(default_roots());
    let mut player = FakePlayer::new();
    let mut out = Vec::new();
    app.sink_detected(sample_tv());
    for _ in 0..3 {
        press(&mut app, &mut player, Key::Down, now);
    }
    press(&mut app, &mut player, Key::Select, now);
    press(&mut app, &mut player, Key::Select, now); // Player
    settings_to(&mut app, &mut player, "Language", now);
    press(&mut app, &mut player, Key::Select, now);
    out.push(Scene {
        name: "settings-language",
        view: View::build(&app, &player.status(), now),
        behind: Behind::Black,
    });
    press(&mut app, &mut player, Key::Back, now);
    press(&mut app, &mut player, Key::Back, now);
    settings_to(&mut app, &mut player, "System", now);
    press(&mut app, &mut player, Key::Select, now);
    settings_to(&mut app, &mut player, "Audio", now);
    press(&mut app, &mut player, Key::Select, now);
    settings_to(&mut app, &mut player, "DTS", now);
    out.push(Scene {
        name: "settings-audio-auto",
        view: View::build(&app, &player.status(), now),
        behind: Behind::Black,
    });
    for _ in 0..6 {
        press(&mut app, &mut player, Key::Up, now);
    }
    press(&mut app, &mut player, Key::Select, now); // Auto off
    settings_to(&mut app, &mut player, "DTS", now);
    press(&mut app, &mut player, Key::Select, now); // DTS on
    out.push(Scene {
        name: "settings-audio-manual",
        view: View::build(&app, &player.status(), now),
        behind: Behind::Black,
    });
    out
}

/// The three places and Settings, a long folder scrolled half way, the settings, and
/// playback with the overlay (last).
pub fn scenes() -> Vec<Scene> {
    let now = Duration::from_secs(1000);
    let mut app = App::new(default_roots());
    let mut player = FakePlayer::new();
    let mut out = Vec::new();

    press(&mut app, &mut player, Key::Down, now);
    out.push(Scene {
        name: "files",
        view: View::build(&app, &player.status(), now),
        behind: Behind::Black,
    });

    // Videos › Series, 32 entries, the 18th focused
    for dir in press(&mut app, &mut player, Key::Select, now) {
        app.listed(
            &dir,
            Ok(vec![
                entry("Series", true),
                entry("Films", true),
                entry("clip.mkv", false),
            ]),
        );
    }
    for dir in press(&mut app, &mut player, Key::Select, now) {
        let mut entries = vec![entry("Extras", true), entry("Specials", true)];
        for season in 1..=3 {
            for episode in 1..=10 {
                entries.push(entry(
                    &format!("A Long-Running Series S{season:02}E{episode:02} – The Episode With a Long Title.mkv"),
                    false,
                ));
            }
        }
        app.listed(&dir, Ok(entries));
    }
    for _ in 0..17 {
        press(&mut app, &mut player, Key::Down, now);
    }
    out.push(Scene {
        name: "folder",
        view: View::build(&app, &player.status(), now),
        behind: Behind::Black,
    });

    // play a 4K HDR10 film and look at it an hour in, paused with the overlay up
    for dir in press(&mut app, &mut player, Key::Back, now) {
        app.listed(&dir, Ok(vec![]));
    }
    press(&mut app, &mut player, Key::Down, now);
    for dir in press(&mut app, &mut player, Key::Select, now) {
        app.listed(
            &dir,
            Ok(vec![entry(
                "Some Film (2019) 2160p HDR10 TrueHD Atmos.mkv",
                false,
            )]),
        );
    }
    press(&mut app, &mut player, Key::Select, now);
    player.advance(OPEN_TIME);
    player.advance(Duration::from_secs(3723));
    let mut status: PlayerStatus = player.status();
    status.counters.dropped = 3;
    status.counters.dropped_in_jumps = 2;
    status.counters.repeated = 1;
    status.av_offset_micros = -1800;
    player.set_status(status);
    let later = now + Duration::from_secs(3723);
    press(&mut app, &mut player, Key::Select, later); // pause, the overlay opens
    out.extend(settings_scenes());
    out.push(Scene {
        name: "playback",
        view: View::build(&app, &player.status(), later),
        behind: Behind::Video,
    });
    out
}
