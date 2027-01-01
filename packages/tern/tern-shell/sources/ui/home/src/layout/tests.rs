// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use tern_api::input::Key;
use tern_api::library::{Kind as Shelf, Title};
use tern_api::playback::{PlaybackEvent, SessionId};

use super::*;
use crate::home::{Home, ROW_TILES, VISIBLE};
use crate::layout::settings_pane::{SLIDER_ADJUST_KNOB, SLIDER_ADJUST_TRACK, SLIDER_TRACK};
use crate::testing::{films, stock};
use crate::view::Morph;

const NOW: Duration = Duration::from_secs(30);

fn fonts() -> Fonts {
    Fonts::load().expect("the baked fonts")
}

/// `n` films with long names, ids from `from`.
fn long(from: u64, n: usize) -> Vec<tern_api::library::Item> {
    let mut items = films(from, n);
    for (i, item) in items.iter_mut().enumerate() {
        item.title = Title::Film {
            title: format!("A rather long stand-in title number {i}"),
            edition: None,
            part: None,
        };
    }
    items
}

/// Home with three rows of `n` (fifty at most) on each shelf; those in Resume have a resume
/// point and no known length (no bar).
fn home(n: usize) -> Home {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    for (kind, from) in [(Shelf::Films, 1), (Shelf::Shows, 10_000)] {
        let mut resume = long(from, n);
        for i in &mut resume {
            i.state.resume = Some(Duration::from_secs(600));
        }
        let recent = long(from + 1000, n);
        let top = long(from + 2000, n);
        stock(&mut h, kind, resume, recent, Some(top));
    }
    h
}

fn settled(h: &Home) -> View {
    let mut v = View::new(h);
    v.sync(h, NOW);
    v.settle();
    v
}

fn arts(scene: &Scene) -> Vec<&Shape> {
    scene.shapes().filter(|s| s.kind == Kind::Art).collect()
}

/// The focused tile's art: the one grown (the widest of those not at a resting width: a
/// poster's, a wide tile's, a folder's).
fn focused_art(scene: &Scene) -> Option<&Shape> {
    // a library tile's pattern is the tile; a folder's is inside its glass
    let rest = [POSTER_W, WIDE_W, TILE_W - 2.0 * 7.0];
    arts(scene)
        .into_iter()
        .filter(|s| rest.iter().all(|w| (s.w - w).abs() > 0.5))
        .max_by(|a, b| a.w.total_cmp(&b.w))
}

#[test]
fn the_focused_tile_is_whole_on_screen_in_every_column_of_every_row() {
    let f = fonts();
    let mut h = home(ROW_TILES * 3);
    h.key(Key::Down, false, NOW);
    assert_eq!(h.focus, Focus::Row { row: 0, col: 0 });
    for row in 0..ROWS {
        for _ in 0..ROW_TILES {
            let v = settled(&h);
            let scene = scene(&h, &v, &f, NOW, Transfer::Sdr);
            let a = focused_art(&scene).expect("a grown tile");
            assert!(a.x >= 0.0 && a.x + a.w <= VIEW_W, "{:?} {row}", h.focus);
            assert!(
                a.y >= FADE.1 && a.y + a.h <= VIEW_H,
                "{:?} y {}",
                h.focus,
                a.y
            );
            h.key(Key::Right, false, NOW);
        }
        h.key(Key::Down, false, NOW);
    }
}

#[test]
fn tiles_are_drawn_only_near_the_screen() {
    let f = fonts();
    let h = home(ROW_TILES * 3);
    let scene = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    // the first row alone (the second waits below the screen, not drawn), the visible and
    // a neighbour or two, never fifty
    let n = arts(&scene).len();
    assert!((VISIBLE..=VISIBLE + 3).contains(&n), "{n}");
}

#[test]
fn the_bar_widens_the_focused_item_and_keeps_inside_the_margins() {
    let f = fonts();
    let mut h = home(10);
    h.key(Key::Up, false, NOW);
    let v = settled(&h);
    let items = bar_items(&f, &v);
    for item in Item::ALL {
        let (x, w) = items[item.index()];
        assert!(x >= MARGIN && x + w <= VIEW_W - MARGIN, "{item:?}");
        if item == Item::Movies {
            assert!(w > ITEM + f.measure(Face::Label, "Movies"));
        } else {
            assert!((w - ITEM).abs() < 0.5, "{item:?} {w}");
        }
    }
    // no two overlap
    let mut spans: Vec<(f32, f32)> = items.to_vec();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    for p in spans.windows(2) {
        assert!(p[0].0 + p[0].1 <= p[1].0 + 0.01);
    }
}

#[test]
fn the_bar_opens_smoothly_over_frames() {
    let f = fonts();
    let mut h = home(10);
    h.key(Key::Up, false, NOW);
    let mut v = settled(&h);
    h.key(Key::Right, false, NOW);
    v.restart(NOW);
    v.sync(&h, NOW);
    let mut last = bar_items(&f, &v)[Item::Tv.index()].1;
    let frame = Duration::from_micros(16_667);
    let mut t = NOW;
    let mut frames = 0;
    let (mut before, mut slowing) = (0.0, false);
    while v.animating() {
        t += frame;
        v.step(t);
        let w = bar_items(&f, &v)[Item::Tv.index()].1;
        // it never shrinks back and never jumps more than a sixth of the way in a frame
        assert!(w + 0.01 >= last);
        assert!(w - last < (f.measure(Face::Label, "TV") + WORD_AT + WORD_END) / 6.0 + 1.0);
        // and once it slows down it only goes slower: no jump at its end
        let step = w - last;
        slowing |= step < before;
        assert!(
            !slowing || step <= before + 0.3,
            "a clunk: {step} after {before}"
        );
        before = step;
        last = w;
        frames += 1;
        assert!(frames < 120, "it settles within two seconds");
    }
    assert!(frames > 8, "it moves over several frames: {frames}");
}

#[test]
fn glyphs_sit_on_whole_pixels_at_1080p_and_so_at_2160p() {
    let f = fonts();
    let h = home(10);
    let scene = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let glyphs: Vec<&GlyphQuad> = scene.layers.iter().flat_map(|l| &l.glyphs).collect();
    assert!(glyphs.len() > 50);
    for g in glyphs {
        assert_eq!(g.x, g.x.round());
        assert_eq!(g.y, g.y.round());
        // at 2160p every 1080p pixel is two: still whole
        assert_eq!(g.x * 2.0, (g.x * 2.0).round());
    }
}

#[test]
fn the_scene_follows_the_transfer_and_has_the_background() {
    let f = fonts();
    let h = home(10);
    let v = settled(&h);
    for t in [Transfer::Sdr, Transfer::Pq, Transfer::Hlg] {
        let s = scene(&h, &v, &f, NOW, t);
        assert_eq!(s.transfer, t);
        assert_eq!(s.backdrop, Backdrop::Background);
    }
}

/// A file playing at 10:00 of 1:30:00, as the fake core tells it.
fn playing(h: &mut Home) {
    h.key(Key::Select, false, NOW);
    let session = SessionId(1);
    let mut media = tern_api::playback::fake::sample_media("Film 2160p.mkv");
    media.duration = Some(Duration::from_secs(5400));
    for e in [
        PlaybackEvent::Media {
            session,
            media: Box::new(media),
        },
        PlaybackEvent::Started { session },
        PlaybackEvent::Progress {
            session,
            progress: tern_api::playback::status::Progress {
                state: tern_api::playback::status::PlayState::Playing,
                position: Duration::from_secs(600),
                at: tern_api::playback::status::Monotonic::from_duration(NOW),
                advancing: true,
                chapter: None,
                counters: Default::default(),
                av_offset_micros: 0,
            },
        },
    ] {
        h.on_playback(e, NOW);
    }
}

mod aside;
mod backup;
mod bars;
mod bubbles;
mod chapters;
mod circles;
mod collection;
mod explore_hero;
mod online;
mod overview;
mod series;
mod shade;
mod tiles;
mod upnext;

/// White fills a bar's part done is drawn with, by width.
fn fills(s: &Scene) -> Vec<f32> {
    s.shapes()
        .filter(|s| s.kind == Kind::Fill && s.color == WHITE)
        .map(|s| s.w)
        .collect()
}

#[test]
fn while_playing_the_overlay_shows_then_nothing_and_a_skip_shows_only_the_bar() {
    let f = fonts();
    let mut h = home(10);
    playing(&mut h);
    let v = settled(&h);
    let s = scene(&h, &v, &f, NOW, Transfer::Pq);
    assert_eq!(s.backdrop, Backdrop::Clear);
    assert_eq!(
        s.layers.len(),
        2,
        "the title at the top left, and the overlay"
    );
    // 10 of 90 minutes done, on the panel's bar
    let w = VIEW_W - 2.0 * MARGIN - 80.0;
    assert!(
        fills(&s).iter().any(|x| (x - w / 9.0).abs() < 1.0),
        "{:?}",
        fills(&s)
    );
    // every piece of glass over video samples nothing beneath (the fallback)
    assert!(
        s.shapes()
            .filter(|s| s.kind == Kind::Glass)
            .all(|s| s.b == 1.0)
    );
    let later = NOW + crate::player::OVERLAY_FOR * 2;
    h.tick(later);
    let mut v = v;
    v.sync(&h, later);
    v.settle();
    let s = scene(&h, &v, &f, later, Transfer::Pq);
    assert!(s.layers.iter().all(Layer::is_empty));
    // Right: the thin bar alone, at 10:10 + the time since
    h.key(Key::Right, false, later);
    v.sync(&h, later);
    v.settle();
    let s = scene(&h, &v, &f, later, Transfer::Pq);
    assert_eq!(s.layers.len(), 1, "the bar");
    assert!(!s.layers[0].glyphs.is_empty(), "its times");
    let glass: Vec<&Shape> = s.shapes().filter(|s| s.kind == Kind::Glass).collect();
    assert_eq!(glass.len(), 1, "one capsule");
    assert!((glass[0].radius - glass[0].h * 0.5).abs() < 0.01);
}

#[test]
fn the_overlay_and_its_lists_fit_the_frame_at_1080p_and_scale_to_2160p() {
    let f = fonts();
    let mut h = home(10);
    playing(&mut h);
    h.key(Key::Select, false, NOW);
    // the facts on, then the audio list over them
    for k in [
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Left,
        Key::Left,
        Key::Left,
    ] {
        h.key(k, false, NOW);
    }
    assert_eq!(
        h.playing.as_ref().map(|p| p.control),
        Some(crate::player::Control::Audio)
    );
    h.key(Key::Select, false, NOW);
    let v = settled(&h);
    let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
    assert_eq!(
        s.layers.len(),
        4,
        "the title, the facts, the overlay and the list in its own layer"
    );
    for l in &s.layers {
        for sh in l.shapes.iter().filter(|s| s.kind != Kind::Shadow) {
            assert!(sh.x >= 0.0 && sh.x + sh.w <= VIEW_W, "{sh:?}");
            assert!(sh.y >= 0.0 && sh.y + sh.h <= VIEW_H, "{sh:?}");
        }
        // glyphs on whole pixels: at 2160p each lands on whole pixels too (twice)
        for g in &l.glyphs {
            assert_eq!(g.x, g.x.round());
            assert_eq!(g.y, g.y.round());
        }
    }
    // the list's glass above the controls
    let controls_top = super::player::Panel::of(false).controls_y;
    let list_bottom = s.layers[3]
        .shapes
        .iter()
        .find(|s| s.kind == Kind::Glass)
        .map(|s| s.y + s.h);
    assert!(list_bottom.is_some_and(|b| b < controls_top));
    // the facts' panel above the bottom one
    let glass_of = |l: &Layer| l.shapes.iter().find(|s| s.kind == Kind::Glass).copied();
    let facts = glass_of(&s.layers[1]).expect("the facts' glass");
    let panel = glass_of(&s.layers[2]).expect("the panel's glass");
    assert!(facts.y + facts.h < panel.y);
}

/// Home playing with the overlay up (paused), its controls' focus on Play/Pause.
fn paused(h: &mut Home) {
    playing(h);
    h.key(Key::Select, false, NOW);
    h.on_playback(
        PlaybackEvent::Paused {
            session: SessionId(1),
        },
        NOW,
    );
}

#[test]
fn the_overlay_has_only_its_controls_and_the_progress_until_info_shows_the_facts() {
    let f = fonts();
    let mut h = home(10);
    paused(&mut h);
    let said_now = said(&h, &f);
    for gone in [
        "Video", "TV", "Decoder", "Frames", "Chapters", "Stop", "Paused",
    ] {
        assert!(
            !said_now.iter().any(|s| s == gone),
            "{gone:?} in {said_now:?}"
        );
    }
    assert!(said_now.iter().any(|s| s == "Play"), "{said_now:?}");
    assert!(said_now.iter().any(|s| s == "Audio"), "{said_now:?}");
    assert!(said_now.iter().any(|s| s == "i"), "the Info button");
    // Info on: the facts, as the overlay said them before
    let p = h.playing.as_ref().expect("playing");
    assert!(super::player::info_words(&f, p, NOW).len() >= 10);
    for k in [Key::Right, Key::Right, Key::Select] {
        h.key(k, false, NOW);
    }
    assert!(h.playing.as_ref().is_some_and(|p| p.info));
    let said_info = said(&h, &f);
    for want in ["Video", "Audio", "TV", "Decoder", "Frames"] {
        assert!(
            said_info.iter().any(|s| s == want),
            "{want:?} in {said_info:?}"
        );
    }
}

#[test]
fn play_pause_is_in_the_middle_audio_left_subtitles_right_and_info_at_the_end() {
    use crate::player::Control;
    let f = fonts();
    let mut h = home(10);
    paused(&mut h);
    let p = h.playing.as_mut().expect("playing");
    // a file with audio and subtitles
    if let Some(m) = p.facts.media.as_deref_mut() {
        let other = tern_api::playback::fake::sample_media("Clip 1080p.mkv");
        m.subtitles = other.subtitles;
    }
    let places = super::player::control_places(&f, p);
    let order: Vec<Control> = places.iter().map(|(c, _, _)| *c).collect();
    assert_eq!(
        order,
        [
            Control::Audio,
            Control::PlayPause,
            Control::Subtitles,
            Control::Info
        ]
    );
    let at = |c: Control| {
        places
            .iter()
            .find(|(x, _, _)| *x == c)
            .map(|(_, x, w)| (*x, *w))
            .expect("placed")
    };
    let (px, pw) = at(Control::PlayPause);
    assert!((px + pw * 0.5 - VIEW_W * 0.5).abs() <= 1.0, "in the middle");
    let (ax, aw) = at(Control::Audio);
    let (sx, sw) = at(Control::Subtitles);
    assert!(ax + aw < px && sx > px + pw);
    assert_eq!(aw, sw, "as wide as each other");
    assert!(
        ((px - (ax + aw)) - (sx - (px + pw))).abs() < 0.01,
        "evenly either side"
    );
    let (ix, iw) = at(Control::Info);
    let panel = super::player::Panel::of(false);
    assert_eq!(ix + iw, panel.right, "at the bar's right end");
    assert_eq!(iw, 64.0, "small and round");
    // a file without audio or subtitles keeps Play/Pause in the middle
    p.facts.media = None;
    let places = super::player::control_places(&f, p);
    assert_eq!(places.len(), 2);
    assert_eq!(places[0].1, px);
}

#[test]
fn ends_at_is_over_the_bars_right_end_and_the_position_over_its_middle() {
    use super::player::{Panel, Part, panel_words};
    let f = fonts();
    let mut h = home(10);
    paused(&mut h);
    let wall = Some(21 * 3600);
    let p = h.playing.as_ref().expect("playing");
    let w = panel_words(&f, p, NOW, wall);
    let at = Panel::of(false);
    let find = |part: Part| w.iter().find(|x| x.part == part).expect("said");
    let ends = find(Part::EndsAt);
    // 10 of 90 minutes done, 80 to go
    assert_eq!(ends.text, "Ends at 22:20");
    assert!((ends.x + ends.w - at.right).abs() <= 1.0);
    assert!(ends.y < at.bar_y, "above the bar");
    let pos = find(Part::Position);
    let len = find(Part::Length);
    assert_eq!(pos.text, "10:00");
    assert_eq!(len.text, " / 1:30:00");
    let mid = (pos.x + len.x + len.w) * 0.5;
    assert!((mid - (at.left + at.right) * 0.5).abs() <= 1.0, "{mid}");
    assert!(pos.y < at.bar_y && pos.y == ends.y);
    // a film: nothing of its title in the panel
    assert!(w.iter().all(|x| x.part != Part::Line));
    assert_eq!(p.heading.line, None);
}

#[test]
fn an_episode_says_its_name_in_the_panel_and_shows_its_shows_logo_at_the_top_left() {
    use super::player::{LOGO_BOX, Panel, Part, panel_words};
    use tern_api::library::PictureId;
    let f = fonts();
    let mut h = home(10);
    paused(&mut h);
    if let Some(p) = h.playing.as_mut() {
        p.heading = crate::player::Heading {
            item: None,
            logo: Some(PictureId(53)),
            name: "Harbour Lights".into(),
            line: Some("S01E02 \u{b7} The Long Pier".into()),
        };
    }
    let p = h.playing.as_ref().expect("playing");
    let w = panel_words(&f, p, NOW, None);
    let line = w.iter().find(|x| x.part == Part::Line).expect("the line");
    assert_eq!(line.text, "S01E02 \u{b7} The Long Pier");
    let at = Panel::of(true);
    assert!(line.y < at.times_at && line.x == at.left);
    assert!(at.y < Panel::of(false).y, "the panel grows up for it");
    // the show's logo asked for at the top left, in its box
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let of = |shadow: bool| {
        *s.shapes()
            .find(|s| {
                s.pic.is_some_and(|p| {
                    p.key.picture == PictureId(53)
                        && matches!(p.fit, crate::scene::Fit::Shadow { .. }) == shadow
                })
            })
            .expect("the logo and its shadow")
    };
    let (logo, under) = (of(false), of(true));
    assert_eq!((logo.x, logo.y), (LOGO_BOX[0], LOGO_BOX[1]));
    assert!(logo.w <= LOGO_BOX[2] && logo.h <= LOGO_BOX[3]);
    // its shadow: the same picture, the same key (one texture asked), black, a little below
    assert_eq!(logo.pic.map(|p| p.key), under.pic.map(|p| p.key));
    assert_eq!((under.x, under.w, under.h), (logo.x, logo.w, logo.h));
    assert!(under.y > logo.y && under.color[..3] == [0.0, 0.0, 0.0]);
    // no band of shade behind it once the logo shows: that is for the name only
    assert!(
        s.shapes()
            .filter(|x| x.kind == Kind::Shadow && x.y < LOGO_BOX[1] + LOGO_BOX[3])
            .all(|x| x.color[3] <= 0.34 + 1e-4)
    );
    // not there yet: the show's name in its place; the series' name isn't in the panel
    let said_now = said(&h, &f);
    assert!(said_now.iter().any(|s| s == "Harbour Lights"));
    assert_eq!(said_now.iter().filter(|s| s.contains("Harbour")).count(), 1);
}

#[test]
fn the_power_menu_and_settings_are_layers_over_home() {
    let f = fonts();
    let mut h = home(10);
    for k in [Key::Up, Key::Right, Key::Right, Key::Right] {
        h.key(k, false, NOW);
    }
    h.key(Key::Select, false, NOW);
    let base = scene(&home(10), &settled(&home(10)), &f, NOW, Transfer::Sdr)
        .layers
        .len();
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(
        s.layers.len(),
        base + 1,
        "the page and its hero faded out; a scrim, the pane and its rows"
    );
    h.key(Key::Back, false, NOW);
    // the page under the bar now Explore's (passed on the way), with its chooser's layer
    let under = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr).layers.len();
    h.key(Key::Right, false, NOW);
    h.key(Key::Select, false, NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(s.layers.len(), under + 1, "the menu");
}

/// Whether `scene` draws the icon, by its place in the atlas.
fn draws(scene: &Scene, f: &Fonts, icon: Icon, fill: bool, size: IconSize) -> bool {
    let Some(g) = f.icon(icon, fill, size) else {
        return false;
    };
    scene
        .layers
        .iter()
        .flat_map(|l| &l.glyphs)
        .any(|q| q.atlas == g.atlas && q.color[3] > 0.5)
}

#[test]
fn the_bar_draws_its_icons_regular_and_the_focused_one_filled() {
    let f = fonts();
    let mut h = home(10);
    h.key(Key::Up, false, NOW);
    assert_eq!(h.focus, Focus::Bar(Item::Movies));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(draws(&s, &f, Icon::Movies, true, IconSize::Bar));
    assert!(!draws(&s, &f, Icon::Movies, false, IconSize::Bar));
    for i in [
        Icon::Search,
        Icon::Tv,
        Icon::Explore,
        Icon::Settings,
        Icon::Power,
    ] {
        assert!(draws(&s, &f, i, false, IconSize::Bar), "{i:?}");
        assert!(!draws(&s, &f, i, true, IconSize::Bar), "{i:?}");
    }
    // the hero's Play button
    assert!(draws(&s, &f, Icon::Play, true, IconSize::Button));
    // the tab shown stays filled while the focus is in its content
    h.key(Key::Down, false, NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(draws(&s, &f, Icon::Movies, true, IconSize::Bar));
    // half-way through focusing, both weights show, faded into each other
    h.key(Key::Up, false, NOW);
    h.key(Key::Right, false, NOW);
    let mut v = settled(&h);
    v.restart(NOW);
    h.key(Key::Right, false, NOW);
    v.sync(&h, NOW);
    v.step(NOW + Duration::from_millis(60));
    let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
    let g = |fill| f.icon(Icon::Explore, fill, IconSize::Bar).map(|g| g.atlas);
    let alphas: Vec<f32> = s
        .layers
        .iter()
        .flat_map(|l| &l.glyphs)
        .filter(|q| Some(q.atlas) == g(false) || Some(q.atlas) == g(true))
        .map(|q| q.color[3])
        .collect();
    assert_eq!(alphas.len(), 2, "{alphas:?}");
}

/// The layer of Settings' rows: the one with a slider.
fn sliders(s: &Scene) -> Vec<Shape> {
    s.layers
        .iter()
        .flat_map(|l| l.shapes.iter())
        .filter(|s| s.kind == Kind::Progress)
        .copied()
        .collect()
}

#[test]
fn the_scene_carries_the_frost_and_settings_shows_it() {
    let f = fonts();
    let mut h = home(10);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(s.frost, 0.3);
    // Settings, Interface, onto the glass frost
    for k in [
        Key::Up,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Down,
        Key::Down,
        Key::Down,
        Key::Down,
        Key::Down,
        Key::Down,
        Key::Right,
    ] {
        h.key(k, false, NOW);
    }
    // on its row, not adjusted: the slider as it rests
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(sliders(&s)[0].h, SLIDER_TRACK);
    // OK: adjusted, the track thicker
    h.key(Key::Select, false, NOW);
    for (keys, want) in [(&[Key::Right][..], 0.4), (&[Key::Left; 7][..], 0.0)] {
        for k in keys {
            h.key(*k, false, NOW);
        }
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        assert_eq!(s.frost, want);
        let track = sliders(&s);
        assert_eq!(
            track.len(),
            2,
            "the frost's slider, then the hero's: the two numbers in Interface"
        );
        assert_eq!(track[0].a, want);
        assert_eq!(track[0].color[3], 1.0, "changeable: full ink");
        assert_eq!(track[0].h, SLIDER_ADJUST_TRACK, "adjusted");
        // the knob, larger, in a halo of light
        assert!(
            s.shapes()
                .any(|s| s.kind == Kind::Fill && s.w == SLIDER_ADJUST_KNOB)
        );
        assert!(s.shapes().any(|s| s.kind == Kind::Shadow
            && s.w == SLIDER_ADJUST_KNOB + 28.0
            && s.color[0] > 0.0
            && s.color[0] == s.color[3]));
        // the focus's lens over its row
        assert!(
            s.shapes()
                .any(|s| s.kind == Kind::Glass && s.a == 1.0 && s.h == 58.0)
        );
    }
    // fixed by the box's configuration: the slider dimmed
    h.take_frost(crate::frost::Frost {
        percent: 70,
        fixed: true,
    });
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let track = sliders(&s);
    assert_eq!(track[0].a, 0.7);
    assert!(track[0].color[3] < 0.6);
    assert_eq!(s.frost, 0.7);
    h.take_frost(crate::frost::Frost {
        percent: 0,
        fixed: false,
    });
    // OK ends adjusting: the slider at rest again
    h.key(Key::Select, false, NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(sliders(&s)[0].h, SLIDER_TRACK);
    // over a playing file the frost goes with the scene too
    h.key(Key::Back, false, NOW);
    h.key(Key::Back, false, NOW);
    h.key(Key::Left, false, NOW);
    h.key(Key::Left, false, NOW);
    h.key(Key::Down, false, NOW);
    h.key(Key::Select, false, NOW);
    assert!(h.playing.is_some());
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!((s.backdrop, s.frost), (Backdrop::Clear, 0.0));
}

#[test]
fn settings_rows_scroll_to_keep_the_focus_whole_in_the_pane_at_every_row() {
    use crate::layout::settings_pane::{LIST_BOTTOM, LIST_TOP, ROW_H};
    let f = fonts();
    let mut h = home(10);
    for k in [Key::Up, Key::Right, Key::Right, Key::Right, Key::Select] {
        h.key(k, false, NOW);
    }
    // System: the longest, with both Auto groups and many old rows
    while h.settings.sections()[h.settings.section].name != "System" {
        h.key(Key::Down, false, NOW);
    }
    h.key(Key::Right, false, NOW);
    let mut v = settled(&h);
    let rows = h.settings.rows(h.frost_now());
    let mut seen = 0;
    let mut last = usize::MAX;
    while h.settings.row != last {
        last = h.settings.row;
        v.sync(&h, NOW);
        v.settle();
        let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
        // the lens: the focused row's glass, whole between the band and the line
        let lens = s
            .shapes()
            .find(|s| s.kind == Kind::Glass && s.h == ROW_H && s.a > 0.99)
            .copied()
            .expect("the lens");
        assert!(lens.y >= LIST_TOP - 0.5, "row {last}: {}", lens.y);
        assert!(
            lens.y + lens.h <= LIST_BOTTOM + 0.5,
            "row {last}: {}",
            lens.y
        );
        seen += 1;
        h.key(Key::Down, false, NOW);
    }
    assert_eq!(seen, rows.iter().filter(|r| r.focusable()).count());
    // back at the top, the "Active" heading shows again
    for _ in 0..seen {
        h.key(Key::Up, false, NOW);
    }
    v.sync(&h, NOW);
    v.settle();
    assert_eq!(v.set.scroll.value, 0.0);
}

#[test]
fn a_choice_opens_a_list_beside_its_row() {
    let f = fonts();
    let mut h = home(10);
    for k in [
        Key::Up,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Right,
    ] {
        h.key(k, false, NOW);
    }
    // Player's rows: the audio language first, then the subtitles
    h.key(Key::Down, false, NOW);
    let before = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr).layers.len();
    h.key(Key::Select, false, NOW);
    assert!(h.settings.popup.is_some());
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(s.layers.len(), before + 1, "the list over the rows");
    let list = s.layers.last().expect("the list");
    // its glass, its lens, the dot of the choice held
    assert!(list.shapes.iter().filter(|s| s.kind == Kind::Glass).count() >= 2);
    assert!(
        list.shapes
            .iter()
            .any(|s| s.kind == Kind::Fill && s.w == 12.0)
    );
    h.key(Key::Back, false, NOW);
    assert!(h.settings.popup.is_none());
}

#[test]
fn every_tab_has_something_on_screen() {
    let f = fonts();
    let mut h = home(0);
    stock(&mut h, Shelf::Films, Vec::new(), Vec::new(), None);
    h.key(Key::Up, false, NOW);
    h.key(Key::Left, false, NOW);
    for _ in 0..4 {
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        assert!(s.layers[0].glyphs.len() > 5, "{:?}", h.tab);
        h.key(Key::Right, false, NOW);
    }
}

#[test]
fn a_resume_point_draws_a_bar_on_its_tile_and_watched_a_mark() {
    let f = fonts();
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    let mut recent = films(1, 4);
    recent[1].state.watched = true;
    stock(
        &mut h,
        Shelf::Films,
        crate::testing::started(films(10, 2), 30),
        recent,
        None,
    );
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let bars: Vec<Shape> = s
        .shapes()
        .filter(|s| s.kind == Kind::Progress)
        .copied()
        .collect();
    assert_eq!(bars.len(), 2, "the two in Resume");
    assert!(
        bars.iter().all(|b| (b.a - 0.25).abs() < 0.01),
        "30 of 120 min"
    );
    // the watched mark: a tick of round dots on its tile, one tick's worth
    let dots = s
        .shapes()
        .filter(|s| s.kind == Kind::Fill && s.w == 5.0 && s.h == 5.0)
        .count();
    assert!((15..=30).contains(&dots), "{dots}");
}

#[test]
fn the_full_list_keeps_its_focus_whole_and_its_chooser_inside_the_margins() {
    let f = fonts();
    let mut h = home(3);
    h.key(Key::Up, false, NOW);
    h.key(Key::Select, false, NOW);
    h.all_answered(
        Shelf::Films,
        tern_api::library::Sort::Title,
        Ok(tern_api::library::List {
            items: long(1, 23),
            truncated: false,
        }),
    );
    // the tab is gone under it
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(
        s.layers
            .iter()
            .all(|l| l.glyphs.is_empty() || l.alpha > 0.5)
    );
    let (choices, [x, _, w]) = full::chooser(&f);
    assert!(x >= MARGIN && x + w <= VIEW_W - MARGIN + 0.5);
    assert!(choices.windows(2).all(|p| p[0].0 + p[0].1 <= p[1].0 + 0.5));
    for _ in 0..6 {
        for _ in 0..5 {
            let v = settled(&h);
            let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
            let a = focused_art(&s).expect("a grown tile");
            let all = h.all.as_ref().map_or(0, |a| a.focus);
            assert!(a.x >= 0.0 && a.x + a.w <= VIEW_W, "{all}");
            assert!(a.y >= 300.0 && a.y + a.h <= VIEW_H, "{all}: y {}", a.y);
            // held: it stops at the row's end, short of the scroll bar
            h.key(Key::Right, true, NOW);
        }
        h.key(Key::Down, false, NOW);
        for _ in 0..5 {
            h.key(Key::Left, false, NOW);
        }
    }
    // the chooser focused: no tile grown, its lens over Title
    // (one more Up would leave for the top bar)
    while h.all.as_ref().is_some_and(|a| a.chooser.is_none()) {
        h.key(Key::Up, false, NOW);
    }
    assert!(h.all.is_some());
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(focused_art(&s).is_none());
    assert!(
        s.shapes()
            .any(|g| g.kind == Kind::Glass && g.a == 1.0 && (g.x - choices[0].0).abs() < 0.5)
    );
}

#[test]
fn the_clock_reads_as_people_write_it() {
    assert_eq!(clock(Duration::from_secs(5)), "0:05");
    assert_eq!(clock(Duration::from_secs(41 * 60 + 12)), "41:12");
    assert_eq!(clock(Duration::from_secs(2 * 3600 + 7 * 60)), "2:07:00");
}

/// Films with the fake's poster and backdrop (11, 12); their pictures fetched from the fake
/// library and uploaded (to nothing) as the front does, until none is missing.
fn with_pictures(h: &Home, v: &View, f: &Fonts) -> crate::pictures::Pictures {
    use tern_api::library::{LibraryEvent, LibraryRequest};
    let lib = tern_api::library::fake::FakeLibrary::new();
    let mut p = crate::pictures::Pictures::new();
    for _ in 0..10 {
        let mut s = scene_with(h, v, f, &p, NOW, Transfer::Sdr);
        p.resolve(&mut s);
        p.pump(NOW);
        for q in p.take_requests() {
            if let tern_api::Request::Library(LibraryRequest::Picture {
                id,
                picture,
                max_width,
                max_height,
            }) = q
            {
                let image = lib.picture(picture, max_width, max_height);
                p.on_event(&LibraryEvent::Picture { id, picture, image }, NOW);
            }
        }
        while p.has_uploads() {
            p.upload(NOW, |_, _, _| Ok(0.0));
        }
    }
    p
}

#[test]
fn posters_are_plain_square_pictures_and_the_hero_s_backdrop_the_frame() {
    let f = fonts();
    let mut items = films(1, 12);
    for i in &mut items {
        i.artwork = Some(Box::new(tern_api::library::Artwork {
            poster: Some(tern_api::library::PictureId(11)),
            backdrop: Some(tern_api::library::PictureId(12)),
            logo: None,
            still: None,
        }));
    }
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(&mut h, Shelf::Films, Vec::new(), items, None);
    h.key(Key::Down, false, NOW);
    let v = settled(&h);
    let p = with_pictures(&h, &v, &f);
    let later = NOW + Duration::from_secs(5);
    let mut s = scene_with(&h, &v, &f, &p, later, Transfer::Sdr);
    let mut p = p;
    p.resolve(&mut s);
    // the backdrop behind everything, the whole frame, dimmed toward its foot
    let back: Vec<&Shape> = s.background.iter().filter(|b| b.pic.is_some()).collect();
    assert_eq!(back.len(), 1);
    assert_eq!(
        (back[0].x, back[0].y, back[0].w, back[0].h),
        (0.0, 0.0, VIEW_W, VIEW_H)
    );
    assert!(back[0].a > 0.0, "dimmed at the foot");
    // each poster a plain square picture, cut to 2:3, with no glass, shadow or pattern
    // under it once it is in: nothing drawn twice
    let posters: Vec<&Shape> = s.shapes().filter(|x| x.pic.is_some()).collect();
    assert!(posters.len() >= VISIBLE, "{}", posters.len());
    for pic in &posters {
        assert_eq!(pic.radius, 0.0);
        let uv = pic.pic.map(|q| q.uv).unwrap_or_default();
        assert!(uv[2] > uv[0] && uv[3] > uv[1]);
        let r = crate::levels::Rect::new(pic.x, pic.y, pic.w, pic.h);
        let under: Vec<&Shape> = s
            .shapes()
            .filter(|x| {
                matches!(x.kind, Kind::Glass | Kind::Shadow | Kind::Art)
                    && crate::levels::Rect::new(x.x, x.y, x.w, x.h).overlaps(&r)
            })
            .collect();
        assert!(under.is_empty(), "{under:?} under {pic:?}");
    }
    // the focused one grown, square, in a thin white outline
    let grown = posters
        .iter()
        .find(|p| p.w > POSTER_W + 1.0)
        .expect("a grown poster");
    let outline = s
        .shapes()
        .find(|x| {
            x.kind == Kind::Fill
                && x.w > grown.w
                && (x.x + x.w * 0.5 - grown.x - grown.w * 0.5).abs() < 0.5
        })
        .expect("its outline");
    assert_eq!(outline.radius, 0.0);
    assert!((outline.w - grown.w - 2.0 * 3.0 * (grown.w / POSTER_W)).abs() < 0.01);
    assert_eq!(outline.color[0], outline.color[3], "white, premultiplied");
    // and no glass in the rows at all, but the hero's buttons and the bar's
    assert!(
        s.shapes()
            .filter(|x| x.kind == Kind::Glass)
            .all(|g| g.y < 620.0 - 24.0),
        "glass only above the rows"
    );
}

/// Every change of screen is the same cross-fade: the screen before fades out under the new
/// one fading in, Home's bar staying as it is when both have it; nothing left once it ends.
#[test]
fn a_change_of_screen_cross_fades_the_same_everywhere() {
    let fonts = fonts();
    let mut home = on_top_rated();
    let mut view = View::new(&home);
    let t0 = Duration::from_secs(1);
    // the last frame drawn, as the front end keeps it
    let mut last: Option<Scene> = None;
    let mut frame =
        |home: &Home, view: &mut View, at: Duration| turn_frame(home, view, &fonts, at, &mut last);
    let (own, shown) = frame(&home, &mut view, t0);
    assert_eq!(own, shown, "at rest: the screen as it is");
    // a film's own screen opens, and closes again: each a turn
    // (Top rated's: Recently added's slides in)
    for (n, keys) in [&[Key::Select][..], &[Key::Back][..]]
        .into_iter()
        .enumerate()
    {
        for k in keys {
            home.key(*k, false, t0);
        }
        assert_eq!(home.detail.is_some(), n == 0);
        let at = t0 + Duration::from_secs(10 * n as u64) + Duration::from_millis(16);
        // (as the front end does when motion starts from rest)
        view.restart(at - Duration::from_millis(16));
        let (own, shown) = frame(&home, &mut view, at);
        assert!(view.turn.value < 0.5 && view.animating());
        assert!(
            shown.layers.len() > own.layers.len(),
            "the screen before is under it"
        );
        let faded = |l: &Layer| l.alpha < 0.999;
        // Home's bar is in both a tab and... not a film's screen: there it fades too
        assert!(shown.layers.iter().filter(|l| !l.steady).all(faded));
        let (own, shown) = frame(&home, &mut view, at + Duration::from_secs(5));
        assert_eq!(own, shown, "the turn over");
        assert!(!view.animating());
    }
    // a tab to its full list and back: the bar stays as it is all along
    for _ in 0..4 {
        if !matches!(home.focus, Focus::Bar(_)) {
            home.key(Key::Up, false, t0);
        }
    }
    let at = t0 + Duration::from_secs(60);
    frame(&home, &mut view, at);
    frame(&home, &mut view, at + Duration::from_secs(5));
    home.key(Key::Select, false, t0);
    assert!(home.all.is_some());
    view.restart(at + Duration::from_secs(6) - Duration::from_millis(16));
    let (_, shown) = frame(&home, &mut view, at + Duration::from_secs(6));
    assert!(view.turn.value < 0.5);
    let bars: Vec<&Layer> = shown.layers.iter().filter(|l| l.steady).collect();
    assert_eq!(bars.len(), 1);
    assert!((bars[0].alpha - 1.0).abs() < 1e-6);
}

/// A frame as the front end draws it: the view moved on, what was on screen given at a
/// change of screen, the screen blended; `last` the frame drawn.
fn turn_frame(
    home: &Home,
    view: &mut View,
    fonts: &Fonts,
    at: Duration,
    last: &mut Option<Scene>,
) -> (Scene, Scene) {
    view.sync(home, at);
    view.step(at);
    let own = scene(home, view, fonts, at, Transfer::Sdr);
    if view.leaving() {
        view.leave(last.take());
    }
    let shown = view.blend(own.clone());
    *last = Some(shown.clone());
    (own, shown)
}

/// A screen left while it still comes in fades out from where it was: the first frame of
/// the next change shows what was on screen, nothing of it at full strength; and two changes
/// before a frame is drawn turn from the frame drawn.
#[test]
fn a_screen_left_mid_turn_fades_from_where_it_was() {
    let fonts = fonts();
    let mut home = on_top_rated();
    let mut view = View::new(&home);
    let mut last = None;
    let t0 = Duration::from_secs(1);
    turn_frame(&home, &mut view, &fonts, t0, &mut last);
    // a film's screen opens; frames until it is about half there
    // (Top rated's: Recently added's slide in)
    home.key(Key::Select, false, t0);
    assert!(home.detail.is_some());
    let mut at = t0 + Duration::from_secs(1);
    view.restart(at - Duration::from_millis(16));
    let mut mid = turn_frame(&home, &mut view, &fonts, at, &mut last).1;
    while view.turn.value < 0.4 {
        at += Duration::from_millis(16);
        mid = turn_frame(&home, &mut view, &fonts, at, &mut last).1;
    }
    assert!(view.turn.value < 0.7, "{}", view.turn.value);
    // Back, in the same instant: the first frame of the turn is the frame drawn
    home.key(Key::Back, false, at);
    assert!(home.detail.is_none());
    let (_, next) = turn_frame(&home, &mut view, &fonts, at, &mut last);
    assert_eq!(view.turn.value, 0.0);
    let seen =
        |s: &Scene| -> Vec<Layer> { s.layers.iter().filter(|l| l.alpha > 0.0).cloned().collect() };
    assert_eq!(seen(&next), seen(&mid), "it starts from what is on screen");
    assert!(
        mid.layers
            .iter()
            .filter(|l| !l.steady)
            .all(|l| l.alpha < 0.9),
        "nothing was at full strength mid-turn"
    );
    // it then fades out, and is gone once the turn ends
    let (own, shown) = turn_frame(
        &home,
        &mut view,
        &fonts,
        at + Duration::from_millis(100),
        &mut last,
    );
    assert!(shown.layers.len() > own.layers.len());
    let (own, shown) = turn_frame(
        &home,
        &mut view,
        &fonts,
        at + Duration::from_secs(5),
        &mut last,
    );
    assert_eq!(own, shown);
    assert!(!view.animating());

    // two changes before a frame is drawn: the second turns from the frame drawn too
    let at = at + Duration::from_secs(10);
    let rest = turn_frame(&home, &mut view, &fonts, at, &mut last).1;
    home.key(Key::Select, false, at);
    assert!(home.detail.is_some());
    view.sync(&home, at);
    home.key(Key::Back, false, at);
    assert!(home.detail.is_none());
    view.restart(at);
    let (_, next) = turn_frame(&home, &mut view, &fonts, at, &mut last);
    assert!(view.turning());
    assert_eq!(seen(&next), seen(&rest), "the frame drawn, not nothing");
}

/// The rating icons a scene draws, left to right: (glyph code, mono).
fn rating_icons(s: &Scene) -> Vec<(u32, bool)> {
    let mut icons: Vec<&Shape> = s
        .layers
        .iter()
        .flat_map(|l| l.shapes.iter())
        .filter(|g| g.kind == Kind::Rating && g.opacity > 0.0)
        .collect();
    icons.sort_by(|a, b| a.x.total_cmp(&b.x));
    icons.iter().map(|g| (g.a as u32, g.b > 0.5)).collect()
}

#[test]
fn the_hero_s_facts_carry_the_ratings_in_order_missing_ones_left_out() {
    use tern_api::library::{Details, Ratings, Score};
    let f = fonts();
    let rated = |r: Ratings| {
        let mut items = films(1, 4);
        for i in &mut items {
            i.details = Some(Box::new(Details {
                ratings: r,
                ..Details::default()
            }));
        }
        let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
        stock(&mut h, Shelf::Films, Vec::new(), items, None);
        h
    };
    let score = |value| Some(Score { value, votes: None });
    // all three: critics (tomato), audience (popcorn), IMDb (the badge)
    let h = rated(Ratings {
        imdb: score(74),
        rt_critics: score(92),
        rt_audience: score(86),
    });
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(rating_icons(&s), vec![(0, false), (2, false), (4, false)]);
    // the critics under 60: the splat; no audience score: no gap, no icon
    let h = rated(Ratings {
        imdb: score(61),
        rt_critics: score(41),
        rt_audience: None,
    });
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(rating_icons(&s), vec![(1, false), (4, false)]);
    // the audience under 60: the tipped tub; in black and white
    let mut h = rated(Ratings {
        imdb: None,
        rt_critics: None,
        rt_audience: score(30),
    });
    h.ratings_mono = true;
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(rating_icons(&s), vec![(3, true)]);
    // none: nothing drawn
    let h = rated(Ratings::default());
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(rating_icons(&s).is_empty());
}

/// The brightest the hero's Play icon is drawn in `scene` (none: not drawn).
fn play_ink(scene: &Scene, f: &Fonts) -> Option<f32> {
    let of = |size| f.icon(Icon::Play, true, size).map(|g| g.atlas);
    let icons = [of(IconSize::Button)?, of(IconSize::Grown)?];
    scene
        .layers
        .iter()
        .flat_map(|l| l.glyphs.iter().map(move |q| (l.alpha, q)))
        .filter(|(_, q)| icons.contains(&q.atlas))
        .map(|(a, q)| a * q.color[3])
        .max_by(f32::total_cmp)
}

#[test]
fn explore_s_hero_offers_request_for_a_title_not_in_the_library_and_its_switch_stays_put() {
    use tern_api::library::{Explore, ExploreItem, ExploreList, ItemId, Ratings};
    let f = fonts();
    let mut h = home(10);
    for k in [Key::Up, Key::Right, Key::Right] {
        h.key(k, false, NOW);
    }
    let title = |t: u64, own: Option<u64>| ExploreItem {
        kind: Shelf::Films,
        tmdb_id: t,
        title: format!("Explored {t}"),
        year: Some(2026),
        overview: None,
        poster: None,
        backdrop: None,
        ratings: Ratings::default(),
        rank: 1,
        in_library: own.map(ItemId),
    };
    h.explore_answered(
        ExploreList::Popular,
        Ok(Explore {
            items: vec![title(1, None), title(2, Some(1001))],
            by: None,
            refreshing: false,
        }),
    );
    // Down from the quad-bar: the switch; from it the hero's Play
    h.key(Key::Down, false, NOW);
    assert_eq!(h.focus, Focus::Explore(crate::home::ExploreAt::Switch));
    h.key(Key::Down, false, NOW);
    assert_eq!(h.focus, Focus::Hero(crate::home::HeroButton::Play));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(play_ink(&s, &f).is_none(), "nothing to play");
    let words = said(&h, &f);
    for w in ["Request", "Details", "Not in your library"] {
        assert!(words.iter().any(|x| x == w), "{w}: {words:?}");
    }
    // the switch: its own layer, held through a change of half, above the hero's words
    let switch = s
        .layers
        .iter()
        .find(|l| l.hold != 0 && l.hold != HERO_HOLD)
        .expect("the switch");
    assert!(switch.alpha > 0.99);
    let top = |l: &Layer| l.shapes.iter().map(|s| s.y).fold(f32::MAX, f32::min);
    let bottom = |l: &Layer| {
        l.shapes
            .iter()
            .filter(|s| s.kind == Kind::Glass)
            .map(|s| s.y + s.h)
            .fold(0.0, f32::max)
    };
    let words_top = s
        .layers
        .iter()
        .find(|l| l.hold == HERO_HOLD)
        .map(|l| l.glyphs.iter().map(|g| g.y).fold(f32::MAX, f32::min))
        .unwrap_or(0.0);
    assert!(
        bottom(switch) < words_top,
        "the switch above the hero's words"
    );
    assert!(top(switch) > 120.0, "below the quad-bar");
    let place = (top(switch), bottom(switch));
    // the library's film: Play as Movies' (its item answered)
    h.item_answered(&long(1001, 1).remove(0), NOW);
    h.key(Key::Down, false, NOW);
    h.key(Key::Right, false, NOW);
    h.tick(NOW);
    h.tick(NOW + crate::home::HERO_FOLLOWS_AFTER);
    let on_row = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let ink = play_ink(&on_row, &f).expect("Play drawn");
    assert!(ink > 0.99, "it plays: {ink}");
    // on a row the switch stays where it was, whole; the page risen under it is faded out
    // before it reaches the switch's foot
    let switch = on_row
        .layers
        .iter()
        .find(|l| l.hold != 0 && l.hold != HERO_HOLD)
        .expect("the switch");
    assert!(switch.alpha > 0.99);
    assert_eq!((top(switch), bottom(switch)), place);
    let page = on_row.layers.first().expect("the page");
    assert!(page.fade.is_some_and(|(hidden, _)| hidden >= place.1));
}

#[test]
fn a_change_of_explore_s_half_cross_fades_its_content_and_holds_its_switch() {
    use tern_api::library::{Explore, ExploreItem, ExploreList, Ratings};
    let fonts = fonts();
    let mut home = crate::testing::home_with(10, 0);
    let t0 = Duration::from_secs(1);
    for k in [Key::Up, Key::Right, Key::Right] {
        home.key(k, false, t0);
    }
    let items = |kind: Shelf, from: u64| Explore {
        items: (from..from + 8)
            .map(|t| ExploreItem {
                kind,
                tmdb_id: t,
                title: format!("Explored {t}"),
                year: None,
                overview: None,
                poster: None,
                backdrop: None,
                ratings: Ratings::default(),
                rank: 1,
                in_library: None,
            })
            .collect(),
        by: None,
        refreshing: false,
    };
    home.explore_answered(ExploreList::Popular, Ok(items(Shelf::Films, 100)));
    home.explore_answered(ExploreList::PopularShows, Ok(items(Shelf::Shows, 200)));
    home.key(Key::Down, false, t0);
    assert_eq!(home.focus, Focus::Explore(crate::home::ExploreAt::Switch));
    let mut view = View::new(&home);
    let mut last: Option<Scene> = None;
    let mut frame =
        |home: &Home, view: &mut View, at: Duration| turn_frame(home, view, &fonts, at, &mut last);
    let (own, shown) = frame(&home, &mut view, t0);
    assert_eq!(own, shown);
    home.key(Key::Right, false, t0);
    assert_eq!(home.explore.kind(), Shelf::Shows);
    let at = t0 + Duration::from_millis(16);
    view.restart(at - Duration::from_millis(16));
    let (own, shown) = frame(&home, &mut view, at);
    assert!(
        view.turn.value < 0.5 && view.animating(),
        "a turn, as a tab's"
    );
    assert!(
        shown.layers.len() > own.layers.len(),
        "the half before under it"
    );
    // the switch once, at full strength; the page's content faded in
    let held: Vec<&Layer> = shown.layers.iter().filter(|l| l.hold != 0).collect();
    assert_eq!(held.len(), 1);
    assert!(held[0].alpha > 0.99);
    assert!(
        shown
            .layers
            .iter()
            .filter(|l| !l.steady && l.hold == 0)
            .all(|l| l.alpha < 0.999)
    );
    let (own, shown) = frame(&home, &mut view, at + Duration::from_secs(5));
    assert_eq!(own, shown, "the turn over");
}

/// Settings open on the row of `key`, in its rows.
fn settings_on(h: &mut Home, key: &str) {
    for k in [Key::Up, Key::Right, Key::Right, Key::Right, Key::Select] {
        h.key(k, false, NOW);
    }
    let place = crate::settings::words::place(key).0;
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == place)
        .expect("its section");
    h.settings.pane = crate::settings::Pane::Rows;
    let live = h.frost_now();
    h.settings.row = h
        .settings
        .rows(live)
        .iter()
        .position(|r| r.id == crate::settings::RowId::Setting(key.to_string()))
        .expect("its row");
}

#[test]
fn the_keyboard_is_a_glass_panel_over_the_rows_its_lens_on_the_key_focused() {
    use crate::layout::settings_pane::{LIST_W, LIST_X, PANE_Y, keyboard_at, keyboard_size};
    let f = fonts();
    let mut h = home(10);
    settings_on(&mut h, "library.tmdb_key");
    let before = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr).layers.len();
    h.key(Key::Select, false, NOW);
    let kb = h
        .settings
        .keyboard
        .as_ref()
        .map(|e| e.kb.clone())
        .expect("open");
    let v = settled(&h);
    let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
    assert_eq!(s.layers.len(), before + 1, "the keyboard over the rows");
    let l = s.layers.last().expect("the keyboard");
    let (w, hh) = keyboard_size(kb.layout.columns(), kb.layout.rows.len());
    let (x, y) = keyboard_at(kb.layout.columns(), kb.layout.rows.len(), 0.0);
    // within the rows' side of the pane and the frame
    assert!(x >= LIST_X && x + w <= LIST_X + LIST_W, "{x} {w}");
    assert!(y > PANE_Y && y + hh < VIEW_H, "{y} {hh}");
    for sh in l.shapes.iter().filter(|s| s.kind != Kind::Shadow) {
        assert!(sh.x >= x && sh.x + sh.w <= x + w + 0.5, "{sh:?}");
        assert!(sh.y >= y && sh.y + sh.h <= y + hh + 0.5, "{sh:?}");
    }
    // its glass and the lens, a key each, every key's label (and the title's, the hint's)
    let glass: Vec<&Shape> = l.shapes.iter().filter(|s| s.kind == Kind::Glass).collect();
    assert_eq!(glass.len(), 2);
    let caps = kb.caps().len();
    assert!(l.shapes.iter().filter(|s| s.kind == Kind::Fill).count() > caps);
    for g in &l.glyphs {
        assert_eq!(
            (g.x, g.y),
            (g.x.round(), g.y.round()),
            "whole pixels, so at 2160p too"
        );
    }
    // the lens glides one key right
    let lens_x = glass[1].x;
    h.key(Key::Right, false, NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let l = s.layers.last().expect("the keyboard");
    let lens = l
        .shapes
        .iter()
        .filter(|s| s.kind == Kind::Glass)
        .nth(1)
        .expect("lens");
    assert!(
        (lens.x - lens_x - 70.0).abs() < 0.5,
        "{} {}",
        lens.x,
        lens_x
    );
    // a key typed shows masked: a dot drawn, the letter only for a moment
    h.key(Key::Select, false, NOW);
    let shown = h.settings.keyboard.as_ref().map(|e| e.kb.shown());
    assert_eq!(shown.as_deref(), Some("2"));
    h.tick(NOW + crate::keyboard::REVEAL);
    let shown = h.settings.keyboard.as_ref().map(|e| e.kb.shown());
    assert_eq!(shown.as_deref(), Some("\u{2022}"));
    assert!(f.has(Face::Body, crate::keyboard::DOT), "the dot is baked");
    h.key(Key::Back, false, NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(s.layers.len(), before, "gone, nothing kept");
}

/// Home on the Search tab, "1" typed, answered with five of the library's and three of
/// TMDB's (made up), the focus on the keyboard.
fn searching() -> Home {
    use tern_api::library::{SearchEntry, SearchResults, SearchTitle, TmdbSearch};
    let mut h = home(4);
    for k in [Key::Up, Key::Left, Key::Select] {
        h.key(k, false, NOW);
    }
    if let Some(k) = Key::number(1) {
        h.key(k, false, NOW);
    }
    let mut entries: Vec<SearchEntry> = long(500, 5).into_iter().map(SearchEntry::Local).collect();
    entries.extend((0..3).map(|i| {
        SearchEntry::Remote(SearchTitle {
            kind: Shelf::Films,
            tmdb_id: 900 + i,
            title: "An invented title of some length".to_string(),
            original_title: None,
            year: Some(2020),
            overview: None,
            poster: None,
            backdrop: None,
            ratings: tern_api::library::Ratings::default(),
            tmdb_vote: None,
        })
    }));
    h.search_answered(Ok(SearchResults {
        entries,
        tmdb: TmdbSearch::Pending,
    }));
    h
}

#[test]
fn search_s_keyboard_and_results_fit_the_frame_and_the_focused_result_is_whole() {
    let f = fonts();
    let mut h = searching();
    let ([px, py, pw, ph], right) = super::search::bounds(&h.search);
    assert!(
        px >= MARGIN && py + ph < VIEW_H - BOTTOM_ROOM * 0.5,
        "{py} {ph}"
    );
    assert!(
        px + pw < super::search::RESULTS_X,
        "the results right of the panel"
    );
    assert!(right <= VIEW_W - MARGIN, "{right}");
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    // the panel's glass and the lens on a key while the keys have the focus
    let glass = |s: &Scene| s.shapes().filter(|s| s.kind == Kind::Glass).count();
    let on_keys = glass(&s);
    for l in &s.layers {
        for g in &l.glyphs {
            assert_eq!(
                (g.x, g.y),
                (g.x.round(), g.y.round()),
                "whole pixels, so 2160p too"
            );
        }
    }
    // over to the results: no lens; each result in turn whole on the frame
    for _ in 0..6 {
        h.key(Key::Right, false, NOW);
    }
    assert_eq!(h.search.at, crate::search::At::Result(0));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(glass(&s), on_keys - 1, "the lens gone from the keys");
    let mut seen = 0;
    for key in [Key::Down, Key::Down, Key::Up, Key::Up] {
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        let a = focused_art(&s).expect("the focused poster");
        assert!(
            a.x >= super::search::RESULTS_X - 20.0 && a.x + a.w <= VIEW_W,
            "{a:?}"
        );
        assert!(a.y >= 120.0 && a.y + a.h <= VIEW_H, "{a:?}");
        seen += 1;
        h.key(key, false, NOW);
    }
    assert_eq!(seen, 4);
    // TMDB's row, scrolled to: the grid moved up
    h.key(Key::Down, false, NOW);
    h.key(Key::Down, false, NOW);
    assert_eq!(h.search.at, crate::search::At::Result(5));
    assert!(h.list_scroll(crate::scrollbar::ListId::Search) > 0.0);
}

/// Every text a scene of `h` draws.
fn said(h: &Home, f: &Fonts) -> Vec<String> {
    SAID.with(|s| s.borrow_mut().clear());
    let _ = scene(h, &settled(h), f, NOW, Transfer::Sdr);
    SAID.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

#[test]
fn media_sources_show_their_states_and_a_password_is_never_drawn() {
    use crate::settings::Nav;
    use tern_api::fake::FakeSources;
    let f = fonts();
    let mut h = home(4);
    let mut fake = FakeSources::new();
    h.overlay = Some(crate::home::Overlay::Settings);
    h.settings.open();
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == crate::sources::SECTION)
        .expect("the section");
    let (_, asked) = h.tick(NOW);
    for a in asked {
        if let crate::home::Action::Sources(q) = a {
            for e in fake.request(&q) {
                h.on_sources(e, NOW);
            }
        }
    }
    let live = h.frost_now();
    let key = |h: &mut Home, n: Nav| h.settings.key_at(n, live, NOW);
    key(&mut h, Nav::Right);
    let words = said(&h, &f);
    for want in [
        "Media sources",
        "films \u{b7} NFS nas.example.test /srv/films",
        "Mounted",
        "Waiting for first use",
        "Offline",
        "Invalid",
        "from the image",
        "Add a source",
    ] {
        assert!(words.iter().any(|w| w == want), "{want} drawn");
    }
    // shows' editor, its password typed: dots only, then "Set"
    key(&mut h, Nav::Down);
    key(&mut h, Nav::Ok);
    for _ in 0..4 {
        key(&mut h, Nav::Down);
    }
    key(&mut h, Nav::Ok);
    let secret = "Hunter2Zebra";
    for c in secret.chars() {
        key(&mut h, Nav::Char(c));
    }
    let words = said(&h, &f);
    assert!(
        words.iter().any(|w| w == "shows: Password"),
        "the keyboard's title"
    );
    assert!(
        words
            .iter()
            .all(|w| !w.contains(secret) && !w.contains("Hunter"))
    );
    let kb = h.settings.sources.keyboard().map(|k| k.layout.rows.len());
    for _ in 0..kb.unwrap_or(0) {
        key(&mut h, Nav::Down);
    }
    while !h.settings.sources.keyboard().is_some_and(|k| {
        k.caps()
            .iter()
            .any(|c| c.focused && c.cap == crate::keyboard::Cap::Done)
    }) {
        key(&mut h, Nav::Right);
    }
    key(&mut h, Nav::Ok);
    let words = said(&h, &f);
    assert!(words.iter().any(|w| w == "Set"));
    assert!(words.iter().all(|w| !w.contains(secret)));
    // the longest editor (an SMB source with a password: nine rows) fits in the pane
    let ed = h.settings.sources.editor.as_ref().expect("the editor");
    assert_eq!(ed.fields().len(), 9);
    let (x, y, height) = settings_pane::editor_at(9, 0.0);
    assert!(y >= settings_pane::PANE_Y && y + height <= settings_pane::PANE_Y + 880.0);
    assert!(x >= settings_pane::LIST_X - 1.0);
}

/// The glass shapes of the switch's layer (the one held through a change of half): its
/// capsule, the widest.
fn switch_glass(s: &Scene) -> Shape {
    let l = s.layers.iter().find(|l| l.hold != 0).expect("the switch");
    l.shapes
        .iter()
        .filter(|x| x.kind == Kind::Glass)
        .max_by(|a, b| a.w.total_cmp(&b.w))
        .cloned()
        .expect("its capsule")
}

/// The quad-bar's glass in `s`: the bar's (steady) glass at the left margin.
fn quad_glass(s: &Scene) -> Shape {
    s.layers
        .iter()
        .filter(|l| l.steady)
        .flat_map(|l| &l.shapes)
        .find(|x| x.kind == Kind::Glass && x.x == MARGIN)
        .cloned()
        .expect("the quad-bar's glass")
}

#[test]
fn explore_s_switch_is_centred_on_the_quad_bar_at_rest_and_stays_as_the_bar_opens() {
    let f = fonts();
    let mut h = home(10);
    for k in [Key::Up, Key::Right, Key::Right] {
        h.key(k, false, NOW);
    }
    // the bar focused on Explore: its item opened with its word, the glass wider
    let open = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    // Down: the switch focused, the bar at rest (icons only)
    h.key(Key::Down, false, NOW);
    assert_eq!(h.focus, Focus::Explore(crate::home::ExploreAt::Switch));
    let rest = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let mid = |s: &Shape| s.x + s.w * 0.5;
    let (qx, qw) = quad_rest();
    let bar = quad_glass(&rest);
    assert!((bar.w - qw).abs() < 0.01, "at rest: {} {}", bar.w, qw);
    assert!(quad_glass(&open).w > qw + 20.0, "opened with a word");
    let switch = switch_glass(&rest);
    for scale in [1.0, 2.0] {
        // at 1080p, and at 2160p (every 1080p pixel two)
        assert!(
            ((mid(&switch) - mid(&bar)) * scale).abs() < 0.01,
            "{} {}",
            mid(&switch),
            mid(&bar)
        );
        assert!(((mid(&switch) - (qx + qw * 0.5)) * scale).abs() < 0.01);
    }
    // it doesn't move with the bar
    let was = switch_glass(&open);
    assert_eq!((was.x, was.w), (switch.x, switch.w));
}

#[test]
fn a_title_not_in_the_library_draws_request_its_state_and_its_line_inside_the_frame() {
    use tern_api::library::{ExploreItem, Ratings, RequestError, RequestOutcome};
    let f = fonts();
    let mut h = home(4);
    let film = ExploreItem {
        kind: Shelf::Films,
        tmdb_id: 910_001,
        title: "Explored 910001".to_string(),
        year: Some(2026),
        overview: Some("A made-up title whose overview runs long enough to wrap. ".repeat(6)),
        poster: None,
        backdrop: None,
        ratings: Ratings::default(),
        rank: 1,
        in_library: None,
    };
    h.explore_detail = Some(crate::explore::ExploreDetail::open(film));
    h.tick(NOW);
    h.arr_title_state(
        Shelf::Films,
        910_001,
        Ok(tern_api::library::TitleState::NotThere),
        Vec::new(),
        NOW,
    );
    let has = |h: &Home, want: &str| said(h, &f).iter().any(|w| w == want);
    assert!(has(&h, "Request"));
    assert!(has(&h, "Not in your library"));
    assert!(has(&h, "Asks Radarr to add this film"));
    // the words and the button whole inside the frame, so at 2160p too (scaled)
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let low = s
        .layers
        .iter()
        .flat_map(|l| l.glyphs.iter().map(|g| g.y + g.h))
        .fold(0.0, f32::max);
    assert!(low < VIEW_H - 24.0, "{low}");
    // OK: Requesting…, then each answer
    let asked = h.key(Key::Select, false, NOW);
    assert_eq!(
        asked,
        vec![crate::home::Action::RequestTitle(Shelf::Films, 910_001)]
    );
    assert!(has(&h, "Requesting\u{2026}"));
    assert!(
        h.key(Key::Select, false, NOW).is_empty(),
        "inactive meanwhile"
    );
    assert!(h.title_requested(
        Shelf::Films,
        910_001,
        Err(RequestError::Refused("Root folder is missing".into()))
    ));
    assert!(has(&h, "Radarr said: Root folder is missing"));
    assert!(has(&h, "Request"));
    h.key(Key::Select, false, NOW);
    assert!(h.title_requested(Shelf::Films, 910_001, Ok(RequestOutcome::Added)));
    assert!(has(&h, "Requested"));
    assert!(has(
        &h,
        "Added to Radarr: it shows in your library once its files are found"
    ));
}

#[test]
fn settings_requests_shows_both_instances_and_a_key_is_never_drawn() {
    use crate::settings::{Nav, RowId};
    let f = fonts();
    let mut h = home(4);
    h.overlay = Some(crate::home::Overlay::Settings);
    h.settings.open();
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == crate::requests::SECTION)
        .expect("the section");
    let live = h.frost_now();
    let key = |h: &mut Home, n: Nav| h.settings.key_at(n, live, NOW);
    key(&mut h, Nav::Right);
    let words = said(&h, &f);
    for want in [
        "Radarr and Sonarr",
        "Radarr (films)",
        "Sonarr (shows)",
        "Address",
        "Status",
        "Checking\u{2026}",
        "API key",
        "Not set",
        "Quality profile",
        "Root folder",
        "The instance's default",
        "Search when added",
        "Off",
        "Where Radarr runs on your network: http://address:port (7878 unless changed); empty: off",
    ] {
        assert!(words.iter().any(|w| w == want), "{want} drawn: {words:?}");
    }
    // the rows in order, a status under each URL
    let ids: Vec<RowId> = h
        .settings
        .rows(live)
        .into_iter()
        .filter(|r| r.focusable())
        .map(|r| r.id)
        .collect();
    let s = |k: &str| RowId::Setting(k.to_string());
    assert_eq!(
        ids,
        vec![
            s("radarr.url"),
            RowId::ArrState(crate::requests::Arr::Radarr),
            s("radarr.api_key"),
            s("radarr.quality_profile"),
            s("radarr.root_folder"),
            s("radarr.search_on_add"),
            s("sonarr.url"),
            RowId::ArrState(crate::requests::Arr::Sonarr),
            s("sonarr.api_key"),
            s("sonarr.quality_profile"),
            s("sonarr.root_folder"),
            s("sonarr.search_on_add"),
        ]
    );
    // the URL opens the URL keyboard with http:// typed
    key(&mut h, Nav::Ok);
    let kb = h.settings.typing().expect("the keyboard");
    assert_eq!(kb.title, "Radarr Address");
    assert_eq!(kb.kb.text(), "http://");
    assert_eq!(kb.kb.layout, crate::keyboard::URL);
    key(&mut h, Nav::Back);
    // Radarr's key typed: dots and at most its last character, never the key
    key(&mut h, Nav::Down);
    key(&mut h, Nav::Down);
    key(&mut h, Nav::Ok);
    let secret = "abc123def456abc123def456";
    for c in secret.chars() {
        key(&mut h, Nav::Char(c));
    }
    let words = said(&h, &f);
    assert!(words.iter().any(|w| w == "Radarr API key"), "{words:?}");
    assert!(
        words
            .iter()
            .all(|w| !w.contains("abc123") && !w.contains("def456"))
    );
    assert!(h.settings.typing().is_some_and(|t| t.kb.mask));
}

#[test]
fn terns_entrys_dialog_says_what_it_adds_and_fits_its_panel() {
    use crate::requests::{Arr, Statuses};
    use crate::settings::{Nav, RowId};
    use tern_api::library::{ArrApp, ArrState, HookFailure, HookState};
    let f = fonts();
    let mut h = home(4);
    h.overlay = Some(crate::home::Overlay::Settings);
    h.settings.open();
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == crate::requests::SECTION)
        .expect("the section");
    h.arr_status(Some(Statuses {
        radarr: ArrState::Connected {
            version: "5.14.0.1".into(),
        },
        sonarr: ArrState::Unreachable,
        radarr_hook: Some(HookState::NotInstalled),
        sonarr_hook: None,
    }));
    let live = h.frost_now();
    let key = |h: &mut Home, n: Nav| h.settings.key_at(n, live, NOW);
    key(&mut h, Nav::Right);
    let at = h
        .settings
        .rows(live)
        .iter()
        .position(|r| r.id == RowId::Hook(Arr::Radarr))
        .expect("the entry's row");
    h.settings.row = at;
    let words = said(&h, &f);
    assert!(
        words
            .iter()
            .any(|w| w == "Tell Tern about new and deleted files")
    );
    assert!(words.iter().any(|w| w == "Not set up"));
    let out = key(&mut h, Nav::Ok);
    assert_eq!(
        out.hook,
        Some((Arr::Radarr, crate::requests::HookAsk::Preview))
    );
    assert!(h.hook_preview(
        ArrApp::Radarr,
        Ok(tern_api::library::fake::hook_preview(false))
    ));
    let words = said(&h, &f);
    for want in [
        "Add Tern's entry to Radarr?",
        "Tern changes nothing else in Radarr.",
        "Cancel",
        "Add",
        crate::settings::HOOK_NOTE,
    ] {
        assert!(words.iter().any(|w| w == want), "{want} drawn: {words:?}");
    }
    // every glyph of the dialog inside its panel, the panel inside the pane
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let d = h.settings.hook.as_ref().expect("the dialog");
    let (body, body_h) = super::settings_pane::hook_body(&f, d, 1000.0 - 2.0 * 30.0 - 16.0);
    assert!(body.len() >= 5);
    let (x, y, ph) = super::settings_pane::hook_at(body_h, d.buttons().len(), 0.0);
    assert!(y >= super::settings_pane::PANE_Y && y + ph <= super::settings_pane::PANE_Y + 880.0);
    let layer = s.layers.last().expect("the dialog's layer");
    for g in &layer.glyphs {
        assert!(g.x >= x && g.x + g.w <= x + 1000.0, "{g:?}");
        assert!(g.y >= y && g.y + g.h <= y + ph, "{g:?}");
    }
    // Add, then a failure said in plain words
    key(&mut h, Nav::Down);
    let out = key(&mut h, Nav::Ok);
    assert_eq!(
        out.hook,
        Some((Arr::Radarr, crate::requests::HookAsk::Install))
    );
    assert!(h.hook_done(
        ArrApp::Radarr,
        tern_api::library::HookAction::Install,
        Err(HookFailure::NameTaken)
    ));
    let words = said(&h, &f);
    assert!(
        words
            .iter()
            .any(|w| w.starts_with("Radarr already has an entry")),
        "{words:?}"
    );
    assert!(words.iter().any(|w| w == "Close"));
    key(&mut h, Nav::Ok);
    assert!(h.settings.hook.is_none());
    assert_eq!(h.settings.row, at, "back on the entry's row");
}

/// Home with the wizard open on the phone's screen, its session open with the fake's code
/// and two sections saved.
fn wizard_on_phone() -> Home {
    use tern_api::setup::{CheckFailure, Section, SectionResult, SetupEvent, SetupRequest};
    let mut h = home(4);
    h.open_wizard(false);
    h.key(Key::Select, false, NOW);
    let asked = h.key(Key::Select, false, NOW);
    let Some(crate::home::Action::Setup(SetupRequest::Start { id })) = asked.first().cloned()
    else {
        panic!("a session asked: {asked:?}");
    };
    let session = tern_api::setup::SetupSession {
        url: tern_api::setup::fake::FAKE_URL.to_string(),
        code: tern_api::setup::fake::FAKE_CODE.to_string(),
        qr: tern_api::setup::fake::fake_qr(),
        expires_in: Duration::from_secs(600),
    };
    h.on_setup(&SetupEvent::Started { id, session }, NOW);
    for (section, result) in [
        (Section::Tmdb, SectionResult::Saved),
        (
            Section::Radarr,
            SectionResult::CheckFailed(CheckFailure::Unreachable),
        ),
    ] {
        h.on_setup(&SetupEvent::Section { section, result }, NOW);
    }
    h
}

#[test]
fn the_qr_code_is_drawn_crisp_dark_on_white_with_its_quiet_zone_in_few_quads() {
    use tern_api::setup::QUIET_ZONE;
    let qr = tern_api::setup::fake::fake_qr();
    let (shapes, side) = super::wizard::qr_shapes(&qr, 100.0, 200.0, super::wizard::QR_MAX);
    let m = super::wizard::module_px(qr.size, super::wizard::QR_MAX);
    assert_eq!(m, m.round(), "whole pixels a module");
    assert!(m >= 10.0, "large enough to scan from a sofa: {m}");
    assert_eq!(side, (usize::from(qr.size) + 2 * QUIET_ZONE) as f32 * m);
    assert!(side <= super::wizard::QR_MAX);
    // the white square first, then only dark runs: each module covered as the matrix says
    assert_eq!(shapes[0].color, [1.0; 4]);
    let n = usize::from(qr.size);
    let mut grid = vec![false; n * n];
    for s in &shapes[1..] {
        assert_eq!(s.color, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(s.radius, 0.0);
        assert_eq!((s.x, s.y, s.w, s.h), (s.x.round(), s.y.round(), s.w, m));
        let col = ((s.x - 100.0) / m) as usize - QUIET_ZONE;
        let row = ((s.y - 200.0) / m) as usize - QUIET_ZONE;
        for c in col..col + (s.w / m) as usize {
            assert!(!grid[row * n + c], "drawn once");
            grid[row * n + c] = true;
        }
    }
    for y in 0..n {
        for x in 0..n {
            assert_eq!(grid[y * n + x], qr.dark(x, y), "module {x},{y}");
        }
    }
    assert!(shapes.len() < 400, "runs, not modules: {}", shapes.len());
}

#[test]
fn the_wizard_s_phone_screen_says_the_address_code_time_and_saves() {
    let f = fonts();
    let h = wizard_on_phone();
    let words = said(&h, &f);
    for w in [
        "Set up from your phone",
        tern_api::setup::fake::FAKE_URL,
        "482 916",
        "10:00 left",
        "Saved and checked",
        "Saved, but Radarr doesn't answer",
        "Done",
        "Continue on the TV",
    ] {
        assert!(words.iter().any(|s| s == w), "{w}: {words:?}");
    }
    // Home's bar and rows fade out under it; the QR code's quads lie in one layer
    let v = settled(&h);
    let scene = scene(&h, &v, &f, NOW, Transfer::Sdr);
    let qr = scene
        .layers
        .iter()
        .find(|l| {
            l.shapes
                .iter()
                .filter(|s| s.color == [0.0, 0.0, 0.0, 1.0])
                .count()
                > 50
        })
        .expect("the code's layer");
    assert!(
        qr.shapes.iter().all(|s| s.kind == Kind::Fill),
        "no glass in it"
    );
}

#[test]
fn wireguard_s_words_are_whole_on_the_rows_and_on_the_phone_s_screen() {
    use tern_api::setup::{
        Section, SectionRefusal, SectionResult, SetupEvent, SetupId, WireGuardConfig,
        WireGuardError, WireGuardProblem, WireGuardState, WireGuardStatus, WireGuardTrouble,
    };
    let f = fonts();
    // every reason a config isn't kept, on the phone's screen: nothing cut
    let mut h = wizard_on_phone();
    for p in WireGuardProblem::ALL {
        let result = SectionResult::Refused(SectionRefusal::WireGuard(WireGuardError::Refused(p)));
        let words = crate::wizard::section_words(Section::WireGuard, Some(&result)).1;
        let section = Section::WireGuard;
        h.on_setup(&SetupEvent::Section { section, result }, NOW);
        assert!(said(&h, &f).contains(&words), "{words}");
    }
    // the line under its row, on one line in the larger type
    let room = crate::layout::settings_pane::LINE_W;
    assert!(f.measure(Face::Body, crate::wireguard::ADD_NOTE) <= room);
    // Settings: why it isn't connected and the lines not used, whole
    let mut h = home(4);
    h.overlay = Some(crate::home::Overlay::Settings);
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == crate::wireguard::SECTION)
        .expect("the section");
    let mut show = |s: WireGuardStatus, id: u64| {
        h.on_wireguard(SetupId(id), &Ok(s), NOW);
        let words = said(&h, &f);
        let v = &h.settings.wireguard;
        for line in v.warnings().into_iter().chain(v.ignored()) {
            assert!(words.contains(&line), "{line}: {words:?}");
        }
        assert!(words.iter().any(|w| w == v.state().0), "{words:?}");
        v.warnings().len()
    };
    let failed = WireGuardStatus {
        config: WireGuardConfig::Ok,
        enabled: true,
        state: WireGuardState::Failed,
        trouble: None,
        endpoint: Some("[2001:db8::1]:51820".to_string()),
        handshake: None,
        ignored: [
            "PreUp",
            "PostUp",
            "PreDown",
            "PostDown",
            "SaveConfig",
            "Table",
            "FwMark",
        ]
        .map(str::to_string)
        .to_vec(),
    };
    assert_eq!(show(failed.clone(), 1), 1);
    for (i, t) in [
        WireGuardTrouble::NoNetwork,
        WireGuardTrouble::EndpointLookup,
        WireGuardTrouble::NoHandshake,
        WireGuardTrouble::Internal,
    ]
    .into_iter()
    .enumerate()
    {
        let trouble = Some(t);
        assert_eq!(
            show(
                WireGuardStatus {
                    trouble,
                    ..failed.clone()
                },
                10 + i as u64
            ),
            1
        );
    }
    for (i, p) in WireGuardProblem::ALL.into_iter().enumerate() {
        let config = WireGuardConfig::Invalid(p);
        assert_eq!(
            show(
                WireGuardStatus {
                    config,
                    ..failed.clone()
                },
                20 + i as u64
            ),
            2
        );
    }
}

#[test]
fn the_wizard_never_draws_a_password_and_the_summary_warns_while_the_default_stands() {
    use tern_api::input::Key as K;
    use tern_api::setup::{SetupEvent, SetupId, SshPassword, SshSharing, SshStatus};
    let f = fonts();
    let mut h = home(4);
    h.open_wizard(false);
    if let Some(w) = h.wizard.as_mut() {
        w.step = crate::wizard::Step::SshChange;
    }
    h.key(K::Select, false, NOW);
    for d in [1, 2, 3, 4, 5, 6, 7, 8] {
        if let Some(k) = K::number(d) {
            h.key(k, false, NOW);
        }
    }
    let words = said(&h, &f);
    assert!(!words.iter().any(|w| w.contains("1234")), "{words:?}");
    assert!(
        words.iter().any(|w| w == "\u{2022}".repeat(8).as_str()),
        "dots only"
    );
    assert!(
        words
            .iter()
            .any(|w| w == "New SSH password (at least 8 characters)")
    );
    // the summary with SSH on and the image's password
    if let Some(w) = h.wizard.as_mut() {
        w.step = crate::wizard::Step::Summary;
    }
    h.on_setup(
        &SetupEvent::Ssh {
            id: SetupId(77),
            status: Ok(SshStatus {
                on: true,
                password: SshPassword::Default,
                sharing: SshSharing::Ready,
            }),
        },
        NOW,
    );
    let words = said(&h, &f);
    assert!(
        words.iter().any(|w| w.contains("Anyone on your network")),
        "{words:?}"
    );
    assert!(
        words
            .iter()
            .any(|w| w == "On, with Tern's default password")
    );
}

/// The hero's cluster's layer, held through the change to its film's screen.
fn held(s: &Scene) -> Layer {
    let mut it = s.layers.iter().filter(|l| l.hold == HERO_HOLD);
    let l = it.next().cloned().expect("the hero's cluster");
    assert!(it.next().is_none(), "one");
    l
}

/// Whether `x` is a button's glass: as tall as one, at rest, grown or between.
fn is_button(x: &Shape) -> bool {
    x.kind == Kind::Glass
        && x.h > BUTTON_H - 0.5
        && x.h < BUTTON_H * (1.0 + super::BUTTON_GROW) + 0.5
}

/// The second button's glass (Details or Options) in `l`: the rightmost of the button
/// row's capsules (as tall as a button, grown or not).
fn second_button(l: &Layer) -> Shape {
    *l.shapes
        .iter()
        .filter(|x| is_button(x))
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .expect("two buttons")
}

/// Home with its hero's Details focused, and the film's screen it opens.
fn hero_and_screen() -> (Home, Home) {
    let at_details = || {
        // films with all the hero shows: facts, genres, a long overview
        let mut films = long(5000, 10);
        for i in &mut films {
            i.details = Some(Box::new(tern_api::library::Details {
                title: "A rather long stand-in title".to_string(),
                year: Some(2024),
                overview: Some("A made-up overview that runs over more than two lines. ".repeat(6)),
                runtime: Some(Duration::from_secs(118 * 60)),
                genres: vec!["Drama".into(), "Mystery".into(), "Romance".into()],
                certification: Some("12".into()),
                ..tern_api::library::Details::default()
            }));
        }
        let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
        stock(&mut h, Shelf::Films, Vec::new(), films, None);
        h.key(Key::Right, false, NOW);
        assert_eq!(h.focus, Focus::Hero(crate::home::HeroButton::Details));
        h
    };
    let card = at_details();
    let mut h = at_details();
    assert_eq!(card.hero().map(|i| i.id), h.hero().map(|i| i.id));
    h.key(Key::Select, false, NOW);
    let d = h.detail.as_ref().expect("the film's screen");
    assert!(d.from_hero);
    assert_eq!(d.button, crate::detail::Button::Options, "the focus kept");
    (card, h)
}

#[test]
fn the_film_s_screen_starts_as_the_hero_s_card_and_rests_in_two_halves() {
    let f = fonts();
    let (card, screen) = hero_and_screen();
    let a = held(&scene(&card, &settled(&card), &f, NOW, Transfer::Sdr));
    // the screen as it comes (its morph at its start)
    let mut v = settled(&card);
    v.step(NOW);
    v.sync(&screen, NOW);
    assert_eq!(v.morphing(Morph::ToDetail), 0.0);
    let start = scene(&screen, &v, &f, NOW, Transfer::Sdr);
    let b = held(&start);
    let row = HERO_BUTTONS + ROWS_PEEK;
    let (sa, sb) = (second_button(&a), second_button(&b));
    // the second button starts where it was, the same size: Details
    assert_eq!(
        (sa.x, sa.y, sa.w, sa.h),
        (sb.x, sb.y, sb.w, sb.h),
        "Details' capsule"
    );
    // as it comes, everything else alike, to the pixel: the logo or title, the facts and
    // ratings, the overview's lines and breaks, Play's capsule and word
    let ours = |l: &Layer| -> (Vec<Shape>, Vec<GlyphQuad>) {
        let shapes = l
            .shapes
            .iter()
            .filter(|x| x.opacity > 0.0 && x.x < sa.x - 30.0)
            .copied()
            .collect();
        let glyphs = l
            .glyphs
            .iter()
            .filter(|g| g.y < row || g.x < sa.x)
            .copied()
            .collect();
        (shapes, glyphs)
    };
    let (ka, ga) = ours(&a);
    let (kb, gb) = ours(&b);
    assert!(ga.len() > 150, "the words: {}", ga.len());
    assert_eq!(ka, kb);
    assert_eq!(ga, gb);
    // the pane not drawn yet: it would be below the frame
    assert!(pane(&start).is_none());
    // at rest, at 1080p and at 2160p (each place twice its 1080p one)
    let rest = scene(&screen, &settled(&screen), &f, NOW, Transfer::Sdr);
    halves(&rest, 1.0);
    halves(&rest, 2.0);
    // the cluster's words are the card's, higher by as much as the logo's box went up
    let l = held(&rest);
    let up = LOGO[1] + ROWS_PEEK - super::detail::TOP;
    let logo = |l: &Layer| -> Vec<f32> {
        l.shapes
            .iter()
            .filter(|x| x.pic.is_some() && x.opacity > 0.0)
            .map(|x| x.y)
            .collect()
    };
    for (x, y) in logo(&a).iter().zip(&logo(&l)) {
        assert!((x - up - y).abs() < 0.01, "{x} {y}");
    }
}

/// A film's screen at rest in `s`, at `scale` times 1080p: its cluster (logo or title,
/// facts, overview, Play and Options) whole in the top half, under the safe area; its pane
/// exactly the bottom half within the margins; nothing over the other, nothing off the
/// frame.
fn halves(s: &Scene, scale: f32) {
    use super::detail::{HALF, PANEL_FOOT, TOP};
    let (w, h) = (VIEW_W * scale, VIEW_H * scale);
    let l = cluster(s);
    let top_half = l
        .glyphs
        .iter()
        .filter(|g| g.color[3] > 0.0)
        .map(|g| (g.x, g.y, g.w, g.h))
        .chain(
            l.shapes
                .iter()
                .filter(|x| x.kind == Kind::Glass || x.pic.is_some())
                .filter(|x| x.opacity > 0.0)
                .map(|x| (x.x, x.y, x.w, x.h)),
        );
    let mut foot: f32 = 0.0;
    for (x, y, gw, gh) in top_half {
        let (x, y, gw, gh) = (x * scale, y * scale, gw * scale, gh * scale);
        assert!(y >= TOP * scale - 1.0, "{y}");
        assert!(x >= 0.0 && x + gw <= w, "{x}");
        foot = foot.max(y + gh);
    }
    let b = second_button(&l);
    // Options in the top half, its capsule whole
    assert!((b.y + b.h) * scale <= HALF * scale, "{}", b.y + b.h);
    let ([px, py, pw, ph], alpha) = pane(s).expect("the pane");
    assert_eq!(alpha, 1.0);
    assert_eq!(
        [px, py, pw, ph].map(|v| v * scale),
        [MARGIN, HALF, VIEW_W - 2.0 * MARGIN, PANEL_FOOT - HALF].map(|v| v * scale)
    );
    assert_eq!(HALF * 2.0, VIEW_H);
    assert!(
        foot <= py * scale,
        "the cluster over the pane: {foot} {}",
        py * scale
    );
    assert!((py + ph) * scale <= h);
    // the pane's words inside it; every word on whole pixels, inside the frame
    let words = s
        .layers
        .iter()
        .find(|l| {
            l.rises
                && l.shapes
                    .iter()
                    .any(|x| x.kind == Kind::Glass && x.w > 1000.0)
        })
        .map(|l| l.glyphs.clone())
        .unwrap_or_default();
    assert!(words.len() > 50, "{}", words.len());
    for g in &words {
        assert!(g.y >= py && g.y + g.h <= py + ph, "{} {}", g.y, py + ph);
        assert!(g.x >= px && g.x + g.w <= px + pw, "{}", g.x);
    }
    for g in s.layers.iter().flat_map(|l| &l.glyphs) {
        assert_eq!(g.y, g.y.round());
        assert!(g.x * scale >= 0.0 && (g.x + g.w) * scale <= w);
        assert!(g.y * scale >= 0.0 && (g.y + g.h) * scale <= h);
    }
}

#[test]
fn details_morphs_into_options_over_the_change_and_back() {
    let f = fonts();
    let (card, mut h) = hero_and_screen();
    let mut v = settled(&card);
    v.step(NOW);
    let shown = scene(&card, &v, &f, NOW, Transfer::Sdr);
    v.sync(&h, NOW);
    assert_eq!(v.morph_way, Some(Morph::ToDetail));
    assert!(v.leaving());
    v.leave(Some(shown));
    let grow = 1.0 + super::BUTTON_GROW;
    let wide = |w: &str| 30.0 + f.measure(Face::Label, w) + 30.0;
    let (wd, wo) = (wide(DETAILS), wide(OPTIONS));
    let mut was = wd;
    let mut mid = 0;
    for ms in [0u64, 30, 60, 90, 120, 160, 220, 300, 2000] {
        let t = NOW + Duration::from_millis(ms);
        v.step(t);
        let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
        // held: the hero's shown once, at full opacity, from the first frame on
        let l = held(&s);
        assert_eq!(l.alpha, 1.0);
        let w = second_button(&l).w / grow;
        let p = v.morphing(Morph::ToDetail);
        assert!((w - (wd + (wo - wd) * p)).abs() < 0.01, "{ms} ms: {w}");
        // the width moves one way only, eased
        assert!((w - was) * (wo - wd) >= -0.001, "{ms} ms: {was} then {w}");
        was = w;
        if p > 0.2 && p < 0.8 {
            mid += 1;
            // the shared letters (t, i, s) slide; nothing is drawn twice at full ink
            assert!(!l.glyphs.is_empty());
        }
    }
    assert!(mid >= 2, "frames part way: {mid}");
    assert!((was - wo).abs() < 0.01, "Options at the end");
    // Back: Options becomes Details again, the card's cluster held
    let t = NOW + Duration::from_secs(3);
    v.step(t);
    let shown = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
    h.key(Key::Back, false, t);
    assert!(h.detail.is_none());
    assert_eq!(h.focus, Focus::Hero(crate::home::HeroButton::Details));
    v.sync(&h, t);
    assert_eq!(v.morph_way, Some(Morph::ToHero));
    v.leave(Some(shown));
    v.step(t + Duration::from_millis(60));
    let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
    let w = second_button(&held(&s)).w / grow;
    assert!(
        w > wd.min(wo) + 0.01 && w < wd.max(wo) - 0.01,
        "part way: {w}"
    );
    v.step(t + Duration::from_secs(3));
    let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
    assert!((second_button(&held(&s)).w / grow - wd).abs() < 0.01);
}

#[test]
fn a_film_s_screen_opened_from_a_tile_holds_nothing_of_the_hero() {
    let f = fonts();
    let mut h = home(10);
    h.key(Key::Down, false, NOW);
    h.key(Key::Down, false, NOW);
    h.key(Key::Select, false, NOW);
    if let Some(d) = h.detail.as_ref() {
        assert!(!d.from_hero);
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        assert!(s.layers.iter().all(|l| l.hold != HERO_HOLD));
    }
}

#[test]
fn kept_letters_pair_the_shared_letters_in_order() {
    let c = |s: &str| s.chars().collect::<Vec<char>>();
    // D e t a i l s / O p t i o n s: t, i, s
    assert_eq!(
        kept_letters(&c(DETAILS), &c(OPTIONS)),
        vec![(2, 2), (4, 3), (6, 6)]
    );
    assert!(kept_letters(&c("abc"), &c("xyz")).is_empty());
}

#[test]
fn the_player_s_panel_holds_its_rows_with_no_empty_band() {
    use super::player::Panel;
    for line in [false, true] {
        let at = Panel::of(line);
        // the controls end the panel's padding above its foot, as the times start below its
        // top; nothing else in it
        let foot = at.y + at.h;
        let controls_end = at.controls_y + 64.0;
        assert!((foot - controls_end - 20.0).abs() < 0.01, "{line}");
        assert!(at.bar_y - at.times_at <= 16.0 && at.controls_y - (at.bar_y + 10.0) <= 20.0);
        // 174 high (224 with an episode's line), down from 210 (260)
        let want = if line { 224.0 } else { 174.0 };
        assert!((at.h - want).abs() < 0.01, "{line}: {}", at.h);
    }
}

/// A glyph's place: x and y in hundredths of a pixel, and which glyph.
type GlyphAt = (i64, i64, [u32; 4]);

/// Where everything of a scene is: each shape's kind and rectangle, each glyph's place.
fn places(s: &Scene) -> (Vec<String>, Vec<GlyphAt>) {
    let r = |v: f32| (v * 100.0).round() as i64;
    let shapes = s
        .layers
        .iter()
        .flat_map(|l| &l.shapes)
        .map(|x| format!("{:?} {} {} {} {}", x.kind, r(x.x), r(x.y), r(x.w), r(x.h)))
        .collect();
    let glyphs = s
        .layers
        .iter()
        .flat_map(|l| &l.glyphs)
        .map(|g| (r(g.x), r(g.y), g.atlas))
        .collect();
    (shapes, glyphs)
}

#[test]
fn over_video_everything_only_fades_nothing_moves_or_grows() {
    let f = fonts();
    let mut h = home(10);
    playing(&mut h);
    // past the opening's overlay: nothing over the video
    let at = NOW + Duration::from_secs(60);
    let mut v = View::new(&h);
    v.sync(&h, at);
    v.settle();
    let mut t = at;
    v.step(t);
    assert!(h.playing.as_ref().is_some_and(|p| !p.overlay_visible(at)));
    // the overlay up, the focus along the controls, the facts on, the audio list open and
    // its focus moved: each change caught part way
    let keys = [
        Key::Select,
        Key::Right,
        Key::Right,
        Key::Select,
        Key::Left,
        Key::Left,
        Key::Left,
        Key::Select,
        Key::Down,
    ];
    let mut checked = 0;
    for k in keys {
        let change = |h: &mut Home| {
            h.key(k, false, at);
        };
        checked += only_fades(&mut h, &mut v, &f, &mut t, at, &format!("{k:?}"), change);
    }
    assert!(checked > 100, "{checked}");
    assert!(h.playing.as_ref().is_some_and(|p| p.popup.is_some()));
}

/// A change at `at` of what shows over the video, caught part way: nothing is anywhere but
/// where it was or where it goes. How many shapes it saw.
fn only_fades(
    h: &mut Home,
    v: &mut View,
    f: &Fonts,
    t: &mut Duration,
    at: Duration,
    what: &str,
    change: impl FnOnce(&mut Home),
) -> usize {
    let mut checked = 0;
    let before = places(&scene(h, v, f, at, Transfer::Sdr));
    change(h);
    v.sync(h, at);
    let mut mids = Vec::new();
    for ms in [16u64, 33, 66, 120] {
        *t += Duration::from_millis(ms);
        v.step(*t);
        mids.push(places(&scene(h, v, f, at, Transfer::Sdr)));
    }
    *t += Duration::from_secs(3);
    v.step(*t);
    let after = places(&scene(h, v, f, at, Transfer::Sdr));
    for (shapes, glyphs) in mids {
        for s in &shapes {
            assert!(
                before.0.contains(s) || after.0.contains(s),
                "{what}: {s} is neither where it was nor where it goes"
            );
            checked += 1;
        }
        for g in &glyphs {
            assert!(
                before.1.contains(g) || after.1.contains(g),
                "{what}: a glyph part way at {g:?}"
            );
        }
    }
    checked
}

/// Whether anything of the page (a glyph, a tile's picture or pattern) is cut by the frame's
/// foot: a sliver of a row waiting below.
fn cut_at_the_foot(scene: &Scene) -> Option<String> {
    for l in &scene.layers {
        if let Some(g) = l
            .glyphs
            .iter()
            .find(|g| g.y < VIEW_H && g.y + g.h > VIEW_H + 0.5 && g.color[3] > 0.0)
        {
            return Some(format!("a glyph at y {}", g.y));
        }
    }
    scene
        .shapes()
        .find(|s| s.kind == Kind::Art && s.opacity > 0.0 && s.y < VIEW_H && s.y + s.h > VIEW_H)
        .map(|s| format!("a tile at y {}", s.y))
}

/// The corner's carets drawn: (x, y) of each glyph left of the rows' margin, near the foot.
fn carets(scene: &Scene) -> Vec<(f32, f32, f32)> {
    scene
        .layers
        .iter()
        .flat_map(|l| l.glyphs.iter().map(move |g| (g, l.alpha)))
        .filter(|(g, _)| g.x + g.w < MARGIN - 20.0 && g.y > VIEW_H - 160.0)
        .map(|(g, a)| (g.x, g.y, g.color[3] * a))
        .collect()
}

#[test]
fn nothing_of_a_row_waiting_below_shows_at_the_frame_s_foot() {
    use tern_api::library::{Explore, ExploreList};
    let f = fonts();
    // Movies, then TV (its Resume wide tiles): each row in turn, nothing cut at the foot
    for tab_keys in [&[][..], &[Key::Up, Key::Right][..]] {
        let mut h = home(ROW_TILES);
        for k in tab_keys {
            h.key(*k, false, NOW);
        }
        to_first_row(&mut h);
        let rows = h.shown().map_or(0, |c| c.rows.len());
        assert!(rows >= 2, "{rows}");
        for row in 0..rows {
            assert!(
                matches!(h.focus, Focus::Row { row: r, .. } if r == row),
                "{:?}",
                h.focus
            );
            let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
            assert_eq!(cut_at_the_foot(&s), None, "{:?} on {:?}", h.focus, h.tab);
            h.key(Key::Down, false, NOW);
        }
    }
    // Explore: Popular focused, Top rated waits below whole
    let mut h = home(10);
    for k in [Key::Up, Key::Right, Key::Right] {
        h.key(k, false, NOW);
    }
    let list = |from: u64| {
        Ok(Explore {
            items: (from..from + 12)
                .map(|t| tern_api::library::ExploreItem {
                    kind: Shelf::Films,
                    tmdb_id: t,
                    title: format!("Explored {t}"),
                    year: Some(2026),
                    overview: None,
                    poster: None,
                    backdrop: None,
                    ratings: tern_api::library::Ratings::default(),
                    rank: 1,
                    in_library: None,
                })
                .collect(),
            by: None,
            refreshing: false,
        })
    };
    h.explore_answered(ExploreList::Popular, list(1));
    h.explore_answered(
        ExploreList::TopRated(crate::explore::DEFAULT_WINDOW),
        list(100),
    );
    for _ in 0..3 {
        h.key(Key::Down, false, NOW);
    }
    assert!(matches!(
        h.focus,
        Focus::Explore(ExploreAt::Tile { row: 0, .. })
    ));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(cut_at_the_foot(&s), None);
    assert!(
        !said(&h, &f)
            .iter()
            .any(|t| t == crate::explore::row_title(1)),
        "Top rated's title waits unseen"
    );
    // brought up, it shows whole
    h.key(Key::Down, false, NOW);
    assert!(
        said(&h, &f)
            .iter()
            .any(|t| t == crate::explore::row_title(1))
    );
}

#[test]
fn the_corner_s_carets_say_more_above_and_below_and_stay_put_as_the_page_scrolls() {
    let f = fonts();
    let mut h = home(ROW_TILES);
    // on the bar: none
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(carets(&s).is_empty());
    to_first_row(&mut h);
    let rows = h.shown().map_or(0, |c| c.rows.len());
    let mut places = Vec::new();
    for row in 0..rows {
        assert!(matches!(h.focus, Focus::Row { row: r, .. } if r == row));
        let v = settled(&h);
        let (up, down) = more(&h);
        assert_eq!((up, down), (row > 0, row + 1 < rows), "row {row}");
        let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let c = carets(&s);
        assert_eq!(c.len(), usize::from(up) + usize::from(down), "row {row}");
        // inside the safe area at the bottom left
        for (x, y, _) in &c {
            assert!(*x >= VIEW_W * 0.015 && *y <= VIEW_H * 0.95, "{x} {y}");
        }
        places.extend(c.iter().map(|(x, y, _)| (*x, *y)));
        h.key(Key::Down, false, NOW);
    }
    // each caret at one place whatever the page's scroll: two places in all
    places.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    places.dedup();
    assert_eq!(places.len(), 2, "{places:?}");
    // they fade at the design's fade pace: Up from the second row ("Top rated") reaches its
    // chooser, still its row's; Up again hides "more above"
    let mut h = home(ROW_TILES);
    to_first_row(&mut h);
    h.key(Key::Down, false, NOW);
    h.key(Key::Up, false, NOW);
    assert_eq!(h.focus, Focus::Window);
    let mut v = settled(&h);
    v.step(NOW);
    assert!(v.more[0].value > 0.99);
    h.key(Key::Up, false, NOW);
    v.sync(&h, NOW);
    v.step(NOW + Duration::from_millis(50));
    let mid = v.more[0].value;
    assert!(mid > 0.05 && mid < 0.95, "fading: {mid}");
    // more below comes as more above goes, each on its own
    assert!(
        (v.more[1].value - (1.0 - mid)).abs() < 0.05,
        "{}",
        v.more[1].value
    );
    v.step(NOW + Duration::from_secs(1));
    assert!(v.more[0].value < 0.01 && v.more[1].value > 0.99);
}

/// Down until the focus is on the first row.
fn to_first_row(h: &mut Home) {
    for _ in 0..4 {
        if matches!(h.focus, Focus::Row { row: 0, .. }) {
            return;
        }
        h.key(Key::Down, false, NOW);
    }
    panic!("no first row: {:?}", h.focus);
}

fn arrival(requested: bool) -> tern_api::library::Arrival {
    tern_api::library::Arrival {
        kind: Shelf::Films,
        tmdb_id: 7,
        title: "A Rather Long Stand-in Title for the Notice".to_string(),
        year: Some(2024),
        episode: None,
        count: 1,
        item: tern_api::library::ItemId(1),
        requested,
    }
}

/// The glass capsules of a layer drawn with the notice's words, and where.
fn notice_glass(s: &Scene, words: &str, f: &Fonts) -> Option<[f32; 4]> {
    let w = f.measure(Face::Label, words);
    s.layers.iter().rev().find_map(|l| {
        l.shapes
            .iter()
            .find(|g| g.kind == Kind::Glass && g.h == NOTICE_H && g.w >= w)
            .map(|g| [g.x, g.y, g.w, g.h])
    })
}

#[test]
fn the_arrival_notice_sits_clear_of_the_bars_and_only_fades_never_over_the_wizard() {
    let f = fonts();
    let mut h = home(8);
    assert!(h.arrived(&arrival(true), NOW));
    // its words, as the design says them
    let words = said(&h, &f);
    assert!(words.iter().any(|t| t == "Downloaded: "), "{words:?}");
    assert!(words.iter().any(|t| t.starts_with("A Rather Long")));
    // the bars at their widest (Settings' word open, Power's): the notice left of them, a
    // glass's reach apart, in the same place whatever opens
    let mut places = Vec::new();
    for at in [Item::Movies, Item::Settings, Item::Power] {
        h.focus = Focus::Bar(at);
        let v = settled(&h);
        let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let r = notice_glass(&s, "Downloaded:", &f).expect("the notice");
        let items = bar_items(&f, &v);
        // the clock's glass at the widest time of day
        let clock = ["00:00", "18:48", "23:59", "11:11"]
            .map(|t| f.measure(Face::Label, t))
            .into_iter()
            .fold(0.0, f32::max);
        let clock_left = items[Item::Settings.index()].0 - BAR_PAD - clock - 30.0;
        assert!(r[0] + r[2] + NOTICE_GAP <= clock_left, "{r:?} {clock_left}");
        let quad_right = items[Item::Explore.index()].0 + items[Item::Explore.index()].1 + BAR_PAD;
        assert!(r[0] > quad_right + NOTICE_GAP, "{r:?}");
        assert!(r[1] >= BAR_TOP && r[1] + r[3] <= BAR_TOP + ITEM + 2.0 * BAR_PAD);
        places.push(r);
    }
    places.dedup();
    assert_eq!(places.len(), 1, "{places:?}");
    // part way in, it is where it ends: only its opacity changes
    let mut v = settled(&h);
    v.notice.snap(0.0);
    v.notice.to(1.0);
    v.step(NOW);
    v.step(NOW + Duration::from_millis(60));
    let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
    let l = s
        .layers
        .iter()
        .find(|l| {
            l.shapes
                .iter()
                .any(|g| g.kind == Kind::Glass && g.h == NOTICE_H)
        })
        .expect("fading in");
    assert!(l.alpha > 0.0 && l.alpha < 1.0, "{}", l.alpha);
    assert_eq!(notice_glass(&s, "Downloaded:", &f), Some(places[0]));
    // it takes no key: Down from the bar goes on as ever
    h.focus = Focus::Bar(Item::Movies);
    h.key(Key::Down, false, NOW);
    assert!(matches!(h.focus, Focus::Hero(_)));
    // over the video: at the top right inside the margin, clear of the logo and the panel
    let mut h = home(8);
    playing(&mut h);
    h.arrived(&arrival(false), NOW);
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    let r = notice_glass(&s, "Added:", &f).expect("over the video");
    assert!((r[0] + r[2] - (VIEW_W - MARGIN)).abs() < 0.5, "{r:?}");
    let [lx, ly, lw, lh] = player::LOGO_BOX;
    assert!(r[0] > lx + lw || r[1] > ly + lh, "{r:?}");
    assert!(r[1] + r[3] < VIEW_H * 0.5);
    // never over the wizard: it waits
    let mut h = wizard_on_phone();
    assert!(!h.arrived(&arrival(false), NOW));
    assert!(h.notices.shown().is_none());
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert_eq!(notice_glass(&s, "Added:", &f), None);
}

/// A film from the hero's Details (its overview `plot`), its file read.
fn film_screen(plot: &str) -> Home {
    let (_, mut h) = hero_and_screen();
    if let Some(d) = h.detail.as_mut() {
        if let Some(details) = d.item.details.as_mut() {
            details.overview = Some(plot.to_string());
            details.directors = vec!["Petra Vale".into()];
            // a cast the core has: none of it shown, no portrait asked
            details.cast = (0..20)
                .map(|i| tern_api::library::CastMember {
                    name: format!("Person {i}"),
                    character: Some("A part".into()),
                    profile: Some(PictureId(500 + i)),
                })
                .collect();
        }
        let id = d.item.id;
        let file = tern_api::library::FileInfo {
            name: "A film.mkv".into(),
            container: "matroska,webm".into(),
            size: 4_000_000_000,
            duration: None,
            video: None,
            audio: Vec::new(),
            subtitles: Vec::new(),
        };
        assert!(h.file_answered(id, Ok(Box::new(file))));
    }
    h
}

/// The pane's glass (`[x, y, w, h]`) and its layer's opacity.
fn pane(s: &Scene) -> Option<([f32; 4], f32)> {
    s.layers.iter().find_map(|l| {
        l.shapes
            .iter()
            .find(|x| x.kind == Kind::Glass && x.w > 1000.0)
            .map(|x| ([x.x, x.y, x.w, x.h], l.alpha))
    })
}

#[test]
fn a_film_s_screen_asks_its_file_at_once() {
    let mut h = home(8);
    h.focus = Focus::Row { row: 1, col: 0 };
    let asked = h.key(Key::Select, false, NOW);
    let id = h.detail.as_ref().map(|d| d.item.id).expect("its screen");
    assert_eq!(asked, vec![crate::home::Action::AskFileInfo(id)]);
    // from the hero's Details too, the file kept as the button becomes Options
    let (_, h) = hero_and_screen();
    let d = h.detail.as_ref().expect("its screen");
    assert_eq!(d.file, Some(crate::detail::FileState::Reading));
    assert!(d.from_hero);
}

#[test]
fn a_film_s_screen_is_its_cluster_over_its_information_all_at_once_with_no_cast() {
    use super::detail::PLOT_LINES;
    let f = fonts();
    // more than the hero's
    const { assert!(PLOT_LINES > 2) };
    for plot in [
        "One line of a plot.".to_string(),
        "A plot that runs on for a good many lines. ".repeat(8),
        "A plot far too long to show whole on the page. ".repeat(60),
    ] {
        let mut h = film_screen(&plot);
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        let words = said(&h, &f);
        for w in [
            "Options",
            "The film",
            "The file",
            "Petra Vale",
            "A film.mkv",
        ] {
            assert!(words.iter().any(|t| t == w), "{w}: {words:?}");
        }
        for w in ["Cast", "Person 0"] {
            assert!(!words.iter().any(|t| t == w), "{w}");
        }
        // no portrait asked
        assert!(
            !s.layers
                .iter()
                .flat_map(|l| &l.shapes)
                .any(|x| x.pic.is_some_and(|p| p.key.picture.0 >= 500))
        );
        halves(&s, 1.0);
        // the buttons under every word of the overview
        let l = held(&s);
        let b = second_button(&l);
        let words_foot = l
            .glyphs
            .iter()
            .filter(|g| g.y < b.y && g.color[3] > 0.0)
            .map(|g| g.y + g.h)
            .fold(0.0, f32::max);
        assert!(words_foot <= b.y, "{words_foot} {}", b.y);
        // Down and Up move nothing: the same frame
        for k in [Key::Down, Key::Up] {
            h.key(k, false, NOW);
            assert_eq!(scene(&h, &settled(&h), &f, NOW, Transfer::Sdr), s);
        }
        // a plot too long for the half is cut, with more lines than the hero's
        let o = h
            .detail
            .as_ref()
            .and_then(|d| crate::library::words::overview(&d.item))
            .unwrap_or_default();
        let (lines, cut) = super::detail::plot_lines(&f, o);
        assert!(lines.len() <= PLOT_LINES);
        assert_eq!(cut, plot.len() > 2000);
        if cut {
            assert_eq!(lines.len(), PLOT_LINES);
        }
    }
}

#[test]
fn the_cluster_rises_and_the_pane_comes_up_from_below_as_details_becomes_options() {
    let f = fonts();
    let (card, _) = hero_and_screen();
    let h = film_screen(&"A plot that runs on for a good many lines. ".repeat(8));
    let mut v = settled(&card);
    v.step(NOW);
    let shown = scene(&card, &v, &f, NOW, Transfer::Sdr);
    v.sync(&h, NOW);
    v.leave(Some(shown));
    let (mut was_y, mut was_p) = (f32::MAX, f32::MAX);
    let mut mid = 0;
    for ms in [0u64, 40, 80, 120, 200, 300, 3000] {
        let t = NOW + Duration::from_millis(ms);
        v.step(t);
        let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
        let y = second_button(&held(&s)).y;
        let ([_, py, _, _], a) = pane(&s).unwrap_or(([0.0, VIEW_H + 60.0, 0.0, 0.0], 1.0));
        // both only go up, together; the pane moves, it doesn't fade
        assert!(y <= was_y + 0.01, "{ms} ms");
        assert!(py <= was_p + 0.01, "{ms} ms");
        assert_eq!(a, 1.0, "{ms} ms");
        if py < VIEW_H && py > super::detail::HALF + 1.0 {
            mid += 1;
        }
        (was_y, was_p) = (y, py);
    }
    assert!(mid >= 2, "frames part way: {mid}");
    assert_eq!(was_p, super::detail::HALF);
    // Back: the pane goes down out of the frame, the cluster down to the card's place
    let t = NOW + Duration::from_secs(5);
    let shown = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
    let mut h = h;
    h.key(Key::Back, false, t);
    v.sync(&h, t);
    assert_eq!(v.morph_way, Some(Morph::ToHero));
    v.leave(Some(shown));
    let (mut was_y, mut was_p) = (0.0, super::detail::HALF);
    for ms in [0u64, 40, 80, 120, 200, 300] {
        let t = t + Duration::from_millis(ms);
        v.step(t);
        v.sync(&h, t);
        let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
        let y = second_button(&held(&s)).y;
        assert!(y >= was_y - 0.01, "{ms} ms");
        was_y = y;
        if let Some(([_, py, _, _], a)) = pane(&s) {
            assert!(py >= was_p - 0.01, "{ms} ms");
            assert_eq!(a, 1.0);
            was_p = py;
        }
    }
    let t = t + Duration::from_secs(3);
    v.step(t);
    v.sync(&h, t);
    let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
    assert!(pane(&s).is_none_or(|p| p.0[1] >= VIEW_H), "gone");
    let row = HERO_BUTTONS + ROWS_PEEK;
    assert!((second_button(&held(&s)).y - row).abs() < 4.0);
}

/// A frame of `h` at `t` with the pictures as the front has them, the store's asks answered
/// only for the pictures in `allow` (the others kept in `pending` until they are); the
/// backdrops drawn, each with its opacity.
fn backdrop_frame(
    h: &Home,
    v: &mut View,
    f: &Fonts,
    p: &mut crate::pictures::Pictures,
    pending: &mut Vec<tern_api::Request>,
    allow: &[PictureId],
    t: Duration,
) -> Vec<(PictureId, f32)> {
    use tern_api::library::{LibraryEvent, LibraryRequest};
    let lib = tern_api::library::fake::FakeLibrary::new();
    v.sync(h, t);
    v.step(t);
    let mut s = scene_with(h, v, f, p, t, Transfer::Sdr);
    p.resolve(&mut s);
    p.pump(t);
    pending.extend(p.take_requests());
    let mut keep = Vec::new();
    for q in pending.drain(..) {
        if let tern_api::Request::Library(LibraryRequest::Picture {
            id,
            picture,
            max_width,
            max_height,
        }) = q
            && allow.contains(&picture)
        {
            let image = lib.picture(picture, max_width, max_height);
            p.on_event(&LibraryEvent::Picture { id, picture, image }, t);
        } else {
            keep.push(q);
        }
    }
    *pending = keep;
    while p.has_uploads() {
        p.upload(t, |_, _, _| Ok(0.0));
    }
    s.background
        .iter()
        .filter(|x| x.w >= VIEW_W)
        .filter_map(|x| x.pic.map(|q| (q.key.picture, x.opacity)))
        .collect()
}

#[test]
fn a_backdrop_is_held_until_the_focused_title_s_comes_and_late_ones_are_ignored() {
    let f = fonts();
    let (a, b, c) = (PictureId(12), PictureId(22), PictureId(32));
    let mut items = films(1, 4);
    for (i, id) in items.iter_mut().zip([Some(a), Some(b), Some(c), None]) {
        i.artwork = Some(Box::new(tern_api::library::Artwork {
            poster: None,
            backdrop: id,
            logo: None,
            still: None,
        }));
    }
    let ids: Vec<tern_api::library::ItemId> = items.iter().map(|i| i.id).collect();
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(&mut h, Shelf::Films, Vec::new(), items, None);
    let k = h.tab.shelf().expect("a shelf");
    let mut v = View::new(&h);
    let mut p = crate::pictures::Pictures::new();
    let mut pending = Vec::new();
    let mut t = NOW;
    let frames = |h: &Home,
                  v: &mut View,
                  p: &mut crate::pictures::Pictures,
                  pending: &mut Vec<tern_api::Request>,
                  allow: &[PictureId],
                  t: &mut Duration,
                  ms: u64| {
        let mut out = Vec::new();
        for _ in 0..ms / 16 {
            *t += Duration::from_millis(16);
            out.push(backdrop_frame(h, v, &f, p, pending, allow, *t));
        }
        out
    };
    let full =
        |fr: &[(PictureId, f32)], id: PictureId| fr.iter().any(|(x, o)| *x == id && *o >= 0.999);
    let seen =
        |fr: &[(PictureId, f32)], id: PictureId| fr.iter().any(|(x, o)| *x == id && *o > 0.0);
    // the first title's backdrop, there and whole
    h.content[k].hero = Some(ids[0]);
    let fr = frames(&h, &mut v, &mut p, &mut pending, &[a], &mut t, 1500);
    assert!(fr.last().is_some_and(|x| full(x, a)), "{:?}", fr.last());
    // on to the second and at once the third, neither's backdrop there yet: the first held
    // whole all the while
    h.content[k].hero = Some(ids[1]);
    for x in frames(&h, &mut v, &mut p, &mut pending, &[a], &mut t, 300) {
        assert!(full(&x, a), "{x:?}");
    }
    h.content[k].hero = Some(ids[2]);
    for x in frames(&h, &mut v, &mut p, &mut pending, &[a], &mut t, 600) {
        assert!(full(&x, a), "{x:?}");
    }
    // the second's comes late: never shown
    for x in frames(&h, &mut v, &mut p, &mut pending, &[a, b], &mut t, 600) {
        assert!(full(&x, a) && !seen(&x, b), "{x:?}");
    }
    // the third's comes: straight from the first to it, the first whole under it until it
    // is whole, never anything dark between
    let fr = frames(&h, &mut v, &mut p, &mut pending, &[a, b, c], &mut t, 1500);
    let mut was = 0.0;
    for x in &fr {
        assert!(full(x, a) || full(x, c), "{x:?}");
        assert!(!seen(x, b), "{x:?}");
        let o = x.iter().find(|(id, _)| *id == c).map_or(0.0, |(_, o)| *o);
        assert!(o >= was - 0.001, "{x:?}");
        was = o;
    }
    assert!(fr.iter().any(|x| seen(x, c) && !full(x, c)), "a cross-fade");
    assert!(fr.last().is_some_and(|x| full(x, c) && !seen(x, a)));
    // a title with no backdrop at all: the third's fades to the background
    h.content[k].hero = Some(ids[3]);
    let fr = frames(&h, &mut v, &mut p, &mut pending, &[a, b, c], &mut t, 1500);
    assert!(
        fr.iter()
            .any(|x| x.iter().any(|(id, o)| *id == c && *o > 0.01 && *o < 0.99))
    );
    assert!(fr.last().is_some_and(|x| !seen(x, c)), "{:?}", fr.last());
}

/// A season as Sonarr counts it, for the seasons' tests.
fn arr_season(
    number: u16,
    total: u32,
    files: u32,
    monitored: bool,
    down: u32,
) -> tern_api::library::ArrSeason {
    tern_api::library::ArrSeason {
        number,
        special: number == 0,
        episodes: if monitored { total } else { 0 },
        total,
        files,
        monitored,
        downloading: down,
        complete: files >= total,
    }
}

/// Every glyph's and shape's box inside the 1080p frame (so the 2160p one, scaled).
fn inside_frame(s: &Scene) -> bool {
    s.layers.iter().all(|l| {
        l.glyphs
            .iter()
            .all(|g| g.x >= 0.0 && g.y >= 0.0 && g.x + g.w <= VIEW_W && g.y + g.h <= VIEW_H)
    })
}

#[test]
fn a_show_partly_there_draws_request_more_and_its_seasons_inside_the_frame() {
    use tern_api::library::{ExploreItem, Ratings, TitleState};
    let f = fonts();
    let mut h = home(4);
    let show = ExploreItem {
        kind: Shelf::Shows,
        tmdb_id: 930_001,
        title: "Explored 930001".to_string(),
        year: Some(2022),
        overview: Some("A made-up show whose overview runs long enough to wrap. ".repeat(4)),
        poster: None,
        backdrop: None,
        ratings: Ratings::default(),
        rank: 1,
        in_library: None,
    };
    h.explore_detail = Some(crate::explore::ExploreDetail::open(show));
    let has = |h: &Home, want: &str| said(h, &f).iter().any(|w| w == want);
    // before Sonarr answers: Request only
    let _ = h.tick(NOW);
    assert!(has(&h, "Request") && !has(&h, "Request more"));
    let seasons: Vec<tern_api::library::ArrSeason> = vec![
        arr_season(0, 3, 0, false, 0),
        arr_season(1, 10, 10, true, 0),
        arr_season(2, 8, 4, true, 2),
    ]
    .into_iter()
    .chain((3..=12).map(|n| arr_season(n, 10, 0, false, 0)))
    .collect();
    let state = TitleState::Downloading {
        percent: 30,
        eta: None,
        episodes: None,
    };
    assert!(h.arr_title_state(Shelf::Shows, 930_001, Ok(state), seasons, NOW));
    assert!(has(&h, "Request more"), "{:?}", said(&h, &f));
    assert!(has(&h, "Downloading 30%"), "the state stays beside it");
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(inside_frame(&s));
    // OK: the seasons not there, a long list showing seven rows, inside the frame
    assert!(h.key(Key::Select, false, NOW).is_empty());
    let words = said(&h, &f);
    for w in [
        "All seasons",
        "Season 2",
        "Downloading \u{b7} 4 of 8",
        "Not requested",
    ] {
        assert!(words.iter().any(|s| s == w), "{w}: {words:?}");
    }
    assert!(
        !words.iter().any(|s| s == "Season 1"),
        "all there: not offered"
    );
    assert!(
        !words.iter().any(|s| s == "Specials"),
        "below the seven showing"
    );
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(inside_frame(&s));
    for _ in 0..12 {
        h.key(Key::Down, false, NOW);
    }
    assert!(has(&h, "Specials"), "scrolled to the last");
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(inside_frame(&s));
}

#[test]
fn a_library_show_s_request_more_sits_at_its_bar_s_right_and_the_bar_makes_room() {
    use tern_api::CoreEvent;
    use tern_api::library::{LibraryEvent, LibraryRequest, TitleState};
    let f = fonts();
    let mut core = tern_api::fake::FakeCore::new();
    let mut h = home(4);
    let item = core.library().show();
    let tmdb = item.details.as_ref().and_then(|d| d.tmdb_id);
    let tmdb = tmdb.expect("the show's TMDB id");
    let Some((v, _)) = crate::show::ShowView::open(item) else {
        panic!("a show's item");
    };
    let show = v.show;
    h.show = Some(v);
    core.send(tern_api::Request::Library(LibraryRequest::Episodes {
        id: tern_api::library::QueryId(1),
        show,
    }));
    for e in core.take_ready() {
        if let CoreEvent::Library(LibraryEvent::Episodes { show, episodes, .. }) = e {
            h.episodes_answered(show, episodes, NOW);
        }
    }
    let has = |h: &Home, want: &str| said(h, &f).iter().any(|w| w == want);
    let (_, asked) = h.tick(NOW);
    assert!(
        asked.contains(&crate::home::Action::ArrTitleState(Shelf::Shows, tmdb)),
        "{asked:?}"
    );
    assert!(!has(&h, "Request more"));
    let seasons = vec![arr_season(1, 3, 3, true, 0), arr_season(2, 6, 0, false, 0)];
    let state = TitleState::Downloaded { episodes: None };
    assert!(h.arr_title_state(Shelf::Shows, tmdb, Ok(state), seasons, NOW));
    assert!(has(&h, "Request more"));
    let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
    assert!(inside_frame(&s));
    // its glass right of the bar's, at the margin
    let bars: Vec<&Shape> = s
        .layers
        .iter()
        .flat_map(|l| l.shapes.iter())
        .filter(|sh| sh.kind == Kind::Glass && (sh.y + sh.h * 0.5 - 80.0).abs() < 1.0)
        .collect();
    let right = |sh: &&Shape| sh.x + sh.w;
    let last = bars.iter().map(right).fold(0.0, f32::max);
    assert!((last - (VIEW_W - MARGIN)).abs() < 1.0, "{last}");
    let mut ends: Vec<f32> = bars.iter().map(right).collect();
    ends.sort_by(f32::total_cmp);
    ends.dedup_by(|a, b| (*a - *b).abs() < 1.0);
    assert!(ends.len() >= 3, "Options, the bar, Request more: {ends:?}");
}

/// The front end's loop, a millisecond a frame: Home, its view, the clock and the frame
/// last drawn (what fades out at a change of screen).
struct Run {
    h: Home,
    v: View,
    t: Duration,
    last: Scene,
}

impl Run {
    fn new(h: Home, f: &Fonts) -> Run {
        let mut v = settled(&h);
        v.restart(NOW);
        let last = scene(&h, &v, f, NOW, Transfer::Sdr);
        Run { h, v, t: NOW, last }
    }

    /// The next frame, as the front draws it.
    fn frame(&mut self, f: &Fonts) -> Scene {
        self.t += Duration::from_millis(1);
        self.v.sync(&self.h, self.t);
        if self.v.leaving() {
            self.v.leave(Some(self.last.clone()));
        }
        self.v.step(self.t);
        let s = self
            .v
            .blend(scene(&self.h, &self.v, f, self.t, Transfer::Sdr));
        self.last = s.clone();
        s
    }

    fn key(&mut self, k: Key) {
        self.h.key(k, false, self.t);
    }

    /// How far open the film's screen is (going back: the one going).
    fn open(&self) -> f32 {
        match self.v.closing() {
            Some((_, p)) => p,
            None => self
                .v
                .openness(self.h.detail.as_ref().is_some_and(|d| d.open)),
        }
    }

    /// Frames until nothing moves (`max` at most), each with how far open it was.
    fn settle(&mut self, f: &Fonts, max: usize) -> Vec<(f32, Scene)> {
        let mut out = Vec::new();
        for _ in 0..max {
            let s = self.frame(f);
            out.push((self.open(), s));
            if !self.v.animating() {
                break;
            }
        }
        out
    }
}

/// The cluster a title's screen and its hero share in `s`: the hero's held one, else the
/// screen's own (it rises, and isn't the pane).
fn cluster(s: &Scene) -> Layer {
    if let Some(l) = s.layers.iter().find(|l| l.hold == HERO_HOLD) {
        return l.clone();
    }
    s.layers
        .iter()
        .find(|l| {
            l.rises
                && !l
                    .shapes
                    .iter()
                    .any(|x| x.kind == Kind::Glass && x.w > 1000.0)
        })
        .cloned()
        .expect("the cluster")
}

/// What moves through a title's screen's morph, in `s`: Play's capsule, the second
/// button's (Details or Options), the shade over the backdrop, the pane (where it would be
/// below the frame, while not drawn).
fn shared_rects(s: &Scene) -> Vec<[f32; 4]> {
    let l = cluster(s);
    let mut buttons: Vec<[f32; 4]> = l
        .shapes
        .iter()
        .filter(|x| is_button(x))
        .map(|x| [x.x, x.y, x.w, x.h])
        .collect();
    buttons.sort_by(|a, b| a[0].total_cmp(&b[0]));
    assert_eq!(buttons.len(), 2, "Play and the second button");
    assert!(s.shade.shows(), "the shade");
    let shade = [s.shade.x, s.shade.y, s.shade.right, s.shade.up];
    let below = super::detail::panel_top(0.0);
    let pane = pane(s).map_or(
        [MARGIN, below, VIEW_W - 2.0 * MARGIN, super::detail::PANEL_H],
        |p| p.0,
    );
    vec![buttons[0], buttons[1], shade, pane]
}

/// What the cluster draws, to compare two frames: its shapes (kind, place, opacity) and its
/// glyphs (place, glyph, ink), those that show, in an order of their own.
type Drawn = (Vec<(String, [i64; 5])>, Vec<[i64; 7]>);

fn drawn(l: &Layer) -> Drawn {
    let r = |v: f32| (v * 100.0).round() as i64;
    let mut shapes: Vec<(String, [i64; 5])> = l
        .shapes
        .iter()
        .filter(|x| x.opacity > 0.001)
        .map(|x| {
            (
                format!("{:?}", x.kind),
                [r(x.x), r(x.y), r(x.w), r(x.h), r(x.opacity)],
            )
        })
        .collect();
    shapes.sort();
    let mut glyphs: Vec<[i64; 7]> = l
        .glyphs
        .iter()
        .filter(|g| g.color[3] > 0.002)
        .map(|g| {
            [
                r(g.x),
                r(g.y),
                i64::from(g.atlas[0]),
                i64::from(g.atlas[1]),
                // ink to a hundredth
                (g.color[3] * 100.0).round() as i64,
                0,
                0,
            ]
        })
        .collect();
    glyphs.sort();
    (shapes, glyphs)
}

/// Every rectangle of `frames` moves one way only through them (from `from` on), and by no
/// more in a millisecond than the hero's spring moves its whole way at its fastest (its
/// peak speed is ω/e of the way a second; a margin for the words' whole pixels).
fn smooth_through(frames: &[(f32, Scene)], from: usize) {
    // the cluster and the pane move, never fade
    for (p, s) in frames {
        assert_eq!(cluster(s).alpha, 1.0, "the cluster at {p}");
        assert!(pane(s).is_none_or(|(_, a)| a == 1.0), "the pane at {p}");
    }
    let rects: Vec<Vec<[f32; 4]>> = frames.iter().map(|(_, s)| shared_rects(s)).collect();
    let fast = crate::motion::speed::HERO_MOVE / std::f32::consts::E / 1000.0;
    // each one's whole way, shut to open (a part of it may be all a path goes)
    let f = fonts();
    let (card, screen) = hero_and_screen();
    let (a, b) = (
        shared_rects(&scene(&card, &settled(&card), &f, NOW, Transfer::Sdr)),
        shared_rects(&scene(&screen, &settled(&screen), &f, NOW, Transfer::Sdr)),
    );
    for e in 0..rects[0].len() {
        for c in 0..4 {
            let path: Vec<f32> = rects.iter().map(|r| r[e][c]).collect();
            let way = path
                .last()
                .map_or(0.0, |b| b - path[from.min(path.len() - 1)]);
            let reach = path
                .iter()
                .fold((a[e][c] - b[e][c]).abs(), |m, v| m.max((v - path[0]).abs()))
                .max(1.0);
            // turned round at `from`, it may go on the old way a little (it keeps its speed)
            // before it comes back: one turn at most, then one way only
            let mut turns = 0;
            let mut last_way = 0.0f32;
            for (i, w) in path.windows(2).enumerate() {
                let step = w[1] - w[0];
                assert!(
                    step.abs() <= fast * reach * 1.15 + 1.0,
                    "element {e}.{c}: a step of {step} at frame {i} (of {reach} in all)"
                );
                if step.abs() < 0.01 {
                    continue;
                }
                if i >= from && last_way != 0.0 && step * last_way < 0.0 {
                    turns += 1;
                }
                if i < from {
                    assert!(
                        from > 0 || step * way >= -0.01,
                        "element {e}.{c} turns back at frame {i}: {step} against {way}"
                    );
                }
                last_way = step;
            }
            let allowed = if from > 0 { 1 } else { 0 };
            assert!(turns <= allowed, "element {e}.{c} turns {turns} times");
        }
    }
}

/// `s` and `card` show the same: every layer's shapes and glyphs where they are, at the
/// same opacity, and the same background.
fn alike(s: &Scene, card: &Scene) {
    assert_eq!(places(s), places(card));
    let alphas = |s: &Scene| -> Vec<i64> {
        s.layers
            .iter()
            .map(|l| (l.alpha * 1000.0).round() as i64)
            .collect()
    };
    assert_eq!(alphas(s), alphas(card));
    assert_eq!(s.background, card.background);
    let shade = |s: &Scene| {
        let h = s.shade;
        [h.x, h.y, h.right, h.up, h.strength * 10.0, h.bars * 10.0]
            .map(|v| (v * 100.0).round() as i64)
    };
    assert_eq!(shade(s), shade(card));
}

/// The film's screen opened from the hero at `p` of the way, drawn as it opens.
fn opened_at(card: &Home, screen: &Home, f: &Fonts, p: f32) -> Scene {
    let mut v = settled(card);
    v.step(NOW);
    v.sync(screen, NOW);
    v.morph.value = p;
    scene(screen, &v, f, NOW, Transfer::Sdr)
}

#[test]
fn back_from_a_film_s_details_is_its_opening_run_backwards_with_no_step() {
    let f = fonts();
    let (card, screen) = hero_and_screen();
    let mut run = Run::new(hero_and_screen().0, &f);
    let rest_card = run.frame(&f);
    run.key(Key::Select);
    let opening = run.settle(&f, 3000);
    assert!(opening.len() > 100, "{}", opening.len());
    smooth_through(&opening, 0);
    assert!(opening.iter().all(|(_, s)| cluster(s).alpha == 1.0));
    // Back: the film's screen goes back into the hero's card
    run.key(Key::Back);
    assert!(run.h.detail.is_none());
    let closing = run.settle(&f, 3000);
    assert!(closing.len() > 100, "{}", closing.len());
    assert_eq!(
        run.h.focus,
        Focus::Hero(crate::home::HeroButton::Details),
        "the focus back on Details"
    );
    // its first frame takes up where the screen at rest was, no step
    let rest = shared_rects(&opening.last().expect("frames").1);
    let first = shared_rects(&closing[0].1);
    for (a, b) in rest.iter().zip(&first) {
        for c in 0..4 {
            assert!((a[c] - b[c]).abs() < 4.0, "{a:?} then {b:?}");
        }
    }
    smooth_through(&closing, 0);
    // every frame of it is the opening's frame as far open, to the hundredth of a pixel
    let mut checked = 0;
    for (p, s) in closing.iter().step_by(7) {
        if *p <= 0.0 || *p >= 1.0 {
            continue;
        }
        let open = opened_at(&card, &screen, &f, *p);
        assert_eq!(drawn(&cluster(s)), drawn(&cluster(&open)), "at {p}");
        // nothing of it hidden under the bar's fade as it comes down from the top half, and
        // none of it faded: the one cluster, held
        assert_eq!(cluster(s).fade, None, "at {p}");
        assert_eq!(cluster(s).alpha, 1.0, "at {p}");
        assert_eq!(pane(s).map(|x| x.0), pane(&open).map(|x| x.0), "at {p}");
        checked += 1;
    }
    assert!(checked > 20, "{checked}");
    // and its last frame is the card as it was
    alike(&closing.last().expect("frames").1, &rest_card);
}

#[test]
fn back_or_details_part_way_turns_the_morph_round_from_where_it_is() {
    let f = fonts();
    let (card, _) = hero_and_screen();
    let mut run = Run::new(card, &f);
    let rest_card = run.frame(&f);
    run.key(Key::Select);
    let mut frames = Vec::new();
    while run.open() < 0.4 {
        let s = run.frame(&f);
        frames.push((run.open(), s));
    }
    // Back part way through the opening: it goes back from there
    let turned = frames.len();
    run.key(Key::Back);
    frames.extend(run.settle(&f, 3000));
    smooth_through(&frames, turned + 1);
    alike(&frames.last().expect("frames").1, &rest_card);
    // Details again part way through going back: it opens again from there
    run.key(Key::Select);
    run.settle(&f, 3000);
    let rest_screen = run.last.clone();
    run.key(Key::Back);
    let mut frames = Vec::new();
    while run.open() > 0.5 {
        let s = run.frame(&f);
        frames.push((run.open(), s));
    }
    let turned = frames.len();
    run.key(Key::Select);
    assert!(run.h.detail.as_ref().is_some_and(|d| d.open));
    frames.extend(run.settle(&f, 3000));
    smooth_through(&frames, turned + 1);
    assert_eq!(
        shared_rects(&frames.last().expect("frames").1),
        shared_rects(&rest_screen)
    );
}

#[test]
fn a_film_from_a_tile_shows_its_hero_and_its_details_slide_in_and_out_on_details_and_back() {
    let f = fonts();
    let mut h = home(10);
    h.key(Key::Down, false, NOW);
    h.key(Key::Down, false, NOW);
    let mut run = Run::new(h, &f);
    run.key(Key::Select);
    let d = run.h.detail.as_ref().expect("the film's screen");
    assert!(!d.open && !d.from_hero, "its hero first, not its details");
    run.settle(&f, 3000);
    let hero = run.last.clone();
    // the title's hero: Play and Details, its cluster where the hero's is, nothing below
    assert!(pane(&hero).is_none());
    assert_eq!(
        second_button(&cluster(&hero)).y,
        HERO_BUTTONS + super::detail::DOWN
    );
    // Details: the details slide in, nothing cross-fades
    run.key(Key::Right);
    run.settle(&f, 3000);
    let on_details = run.last.clone();
    run.key(Key::Select);
    let opening = run.settle(&f, 3000);
    assert!(opening.len() > 100);
    for (_, s) in &opening {
        assert!(s.layers.iter().all(|l| l.alpha > 0.999), "nothing fades");
    }
    smooth_through(&opening, 0);
    halves(&run.last, 1.0);
    // Back: the exact reverse, to the title's hero as it was
    run.key(Key::Back);
    assert!(run.h.detail.as_ref().is_some_and(|d| !d.open));
    let closing = run.settle(&f, 3000);
    smooth_through(&closing, 0);
    assert_eq!(
        shared_rects(&closing.last().expect("frames").1),
        shared_rects(&on_details)
    );
    alike(&closing.last().expect("frames").1, &on_details);
}

/// `h` with the focus on Recently added's first film of its own (past what is in progress)
/// on Movies, reached by the keys.
fn on_recently_added(mut h: Home) -> Home {
    for _ in 0..40 {
        if let Focus::Row { row, col } = h.focus
            && h.shown()
                .and_then(|c| c.rows.get(row))
                .is_some_and(|r| r.which == tern_api::library::Row::RecentlyAdded && col >= r.lead)
        {
            // the hero follows the tile the focus rests on
            h.tick(NOW);
            h.tick(NOW + Duration::from_secs(1));
            return h;
        }
        let k = if matches!(h.focus, Focus::Row { .. }) {
            Key::Right
        } else {
            Key::Down
        };
        h.key(k, false, NOW);
    }
    panic!("no Recently added at {:?}", h.focus);
}

/// The cluster's lowest second button's top, Details' (the cluster's place).
fn details_top(s: &Scene) -> f32 {
    second_button(&cluster(s)).y
}

/// Movies with Recently added and Top rated, the focus on Top rated's first film.
fn on_top_rated() -> Home {
    let mut h = Home::with_settings(tern_api::fake::FakeCore::new().settings());
    stock(
        &mut h,
        Shelf::Films,
        Vec::new(),
        films(1, 10),
        Some(films(100, 10)),
    );
    for _ in 0..10 {
        if let Focus::Row { row, .. } = h.focus
            && h.shown()
                .and_then(|c| c.rows.get(row))
                .is_some_and(|r| crate::home::is_top(r.which))
        {
            return h;
        }
        h.key(Key::Down, false, NOW);
    }
    panic!("no Top rated at {:?}", h.focus);
}

#[test]
fn a_long_file_name_shows_whole_and_its_column_still_fits_the_pane() {
    let f = fonts();
    for (n, name) in crate::shot::LONG_NAMES.iter().enumerate() {
        let (_, mut h) = hero_and_screen();
        let id = h.detail.as_ref().map(|d| d.item.id).expect("its screen");
        let mut file = crate::shot::dolby_vision_file("The Harbour Keeper");
        file.name = (*name).to_string();
        assert!(h.file_answered(id, Ok(Box::new(file))));
        let said = said(&h, &f);
        let at = said.iter().position(|w| w == "File").expect("its label");
        let end = said
            .iter()
            .position(|w| w == "Container")
            .expect("the next");
        let lines = &said[at + 1..end];
        let bare = |s: &str| s.chars().filter(|c| *c != ' ').collect::<String>();
        if n < 2 {
            // whole, over three lines or four
            assert_eq!(bare(&lines.concat()), bare(name), "{lines:?}");
            assert!((3..=4).contains(&lines.len()), "{lines:?}");
        } else {
            // past four: its start and its end
            assert_eq!(lines.len(), 4, "{lines:?}");
            assert!(lines[2].starts_with('\u{2026}'));
            assert!(lines[3].ends_with(".mkv"));
        }
        // the column held to the pane: the audio counted earlier, the subtitles shorter
        assert!(
            said.iter()
                .any(|w| w.starts_with("and ") && w.ends_with(" more"))
        );
        assert!(said.iter().any(|w| w == "Subtitles"));
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        let ([_, py, _, ph], _) = pane(&s).expect("the pane");
        let l = s
            .layers
            .iter()
            .find(|l| {
                l.shapes
                    .iter()
                    .any(|x| x.kind == Kind::Glass && x.w > 1000.0)
            })
            .expect("its layer");
        let foot = l.glyphs.iter().map(|g| g.y + g.h).fold(0.0f32, f32::max);
        assert!(foot <= py + ph - 12.0, "{foot} past the pane's {}", py + ph);
        // at 1080p, and at 2160p (every 1080p pixel two): inside the frame
        assert!(inside_frame(&s));
    }
}

/// The tab's hero's cluster in `s`: the layer with Play and Details (the tab's own, or the
/// title's screen's coming down in its place).
fn hero_block(s: &Scene) -> &Layer {
    s.layers
        .iter()
        .find(|l| !l.steady && l.shapes.iter().filter(|x| is_button(x)).count() == 2)
        .expect("the hero's cluster")
}

/// The middle of Details in the hero's cluster of `s` (where it is, grown by the focus or not).
fn details_middle(s: &Scene) -> f32 {
    let b = second_button(hero_block(s));
    b.y + b.h * 0.5
}

/// The posters' tops in `s` (the tab's rows), the highest; none when none is drawn.
fn rows_top(s: &Scene) -> Option<f32> {
    s.layers
        .iter()
        .filter(|l| !l.steady && !l.rises)
        .flat_map(|l| l.shapes.iter())
        .filter(|x| x.kind == Kind::Art && x.opacity > 0.0)
        .map(|x| x.y)
        .reduce(f32::min)
}

/// The bars' opacity in `s`: none drawn, 0.
fn bars(s: &Scene) -> f32 {
    s.layers
        .iter()
        .filter(|l| l.steady)
        .map(|l| l.alpha)
        .fold(0.0, f32::max)
}

/// Frames until nothing moves, each with how far the title's hero has come.
fn slide_frames(run: &mut Run, f: &Fonts) -> Vec<(f32, Scene)> {
    let mut out = Vec::new();
    for _ in 0..3000 {
        let s = run.frame(f);
        out.push((run.v.slid(), s));
        if !run.v.animating() {
            break;
        }
    }
    out
}

#[test]
fn ok_on_recently_added_brings_its_hero_down_as_up_does_and_the_rows_out_of_the_frame() {
    let row = || on_recently_added(home(10));
    comes_down_and_goes_back_up(row(), Some(row()));
}

/// OK on the tile the focus of `row` is on, whose title the hero shows, brings that hero down
/// to its place as Up does from `up` (the same Home; none where Up goes elsewhere first), the
/// rows out of the frame; Back is the same backwards, to the tile.
fn comes_down_and_goes_back_up(row: Home, up: Option<Home>) {
    let f = fonts();
    let from = row.focus;
    let Focus::Row { row: r, col } = from else {
        panic!("on a row");
    };
    let item = row.shown().map(|c| c.rows[r].items[col].id);
    assert_eq!(
        row.hero().map(|h| h.id),
        item,
        "the hero is the title already"
    );
    // Up from the rows, for the hero's motion
    let up_frames = up.map(|h| {
        let mut up = Run::new(h, &f);
        up.frame(&f);
        up.key(Key::Up);
        assert!(matches!(up.h.focus, Focus::Hero(_)));
        up.settle(&f, 3000)
    });
    // OK on the tile
    let mut run = Run::new(row, &f);
    let rest_row = run.frame(&f);
    let y0 = details_middle(&rest_row);
    let rows0 = rows_top(&rest_row).expect("the rows");
    run.key(Key::Select);
    let d = run.h.detail.as_ref().expect("the title's hero");
    assert!(d.slides && !d.open);
    let opening = slide_frames(&mut run, &f);
    // Up's pace (its spring rests within a pixel, this one closer)
    if let Some(up) = &up_frames {
        assert!(opening.len().abs_diff(up.len()) < 60, "{}", up.len());
    }
    let y1 = details_middle(&run.last);
    assert_eq!(
        y1,
        HERO_BUTTONS + super::detail::DOWN + BUTTON_H * 0.5,
        "today's place at the end"
    );
    // the first frame is the rows as they were, the hero's cluster where it was
    let (_, first) = &opening[0];
    assert!((details_middle(first) - y0).abs() < 1.0);
    assert!((rows_top(first).expect("the rows") - rows0).abs() < 1.0);
    assert!(bars(first) > 0.99);
    let mut last_rows = rows0;
    let mut last_bars = 1.0;
    let mut last_y = y0;
    for (i, (s, frame)) in opening.iter().enumerate() {
        let block = hero_block(frame);
        // nothing of the cluster ever below the frame: it is on screen from the start
        assert!(block.shapes.iter().all(|x| x.y < VIEW_H), "at {s}");
        assert_eq!(block.alpha, 1.0, "never faded");
        // its place: Up's at the same frame, only ever down
        let y = details_middle(frame);
        if let Some(up) = &up_frames {
            let up_y = up.get(i).map_or(y1, |(_, u)| details_middle(u));
            assert!((y - up_y).abs() < 0.01, "frame {i}: {y}, Up's {up_y}");
        }
        assert!(y >= last_y - 0.01 && y <= y1 + 0.01);
        last_y = y;
        // the rows only go down, out of the frame by the end; the bars only fade
        if let Some(r) = rows_top(frame) {
            assert!(r >= last_rows - 0.01, "the rows come back up at {s}");
            last_rows = r;
        }
        assert!(bars(frame) <= last_bars + 0.001);
        last_bars = bars(frame);
        // the backdrop the title's all along: no cross-fade of the whole frame
        // (the tab's hero's backdrop stays as it was, the title's coming over it)
        assert!(
            rest_row
                .background
                .iter()
                .all(|b| frame.background.contains(b)),
            "at {s}"
        );
    }
    assert!(
        rows_top(&run.last).is_none_or(|r| r >= VIEW_H),
        "the rows out of the frame"
    );
    assert_eq!(bars(&run.last), 0.0);
    // the end: today's title's hero at rest, exactly
    let rest = scene(&run.h, &settled(&run.h), &f, NOW, Transfer::Sdr);
    assert_eq!(places(&run.last), places(&rest));
    // Back: the same motion backwards, to the rows as they were, the focus on the tile
    run.key(Key::Back);
    assert!(run.h.detail.is_none());
    assert_eq!(run.h.focus, from);
    let back = slide_frames(&mut run, &f);
    let mut last_rows = f32::INFINITY;
    let mut last_y = y1;
    for (s, frame) in &back {
        // up again the way it came, only ever up, as Down from the hero takes it
        let y = details_middle(frame);
        assert!(y <= last_y + 0.01 && y >= y0 - 0.01, "back at {s}");
        last_y = y;
        if let Some(r) = rows_top(frame) {
            assert!(r <= last_rows + 0.01, "the rows go back down at {s}");
            last_rows = r;
        }
    }
    alike(&run.last, &rest_row);
}

#[test]
fn back_or_details_part_way_through_recently_added_s_motion_goes_on_from_where_it_is() {
    let f = fonts();
    let fast = crate::motion::speed::HERO_MOVE / std::f32::consts::E / 1000.0;
    let rise = (super::detail::DOWN - super::detail::REST_DY).abs();
    let bound = fast * (super::detail::DOWN + rise) * 1.15 + 1.0;
    // Back part way: it turns round, at the speed it had
    let mut run = Run::new(on_recently_added(home(10)), &f);
    let rest_row = run.frame(&f);
    run.key(Key::Select);
    let mut ys = vec![second_button(hero_block(&run.frame(&f))).y];
    while run.v.slid() < 0.4 {
        ys.push(second_button(hero_block(&run.frame(&f))).y);
    }
    run.key(Key::Back);
    assert_eq!(
        run.v.slide_way,
        Some(Morph::SlideIn),
        "until the next frame"
    );
    for (_, s) in slide_frames(&mut run, &f) {
        ys.push(second_button(hero_block(&s)).y);
    }
    let mut turns = 0;
    for w in ys.windows(3) {
        assert!((w[2] - w[1]).abs() <= bound, "a step of {}", w[2] - w[1]);
        if (w[1] - w[0]) * (w[2] - w[1]) < -0.0001 {
            turns += 1;
        }
    }
    assert!(turns <= 1, "{turns} turns");
    alike(&run.last, &rest_row);
    // Details part way (0.1, 0.2, 0.3 s in): its details open from where the cluster is
    let mut rests = Vec::new();
    for ms in [100, 200, 300] {
        let mut run = Run::new(on_recently_added(home(10)), &f);
        run.frame(&f);
        run.key(Key::Select);
        let mut ys = Vec::new();
        for _ in 0..ms {
            ys.push(details_top(&run.frame(&f)));
        }
        assert!(run.v.slide_way.is_some(), "still coming down at {ms} ms");
        run.key(Key::Right);
        run.key(Key::Select);
        assert!(run.h.detail.as_ref().is_some_and(|d| d.open));
        for _ in 0..3000 {
            let s = run.frame(&f);
            ys.push(details_top(&s));
            assert_eq!(cluster(&s).alpha, 1.0);
            if !run.v.animating() {
                break;
            }
        }
        for (i, w) in ys.windows(2).enumerate() {
            assert!(
                (w[1] - w[0]).abs() <= bound,
                "{ms} ms: a step of {} at {i}",
                w[1] - w[0]
            );
        }
        rests.push(shared_rects(&run.last));
    }
    assert!(rests.windows(2).all(|w| w[0] == w[1]), "{rests:?}");
    // a film chosen before the hero has followed it: the cross-fade, as elsewhere
    let mut h = on_recently_added(home(10));
    h.key(Key::Right, false, NOW + Duration::from_secs(1));
    let mut run = Run::new(h, &f);
    run.key(Key::Select);
    assert!(run.h.detail.as_ref().is_some_and(|d| !d.slides));
}

#[test]
fn top_rated_s_films_open_their_hero_with_the_cross_fade() {
    let f = fonts();
    let mut h = on_recently_added(home(10));
    h.key(Key::Down, false, NOW);
    let mut run = Run::new(h, &f);
    run.key(Key::Select);
    let d = run.h.detail.as_ref().expect("the film's hero");
    assert!(!d.slides);
    run.frame(&f);
    assert_eq!((run.v.morph_way, run.v.slide_way), (None, None));
    assert!(run.v.turn.value < 0.5, "a cross-fade");
}

#[test]
fn the_skips_settings_say_whole_what_they_do() {
    use crate::player::steps::{DELAY_KEY, STEPS_KEY};
    let f = fonts();
    let settings = tern_api::fake::FakeCore::new().settings();
    let room = settings_pane::LIST_W - 40.0;
    for key in [STEPS_KEY, DELAY_KEY] {
        let s = settings.get(key).expect("the core's setting");
        let note = crate::settings::words::note(s, &settings);
        let lines = f.wrap(Face::Small, &note, room, 2);
        assert_eq!(lines.join(" "), note, "cut");
    }
}

#[test]
fn the_database_s_check_and_repair_are_said_whole() {
    use crate::store;
    use tern_api::library::{LibraryError, MarksLost, StoreRepair};
    let f = fonts();
    // the line under the rows: one line, else smaller on two; the row's label on its one
    let room = settings_pane::LIST_W - 40.0;
    let whole = |note: &str| {
        let lines = f.wrap(Face::Small, note, room, 2);
        assert!(
            f.measure(Face::Body, note) <= room || lines.join(" ") == note,
            "{note} is cut"
        );
    };
    for note in [
        store::CHECK_NOTE,
        store::CHECKING_NOTE,
        store::SOUND_NOTE,
        store::DAMAGED_NOTE,
        store::MARKS_NOTE,
        store::REPAIRING_NOTE,
    ] {
        whole(note);
    }
    let mut s = store::StoreCheck::default();
    s.ok(false);
    s.refused(LibraryError::Busy);
    whole(&s.row().1);
    for label in [store::CHECK, store::REPAIR, store::SURE] {
        assert!(f.measure(Face::Body, label) <= room - 60.0, "{label}");
    }
    // the message on Home: one line
    for lost in [
        None,
        Some(MarksLost::Files(0)),
        Some(MarksLost::Files(1)),
        Some(MarksLost::Files(98_765)),
        Some(MarksLost::Some),
        Some(MarksLost::All),
        Some(MarksLost::Anew),
    ] {
        let said = store::repaired(lost.map(|marks_lost| StoreRepair {
            refetched: 0,
            marks_lost,
        }));
        assert_eq!(f.fit(Face::Body, &said, TOAST_WORDS), said);
    }
}

/// The picture cache's slider: the yellow as far towards the line as the cache is full, the
/// line red from nine tenths on, where it stands the size's alone.
#[test]
fn the_picture_cache_s_line_turns_red_when_it_is_nearly_full() {
    use crate::layout::settings_pane::{LEVEL_LINE, LEVEL_RED, LEVEL_W, LEVEL_YELLOW};
    let f = fonts();
    let mut h = home(10);
    h.key(Key::Up, false, NOW);
    for _ in 0..3 {
        h.key(Key::Right, false, NOW);
    }
    h.key(Key::Select, false, NOW);
    let rows = |h: &mut Home| {
        let live = h.frost_now();
        h.settings.rows(live).iter().position(|r| {
            r.id == crate::settings::RowId::Setting(crate::settings::CACHE_KEY.into())
        })
    };
    let media = (0..20).find(|s| {
        h.settings.section = *s;
        rows(&mut h).is_some()
    });
    assert!(media.is_some(), "the row's section");
    h.settings.pane = crate::settings::Pane::Rows;
    h.settings.row = rows(&mut h).expect("the row");
    let given = 2048.0;
    let mut at = None;
    for (held, red) in [
        (0_u64, false),
        (1024, false),
        (1843, false),
        (1844, true),
        (2048, true),
    ] {
        h.settings.cache_used(held << 20);
        let s = scene(&h, &settled(&h), &f, NOW, Transfer::Sdr);
        let track = sliders(&s);
        let track = track.iter().find(|s| s.w == LEVEL_W).expect("its track");
        assert_eq!(track.color, LEVEL_YELLOW);
        let line = s
            .shapes()
            .find(|s| s.kind == Kind::Fill && [s.w, s.h] == LEVEL_LINE)
            .copied()
            .expect("its line");
        let place = (line.x + line.w * 0.5 - track.x) / LEVEL_W;
        assert_eq!(*at.get_or_insert(place), place, "the line stays");
        assert!(
            (track.a - place * held as f32 / given).abs() < 1e-3,
            "{held}"
        );
        assert_eq!(line.color == LEVEL_RED, red, "{held} MB");
    }
}
