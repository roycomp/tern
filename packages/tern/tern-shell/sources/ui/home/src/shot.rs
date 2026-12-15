// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A frame of Home as a PNG, on the build machine (its own GL, through the same bindings and
//! renderer as the box), for a person to look at the look: `examples/shot.rs`. Stand-in
//! titles, made up; nothing of anyone's media. Not part of the program's path: the front end
//! never calls it.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use tern_api::browse::{Entry, EntryKind};
use tern_api::input::Key;
use tern_api::plane::Transfer;
use tern_api::playback::status::{Counters, Monotonic, PlayState, Progress};
use tern_api::playback::{PlaybackEvent, SessionId};
use tern_api::settings::Snapshot;

use crate::home::Home;
use crate::layout;
use crate::library::Shelf;
use crate::render::Renderer;
use crate::scene::{VIEW_H, VIEW_W};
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
    /// A file playing: the pill over (here) black.
    Playing,
    /// Settings open on Player: its active rows, the inactive ones under them.
    Settings,
    /// Settings with the subtitles' choice open.
    SettingsChoice,
    /// Settings on System: the Auto groups, switches and numbers.
    SettingsSystem,
}

impl Shot {
    pub fn parse(s: &str) -> Option<Shot> {
        match s {
            "row" => Some(Shot::Row),
            "bar" => Some(Shot::Bar),
            "power" => Some(Shot::Power),
            "playing" => Some(Shot::Playing),
            "settings" => Some(Shot::Settings),
            "settings-choice" => Some(Shot::SettingsChoice),
            "settings-system" => Some(Shot::SettingsSystem),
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

/// Home as `shot` says, with the core's `settings`, its glass `frost` percent frosted (the
/// default when `None`), drawn at 1920x1080: a PNG file's bytes (the example writes them; the
/// library writes no file).
pub fn png(shot: Shot, frost: Option<u8>, settings: Snapshot) -> Result<Vec<u8>, String> {
    let fonts = Fonts::load()?;
    let mut home = Home::with_settings(settings);
    if let Some(p) = frost {
        home.take_frost(crate::frost::Frost {
            percent: p,
            fixed: false,
        });
    }
    home.set_shelves(&[Shelf::Ready(entries(0)), Shelf::Ready(entries(7))]);
    let now = Duration::from_secs(100);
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
        Shot::Playing => &[Key::Select],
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
    if shot == Shot::Playing {
        home.on_playback(
            PlaybackEvent::Started {
                session: SessionId(1),
            },
            now,
        );
        if let Some(p) = home.playing.as_mut() {
            p.duration = Some(Duration::from_secs(2 * 3600 + 7 * 60));
            p.progress = Some(Progress {
                state: PlayState::Playing,
                position: Duration::from_secs(41 * 60 + 12),
                at: Monotonic::from_duration(now),
                advancing: false,
                chapter: None,
                counters: Counters::default(),
                av_offset_micros: 0,
            });
        }
    }
    let mut view = View::new(&home);
    view.sync(&home, now);
    view.settle();
    let scene = layout::scene(&home, &view, &fonts, now, Transfer::Sdr);
    let (mut r, _) = Renderer::new(&fonts)?;
    let size = (VIEW_W as u32, VIEW_H as u32);
    let px = r.offscreen(&scene, size)?;
    crate::png::encode(size.0, size.1, &px)
}
