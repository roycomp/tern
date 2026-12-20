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
//! - `once`: while Settings turns in over Home, or out, what lies beneath its pane is
//!   blurred once for the whole turn and not again in each frame (`crate::render`,
//!   "A pane's turn"): the pane's glass is a window onto that one blurred picture. The
//!   scrim is folded into what it darkens, and the pane's glass is drawn in two parts, its
//!   rim by the glass's program and its flat inside by a small one. The frames of the turn
//!   differ a little from the shipped ones; the frame at rest is drawn the shipped way.

/// Which candidates a renderer draws with. The default, none, is the shipped way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    pub once: bool,
}

#[cfg(test)]
impl Candidate {
    /// The candidates and what each is called in `AUDIT_CANDIDATE`.
    pub const NAMES: [&'static str; 1] = ["once"];

    /// From names joined by `+`; `shipped` or nothing: none.
    pub fn parse(names: &str) -> Result<Candidate, String> {
        let mut c = Candidate::default();
        for name in names.split('+').map(str::trim).filter(|n| !n.is_empty()) {
            match name {
                "once" => c.once = true,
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
        let names: Vec<&str> = [(self.once, "once")]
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
        assert!(Candidate::parse("faster").is_err());
    }
}
