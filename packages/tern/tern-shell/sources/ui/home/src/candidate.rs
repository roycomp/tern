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

/// Which candidates a renderer draws with. The default, none, is the shipped way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {}

#[cfg(test)]
impl Candidate {
    /// The candidates and what each is called in `AUDIT_CANDIDATE`.
    pub const NAMES: [&'static str; 0] = [];

    /// From names joined by `+`; `shipped` or nothing: none.
    pub fn parse(names: &str) -> Result<Candidate, String> {
        let c = Candidate::default();
        for name in names.split('+').map(str::trim).filter(|n| !n.is_empty()) {
            if name != "shipped" {
                return Err(format!(
                    "no candidate '{name}': {} (joined by +), or shipped",
                    Candidate::NAMES.join(", ")
                ));
            }
        }
        Ok(c)
    }

    /// Its names joined by `+`; `shipped` for none.
    pub fn name(&self) -> String {
        "shipped".to_string()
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
