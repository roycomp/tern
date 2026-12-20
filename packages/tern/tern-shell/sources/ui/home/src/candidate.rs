// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Ways of drawing the same frame that are not shipped: each is off in the program (nothing
//! outside the tests can turn one on) and is there to be measured on the box's own GPU
//! against the shipped way, by the audit (`crate::audit`, `AUDIT_CANDIDATE`), which also
//! counts the pixels that come out different. One that the box's numbers favour is then
//! made the shipped way in a change of its own.
//!
//! What was here and is not any more (the Pi 5, 2026-12-20, 2970 frames at 1920x1080):
//! - a program for each group of shape kinds and each curve of the output, in place of one
//!   program that switched on both for every pixel: 6.09 ms of GPU a frame against 7.39,
//!   no frame differing. It is the shipped way now (`shaders::group_fs`).
//! - a shadow's one-colour interior as a quad of its own: 1 % slower, and 1 of 255 off in
//!   1279 frames on the build machine. Dropped.
//! - a capture's target invalidated before it is drawn into (the way before the captures
//!   were made defined): no faster. Dropped.
//! - by the audit's counts alone: captures put through the blur's targets together (in
//!   every frame with two captures the later one redraws glass that samples the earlier,
//!   so none can share), and shapes cut round what covers them (0.2 screens a frame hidden
//!   of 1.6).

//!
//! What is here (2026-12-20, neither measured on the box yet):
//! - `interior`: the glass's and the fills' pixels deep inside a box-like shape take a short
//!   way through the shader (`shaders::interior`): a pane's glass is three quarters of a
//!   screen at 11.5 ms a screen, a scrim a whole one. By construction the same values.
//! - `merged`: a backdrop that the ground holds twice in a row (a screen's turn lays the
//!   screen before's under the new one's, and Home's hero is under a show's backdrop too)
//!   laid once at the two's opacity together ([`merged`]): a full-screen picture fewer in
//!   each frame of the turn. The same in exact numbers; rounded to 8 bits once where it was
//!   twice, so 1 of 255 off here and there.

use crate::scene::{Scene, Shape};

/// Which candidates a renderer draws with. The default, none, is the shipped way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    pub interior: bool,
    pub merged: bool,
}

/// `scene` with each opaque picture its background holds twice in a row, alike but for the
/// opacity, held once at both's opacity together: `a` under `b` covers what is beneath as
/// one at `a + b - a * b` does. None where there is none (the scene is drawn as it is).
/// `opaque`: whether a texture is opaque all over (one that is not shows through itself
/// twice, which one laying cannot give).
pub fn merged(scene: &Scene, opaque: impl Fn(u32) -> bool) -> Option<Scene> {
    let alike = |a: &Shape, b: &Shape| {
        a.pic.is_some_and(|p| p.tex != 0 && opaque(p.tex)) && a.opacity(1.0) == b.opacity(1.0)
    };
    let back = &scene.background;
    if !back.windows(2).any(|w| alike(&w[0], &w[1])) {
        return None;
    }
    let mut out: Vec<Shape> = Vec::with_capacity(back.len());
    for s in back {
        match out.last_mut() {
            Some(last) if alike(last, s) => {
                let (a, b) = (last.opacity, s.opacity);
                *last = last.opacity(a + b - a * b);
            }
            Some(_) | None => out.push(*s),
        }
    }
    Some(Scene {
        background: out,
        ..scene.clone()
    })
}

#[cfg(test)]
impl Candidate {
    /// The candidates and what each is called in `AUDIT_CANDIDATE`.
    pub const NAMES: [&'static str; 2] = ["interior", "merged"];

    /// From names joined by `+`; `shipped` or nothing: none.
    pub fn parse(names: &str) -> Result<Candidate, String> {
        let mut c = Candidate::default();
        for name in names.split('+').map(str::trim).filter(|n| !n.is_empty()) {
            match name {
                "interior" => c.interior = true,
                "merged" => c.merged = true,
                "shipped" => {}
                other => {
                    return Err(format!(
                        "no candidate '{other}': {} (joined by +), or shipped",
                        Candidate::NAMES.join(", ")
                    ));
                }
            }
        }
        Ok(c)
    }

    /// Its names joined by `+`; `shipped` for none.
    pub fn name(&self) -> String {
        let names: Vec<&str> = [(self.interior, "interior"), (self.merged, "merged")]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
        if names.is_empty() {
            "shipped".to_string()
        } else {
            names.join("+")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Backdrop, Fit, Kind, Pic, PicKey};
    use tern_api::plane::Transfer;

    #[test]
    fn a_candidate_is_named_and_read_back_and_none_is_the_shipped_way() {
        assert_eq!(Candidate::parse(""), Ok(Candidate::default()));
        assert_eq!(Candidate::parse("shipped"), Ok(Candidate::default()));
        assert_eq!(Candidate::default().name(), "shipped");
        for n in Candidate::NAMES {
            let c = Candidate::parse(n).expect("a name of its own");
            assert_eq!(c.name(), n);
            assert_ne!(c, Candidate::default());
        }
        let both = Candidate::parse("merged + interior").expect("two");
        assert_eq!(both.name(), "interior+merged");
        assert!(Candidate::parse("faster").is_err());
    }

    fn backdrop(picture: u64, tex: u32, opacity: f32) -> Shape {
        let mut s = Shape::new(Kind::Picture, 0.0, 0.0, 1920.0, 1080.0, 0.0).opacity(opacity);
        s.pic = Some(Pic {
            key: PicKey {
                picture: tern_api::library::PictureId(picture),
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
            backdrop(1, 5, 0.4),
            backdrop(1, 5, 0.6),
            backdrop(2, 6, 0.6),
        ]);
        let m = merged(&turn, opaque).expect("merged");
        assert_eq!(m.background.len(), 2);
        assert!((m.background[0].opacity - 0.76).abs() < 1e-6);
        assert_eq!(
            m.background[0].opacity(1.0),
            turn.background[0].opacity(1.0)
        );
        assert_eq!(m.background[1], turn.background[2]);
        assert_eq!(m.layers, turn.layers);
        // three alike: all in one
        let three = scene(vec![
            backdrop(1, 5, 0.5),
            backdrop(1, 5, 0.5),
            backdrop(1, 5, 0.5),
        ]);
        let m = merged(&three, opaque).expect("merged");
        assert_eq!(m.background.len(), 1);
        assert!((m.background[0].opacity - 0.875).abs() < 1e-6);
        // nothing to merge: other pictures, one not on the GPU yet, one not opaque, one
        // placed otherwise, one between
        assert!(
            merged(
                &scene(vec![backdrop(1, 5, 0.4), backdrop(2, 6, 0.6)]),
                opaque
            )
            .is_none()
        );
        assert!(
            merged(
                &scene(vec![backdrop(1, 0, 0.4), backdrop(1, 0, 0.6)]),
                opaque
            )
            .is_none()
        );
        assert!(
            merged(
                &scene(vec![backdrop(1, 9, 0.4), backdrop(1, 9, 0.6)]),
                opaque
            )
            .is_none()
        );
        let mut moved = backdrop(1, 5, 0.6);
        moved.x = 10.0;
        assert!(merged(&scene(vec![backdrop(1, 5, 0.4), moved]), opaque).is_none());
        let between = vec![
            backdrop(1, 5, 0.4),
            backdrop(2, 6, 0.5),
            backdrop(1, 5, 0.6),
        ];
        assert!(merged(&scene(between), opaque).is_none());
        assert!(merged(&scene(Vec::new()), opaque).is_none());
    }
}
