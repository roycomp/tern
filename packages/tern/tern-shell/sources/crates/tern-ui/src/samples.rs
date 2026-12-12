// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Fixed scenes of both screens, made through the model as a person would reach them: for
//! the reference-image tests and for `examples/render_screens.rs`, which writes them as PNG
//! files to look at.

use std::path::PathBuf;
use std::time::Duration;

use tern_core::event::Event;
use tern_core::key::{Key, KeyState};
use tern_core::status::{PlayerControl, PlayerStatus};

use crate::app::App;
use crate::fake::{FakePlayer, OPEN_TIME};
use crate::media::{Entry, default_roots};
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

/// The three places, a long folder scrolled half way, and playback with the overlay.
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
    out.push(Scene {
        name: "playback",
        view: View::build(&app, &player.status(), later),
        behind: Behind::Video,
    });
    out
}
