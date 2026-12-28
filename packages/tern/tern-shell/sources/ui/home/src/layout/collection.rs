// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A collection's view drawn (`crate::collection`), laid out as Movies' home with the focus
//! on a row: the hero's cluster at the hero's place (its logo or name, its facts, two lines
//! of its overview; under the collection's own, its Play) over its backdrop, and under it
//! one row of the collection's films as posters, its title at the rows' place. The hero
//! shows the collection while the focus is on Play and follows the film it rests on in the
//! row; a change of title cross-fades its words and its backdrop as Movies' hero does. No
//! bars: Up from Play goes nowhere, Back leaves.
//! It cross-fades in and out, wherever it was opened from.

use crate::collection::{CollectionView, Members};
use crate::home::Home;
use crate::scene::{Layer, Shape, VIEW_H};
use crate::text::{Face, Fonts};
use crate::view::{COLLECTION, COLLECTION_BACKDROP, View};

use super::{
    Art, BOTTOM_ROOM, CAPTION, COL, HERO_BUTTONS, Icon, MARGIN, POSTER_H, ROW_TOP, TILE_GROW,
    TILE_TOP, WHITE, Words, backdrop_of, button, follow_backdrop, grey, hero_text, row_tile, text,
};

/// The row's title.
pub(crate) const ROW_TITLE: &str = "Films in this collection";

/// How far the view sits above Movies' resting place: as far as Movies' page scrolls for
/// its first row of posters to show its focused tile (grown) and caption whole
/// (`super::page_scroll`); the view never scrolls.
pub(super) const LIFT: f32 = ROW_TOP + TILE_TOP + POSTER_H * (1.0 + TILE_GROW * 0.5) + CAPTION
    - BOTTOM_ROOM * 0.5
    - (VIEW_H - BOTTOM_ROOM);
// a focused poster's caption ends inside the frame's safe room
const _: () = assert!(
    LIFT > 0.0 && ROW_TOP - LIFT + TILE_TOP + POSTER_H * 1.04 + CAPTION <= VIEW_H - 24.0 + 0.01
);

/// The collection's view open in `home`, at opacity `a`.
pub fn layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    match &home.collection {
        Some(v) => screen(fonts, home, view, art, v, a),
        None => Vec::new(),
    }
}

/// What lies over the background for the view open: its hero's backdrop, held until the
/// next one has come over it (`super::follow_backdrop`), at opacity `a`.
pub fn backdrop(home: &Home, view: &View, art: Art, a: f32) -> Vec<Shape> {
    let Some(v) = &home.collection else {
        return Vec::new();
    };
    let mix = view.coll_mix.value.clamp(0.0, 1.0);
    let now = backdrop_of(Some(v.hero_item()));
    match view.backdrops.get(COLLECTION_BACKDROP) {
        Some(mem) => follow_backdrop(mem, art, now, mix, a),
        None => Vec::new(),
    }
}

/// The item of the view's whose id is `id` (its entry's, a film's).
fn item_of(
    v: &CollectionView,
    id: Option<tern_api::library::ItemId>,
) -> Option<&tern_api::library::Item> {
    let id = id?;
    std::iter::once(&v.entry)
        .chain(v.films())
        .find(|i| i.id == id)
}

/// The view `v` at opacity `a`: the cluster (the hero's words
/// cross-fading from the title before, the collection's Play under its own), and the row.
fn screen(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    v: &CollectionView,
    a: f32,
) -> Vec<Layer> {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    let up = -LIFT;
    let mix = view.coll_mix.value.clamp(0.0, 1.0);
    let now = item_of(v, view.coll_now).unwrap_or_else(|| v.hero_item());
    let was = item_of(v, view.coll_was).filter(|w| w.id != now.id);
    // the words and the collection's Play cross-fade as Movies' hero's do: the title
    // before going over the first half, this one coming over the second
    let shows = match was {
        Some(w) if mix < 0.5 => (w, 1.0 - 2.0 * mix),
        Some(_) => (now, (2.0 * mix - 1.0).min(1.0)),
        None => (now, 1.0),
    };
    let (item, ink) = shows;
    hero_text(
        &mut l,
        fonts,
        art,
        &Words::of(item),
        ink,
        up,
        home.ratings_mono,
        2,
    );
    if item.id == v.entry.id && ink > 0.0 {
        let (s0, g0) = (l.shapes.len(), l.glyphs.len());
        button(
            &mut l,
            fonts,
            Some(Icon::Play),
            crate::home::PLAY,
            MARGIN,
            HERO_BUTTONS + up,
            view.coll_play.value,
        );
        super::dim_since(&mut l, s0, g0, ink);
    }
    // the row of its films
    let ry = ROW_TOP + up;
    text(
        &mut l,
        fonts,
        Face::Heading,
        ROW_TITLE,
        MARGIN,
        ry + 32.0,
        WHITE,
    );
    let ty = ry + TILE_TOP;
    match &v.members {
        Members::Loading => {
            text(
                &mut l,
                fonts,
                Face::Body,
                "Loading the collection\u{2026}",
                MARGIN,
                ty + 30.0,
                grey(1.0, 0.8),
            );
        }
        Members::Failed => {
            text(
                &mut l,
                fonts,
                Face::Body,
                "The collection's films can't be listed right now.",
                MARGIN,
                ty + 30.0,
                grey(1.0, 0.8),
            );
        }
        Members::Ready(films) => {
            let scroll = view.coll_row.value;
            let focused = match v.at {
                crate::collection::At::Film(c) => Some(c),
                crate::collection::At::Play => None,
            };
            let mut last: Option<usize> = None;
            for (c, f) in films.iter().enumerate() {
                let x = MARGIN + c as f32 * COL - scroll;
                if x + COL < -COL || x > super::VIEW_W + COL {
                    continue;
                }
                // the focused one (or the one fading) last, over its neighbours
                if focused == Some(c) {
                    last = Some(c);
                    continue;
                }
                let focus = view.tile((COLLECTION, 0, c));
                row_tile(&mut l, fonts, art, f, 1, false, x, ty, focus);
            }
            if let Some(c) = last
                && let Some(f) = films.get(c)
            {
                let x = MARGIN + c as f32 * COL - scroll;
                let focus = view.tile((COLLECTION, 0, c));
                row_tile(&mut l, fonts, art, f, 1, false, x, ty, focus);
            }
            if films.is_empty() {
                text(
                    &mut l,
                    fonts,
                    Face::Body,
                    "None of its films is on this box any more.",
                    MARGIN,
                    ty + 30.0,
                    grey(1.0, 0.8),
                );
            }
        }
    }
    vec![l]
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tern_api::input::Key;
    use tern_api::library::fake::loft_item;
    use tern_api::plane::Transfer;

    use super::*;
    use crate::home::Focus;
    use crate::layout::{SAID, scene};
    use crate::scene::{Kind as ShapeKind, Scene, VIEW_W};
    use crate::testing::{fake_core, fake_home};

    const NOW: Duration = Duration::from_secs(30);

    fn fonts() -> Fonts {
        Fonts::load().expect("the baked fonts")
    }

    fn settled(h: &Home) -> View {
        let mut v = View::new(h);
        v.sync(h, NOW);
        v.settle();
        v
    }

    fn said(h: &Home, v: &View, f: &Fonts) -> Vec<String> {
        SAID.with(|s| s.borrow_mut().clear());
        let _ = scene(h, v, f, NOW, Transfer::Sdr);
        SAID.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    /// Movies with the fake core's films, the focus on The Loft Trilogy's card in Recently
    /// added; and its entry with its films, as the core answers `Details`.
    fn on_card() -> (Home, tern_api::library::Item) {
        let mut core = fake_core();
        let mut h = fake_home(&mut core);
        let (row, col) = h.content[0]
            .rows
            .iter()
            .enumerate()
            .find_map(|(r, row)| {
                row.items
                    .iter()
                    .position(|i| i.id == loft_item())
                    .map(|c| (r, c))
            })
            .expect("its card");
        h.focus = Focus::Row { row, col };
        let entry = core.library().item(loft_item()).expect("the collection");
        (h, entry)
    }

    /// Whether `s` shows a button's glass at the hero's Play.
    fn play_capsule(s: &Scene) -> bool {
        s.layers.iter().filter(|l| l.alpha > 0.01).any(|l| {
            l.shapes.iter().any(|g| {
                g.kind == ShapeKind::Glass
                    && g.opacity > 0.01
                    && (g.x - MARGIN).abs() < 10.0
                    && (g.y + g.h * 0.5 - (HERO_BUTTONS - LIFT + 32.0)).abs() < 2.0
            })
        })
    }

    /// The posters' rectangles (a tile's art) in `s`.
    fn posters(s: &Scene) -> Vec<[f32; 4]> {
        s.shapes()
            .filter(|s| s.kind == ShapeKind::Art)
            .map(|s| [s.x, s.y, s.w, s.h])
            .collect()
    }

    #[test]
    fn the_view_is_the_collection_s_hero_over_a_row_of_its_films() {
        let f = fonts();
        let (mut h, entry) = on_card();
        h.key(Key::Select, false, NOW);
        h.item_answered(&entry, NOW);
        let v = settled(&h);
        let words = said(&h, &v, &f);
        for w in ["The Loft Trilogy", ROW_TITLE, "Play"] {
            assert!(words.iter().any(|s| s == w), "{w}: {words:?}");
        }
        assert!(
            words
                .iter()
                .any(|s| s.starts_with("Collection  \u{b7}  2 of 3 films"))
        );
        let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
        // no bars: nothing steady; the collection's Play under its words
        assert!(s.layers.iter().all(|l| !l.steady));
        assert!(play_capsule(&s));
        // its two films, whole in the frame, under the hero's buttons
        let p = posters(&s);
        assert_eq!(p.len(), 2, "{p:?}");
        for r in &p {
            assert!(r[0] >= MARGIN - 1.0 && r[0] + r[2] <= VIEW_W && r[1] + r[3] <= VIEW_H);
            assert!(r[1] > HERO_BUTTONS - LIFT + 64.0);
        }
        // the second film focused: the hero is its, its Play gone
        h.key(Key::Down, false, NOW);
        h.key(Key::Right, false, NOW);
        h.tick(NOW + Duration::from_secs(1));
        let v = settled(&h);
        let words = said(&h, &v, &f);
        assert!(words.iter().any(|s| s == "Loft Returns"), "{words:?}");
        let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
        assert!(
            !play_capsule(&s),
            "the collection's Play goes with its words"
        );
    }

    #[test]
    fn it_cross_fades_in_and_out_from_recently_added_as_from_anywhere_else() {
        let f = fonts();
        let (mut h, entry) = on_card();
        let mut v = settled(&h);
        let movies = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let place = |s: &Scene| posters(s).iter().map(|r| r[1]).fold(f32::MAX, f32::min);
        for (key, t) in [
            (Key::Select, NOW),
            (Key::Back, NOW + Duration::from_secs(9)),
        ] {
            let before = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
            v.step(t);
            h.key(key, false, t);
            h.item_answered(&entry, t);
            v.sync(&h, t);
            assert_eq!((v.slide_way, v.morph_way), (None, None), "{key:?}");
            assert!(v.leaving(), "{key:?}: what was on screen fades out");
            v.leave(Some(before));
            // half way: both there, each part way, the view's row at its place already
            let mut at = t;
            while v.turn.value < 0.5 {
                at += Duration::from_millis(1);
                v.step(at);
            }
            let s = v.blend(scene(&h, &v, &f, t, Transfer::Sdr));
            let faded = s
                .layers
                .iter()
                .filter(|l| l.alpha > 0.4 && l.alpha < 0.6)
                .count();
            assert!(faded >= 2, "{key:?}: {faded} layers half way");
            v.settle();
            let rest = scene(&h, &v, &f, t, Transfer::Sdr);
            if key == Key::Select {
                assert!(place(&rest) < VIEW_H - 300.0);
                assert!((place(&s) - place(&rest)).abs() < 40.0, "nothing slides");
            } else {
                assert_eq!(rest.layers, movies.layers, "Movies as it was");
            }
        }
    }
}
