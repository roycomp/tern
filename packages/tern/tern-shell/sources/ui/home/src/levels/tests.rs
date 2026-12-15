// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use tern_api::browse::{Entry, EntryKind};
use tern_api::input::Key;
use tern_api::plane::Transfer;

use super::*;
use crate::home::Home;
use crate::library::Shelf;
use crate::scene::GlyphQuad;
use crate::text::Fonts;
use crate::view::View;

const NOW: Duration = Duration::from_secs(30);

fn scene(layers: Vec<Layer>) -> Scene {
    Scene {
        backdrop: Backdrop::Background,
        layers,
        transfer: Transfer::Sdr,
        frost: 0.5,
    }
}

fn glass(x: f32, y: f32, w: f32, h: f32) -> Shape {
    Shape::new(Kind::Glass, x, y, w, h, 20.0).color([0.9, 0.9, 1.0, 0.1])
}

fn lens(x: f32, y: f32, w: f32, h: f32) -> Shape {
    glass(x, y, w, h).params(1.0, 0.0)
}

fn shadow(x: f32, y: f32, w: f32, h: f32) -> Shape {
    Shape::new(Kind::Shadow, x - 30.0, y - 20.0, w + 60.0, h + 60.0, 20.0)
        .params(30.0, 0.0)
        .color([0.0, 0.0, 0.0, 0.4])
}

fn word(x: f32, y: f32) -> GlyphQuad {
    GlyphQuad {
        x,
        y,
        w: 120.0,
        h: 30.0,
        atlas: [0, 0, 8, 8],
        color: [1.0; 4],
    }
}

/// A pane with a word on it.
fn pane() -> Layer {
    let mut l = Layer::new();
    l.shapes.push(shadow(100.0, 200.0, 1700.0, 700.0));
    l.shapes.push(glass(100.0, 200.0, 1700.0, 700.0));
    // under where the menu opens
    l.glyphs.push(word(1450.0, 420.0));
    l
}

/// A menu over the pane, the focus on its row `row`.
fn menu(row: usize) -> Layer {
    let mut l = Layer::new();
    l.shapes.push(shadow(1400.0, 250.0, 340.0, 300.0));
    l.shapes.push(glass(1400.0, 250.0, 340.0, 300.0));
    l.shapes
        .push(lens(1410.0, 260.0 + 60.0 * row as f32, 320.0, 60.0));
    l.glyphs.push(word(1430.0, 280.0));
    l
}

#[test]
fn glass_over_the_background_alone_samples_its_blur_and_captures_nothing() {
    let s = scene(vec![pane()]);
    let p = plan(&s);
    assert!(p.captures.is_empty());
    assert_eq!(p.glass_levels(&s), vec![0]);
    // one draw for the shapes, one for the words
    assert_eq!(p.draws.len(), 2);
}

#[test]
fn a_menu_over_a_pane_sees_the_pane_and_its_focus_sees_the_menu() {
    let s = scene(vec![pane(), menu(1)]);
    let p = plan(&s);
    // the pane on the background; the menu on the pane; the lens on the menu
    assert_eq!(p.glass_levels(&s), vec![0, 1, 2]);
    assert_eq!(p.captures.len(), 2);
    let drawn = |c: &Capture| -> Vec<Draw> { p.draws[..c.draws].to_vec() };
    // the menu's capture: the pane and its word, not the menu's own shadow
    let first = drawn(&p.captures[0]);
    assert_eq!(first.len(), 2);
    assert!(first.iter().all(|d| d.layer == 0));
    // the lens's: the menu's shadow and glass as well, not the lens
    let second = drawn(&p.captures[1]);
    let Some(last) = second.last() else {
        panic!("the lens's capture holds draws");
    };
    assert_eq!(last.layer, 1);
    assert_eq!(last.what, What::Shapes { start: 0, end: 2 });
    // each region covers its glass, the lens's the whole menu it sits on
    let menu_rect = Rect::new(1400.0, 250.0, 340.0, 300.0);
    assert!(p.captures[0].region.contains(&menu_rect));
    assert!(!p.captures[1].region.contains(&menu_rect));
    assert!(p.captures[1].wide.contains(&menu_rect));
    assert!(
        !p.captures[1]
            .wide
            .contains(&Rect::new(100.0, 200.0, 1700.0, 700.0))
    );
    // whole blocks within the frame
    for r in p.captures.iter().flat_map(|c| [c.region, c.wide]) {
        assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= VIEW_W && r.y1 <= VIEW_H);
        assert_eq!(r.x0 % ALIGN, 0.0);
        assert_eq!(r.y0 % ALIGN, 0.0);
    }
}

#[test]
fn glass_beside_others_shares_their_level_and_its_own_shadow_is_never_beneath_it() {
    // two capsules on one bar: one capture for both, before their shadows
    let mut bar = Layer::new();
    bar.shapes.push(glass(40.0, 40.0, 900.0, 80.0));
    bar.shapes.push(shadow(50.0, 48.0, 200.0, 64.0));
    bar.shapes.push(lens(50.0, 48.0, 200.0, 64.0));
    bar.shapes.push(shadow(600.0, 48.0, 200.0, 64.0));
    bar.shapes.push(lens(600.0, 48.0, 200.0, 64.0));
    let s = scene(vec![bar]);
    let p = plan(&s);
    assert_eq!(p.glass_levels(&s), vec![0, 1, 1]);
    assert_eq!(p.captures.len(), 1);
    // the capture holds the bar's glass only
    assert_eq!(
        p.draws[..p.captures[0].draws],
        [Draw {
            layer: 0,
            what: What::Shapes { start: 0, end: 1 },
            level: 0
        }]
    );
}

#[test]
fn over_video_glass_samples_nothing_of_the_frame() {
    let mut s = scene(vec![pane(), menu(0)]);
    s.backdrop = Backdrop::Clear;
    let p = plan(&s);
    assert!(p.captures.is_empty());
    assert!(p.glass_levels(&s).iter().all(|l| *l == 0));
}

#[test]
fn what_is_hidden_is_not_beneath() {
    // a pane faded out where the glass is, or wholly transparent: no level
    let mut faded = pane();
    faded.fade = Some((950.0, 960.0));
    let s = scene(vec![faded, menu(0)]);
    assert_eq!(plan(&s).glass_levels(&s)[..2], [0, 0]);
    let mut gone = pane();
    gone.alpha = 0.0;
    let s = scene(vec![gone, menu(0)]);
    assert_eq!(plan(&s).glass_levels(&s)[..1], [0]);
}

#[test]
fn levels_stop_at_the_most_captures_and_a_dropped_level_falls_back() {
    // glass stacked six deep
    let mut layers = Vec::new();
    for i in 0..6 {
        let mut l = Layer::new();
        let d = 20.0 * i as f32;
        l.shapes.push(glass(200.0 + d, 200.0 + d, 600.0, 400.0));
        layers.push(l);
    }
    let s = scene(layers);
    let mut p = plan(&s);
    assert_eq!(p.captures.len(), MAX_CAPTURES);
    let levels = p.glass_levels(&s);
    assert_eq!(levels[..5], [0, 1, 2, 3, 4]);
    // the sixth samples the latest capture below it
    assert_eq!(levels[5], MAX_CAPTURES);
    p.truncate(2);
    assert_eq!(p.captures.len(), 2);
    assert_eq!(p.glass_levels(&s), vec![0, 1, 2, 0, 0, 0]);
}

/// Each capture of a frame: kept from `kept`, or made again; the new state and how many
/// were made.
fn frame(scene: &Scene, kept: &[Option<Kept>]) -> (Vec<Option<Kept>>, usize) {
    let p = plan(scene);
    let mut sigs = Vec::new();
    let mut out = Vec::new();
    let mut made = 0;
    for k in 0..p.captures.len() {
        match fresh(kept.get(k).copied().flatten(), scene, &p, k, &sigs) {
            Fresh::Keep(sig) => {
                sigs.push(sig);
                out.push(kept.get(k).copied().flatten());
            }
            Fresh::Capture(c) => {
                made += 1;
                sigs.push(c.sig);
                out.push(Some(c));
            }
        }
    }
    (out, made)
}

#[test]
fn captures_are_made_again_only_when_what_is_beneath_changes() {
    let s = scene(vec![pane(), menu(0)]);
    let (kept, made) = frame(&s, &[]);
    assert_eq!(made, 2);
    // the same frame again: nothing
    let (kept, made) = frame(&s, &kept);
    assert_eq!(made, 0);
    // the focus moves down the menu: what is beneath it is the same; its capture is made
    // once over the whole menu, then kept as the focus moves on
    let first = kept[1].map(|k| k.region);
    let (kept, made) = frame(&scene(vec![pane(), menu(2)]), &kept);
    assert_eq!(made, 1);
    let wide = kept[1].map(|k| k.region);
    assert!(
        wide.zip(first)
            .is_some_and(|(w, f)| w.contains(&f) && w != f)
    );
    let (kept, made) = frame(&scene(vec![pane(), menu(4)]), &kept);
    assert_eq!(made, 0);
    let (kept, made) = frame(&scene(vec![pane(), menu(0)]), &kept);
    assert_eq!(made, 0);
    // the menu fades: the lens's capture again, not the menu's, over just the lens
    let mut fading = menu(0);
    fading.alpha = 0.6;
    let s = scene(vec![pane(), fading.clone()]);
    let (kept, made) = frame(&s, &kept);
    assert_eq!(made, 1);
    assert_eq!(kept[1].map(|k| k.region), Some(plan(&s).captures[1].region));
    // a word on the pane changes: both again (the lens's sees the menu, which sees the word)
    let mut changed = pane();
    changed.glyphs[0].color = [0.5; 4];
    let (kept, made) = frame(&scene(vec![changed.clone(), fading.clone()]), &kept);
    assert_eq!(made, 2);
    // a word far from both changes: nothing
    let mut far = changed.clone();
    far.glyphs.push(word(200.0, 800.0));
    let (kept, made) = frame(&scene(vec![far.clone(), fading.clone()]), &kept);
    assert_eq!(made, 0);
    // the frost changes: everything
    let mut frosted = scene(vec![far, fading]);
    frosted.frost = 0.9;
    let (_, made) = frame(&frosted, &kept);
    assert_eq!(made, 2);
}

// Home's own screens

fn fonts() -> Fonts {
    Fonts::load().expect("the baked fonts")
}

fn home() -> Home {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    let e: Vec<Entry> = (0..12)
        .map(|i| {
            Entry::new(
                Path::new("/m"),
                OsStr::new(&format!("Stand-in {i}.mkv")),
                EntryKind::Video,
            )
        })
        .collect();
    h.set_shelves(&[Shelf::Ready(e.clone()), Shelf::Ready(e)]);
    h
}

fn screen(keys: &[Key]) -> Scene {
    let f = fonts();
    let mut h = home();
    for k in keys {
        h.key(*k, false, NOW);
    }
    let mut v = View::new(&h);
    v.sync(&h, NOW);
    v.settle();
    crate::layout::scene(&h, &v, &f, NOW, Transfer::Sdr)
}

/// The glass's levels, largest first, with the glass's size: (level, w, h).
fn levelled(s: &Scene) -> Vec<(usize, f32, f32)> {
    let p = plan(s);
    let mut out = Vec::new();
    for d in &p.draws {
        if let What::Shapes { start, end } = d.what {
            for g in &s.layers[d.layer].shapes[start..end] {
                if g.kind == Kind::Glass && g.b < 0.5 && g.opacity > 0.0 {
                    out.push((d.level, g.w, g.h));
                }
            }
        }
    }
    out
}

#[test]
fn on_the_bar_the_focus_sees_the_bar() {
    let s = screen(&[Key::Up]);
    let l = levelled(&s);
    // the bar's groups (80 high) on what is under them; the focused capsule (the last glass,
    // 64 high) on its group
    let Some(lit) = l.last() else {
        panic!("glass: {l:?}");
    };
    assert_eq!(lit.2, 64.0, "{l:?}");
    let groups: Vec<_> = l.iter().filter(|g| g.2 == 80.0).collect();
    assert!(!groups.is_empty(), "{l:?}");
    assert!(groups.iter().all(|g| g.0 < lit.0), "{l:?}");
}

#[test]
fn the_power_menu_sees_the_explore_pane_and_its_focus_sees_the_menu() {
    // Explore shown, then the Power menu opened
    let to_explore = [Key::Up, Key::Right, Key::Right, Key::Select];
    let mut keys = to_explore.to_vec();
    keys.extend([Key::Right, Key::Right, Key::Select]);
    let s = screen(&keys);
    let p = plan(&s);
    let l = levelled(&s);
    // the pane (biggest) on the background; the menu (340 wide) above it; its focused row
    // above the menu
    let Some(pane) = l.iter().find(|g| g.1 > 1500.0) else {
        panic!("the Explore pane: {l:?}");
    };
    assert_eq!(pane.0, 0);
    let Some(menu) = l.iter().find(|g| g.1 == 340.0) else {
        panic!("the menu: {l:?}");
    };
    assert!(menu.0 > 0, "{l:?}");
    let Some(row) = l.iter().rfind(|g| g.0 > 0 && g.1 < 340.0) else {
        panic!("the menu's focus: {l:?}");
    };
    assert!(row.0 > menu.0, "{l:?}");
    assert!(p.captures.len() <= MAX_CAPTURES);
    // at rest the next frame captures nothing
    let (kept, made) = frame(&s, &[]);
    assert!(made >= 2);
    assert_eq!(frame(&s, &kept).1, 0);
}

#[test]
fn a_choice_list_over_settings_sees_the_pane_and_its_rows() {
    let keys = [
        Key::Up,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Right,
        Key::Down,
        Key::Select,
    ];
    let s = screen(&keys);
    let l = levelled(&s);
    // the pane over the scrim; the focused row over the pane; the list over the rows; the
    // list's focus over the list
    let mut seen: Vec<usize> = l.iter().map(|g| g.0).collect();
    seen.dedup();
    assert!(seen.len() >= 3, "{l:?}");
    // (the last: the page under the scrim may hold a pane as wide)
    let Some(pane) = l.iter().rfind(|g| g.1 > 1200.0) else {
        panic!("the pane: {l:?}");
    };
    assert!(pane.0 > 0, "{l:?}");
    let Some(top) = l.last() else {
        panic!("glass: {l:?}");
    };
    assert!(top.0 > pane.0, "{l:?}");
    let (kept, _) = frame(&s, &[]);
    assert_eq!(frame(&s, &kept).1, 0);
}
