// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of a film's versions and of collections (ADR-0018), over a made-up library as the
//! core would give it (no fake core: this module is in the program's library): "Lantern Bay"
//! in two versions, "The Loft Trilogy" with two of its three films, "Harbour Dawn" alone.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{
    self as lib, Artwork, Collection, Details, Item, ItemId, Kind, MatchState, PictureId, Title,
    UserState, Version,
};
use tern_api::plane::Transfer;

use super::{PictureSource, fetch, people, read_file};
use crate::home::{Focus, HeroButton, Home};
use crate::layout;
use crate::pictures::Pictures;
use crate::render::Renderer;
use crate::scene::{VIEW_H, VIEW_W};
use crate::text::Fonts;
use crate::view::View;

/// The collection's entry.
const LOFT: ItemId = ItemId(1101);

/// A made-up film of these shots, its pictures the API's fake's (poster, backdrop) as the
/// example's picture source makes them.
struct Made {
    id: u64,
    title: &'static str,
    edition: Option<&'static str>,
    year: u16,
    pictures: (u64, u64),
    minutes: u64,
    resume: Option<u64>,
    watched: bool,
}

const LANTERN: Made = Made {
    id: 1,
    title: "Lantern Bay",
    edition: None,
    year: 2012,
    pictures: (91, 92),
    minutes: 104,
    resume: None,
    watched: false,
};
const EXTENDED: Made = Made {
    id: 2,
    edition: Some("Extended"),
    minutes: 131,
    resume: Some(30),
    ..LANTERN
};
const LOFT_FILM: Made = Made {
    id: 3,
    title: "Loft",
    edition: None,
    year: 2008,
    pictures: (93, 94),
    minutes: 96,
    resume: None,
    watched: true,
};
const LOFT_RETURNS: Made = Made {
    id: 4,
    title: "Loft Returns",
    edition: None,
    year: 2011,
    pictures: (95, 96),
    minutes: 101,
    resume: None,
    watched: false,
};
const HARBOUR: Made = Made {
    id: 5,
    title: "Harbour Dawn",
    edition: None,
    year: 2015,
    pictures: (97, 98),
    minutes: 110,
    resume: None,
    watched: false,
};

fn minutes(m: u64) -> Duration {
    Duration::from_secs(m * 60)
}

fn art(poster: u64, backdrop: u64, logo: Option<u64>) -> Option<Box<Artwork>> {
    Some(Box::new(Artwork {
        poster: Some(PictureId(poster)),
        backdrop: Some(PictureId(backdrop)),
        logo: logo.map(PictureId),
        still: None,
    }))
}

/// A made-up film's item as a row gives it.
fn film(m: &Made) -> Item {
    let started = m.resume.is_some() || m.watched;
    Item {
        id: ItemId(m.id),
        title: Title::Film {
            title: m.title.to_string(),
            edition: m.edition.map(str::to_string),
            part: None,
        },
        year: Some(m.year),
        state: UserState {
            resume: m.resume.map(minutes),
            duration: started.then_some(minutes(m.minutes)),
            watched: m.watched,
        },
        artwork: art(m.pictures.0, m.pictures.1, None),
        show: None,
        matched: MatchState::Matched,
        details: Some(Box::new(Details {
            title: m.title.to_string(),
            year: Some(m.year),
            overview: Some("Made up for the shots of versions and collections.".to_string()),
            runtime: Some(minutes(m.minutes)),
            genres: vec!["Drama".to_string()],
            certification: Some("12".to_string()),
            ..Details::default()
        })),
        show_details: None,
    }
}

/// A film's version as the core lists it: its edition, else the file's name.
fn version(m: &Made) -> Version {
    let item = film(m);
    Version {
        item: item.id,
        label: m
            .edition
            .map_or_else(|| format!("{} ({})", m.title, m.year), str::to_string),
        edition: m.edition.map(str::to_string),
        tags: Vec::new(),
        runtime: item.state.duration,
        state: item.state,
    }
}

/// "Lantern Bay" as the core gives it: by its version played last (the Extended), with both.
fn lantern_bay() -> Item {
    let mut item = film(&EXTENDED);
    if let Some(d) = item.details.as_mut() {
        d.versions = vec![version(&LANTERN), version(&EXTENDED)];
    }
    item
}

/// A film of the collection, naming its entry.
fn member(m: &Made) -> Item {
    let mut item = film(m);
    if let Some(d) = item.details.as_mut() {
        d.in_collection = Some(LOFT);
    }
    item
}

/// The collection's entry; with `members`, its films on the box in release order.
fn collection(members: bool) -> Item {
    const NAME: &str = "The Loft Trilogy";
    const ABOUT: &str = "Three summers in one attic room, years apart.";
    Item {
        id: LOFT,
        title: Title::Film {
            title: NAME.to_string(),
            edition: None,
            part: None,
        },
        year: None,
        state: UserState::default(),
        artwork: art(99, 100, Some(101)),
        show: None,
        matched: MatchState::Matched,
        details: Some(Box::new(Details {
            title: NAME.to_string(),
            overview: Some(ABOUT.to_string()),
            genres: vec!["Drama".to_string()],
            collection: Some(Box::new(Collection {
                tmdb_id: 900_900,
                name: NAME.to_string(),
                overview: Some(ABOUT.to_string()),
                films: 2,
                parts: Some(3),
                members: if members {
                    vec![member(&LOFT_FILM), member(&LOFT_RETURNS)]
                } else {
                    Vec::new()
                },
            })),
            ..Details::default()
        })),
        show_details: None,
    }
}

/// Movies' rows as the core would answer them: the collection in its films' place, each film
/// once (by the version that stands for it).
fn rows(home: &mut Home) {
    let recent = vec![film(&HARBOUR), collection(false), lantern_bay()];
    let mut top = recent.clone();
    top.reverse();
    for r in crate::library::row_order(Kind::Films, crate::library::DEFAULT_TOP) {
        let items = if r == lib::Row::RecentlyAdded {
            recent.clone()
        } else if matches!(r, lib::Row::TopRated(_)) {
            top.clone()
        } else {
            vec![lantern_bay()]
        };
        home.rows_answered(Kind::Films, r, Ok(items));
    }
}

/// Which shot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionsShot {
    /// "Lantern Bay"'s versions unfolding from Movies' hero's Resume, `pct` percent open.
    Hero(u8),
    /// The same from its details' Resume.
    Detail(u8),
    /// Movies with the focus on "The Loft Trilogy"'s card in Recently added.
    Card,
    /// The collection's view as it opens (0), or with its `n`th film focused (1 the first).
    View(u8),
    /// The collection's view with the focus on its hero's Play (Up from its row).
    ViewHero,
    /// The details of a film of the collection, made up with two versions: its information
    /// names the collection and the versions.
    Info,
}

impl VersionsShot {
    /// `versions-hero-<pct>`, `versions-detail-<pct>`, `collection-card`, `collection-view`,
    /// `collection-view-<n>`, `collection-hero`, `collection-info`.
    pub fn parse(s: &str) -> Option<VersionsShot> {
        if let Some(p) = s.strip_prefix("versions-hero-") {
            return Some(VersionsShot::Hero(p.parse::<u8>().ok()?.min(100)));
        }
        if let Some(p) = s.strip_prefix("versions-detail-") {
            return Some(VersionsShot::Detail(p.parse::<u8>().ok()?.min(100)));
        }
        if let Some(n) = s.strip_prefix("collection-view-") {
            return Some(VersionsShot::View(n.parse().ok()?));
        }
        Some(match s {
            "collection-card" => VersionsShot::Card,
            "collection-view" => VersionsShot::View(0),
            "collection-hero" => VersionsShot::ViewHero,
            "collection-info" => VersionsShot::Info,
            _ => return None,
        })
    }
}

/// Where `id` is on Movies' rows.
fn place(home: &Home, id: lib::ItemId) -> Option<Focus> {
    home.content[0]
        .rows
        .iter()
        .enumerate()
        .find_map(|(r, row)| {
            row.items
                .iter()
                .rposition(|i| i.id == id)
                .map(|col| Focus::Row { row: r, col })
        })
}

/// The focus on the collection's card on Recently added, the hero settled on it.
pub(super) fn on_collection_card(home: &mut Home, now: Duration) {
    rows(home);
    if let Some(f) = place(home, LOFT) {
        home.focus = f;
    }
    home.tick(now);
    home.tick(now + Duration::from_secs(1));
}

/// The collection as the core answers it once its view asks.
pub(super) fn collection_told(home: &mut Home, now: Duration) {
    home.item_answered(&collection(true), now);
}

/// The collection's view open, its films told, the focus on one of them.
pub(super) fn open_collection(home: &mut Home, now: Duration) {
    if let Some(f) = place(home, LOFT) {
        home.focus = f;
    }
    home.key(Key::Select, false, now);
    home.item_answered(&collection(true), now);
}

/// [`VersionsShot`]'s frame as a PNG's bytes, and the pictures' line.
pub(super) fn png(
    mut home: Home,
    shot: VersionsShot,
    fonts: &Fonts,
    pictures: PictureSource,
) -> Result<(Vec<u8>, String), String> {
    rows(&mut home);
    let now = Duration::from_secs(100);
    let bay = home.content[0]
        .rows
        .iter()
        .flat_map(|r| &r.items)
        .find(|i| i.versions().len() >= 2)
        .map(|i| i.id);
    home.focus = Focus::Hero(HeroButton::Play);
    // what unfolds: Resume, `pct` percent of the way, after the frame at rest
    let mut unfold = None;
    match shot {
        VersionsShot::Hero(pct) => {
            home.content[0].hero = bay;
            unfold = Some(pct);
        }
        VersionsShot::Detail(pct) => {
            home.content[0].hero = bay;
            home.key(Key::Right, false, now);
            home.key(Key::Select, false, now);
            if let Some(d) = home.detail.as_mut().and_then(|d| d.item.details.as_mut()) {
                people(d);
            }
            read_file(&mut home);
            home.key(Key::Left, false, now);
            unfold = Some(pct);
        }
        VersionsShot::Card => {
            if let Some(f) = place(&home, LOFT) {
                home.focus = f;
            }
            home.tick(now);
            home.tick(now + Duration::from_secs(1));
        }
        VersionsShot::View(n) => {
            open_collection(&mut home, now);
            if n > 0 {
                let films = home.collection.as_ref().map_or(0, |v| v.films().len());
                for _ in 1..films {
                    home.key(Key::Left, false, now);
                }
                for _ in 1..n {
                    home.key(Key::Right, false, now);
                }
            }
            home.tick(now);
            home.tick(now + Duration::from_secs(1));
        }
        VersionsShot::ViewHero => {
            open_collection(&mut home, now);
            home.key(Key::Up, false, now);
        }
        VersionsShot::Info => {
            open_collection(&mut home, now);
            // (it opens on the second of its two films, the first watched)
            for k in [Key::Up, Key::Right, Key::Select] {
                home.key(k, false, now);
            }
            if let Some(d) = home.detail.as_mut() {
                let id = d.item.id;
                if let Some(det) = d.item.details.as_mut() {
                    people(det);
                    // made up: a second version of it, so the line shows
                    let own = Version {
                        item: id,
                        label: "Loft Returns (2011)".into(),
                        edition: None,
                        tags: Vec::new(),
                        runtime: None,
                        state: lib::UserState::default(),
                    };
                    let cut = Version {
                        item: lib::ItemId(id.0 + 500),
                        label: "Director's Cut 2160p".into(),
                        edition: Some("Director's Cut".into()),
                        tags: vec!["2160p".into()],
                        runtime: None,
                        state: lib::UserState::default(),
                    };
                    det.versions = vec![own, cut];
                }
            }
            read_file(&mut home);
        }
    }
    let mut view = View::new(&home);
    view.sync(&home, now);
    view.settle();
    let (mut r, _) = Renderer::new(fonts)?;
    let mut pics = Pictures::new();
    fetch(&mut pics, &home, &view, fonts, now, pictures, &mut r)?;
    let at = if pics.textures() > 0 {
        now + Duration::from_secs(5)
    } else {
        now
    };
    let mut scene = layout::scene_with(&home, &view, fonts, &pics, at, Transfer::Sdr);
    pics.resolve(&mut scene);
    if let Some(pct) = unfold {
        // Resume chosen: the view's clock stepped a millisecond at a time to `pct` percent
        view.restart(at);
        home.key(Key::Select, false, at);
        view.sync(&home, at);
        let want = f32::from(pct) / 100.0;
        let mut t = at;
        for _ in 0..5000 {
            if want < 1.0 && view.picker.value >= want {
                break;
            }
            if !view.animating() && view.picker.value >= 1.0 {
                break;
            }
            t += Duration::from_millis(1);
            view.step(t);
        }
        scene = view.blend(layout::scene_with(
            &home,
            &view,
            fonts,
            &pics,
            at,
            Transfer::Sdr,
        ));
        pics.resolve(&mut scene);
    }
    let k = match std::env::var("TERN_SHOT_SCALE").as_deref() {
        Ok("2") => 2,
        _ => 1,
    };
    let size = (VIEW_W as u32 * k, VIEW_H as u32 * k);
    let px = r.offscreen(&scene, size)?;
    let line = format!(
        "pictures: {} in {} textures; open {:.2}",
        pics.take_stats().uploads,
        pics.textures(),
        view.picker.value
    );
    Ok((crate::png::encode(size.0, size.1, &px)?, line))
}
