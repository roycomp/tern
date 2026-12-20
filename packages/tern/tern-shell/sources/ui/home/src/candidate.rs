// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Ways of drawing the same frame that are not shipped: each is off in the program (nothing
//! outside the tests can turn one on) and is there to be measured on the box's own GPU
//! against the shipped way, by the audit (`crate::audit`, `AUDIT_CANDIDATE`), which also
//! counts the pixels that come out different. One that the box's numbers favour is then
//! made the shipped way in a change of its own.
//!
//! Two that were looked at are not here, by the audit's counts (`audit::counts`): captures
//! put through the blur's targets together (in every frame with two captures the later one
//! redraws glass that samples the earlier, so none can share), and shapes cut round what
//! covers them (0.2 screens a frame hidden of 1.6, most of it the ground's one-read sheet,
//! and it could not apply to a capture or to the still part's copy).

/// Which candidates a renderer draws with. The default, none, is the shipped way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    /// A program for each group of shape kinds and for the output's curve, in place of the
    /// one shape program that switches on both for every pixel; a draw call is split where
    /// the group changes inside it.
    pub groups: bool,
    /// A shadow's interior, where its shader's result is its colour alone
    /// (`scene::shadow_interior`), drawn as a quad of its own that takes the shader's
    /// shortest way; the rest of the shadow as four quads round it.
    pub flat: bool,
    /// The way that was shipped until the captures were made defined: a capture's base
    /// invalidated before it is drawn into under a scissor, which saves a tiler the load of
    /// the tiles under the region and leaves what the base holds outside it undefined (the
    /// blur and the levels of detail read some of it). Kept to measure on the box what the
    /// load costs and what the pixels were.
    pub invalidated: bool,
}

#[cfg(test)]
impl Candidate {
    /// The candidates and what each is called in `AUDIT_CANDIDATE`.
    pub const NAMES: [&'static str; 3] = ["groups", "flat", "invalidated"];

    /// From names joined by `+` (`groups+flat`); `shipped` or nothing: none.
    pub fn parse(names: &str) -> Result<Candidate, String> {
        let mut c = Candidate::default();
        for name in names.split('+').map(str::trim).filter(|n| !n.is_empty()) {
            match name {
                "shipped" => {}
                "groups" => c.groups = true,
                "flat" => c.flat = true,
                "invalidated" => c.invalidated = true,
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
        let on = [self.groups, self.flat, self.invalidated];
        let names: Vec<&str> = Candidate::NAMES
            .iter()
            .zip(on)
            .filter_map(|(n, on)| on.then_some(*n))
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
        let c = Candidate::parse("groups + flat").expect("two candidates");
        assert!(c.groups && c.flat && !c.invalidated);
        assert_eq!(c.name(), "groups+flat");
        for n in Candidate::NAMES {
            let c = Candidate::parse(n).expect("a name of its own");
            assert_eq!(c.name(), n);
            assert_ne!(c, Candidate::default());
        }
        assert!(Candidate::parse("faster").is_err());
    }
}
