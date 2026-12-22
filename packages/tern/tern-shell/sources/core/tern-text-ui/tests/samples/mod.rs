// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Fixed scenes of the screens, made through the model as a person would reach them, with
//! tern-api's fake core: for the reference-image tests (`tests/screens.rs`) and for
//! `examples/render_screens.rs` (which takes this file in with `#[path]`), which writes them
//! as PNG files to look at. Test code, not the library's: the fake core is a dev-dependency's
//! feature, never in the program.

use std::time::Duration;

use tern_api::browse::EntryKind;
use tern_api::display::Mode;
use tern_api::fake::{FakeCore, FakeTv, OPEN_TIME};
use tern_api::input::{InputEvent, Key, KeyState};
use tern_api::playback::status::Monotonic;
use tern_api::settings::{SettingsId, SettingsRequest, Value};
use tern_api::subtitles::{Match, Timing};
use tern_api::{CoreEvent, Request};

use tern_text_ui::app::App;
use tern_text_ui::view::View;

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
    /// Also drawn as a PQ output gets it (HDR10 playing: white at 203 cd/m²).
    pub pq: bool,
}

/// The model's fake core, wired as the host wires the core.
struct Fakes {
    core: FakeCore,
}

impl Fakes {
    fn new() -> Fakes {
        Fakes {
            core: FakeCore::new(),
        }
    }

    /// Requests carried out, and the core's answers (a setting's change, a session's events)
    /// given back to the model.
    fn ask(&mut self, app: &mut App, requests: Vec<Request>, now: Duration) {
        for r in requests {
            self.core.send(r);
        }
        let answers = self.core.take_ready();
        self.tell(app, answers, now);
    }

    /// The core's events to the model, then its look at the time (what it asks then, the
    /// progress, carried out too).
    fn tell(&mut self, app: &mut App, events: Vec<CoreEvent>, now: Duration) {
        for e in events {
            app.handle_event(e, now);
        }
        let asked = app.update(now);
        for r in asked {
            self.core.send(r);
        }
        for answer in self.core.take_ready() {
            app.handle_event(answer, now);
        }
    }
}

/// A key pressed; as the host does, its requests are carried out, and the core's answers
/// given back to the model.
fn press(app: &mut App, fakes: &mut Fakes, key: Key, now: Duration) {
    let event = InputEvent::key(key, KeyState::Pressed).into();
    let requests = app.handle_event(event, now);
    fakes.ask(app, requests, now);
}

/// The core answers the folder asked for last (if one was) with these entries.
fn answer(app: &mut App, fakes: &mut Fakes, entries: &[(&str, EntryKind)], now: Duration) {
    for listed in fakes.core.answer(entries) {
        app.handle_event(listed, now);
    }
}

const DIR: EntryKind = EntryKind::Folder;
const VIDEO: EntryKind = EntryKind::Video;

/// A 4K HDR TV with a Dolby-only sound system, as a connection finds it.
pub fn sample_tv() -> FakeTv {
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
    let modes: Vec<Mode> = modes.iter().filter_map(|m| Mode::parse(m)).collect();
    FakeTv {
        sink: "Example TV".into(),
        preferred: modes.first().copied(),
        modes,
        pq: true,
        hlg: true,
        formats: vec!["ac3".into(), "eac3".into(), "truehd".into()],
        channels: 8,
    }
}

/// Down to the row labelled `label` in the settings' current list (at most 40 rows).
fn settings_to(app: &mut App, fakes: &mut Fakes, label: &str, now: Duration) {
    for _ in 0..40 {
        let View::Settings(v) = View::build(app, now) else {
            return;
        };
        if v.rows.iter().any(|r| r.focused && r.label == label) {
            return;
        }
        press(app, fakes, Key::Down, now);
    }
}

/// The settings: Player › Language (Tern's setting, then the inactive ones), and System ›
/// Audio with Auto on (DTS greyed, as the TV says; then Keep audio device alive and the idle
/// signals for PCM and TrueHD, which Auto doesn't govern) and off (DTS switched on by hand),
/// and Interface › Skin (Frosted glass, Background blur, Debug overlay).
pub fn settings_scenes() -> Vec<Scene> {
    let now = Duration::from_secs(1000);
    let mut fakes = Fakes::new();
    let mut app = App::new(FakeCore::roots(), fakes.core.settings());
    let mut out = Vec::new();
    for connected in fakes.core.connect(sample_tv()) {
        app.handle_event(connected, now);
    }
    for _ in 0..4 {
        press(&mut app, &mut fakes, Key::Down, now);
    }
    press(&mut app, &mut fakes, Key::Select, now);
    press(&mut app, &mut fakes, Key::Select, now); // Player
    settings_to(&mut app, &mut fakes, "Language", now);
    press(&mut app, &mut fakes, Key::Select, now);
    out.push(Scene {
        name: "settings-language",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    press(&mut app, &mut fakes, Key::Back, now);
    press(&mut app, &mut fakes, Key::Back, now);
    settings_to(&mut app, &mut fakes, "System", now);
    press(&mut app, &mut fakes, Key::Select, now);
    settings_to(&mut app, &mut fakes, "Audio", now);
    press(&mut app, &mut fakes, Key::Select, now);
    settings_to(&mut app, &mut fakes, "DTS", now);
    out.push(Scene {
        name: "settings-audio-auto",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    // Keep audio device alive: open (not greyed) under Auto, its line on when it applies
    settings_to(&mut app, &mut fakes, "Keep audio device alive", now);
    out.push(Scene {
        name: "settings-audio-keepalive",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    // Idle signal for PCM: the same, below it, its line saying what the noise is
    settings_to(&mut app, &mut fakes, "Idle signal for PCM", now);
    out.push(Scene {
        name: "settings-audio-idle-pcm",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    // Idle signal for TrueHD: below that, its line saying what it is
    settings_to(&mut app, &mut fakes, "Idle signal for TrueHD", now);
    out.push(Scene {
        name: "settings-audio-idle-truehd",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    // up to the Auto switch (the focus stops at the first row that takes it)
    for _ in 0..15 {
        press(&mut app, &mut fakes, Key::Up, now);
    }
    press(&mut app, &mut fakes, Key::Select, now); // Auto off
    settings_to(&mut app, &mut fakes, "DTS", now);
    press(&mut app, &mut fakes, Key::Select, now); // DTS on
    out.push(Scene {
        name: "settings-audio-manual",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    // Interface › Skin: Frosted glass, Background blur and Debug overlay, Tern's rows there,
    // each line saying it does nothing in this interface; Kodi's look and feel below, inactive
    press(&mut app, &mut fakes, Key::Back, now);
    press(&mut app, &mut fakes, Key::Back, now);
    for _ in 0..12 {
        press(&mut app, &mut fakes, Key::Up, now); // to the first section: Interface is above
    }
    settings_to(&mut app, &mut fakes, "Interface", now);
    press(&mut app, &mut fakes, Key::Select, now);
    settings_to(&mut app, &mut fakes, "Skin", now);
    press(&mut app, &mut fakes, Key::Select, now);
    settings_to(&mut app, &mut fakes, "Frosted glass", now);
    out.push(Scene {
        name: "settings-interface-glass",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });
    out
}

/// The three places, Library, Settings and Power, a long folder scrolled half way, the
/// settings, the bar, power, the library, and playback with the overlay (last).
pub fn scenes() -> Vec<Scene> {
    let now = Duration::from_secs(1000);
    let mut fakes = Fakes::new();
    let mut app = App::new(FakeCore::roots(), fakes.core.settings());
    let mut out = Vec::new();

    press(&mut app, &mut fakes, Key::Down, now);
    out.push(Scene {
        name: "files",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });

    // Videos › Series, 32 entries, the 18th focused
    press(&mut app, &mut fakes, Key::Select, now);
    answer(
        &mut app,
        &mut fakes,
        &[("Series", DIR), ("Films", DIR), ("clip.mkv", VIDEO)],
        now,
    );
    press(&mut app, &mut fakes, Key::Select, now);
    let mut names = Vec::new();
    for season in 1..=3 {
        for episode in 1..=10 {
            names.push(format!(
                "A Long-Running Series S{season:02}E{episode:02} – The Episode With a Long Title.mkv"
            ));
        }
    }
    let mut entries = vec![("Extras", DIR), ("Specials", DIR)];
    entries.extend(names.iter().map(|n| (n.as_str(), VIDEO)));
    answer(&mut app, &mut fakes, &entries, now);
    for _ in 0..17 {
        press(&mut app, &mut fakes, Key::Down, now);
    }
    out.push(Scene {
        name: "folder",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    });

    // play a 4K HDR10 film and look at it an hour in, paused with the overlay up
    press(&mut app, &mut fakes, Key::Back, now);
    answer(&mut app, &mut fakes, &[], now);
    press(&mut app, &mut fakes, Key::Down, now);
    press(&mut app, &mut fakes, Key::Select, now);
    answer(
        &mut app,
        &mut fakes,
        &[("Some Film (2019) 2160p HDR10 TrueHD Atmos.mkv", VIDEO)],
        now,
    );
    press(&mut app, &mut fakes, Key::Select, now);
    let started = fakes.core.advance(OPEN_TIME);
    fakes.tell(&mut app, started, now);
    let later = now + Duration::from_secs(3723);
    let played = fakes.core.advance(Duration::from_secs(3723));
    fakes.tell(&mut app, played, later);
    fakes.core.set_counters(|c| {
        c.dropped = 3;
        c.dropped_in_jumps = 2;
        c.repeated = 1;
    });
    fakes.core.set_av_offset(-1800);
    press(&mut app, &mut fakes, Key::Select, later); // pause, the overlay opens
    out.extend(settings_scenes());
    out.extend(bar_scenes());
    out.extend(power_scenes());
    out.extend(library_scenes());
    out.push(Scene {
        name: "playback",
        view: View::build(&app, later),
        behind: Behind::Video,
        pq: true,
    });
    out.extend(subtitle_scenes(&mut app, &mut fakes, later));
    out
}

/// The subtitles' list over the film, one got online shown, and the languages.
fn subtitle_scenes(app: &mut App, fakes: &mut Fakes, now: Duration) -> Vec<Scene> {
    fakes.core.send(
        SettingsRequest::Set {
            id: SettingsId(9_000),
            key: "library.opensubtitles_key".into(),
            value: Value::Text("inventedKEY".into()),
        }
        .into(),
    );
    let set = fakes.core.take_ready();
    fakes.tell(app, set, now);
    press(app, fakes, Key::Blue, now);
    press(app, fakes, Key::Down, now);
    press(app, fakes, Key::Down, now);
    press(app, fakes, Key::Select, now);
    let languages = Scene {
        name: "subtitles-languages",
        view: View::build(app, now),
        behind: Behind::Video,
        pq: false,
    };
    press(app, fakes, Key::Select, now);
    let timing = Timing::Corrected {
        shift_millis: 1_200,
        rate: false,
    };
    let found = fakes
        .core
        .subtitles_found(Match::SameRelease, timing, Some(17));
    fakes.tell(app, found, now);
    let list = Scene {
        name: "subtitles",
        view: View::build(app, now),
        behind: Behind::Video,
        pq: false,
    };
    vec![languages, list]
}

/// The library, from the top list's row below the places: its menu, and Films · Resume
/// (two films in progress, the second focused).
pub fn library_scenes() -> Vec<Scene> {
    let now = Duration::from_secs(1000);
    let mut fakes = Fakes::new();
    let mut app = App::new(FakeCore::roots(), fakes.core.settings());
    for _ in 0..3 {
        press(&mut app, &mut fakes, Key::Down, now);
    }
    press(&mut app, &mut fakes, Key::Select, now);
    press(&mut app, &mut fakes, Key::Down, now);
    let menu = Scene {
        name: "library",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    };
    press(&mut app, &mut fakes, Key::Up, now);
    press(&mut app, &mut fakes, Key::Select, now);
    press(&mut app, &mut fakes, Key::Down, now);
    vec![
        menu,
        Scene {
            name: "library-resume",
            view: View::build(&app, now),
            behind: Behind::Black,
            pq: false,
        },
    ]
}

/// The power screen, from the top list's last row, Shut down focused, after a library scan
/// (its counts on the last row).
pub fn power_scenes() -> Vec<Scene> {
    let now = Duration::from_secs(1000);
    let mut fakes = Fakes::new();
    let mut app = App::new(FakeCore::roots(), fakes.core.settings());
    for _ in 0..5 {
        press(&mut app, &mut fakes, Key::Down, now);
    }
    press(&mut app, &mut fakes, Key::Select, now);
    press(&mut app, &mut fakes, Key::Down, now);
    press(&mut app, &mut fakes, Key::Down, now);
    press(&mut app, &mut fakes, Key::Select, now); // Update library
    press(&mut app, &mut fakes, Key::Up, now);
    vec![Scene {
        name: "power",
        view: View::build(&app, now),
        behind: Behind::Black,
        pq: false,
    }]
}

/// Time passes: the fake player moves on, and the model hears what it did.
fn wait(app: &mut App, fakes: &mut Fakes, now: &mut Duration, dt: Duration) {
    *now += dt;
    let said = fakes.core.advance(dt);
    fakes.tell(app, said, *now);
}

/// The thin bar a skip brings up over the 4K HDR10 film playing, its overlay long gone: Right
/// near the start, Up into a chapter with a title (also as PQ, the film being HDR10), Right
/// in the middle and near the end.
pub fn bar_scenes() -> Vec<Scene> {
    let mut now = Duration::from_secs(1000);
    let mut fakes = Fakes::new();
    // the player's clock is the link's, as on the box
    fakes.core.set_clock(Monotonic::from_duration(now));
    let mut app = App::new(FakeCore::roots(), fakes.core.settings());
    let mut out = Vec::new();
    press(&mut app, &mut fakes, Key::Down, now);
    press(&mut app, &mut fakes, Key::Select, now);
    answer(
        &mut app,
        &mut fakes,
        &[("Some Film (2019) 2160p HDR10 TrueHD Atmos.mkv", VIDEO)],
        now,
    );
    press(&mut app, &mut fakes, Key::Select, now);
    wait(&mut app, &mut fakes, &mut now, OPEN_TIME);
    let mut skip = |name, app: &mut App, fakes: &mut Fakes, now, key, pq| {
        press(app, fakes, key, now);
        out.push(Scene {
            name,
            view: View::build(app, now),
            behind: Behind::Video,
            pq,
        });
    };
    // 0:25, Right: 0:35
    wait(&mut app, &mut fakes, &mut now, Duration::from_secs(25));
    skip("bar-start", &mut app, &mut fakes, now, Key::Right, false);
    // 55:00 (chapter 6), Up: 1:00:00, chapter 7, "The Long Night"
    wait(
        &mut app,
        &mut fakes,
        &mut now,
        Duration::from_secs(3300 - 35),
    );
    skip("bar-chapter", &mut app, &mut fakes, now, Key::Up, true);
    // 1:02:03, Right: 1:02:13
    wait(&mut app, &mut fakes, &mut now, Duration::from_secs(123));
    skip("bar-middle", &mut app, &mut fakes, now, Key::Right, false);
    // 2:09:50, Right: 2:10:00 of 2:11:07
    wait(
        &mut app,
        &mut fakes,
        &mut now,
        Duration::from_secs(7790 - 3733),
    );
    skip("bar-end", &mut app, &mut fakes, now, Key::Right, false);
    out
}
