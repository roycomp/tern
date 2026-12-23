// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Ways of drawing the same frame that are not shipped: each is off in the program (nothing
//! outside the tests can turn one on) and is there to be measured on the box's own GPU
//! against the shipped way, by the audit (`crate::audit`, `AUDIT_CANDIDATE`), which also
//! counts the pixels that come out different (`audit::pixels`, `AUDIT_PIXELS=diff`). One
//! that the box's numbers favour is then made the shipped way in a change of its own.
//!
//! What was here and is not any more (the Pi 5, 2026-12-20, 2970 frames at 1920x1080):
//! - a program for each group of shape kinds and each curve of the output, in place of one
//!   program that switched on both for every pixel: 6.09 ms of GPU a frame against 7.39,
//!   no frame differing. It is the shipped way now (`shaders::group_fs`).
//! - `merged`, a backdrop that the ground holds twice in a row laid once at the two's
//!   opacity together: a show opens at 12.8 ms of GPU a frame (13.8 at worst) against 16.8
//!   (18.0), and closes at 12.2 (12.7) against 16.5 (17.2); 86 of the 2970 frames differ on
//!   V3D, by 4 of 255 at most. It is the shipped way now (`ground::merged`).
//! - `once` (measured 2026-12-23: 5 runs, 1080p SDR, Mesa 26.3.2, kernel 6.18.68), while
//!   Settings turns in over Home, or out, what lies beneath its pane blurred once for the
//!   whole turn and not again in each frame: Settings opens at 11.9 ms of GPU a frame (20.8
//!   at worst: the one frame of its 22 drawn whole, at rest after the turn; the other 21
//!   are under 13) against 22.4 (22.7), and closes at 11.8 (12.4) against 22.0 (23.1); 42
//!   of 2848 frames differ on V3D, in SDR and in PQ, all inside the pane, by 3 of 255 at
//!   most. It is the shipped way now (`crate::once`).
//! - `interior`, the glass's and the fills' pixels deep inside a box-like shape taking a
//!   short way through the shader: the same pixels on V3D in SDR and PQ, and no gain.
//!   Dropped.
//! - a shadow's one-colour interior as a quad of its own: 1 % slower, and 1 of 255 off in
//!   1279 frames on the build machine. Dropped.
//! - a capture's target invalidated before it is drawn into (the way before the captures
//!   were made defined): no faster. Dropped.
//! - by the audit's counts alone: captures put through the blur's targets together (in
//!   every frame with two captures the later one redraws glass that samples the earlier,
//!   so none can share), and shapes cut round what covers them (0.2 screens a frame hidden
//!   of 1.6).
//!
//! What is here (2026-12-20, not measured on the box yet):
//! - `once-wizard` (round 5): what Settings' own turn does now (`crate::once`), for the
//!   setup wizard's turns onto Settings' pane and off it (Continue on the TV, Back from its
//!   first part, on to SSH from its last), where Home's page and its bars fade beneath the
//!   pane at shares of their own: up to four pictures blurred ahead (with and without the
//!   page, with and without the bars) mixed bilinearly. On the build machine 21 of 15399
//!   frames differ, all of the turn onto Settings' pane, inside the pane's glass, by 2 of
//!   255 at most.
//! - `parts` (round 5): a box-like glass's flat inside drawn by the small program in every
//!   frame, its rim by the glass's, under scissors, from the shape's own vertices: the same
//!   arithmetic, but on the build machine 783 of 15387 frames differ by 1 of 255 (1567
//!   pixels in all, at most 14 in a frame). What it saves on V3D is the question:
//!   `interior` (a short way in the same program) saved 0.7 ms of 17.8.

/// Which candidates a renderer draws with. The default, none, is the shipped way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    /// The setup wizard's turns between its own pane and Settings' (Home's page and bars
    /// fading beneath at shares of their own) drawn as Settings' own turn is: `crate::once`.
    pub once_wizard: bool,
    /// A box-like glass's flat inside drawn by a small program of its own in every frame
    /// (`render::flat_inside`), its rim by the glass's: the same arithmetic, but not the
    /// same pixels on every driver.
    pub parts: bool,
}

#[cfg(test)]
impl Candidate {
    /// The candidates and what each is called in `AUDIT_CANDIDATE`.
    pub const NAMES: [&'static str; 2] = ["once-wizard", "parts"];

    /// From names joined by `+`; `shipped` or nothing: none.
    pub fn parse(names: &str) -> Result<Candidate, String> {
        let mut c = Candidate::default();
        for name in names.split('+').map(str::trim).filter(|n| !n.is_empty()) {
            match name {
                "once-wizard" => c.once_wizard = true,
                "parts" => c.parts = true,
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
        let names: Vec<&str> = [(self.once_wizard, "once-wizard"), (self.parts, "parts")]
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
        let both = Candidate::parse("parts + once-wizard").expect("two");
        assert_eq!(both.name(), "once-wizard+parts");
        assert!(Candidate::parse("faster").is_err());
        assert!(Candidate::parse("once").is_err(), "it ships");
    }
}
