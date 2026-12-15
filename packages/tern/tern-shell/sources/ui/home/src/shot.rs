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
use crate::scene::{Backdrop, Kind, Layer, Scene, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts, Icon, IconSize};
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
    /// Not Home: the glass's reference set-up (`glass_reference`), to hold beside the look
    /// it is drawn after.
    GlassRef,
    /// Not Home: the second set-up (`glass_reference_2`).
    GlassRef2,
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
            "glass-ref" => Some(Shot::GlassRef),
            "glass-ref2" => Some(Shot::GlassRef2),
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
        | Shot::GlassRef
        | Shot::GlassRef2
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
    let reference = match shot {
        Shot::GlassRef => Some(glass_reference as fn(&Fonts, f32, Transfer) -> Scene),
        Shot::GlassRef2 => Some(glass_reference_2 as fn(&Fonts, f32, Transfer) -> Scene),
        Shot::Row
        | Shot::Bar
        | Shot::Power
        | Shot::Playing
        | Shot::PlayerAudio
        | Shot::PlayerSkip
        | Shot::Browser
        | Shot::Settings
        | Shot::SettingsChoice
        | Shot::SettingsSystem
        | Shot::SettingsAdjust => None,
    };
    if let Some(make) = reference {
        let p = frost.unwrap_or(crate::frost::DEFAULT_PERCENT);
        return draw(&fonts, &make(&fonts, f32::from(p) / 100.0, Transfer::Sdr));
    }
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
        Shot::Playing
        | Shot::PlayerAudio
        | Shot::PlayerSkip
        | Shot::Browser
        | Shot::GlassRef
        | Shot::GlassRef2 => &[],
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
        | Shot::SettingsAdjust
        | Shot::GlassRef
        | Shot::GlassRef2 => {}
    }
    let mut view = View::new(&home);
    view.sync(&home, now);
    view.settle();
    let mut scene = layout::scene(&home, &view, &fonts, now, Transfer::Sdr);
    if home.playing.is_some() {
        scene.layers.insert(0, picture());
    }
    draw(&fonts, &scene)
}

/// A scene drawn at 1920x1080, as a PNG file's bytes.
fn draw(fonts: &Fonts, scene: &Scene) -> Result<Vec<u8>, String> {
    let (mut r, _) = Renderer::new(fonts)?;
    let size = (VIEW_W as u32, VIEW_H as u32);
    let px = r.offscreen(scene, size)?;
    crate::png::encode(size.0, size.1, &px)
}

/// The first reference set-up's places, pixels of the 1080p frame: where the black band
/// ends and the blue begins; the dark panel of glass (x, y, w, h, corner); the capsule.
pub const REF_SPLIT: f32 = 512.0;
pub const REF_PANEL: [f32; 5] = [520.0, 390.0, 728.0, 158.0, 158.0 / 3.0];
pub const REF_PILL: [f32; 4] = [1250.0, 452.0, 300.0, 80.0];
/// The blue band's colour, the black's is black.
pub const REF_BLUE: [f32; 4] = [0.21, 0.40, 0.67, 1.0];
/// The second's: the panel; the disc under its left end (centre x, y, diameter); the capsule
/// and the disc under its left end; the discs' orange.
pub const REF2_PANEL: [f32; 5] = [409.0, 330.0, 726.0, 159.0, 159.0 / 3.0];
pub const REF2_DISC: [f32; 3] = [485.0, 414.0, 72.0];
pub const REF2_PILL: [f32; 4] = [1250.0, 640.0, 300.0, 80.0];
pub const REF2_PILL_DISC: [f32; 3] = [1290.0, 680.0, 56.0];
pub const REF2_ORANGE: [f32; 4] = [0.93, 0.43, 0.27, 1.0];

fn grey(v: f32, a: f32) -> [f32; 4] {
    [v * a, v * a, v * a, a]
}

/// A disc of `color`, centre `cx`, `cy`, `size` across.
fn disc(cx: f32, cy: f32, size: f32, color: [f32; 4]) -> Shape {
    Shape::new(
        Kind::Fill,
        cx - size * 0.5,
        cy - size * 0.5,
        size,
        size,
        size * 0.5,
    )
    .color(color)
}

/// The references' dark panel of glass (`[x, y, w, h, corner]`) with its soft shadow, a name
/// and a slider on it.
fn ref_panel(layer: &mut Layer, fonts: &Fonts, rect: [f32; 5]) {
    let [x, y, w, h, r] = rect;
    layer.shapes.push(
        Shape::new(Kind::Shadow, x - 24.0, y - 18.0, w + 48.0, h + 48.0, r)
            .params(24.0, 0.0)
            .color(grey(0.0, 0.18)),
    );
    layer.shapes.push(
        Shape::new(Kind::Glass, x, y, w, h, r)
            .params(0.0, 0.0)
            .color([0.55, 0.55, 0.56, 0.40]),
    );
    let (sx, sy, sw) = (x + 76.0, y + h - 66.0, w - 160.0);
    layer
        .shapes
        .push(Shape::new(Kind::Fill, sx, sy, sw, 9.0, 4.5).color(grey(1.0, 0.16)));
    layer
        .shapes
        .push(Shape::new(Kind::Fill, sx, sy, sw * 0.44, 9.0, 4.5).color(grey(1.0, 1.0)));
    layout::text(
        layer,
        fonts,
        Face::Heading,
        "Desktop Speakers",
        x + 40.0,
        y + 58.0,
        grey(1.0, 1.0),
    );
}

/// A capsule of Home's own glass (`[x, y, w, h]`) with its shadow.
fn ref_pill(layer: &mut Layer, rect: [f32; 4]) {
    let [px, py, pw, ph] = rect;
    layer.shapes.push(
        Shape::new(
            Kind::Shadow,
            px - 20.0,
            py - 12.0,
            pw + 40.0,
            ph + 40.0,
            ph * 0.5,
        )
        .params(20.0, 0.0)
        .color(grey(0.0, 0.30)),
    );
    layer.shapes.push(
        Shape::new(Kind::Glass, px, py, pw, ph, ph * 0.5)
            .params(0.0, 0.0)
            .color([0.86, 0.91, 1.0, 0.10]),
    );
}

/// The first look the glass is drawn after (a reference the user gave, 2026-12-15): a black
/// band over a blue one, a dark search field with its words on the black, a dark panel of
/// glass lying over the field and the bands' meeting, its words and a slider on it; and, to
/// the right, a capsule of Home's own glass over the meeting and a line of words. Nothing of
/// Home's: a set-up to compare the glass with the reference.
pub fn glass_reference(fonts: &Fonts, frost: f32, transfer: Transfer) -> Scene {
    let mut ground = Layer::new();
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, REF_SPLIT, 0.0).color(grey(0.0, 1.0)));
    ground.shapes.push(
        Shape::new(Kind::Fill, 0.0, REF_SPLIT, VIEW_W, VIEW_H - REF_SPLIT, 0.0).color(REF_BLUE),
    );
    // the search field and the round button before it, as in the reference
    let (fy, fh) = (384.0, 108.0);
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 280.0, fy, fh, fh, fh * 0.5).color(grey(0.125, 1.0)));
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 408.0, fy, 1080.0, fh, fh * 0.5).color(grey(0.125, 1.0)));
    let words = grey(0.72, 1.0);
    layout::icon(
        &mut ground,
        fonts,
        Icon::Search,
        false,
        IconSize::Pill,
        462.0,
        fy + fh * 0.5,
        words,
    );
    layout::text(
        &mut ground,
        fonts,
        Face::Title,
        "What do you want to play?",
        510.0,
        fy + fh * 0.5 + 19.0,
        words,
    );
    layout::text(
        &mut ground,
        fonts,
        Face::Heading,
        "Kites over Kyoto",
        1290.0,
        REF_SPLIT + 10.0,
        grey(0.9, 1.0),
    );
    let mut top = Layer::new();
    ref_panel(&mut top, fonts, REF_PANEL);
    ref_pill(&mut top, REF_PILL);
    Scene {
        backdrop: Backdrop::Background,
        layers: vec![ground, top],
        transfer,
        frost,
    }
}

/// The second (the user's, 2026-12-15): on a dark page, a black header with a round orange
/// avatar (a dark ring round it, a letter on it); the dark panel's left end lies over the
/// avatar, so the rim wraps its orange round the end. And a capsule of Home's glass with an
/// orange disc under its left end.
pub fn glass_reference_2(fonts: &Fonts, frost: f32, transfer: Transfer) -> Scene {
    let mut ground = Layer::new();
    ground.shapes.push(
        Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color([0.08, 0.075, 0.06, 1.0]),
    );
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, 540.0, 488.0, 0.0).color(grey(0.0, 1.0)));
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 488.0, 524.0, 592.0, 0.0).color(grey(0.07, 1.0)));
    let [cx, cy, size] = REF2_DISC;
    ground.shapes.push(disc(cx, cy, 110.0, grey(0.125, 1.0)));
    ground.shapes.push(disc(cx, cy, size, REF2_ORANGE));
    let a = fonts.measure(Face::Heading, "A");
    layout::text(
        &mut ground,
        fonts,
        Face::Heading,
        "A",
        (cx - a * 0.5).round(),
        cy + 11.0,
        grey(0.0, 1.0),
    );
    let [dx, dy, dsize] = REF2_PILL_DISC;
    ground.shapes.push(disc(dx, dy, dsize, REF2_ORANGE));
    let mut top = Layer::new();
    ref_panel(&mut top, fonts, REF2_PANEL);
    ref_pill(&mut top, REF2_PILL);
    Scene {
        backdrop: Backdrop::Background,
        layers: vec![ground, top],
        transfer,
        frost,
    }
}

#[cfg(test)]
mod tests;
