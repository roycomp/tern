// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A frame of Home as a PNG, on the build machine (its own GL, through the same bindings and
//! renderer as the box), for a person to look at the look: `examples/shot.rs`. Stand-in
//! titles, made up; nothing of anyone's media. Not part of the program's path: the front end
//! never calls it.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use tern_api::browse::{Entry, EntryKind, Listing};
use tern_api::input::Key;
use tern_api::plane::Transfer;
use tern_api::playback::status::{Counters, Monotonic, PlayState, Progress};
use tern_api::playback::{PlaybackEvent, SessionId};
use tern_api::settings::Snapshot;

use crate::home::{Action, Home};
use crate::layout;
use crate::library::Shelf;
use crate::render::Renderer;
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::Fonts;
use crate::view::View;

/// Made-up titles for the stand-in rows.
const TITLES: [&str; 18] = [
    "The Glass Harbour",
    "Northern Lights",
    "A Quiet Orchard",
    "The Cartographer",
    "City of Salt",
    "Paper Moons",
    "Low Tide",
    "Lanterns at Dusk",
    "The Last Lighthouse",
    "Morning Ferry",
    "Distant Signals",
    "Ember and Ash",
    "Winter Garden",
    "The Long Field",
    "Saltwater Hymn",
    "Echoes of the Valley",
    "Kites over Kyoto",
    "Small Hours",
];

/// What the picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shot {
    /// The Movies tab, the focus on the first row's second tile.
    Row,
    /// The Movies tab, the focus on the bar's Movies (its word shown).
    Bar,
    /// The Power menu open.
    Power,
    /// A file paused: the player's overlay, over a stand-in picture (bright on the left,
    /// dark on the right).
    Playing,
    /// The overlay with the audio list open.
    PlayerAudio,
    /// A skip while playing: only the thin bar.
    PlayerSkip,
    /// The folder browser in a folder of a folder.
    Browser,
    /// Settings open on Player: its active rows, the inactive ones under them.
    Settings,
    /// Settings with the subtitles' choice open.
    SettingsChoice,
    /// Settings on System: the Auto groups, switches and numbers.
    SettingsSystem,
    /// Settings on Interface, the glass frost being adjusted (OK on it, Right once).
    SettingsAdjust,
}

impl Shot {
    pub fn parse(s: &str) -> Option<Shot> {
        match s {
            "row" => Some(Shot::Row),
            "bar" => Some(Shot::Bar),
            "power" => Some(Shot::Power),
            "playing" | "player-overlay" => Some(Shot::Playing),
            "player-audio" => Some(Shot::PlayerAudio),
            "player-skip" => Some(Shot::PlayerSkip),
            "browser" => Some(Shot::Browser),
            "settings" => Some(Shot::Settings),
            "settings-choice" => Some(Shot::SettingsChoice),
            "settings-system" => Some(Shot::SettingsSystem),
            "settings-adjust" => Some(Shot::SettingsAdjust),
            _ => None,
        }
    }
}

fn entries(skip: usize) -> Vec<Entry> {
    TITLES
        .iter()
        .cycle()
        .skip(skip)
        .take(TITLES.len())
        .map(|t| {
            Entry::new(
                Path::new("/stand-in"),
                OsStr::new(&format!("{t}.mkv")),
                EntryKind::Video,
            )
        })
        .collect()
}

fn named(dir: &str, names: &[(&str, EntryKind)]) -> Vec<Entry> {
    names
        .iter()
        .map(|(n, k)| Entry::new(Path::new(dir), OsStr::new(n), *k))
        .collect()
}

/// The player's shots: `playback` (what the core told of the file, the example's fake's)
/// given for the session Home opened, the progress at 41:12 of the file, and the keys of the
/// shot after.
fn play(home: &mut Home, shot: Shot, playback: &[PlaybackEvent], now: Duration) -> Duration {
    home.key(Key::Select, false, now);
    for e in playback {
        home.on_playback(e.clone(), now);
    }
    let progress = |state| PlaybackEvent::Progress {
        session: SessionId(1),
        progress: Progress {
            state,
            position: Duration::from_secs(41 * 60 + 12),
            at: Monotonic::from_duration(now),
            advancing: false,
            chapter: Some(4),
            counters: Counters {
                shown: 59_318,
                dropped: 2,
                repeated: 1,
                ..Counters::default()
            },
            av_offset_micros: 1_300,
        },
    };
    home.on_playback(progress(PlayState::Playing), now);
    // the opening's overlay gone
    let later = now + Duration::from_secs(10);
    home.tick(later);
    let keys: &[Key] = match shot {
        Shot::PlayerSkip => &[Key::Right, Key::Right],
        Shot::PlayerAudio => &[Key::Select, Key::Right, Key::Select],
        Shot::Playing
        | Shot::Row
        | Shot::Bar
        | Shot::Power
        | Shot::Settings
        | Shot::SettingsChoice
        | Shot::SettingsSystem
        | Shot::SettingsAdjust
        | Shot::Browser => &[Key::Select],
    };
    for k in keys {
        home.key(*k, false, later);
    }
    if shot != Shot::PlayerSkip {
        home.on_playback(
            PlaybackEvent::Paused {
                session: SessionId(1),
            },
            later,
        );
        home.on_playback(progress(PlayState::Paused), later);
    }
    later
}

/// The browser's shot: a series' folder, then its first season.
fn browse(home: &mut Home, now: Duration) {
    let series = "/stand-in/Kites over Kyoto";
    home.set_shelves(&[
        Shelf::Ready(
            named("/stand-in", &[("Kites over Kyoto", EntryKind::Folder)])
                .into_iter()
                .chain(entries(0))
                .collect(),
        ),
        Shelf::Ready(entries(7)),
    ]);
    let answer = |home: &mut Home, actions: Vec<Action>, listing: Vec<Entry>| {
        for a in actions {
            if let Action::Browse(dir) = a {
                home.browser_listed(&dir, Ok(Listing::new(listing.clone(), false)));
            }
        }
    };
    home.key(Key::Down, false, now);
    let a = home.key(Key::Select, false, now);
    let mut seasons = named(
        series,
        &[
            ("Season 1", EntryKind::Folder),
            ("Season 2", EntryKind::Folder),
            ("Extras", EntryKind::Folder),
        ],
    );
    seasons.extend(named(series, &[("Trailer.mkv", EntryKind::Video)]));
    answer(home, a, seasons);
    let a = home.key(Key::Select, false, now);
    let episodes: Vec<Entry> = (1..=10)
        .map(|i| {
            Entry::new(
                Path::new(series),
                OsStr::new(&format!("Episode {i} - {}.mkv", TITLES[i % TITLES.len()])),
                EntryKind::Video,
            )
        })
        .collect();
    answer(home, a, episodes);
    for k in [Key::Right, Key::Down] {
        home.key(k, false, now);
    }
}

/// A stand-in for the video under the player: a bright left half, a dark right half.
fn picture() -> Layer {
    let mut l = Layer::new();
    l.shapes.push(
        Shape::new(Kind::Art, 0.0, 0.0, VIEW_W, VIEW_H, 0.0)
            .params(0.12, 0.4)
            .color([0.10, 0.12, 0.20, 1.0]),
    );
    l.shapes.push(
        Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W * 0.5, VIEW_H, 0.0).color([0.92, 0.90, 0.84, 1.0]),
    );
    l
}

/// Home as `shot` says, with the core's `settings`, its glass `frost` percent frosted (the
/// default when `None`), and for the player's shots `playback`, what the core tells of the
/// file Home opens (session 1), drawn at 1920x1080: a PNG file's bytes (the example writes
/// them; the library writes no file).
pub fn png(
    shot: Shot,
    frost: Option<u8>,
    settings: Snapshot,
    playback: &[PlaybackEvent],
) -> Result<Vec<u8>, String> {
    let fonts = Fonts::load()?;
    let mut home = Home::with_settings(settings);
    if let Some(p) = frost {
        home.take_frost(crate::frost::Frost {
            percent: p,
            fixed: false,
        });
    }
    home.set_shelves(&[Shelf::Ready(entries(0)), Shelf::Ready(entries(7))]);
    let mut now = Duration::from_secs(100);
    let keys: &[Key] = match shot {
        Shot::Row => &[Key::Down, Key::Right],
        Shot::Bar => &[Key::Up],
        Shot::Power => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
        ],
        Shot::Playing | Shot::PlayerAudio | Shot::PlayerSkip | Shot::Browser => &[],
        // Player's rows, the focus on the subtitles
        Shot::Settings => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Right,
            Key::Down,
        ],
        Shot::SettingsChoice => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Right,
            Key::Down,
            Key::Select,
        ],
        Shot::SettingsAdjust => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Right,
            Key::Select,
            Key::Right,
        ],
        Shot::SettingsSystem => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Right,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
        ],
    };
    for k in keys {
        home.key(*k, false, now);
    }
    match shot {
        Shot::Playing | Shot::PlayerAudio | Shot::PlayerSkip => {
            now = play(&mut home, shot, playback, now);
        }
        Shot::Browser => browse(&mut home, now),
        Shot::Row
        | Shot::Bar
        | Shot::Power
        | Shot::Settings
        | Shot::SettingsChoice
        | Shot::SettingsSystem
        | Shot::SettingsAdjust => {}
    }
    let mut view = View::new(&home);
    view.sync(&home, now);
    view.settle();
    let mut scene = layout::scene(&home, &view, &fonts, now, Transfer::Sdr);
    if home.playing.is_some() {
        scene.layers.insert(0, picture());
    }
    let (mut r, _) = Renderer::new(&fonts)?;
    let size = (VIEW_W as u32, VIEW_H as u32);
    let px = r.offscreen(&scene, size)?;
    crate::png::encode(size.0, size.1, &px)
}
