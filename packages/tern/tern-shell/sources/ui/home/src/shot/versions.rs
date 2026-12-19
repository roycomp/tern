// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of a film's versions and of collections (ADR-0018), over the API's fake core's
//! films with their versions and collections (`FakeLibrary::add_versions_and_collections`):
//! Movies' rows as that core answers them.

use std::time::Duration;

use tern_api::fake::FakeCore;
use tern_api::input::Key;
use tern_api::library::fake::loft_item;
use tern_api::library::{self as lib, Kind, LibraryEvent, LibraryRequest, QueryId, Version};
use tern_api::plane::Transfer;
use tern_api::{CoreEvent, Request};

use super::{PictureSource, fetch, people, read_file};
use crate::home::{Focus, HeroButton, Home};
use crate::layout;
use crate::pictures::Pictures;
use crate::render::Renderer;
use crate::scene::{VIEW_H, VIEW_W};
use crate::text::Fonts;
use crate::view::View;

/// Which shot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionsShot {
    /// "Lantern Bay"'s versions unfolding from Movies' hero's Resume, `pct` percent open.
    Hero(u8),
    /// The same from its details' Resume.
    Detail(u8),
    /// Movies with the focus on "The Loft Trilogy"'s card in Recently added.
    Card,
    /// The collection's view at rest (the collection's hero), or with its `n`th film focused
    /// (1 the first).
    View(u8),
    /// The details of a film of the collection, made up with two versions: its information
    /// names the collection and the versions.
    Info,
}

impl VersionsShot {
    /// `versions-hero-<pct>`, `versions-detail-<pct>`, `collection-card`, `collection-view`,
    /// `collection-view-<n>`, `collection-info`.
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
            "collection-info" => VersionsShot::Info,
            _ => return None,
        })
    }
}

/// The fake core's answer to a row of films.
fn row(core: &mut FakeCore, row: lib::Row) -> Result<Vec<lib::Item>, lib::LibraryError> {
    core.send(Request::Library(LibraryRequest::Row {
        id: QueryId(1),
        row,
        kind: Kind::Films,
        limit: crate::library::ROW_LIMIT,
    }));
    core.take_ready()
        .into_iter()
        .find_map(|e| {
            if let CoreEvent::Library(LibraryEvent::Row { items, .. }) = e {
                Some(items)
            } else {
                None
            }
        })
        .unwrap_or(Err(lib::LibraryError::Unreachable))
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

/// The collection's view open, its films told.
fn open_collection(home: &mut Home, core: &FakeCore, now: Duration) {
    if let Some(f) = place(home, loft_item()) {
        home.focus = f;
    }
    home.key(Key::Select, false, now);
    if let Some(entry) = core.library().item(loft_item()) {
        home.item_answered(&entry, now);
    }
}

/// [`VersionsShot`]'s frame as a PNG's bytes, and the pictures' line.
pub(super) fn png(
    mut home: Home,
    shot: VersionsShot,
    fonts: &Fonts,
    pictures: PictureSource,
) -> Result<(Vec<u8>, String), String> {
    let mut core = FakeCore::new();
    core.library_mut().add_versions_and_collections();
    for r in crate::library::row_order(Kind::Films, crate::library::DEFAULT_TOP) {
        let items = row(&mut core, r);
        home.rows_answered(Kind::Films, r, items);
    }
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
            if let Some(f) = place(&home, loft_item()) {
                home.focus = f;
            }
            home.tick(now);
            home.tick(now + Duration::from_secs(1));
        }
        VersionsShot::View(n) => {
            open_collection(&mut home, &core, now);
            for k in 0..n {
                let key = if k == 0 { Key::Down } else { Key::Right };
                home.key(key, false, now);
            }
            home.tick(now + Duration::from_secs(1));
        }
        VersionsShot::Info => {
            open_collection(&mut home, &core, now);
            for k in [Key::Down, Key::Right, Key::Select, Key::Right, Key::Select] {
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
