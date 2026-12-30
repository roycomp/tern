// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What lies under the layers, as data: Home's generated background and the pictures over it
//! (a hero's or a show's backdrop, cross-fading), as full-screen *sheets* the renderer lays
//! one over the other, each at its opacity. What an opaque sheet covers is left out: under a
//! backdrop shown in full nothing else is drawn, the generated background included.
//!
//! The renderer keeps what each sheet costs to make: the generated background drawn once at
//! the frame's size, and for the glass each sheet's blurred copy, made once per sheet (and
//! frost), never a frame. What the glass samples (level 0, `crate::levels`) is then the one
//! sheet's blurred copy as it is, or, while two cross-fade, their blurred copies laid one over
//! the other at the sheets' opacities: the blur is linear, so for opaque sheets that is
//! exactly the blur of the frame's ground, at the cost of a pass at a quarter of the frame's
//! size instead of a blur a frame. The shade a hero's words lie in (`Scene::shade`) is no part
//! of a sheet: it is laid with the sheets, in the same draws, and with their blurred copies in
//! that same small pass, so it may move from frame to frame and no sheet is blurred again for
//! it (blurred with the picture it would come out the same to the eye: it changes over
//! hundreds of pixels, the blur gathers over tens). A backdrop asked ahead (unseen) has its blurred copy made
//! as soon as it is on the GPU ([`Ground::ahead`]), so the cross-fade finds it ready.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::scene::{Backdrop, Scene, Shape, VIEW_H, VIEW_W};

/// A sheet of the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    /// Home's generated background.
    Generated,
    /// The scene's background picture of this index (`Scene::background`).
    Picture(usize),
}

/// The ground of a frame: its sheets, bottom first, each with its opacity (the first's is 1),
/// and the pictures to have ready (unseen yet).
#[derive(Clone, Debug, PartialEq)]
pub struct Ground {
    pub sheets: Vec<(Sheet, f32)>,
    pub ahead: Vec<usize>,
}

/// Opacity this close to 1 is full.
const FULL: f32 = 0.999;

/// Whether `s` covers the whole frame.
fn covers(s: &Shape) -> bool {
    s.x <= 0.0 && s.y <= 0.0 && s.x + s.w >= VIEW_W && s.y + s.h >= VIEW_H
}

/// The scene's ground; `opaque` says whether a picture's texture is opaque all over. None
/// over video (the backdrop is clear).
pub fn ground(scene: &Scene, opaque: impl Fn(u32) -> bool) -> Ground {
    let mut g = Ground {
        sheets: Vec::new(),
        ahead: Vec::new(),
    };
    if scene.backdrop == Backdrop::Clear {
        return g;
    }
    g.sheets.push((Sheet::Generated, 1.0));
    for (i, s) in scene.background.iter().enumerate() {
        let Some(tex) = s.pic.map(|p| p.tex).filter(|t| *t != 0) else {
            continue;
        };
        if s.opacity <= 0.0 {
            g.ahead.push(i);
            continue;
        }
        if s.opacity >= FULL && covers(s) && opaque(tex) {
            // nothing under it shows
            g.sheets.clear();
            g.sheets.push((Sheet::Picture(i), 1.0));
        } else {
            g.sheets.push((Sheet::Picture(i), s.opacity));
        }
    }
    g
}

/// A sheet's own look, whatever its opacity: what its blurred copy is made of.
pub fn sheet_key(scene: &Scene, sheet: Sheet) -> u64 {
    let mut h = DefaultHasher::new();
    match sheet {
        Sheet::Generated => 0u8.hash(&mut h),
        Sheet::Picture(i) => {
            1u8.hash(&mut h);
            if let Some(s) = scene.background.get(i) {
                for v in [s.x, s.y, s.w, s.h, s.a, s.b] {
                    v.to_bits().hash(&mut h);
                }
                for v in s.color {
                    v.to_bits().hash(&mut h);
                }
                if let Some(p) = s.pic {
                    p.tex.hash(&mut h);
                    for v in p.uv {
                        v.to_bits().hash(&mut h);
                    }
                }
            }
        }
    }
    h.finish()
}

/// The shade over the scene's pictures, into a signature; nothing where none is drawn.
pub fn shade_into(scene: &Scene, h: &mut impl Hasher) {
    if let Some(s) = scene.shaded() {
        for v in [s.x, s.y, s.right, s.up, s.strength, s.bars] {
            v.to_bits().hash(h);
        }
    }
}

impl Ground {
    /// The ground's look: its sheets, their opacities and the shade over them (what the
    /// glass's level 0 is made of).
    pub fn signature(&self, scene: &Scene) -> u64 {
        let mut h = DefaultHasher::new();
        for (sheet, o) in &self.sheets {
            sheet_key(scene, *sheet).hash(&mut h);
            o.to_bits().hash(&mut h);
        }
        shade_into(scene, &mut h);
        h.finish()
    }

    /// One sheet in full and no shade over it: the glass samples its blurred copy as it is,
    /// no pass made.
    pub fn single(&self, scene: &Scene) -> Option<Sheet> {
        match self.sheets.as_slice() {
            [(s, _)] if *s == Sheet::Generated || scene.shaded().is_none() => Some(*s),
            _ => None,
        }
    }
}

/// `background` with each opaque picture it holds twice in a row, alike but for the
/// opacity, held once at both's opacity together: `a` under `b` covers what is beneath as
/// one at `a + b - a * b` does. A screen's turn lays the screen before's backdrop under the
/// new one's, and Home's hero is under a show's backdrop too: a full-screen picture fewer in
/// each frame of the turn (a quarter less of the Pi 5's GPU for a show's opening). The same
/// in exact numbers; rounded to 8 bits once where it was twice, so up to 4 of 255 off in
/// those frames. None where there is none (it is drawn as it is).
/// `opaque`: whether a texture is opaque all over (one that is not, or a shape whose colour
/// is not, shows through itself twice, which one laying cannot give).
pub fn merged(background: &[Shape], opaque: impl Fn(u32) -> bool) -> Option<Vec<Shape>> {
    let alike = |a: &Shape, b: &Shape| {
        a.color[3] >= 1.0
            && a.pic.is_some_and(|p| p.tex != 0 && opaque(p.tex))
            && a.opacity(1.0) == b.opacity(1.0)
    };
    if !background.windows(2).any(|w| alike(&w[0], &w[1])) {
        return None;
    }
    let mut out: Vec<Shape> = Vec::with_capacity(background.len());
    for s in background {
        match out.last_mut() {
            Some(last) if alike(last, s) => {
                let (a, b) = (last.opacity, s.opacity);
                *last = last.opacity(a + b - a * b);
            }
            Some(_) | None => out.push(*s),
        }
    }
    Some(out)
}

/// `scene` with `background` for its own, made of its parts (its own background is not
/// copied to be dropped).
pub fn with_background(scene: &Scene, background: Vec<Shape>) -> Scene {
    Scene {
        backdrop: scene.backdrop,
        background,
        shade: scene.shade,
        layers: scene.layers.clone(),
        transfer: scene.transfer,
        frost: scene.frost,
        blur: scene.blur,
        turn: scene.turn.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Fit, Shade};
    use tern_api::library::PictureId;
    use tern_api::plane::Transfer;

    fn backdrop(tex: u32, opacity: f32) -> Shape {
        let mut s = Shape::picture(
            PictureId(u64::from(tex)),
            (VIEW_W, VIEW_H),
            Fit::Cover,
            0.0,
            0.0,
            VIEW_W,
            VIEW_H,
            0.0,
        )
        .params(0.55, 0.0)
        .opacity(opacity);
        if let Some(p) = s.pic.as_mut() {
            p.tex = tex;
        }
        s
    }

    fn scene(background: Vec<Shape>) -> Scene {
        let mut s = Scene::new(Backdrop::Background, Vec::new(), Transfer::Sdr, 0.3);
        s.background = background;
        s
    }

    #[test]
    fn an_opaque_backdrop_in_full_hides_everything_under_it() {
        let s = scene(vec![backdrop(4, 1.0)]);
        let g = ground(&s, |_| true);
        assert_eq!(g.sheets, vec![(Sheet::Picture(0), 1.0)]);
        assert_eq!(g.single(&s), Some(Sheet::Picture(0)));
        // one with see-through parts: the generated background stays under it
        let g = ground(&s, |_| false);
        assert_eq!(
            g.sheets,
            vec![(Sheet::Generated, 1.0), (Sheet::Picture(0), 1.0)]
        );
        assert_eq!(g.single(&s), None);
    }

    #[test]
    fn a_shade_is_part_of_the_ground_and_leaves_its_blurred_copies_as_they_are() {
        let clear = scene(vec![backdrop(4, 1.0)]);
        let mut s = clear.clone();
        s.shade = Shade {
            x: 600.0,
            y: 860.0,
            right: 1300.0,
            up: 580.0,
            strength: 0.45,
            bars: 0.0,
        };
        let g = ground(&s, |_| true);
        // the same sheets, their copies' keys the same; but glass over them can't take one
        // of the copies for what is beneath it
        assert_eq!(g.sheets, ground(&clear, |_| true).sheets);
        assert_eq!(g.single(&s), None);
        // and what is made of the ground is made again when the shade moves, not else
        let of = |s: &Scene| ground(s, |_| true).signature(s);
        assert_ne!(of(&s), of(&clear));
        assert_eq!(of(&s), of(&s.clone()));
        let mut moved = s.clone();
        moved.shade.y -= 1.0;
        assert_ne!(of(&s), of(&moved));
        // over no picture there is nothing to darken
        s.background.clear();
        assert_eq!(s.shaded(), None);
    }

    #[test]
    fn a_cross_fade_is_two_sheets_and_the_next_is_made_ahead() {
        // the old in full under the new coming in, the next hero's asked ahead
        let s = scene(vec![backdrop(4, 1.0), backdrop(5, 0.4), backdrop(6, 0.0)]);
        let g = ground(&s, |_| true);
        assert_eq!(
            g.sheets,
            vec![(Sheet::Picture(0), 1.0), (Sheet::Picture(1), 0.4)]
        );
        assert_eq!(g.ahead, vec![2]);
        // the new in full: the old is left out
        let s = scene(vec![backdrop(4, 1.0), backdrop(5, 1.0)]);
        assert_eq!(ground(&s, |_| true).sheets, vec![(Sheet::Picture(1), 1.0)]);
    }

    #[test]
    fn a_picture_not_on_the_gpu_and_the_video_add_no_sheet() {
        let s = scene(vec![backdrop(0, 1.0)]);
        assert_eq!(ground(&s, |_| true).sheets, vec![(Sheet::Generated, 1.0)]);
        let mut clear = scene(vec![backdrop(4, 1.0)]);
        clear.backdrop = Backdrop::Clear;
        assert!(ground(&clear, |_| true).sheets.is_empty());
        // a picture smaller than the frame never hides what is under it
        let mut small = backdrop(4, 1.0);
        small.w = 600.0;
        let g = ground(&scene(vec![small]), |_| true);
        assert_eq!(g.sheets.len(), 2);
    }

    #[test]
    fn a_sheet_keeps_its_key_as_it_fades_and_the_ground_does_not() {
        let a = scene(vec![backdrop(4, 1.0), backdrop(5, 0.3)]);
        let b = scene(vec![backdrop(4, 1.0), backdrop(5, 0.6)]);
        assert_eq!(
            sheet_key(&a, Sheet::Picture(1)),
            sheet_key(&b, Sheet::Picture(1))
        );
        assert_ne!(
            sheet_key(&a, Sheet::Picture(0)),
            sheet_key(&a, Sheet::Picture(1))
        );
        let (ga, gb) = (ground(&a, |_| true), ground(&b, |_| true));
        assert_ne!(ga.signature(&a), gb.signature(&b));
        assert_eq!(ga.signature(&a), ground(&a, |_| true).signature(&a));
    }

    #[test]
    fn the_generated_background_is_opaque_black_through_every_curve() {
        // what lets the renderer clear instead of drawing it (`Renderer::lay_sharp`): its
        // texture drawn through each curve is 0, 0, 0, 255 in every pixel of an 8-bit frame
        let fonts = crate::text::Fonts::load().expect("the baked fonts");
        let mut r = match crate::render::Renderer::new(&fonts) {
            Ok((r, _)) => r,
            Err(e) => {
                eprintln!("no GL on this machine, the background's pixels unchecked: {e}");
                return;
            }
        };
        for t in [Transfer::Sdr, Transfer::Pq, Transfer::Hlg] {
            let px = r.generated_drawn(t, (320, 180)).expect("drawn");
            assert_eq!(px.len(), 320 * 180 * 4);
            let off = px
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| **p != [0, 0, 0, 255])
                .count();
            assert_eq!(off, 0, "{t:?}: {off} pixels are not opaque black");
        }
    }

    fn backdrop_of(picture: u64, tex: u32, opacity: f32) -> Shape {
        let mut s =
            Shape::new(crate::scene::Kind::Picture, 0.0, 0.0, 1920.0, 1080.0, 0.0).opacity(opacity);
        s.pic = Some(crate::scene::Pic {
            key: crate::scene::PicKey {
                picture: PictureId(picture),
                w: 1920,
                h: 1080,
            },
            fit: Fit::Cover,
            tex,
            uv: [0.0, 0.0, 1.0, 1.0],
        });
        s
    }

    #[test]
    fn a_backdrop_held_twice_in_a_row_is_held_once_at_both_s_opacity() {
        let scene = |back: Vec<Shape>| Scene {
            background: back,
            ..Scene::new(Backdrop::Background, Vec::new(), Transfer::Sdr, 0.3)
        };
        let opaque = |tex: u32| tex != 9;
        // a turn: the hero's under itself, then the show's
        let turn = scene(vec![
            backdrop_of(1, 5, 0.4),
            backdrop_of(1, 5, 0.6),
            backdrop_of(2, 6, 0.6),
        ]);
        let m = merged(&turn.background, opaque).expect("merged");
        assert_eq!(m.len(), 2);
        assert!((m[0].opacity - 0.76).abs() < 1e-6);
        assert_eq!(m[0].opacity(1.0), turn.background[0].opacity(1.0));
        assert_eq!(m[1], turn.background[2]);
        // the scene drawn with it: but for its background, the scene
        let drawn = with_background(&turn, m.clone());
        assert_eq!(drawn.background, m);
        assert_eq!(
            Scene {
                background: turn.background.clone(),
                ..drawn
            },
            turn
        );
        // three alike: all in one
        let three = scene(vec![
            backdrop_of(1, 5, 0.5),
            backdrop_of(1, 5, 0.5),
            backdrop_of(1, 5, 0.5),
        ]);
        let m = merged(&three.background, opaque).expect("merged");
        assert_eq!(m.len(), 1);
        assert!((m[0].opacity - 0.875).abs() < 1e-6);
        // nothing to merge: other pictures, one not on the GPU yet, one not opaque, one
        // whose colour is not, one placed otherwise, one between
        assert!(
            merged(
                &scene(vec![backdrop_of(1, 5, 0.4), backdrop_of(2, 6, 0.6)]).background,
                opaque
            )
            .is_none()
        );
        assert!(
            merged(
                &scene(vec![backdrop_of(1, 0, 0.4), backdrop_of(1, 0, 0.6)]).background,
                opaque
            )
            .is_none()
        );
        assert!(
            merged(
                &scene(vec![backdrop_of(1, 9, 0.4), backdrop_of(1, 9, 0.6)]).background,
                opaque
            )
            .is_none()
        );
        let see_through = |opacity: f32| {
            let mut s = backdrop_of(1, 5, opacity);
            s.color[3] = 0.5;
            s
        };
        assert!(
            merged(
                &scene(vec![see_through(0.4), see_through(0.6)]).background,
                opaque
            )
            .is_none()
        );
        let mut moved = backdrop_of(1, 5, 0.6);
        moved.x = 10.0;
        assert!(
            merged(
                &scene(vec![backdrop_of(1, 5, 0.4), moved]).background,
                opaque
            )
            .is_none()
        );
        let between = vec![
            backdrop_of(1, 5, 0.4),
            backdrop_of(2, 6, 0.5),
            backdrop_of(1, 5, 0.6),
        ];
        assert!(merged(&scene(between).background, opaque).is_none());
        assert!(merged(&scene(Vec::new()).background, opaque).is_none());
    }
}
