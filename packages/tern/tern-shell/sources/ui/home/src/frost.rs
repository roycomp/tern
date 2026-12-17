// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The glass's frost: one value, 0 to 100 percent, the core's setting `ui.glass_frost`
//! (default 30). At 100 the glass is Home's full look: the backdrop blurred through every
//! pass, tinted, lifted, with a sheen. At 0 it is nearly clear: the backdrop barely blurred,
//! a faint tint, no lift; the bend, the rim of light and the specular stay, so it still reads
//! as glass. In between it moves smoothly.
//!
//! What it costs: the blur is made once and again only when the frost changes (a key in
//! Settings), never a frame; less frost makes it with fewer passes ([`blur_plan`]), and the
//! glass samples one texture whatever the frost, so no frame does more work than at 100.

use tern_api::settings::{Lock, Snapshot, Value};

/// The core's setting.
pub const KEY: &str = "ui.glass_frost";
/// The setting's default, percent (the core's own default for `ui.glass_frost`), for a core
/// whose settings lack it.
pub const DEFAULT_PERCENT: u8 = 30;
/// A step of the control in Settings (the setting's own step).
pub const STEP_PERCENT: u8 = 10;
/// The core's switch for the glass's blur (`ui.glass_blur`, on by default): off, no blur is
/// made at all (no blurred copy, no levels of detail, no capture blurred) and the glass
/// samples the sharp scene; its bend, rim, tint and light stay.
pub const BLUR_KEY: &str = "ui.glass_blur";
/// The core's switch for the debug overlay (`ui.debug_overlay`, off by default):
/// `crate::overlay`.
pub const OVERLAY_KEY: &str = "ui.debug_overlay";

/// The core's setting for how long Home's hero stays before the next, in seconds
/// (`interface.hero_seconds`, 4 to 30, 8 by default).
pub const HERO_KEY: &str = "interface.hero_seconds";
/// The hero's time when the core's settings lack it (the core's own default).
pub const HERO_DEFAULT: std::time::Duration = std::time::Duration::from_secs(8);

/// How long the hero stays, from the core's settings; [`HERO_DEFAULT`] when they lack it (or
/// hold it as something other than a number). Never under a second.
pub fn hero_every(settings: &Snapshot) -> std::time::Duration {
    match settings.get(HERO_KEY).map(|s| &s.value) {
        Some(Value::Number(n)) => std::time::Duration::from_secs((*n).clamp(1, 3600) as u64),
        Some(
            Value::Switch(_)
            | Value::Choice(_)
            | Value::Text(_)
            | Value::List(_)
            | Value::Info(_)
            | Value::Secret { .. },
        )
        | None => HERO_DEFAULT,
    }
}

/// A switch of the core's settings; none when they lack it (or hold it as something other
/// than a switch): Home then keeps its own default.
pub fn switch(settings: &Snapshot, key: &str) -> Option<bool> {
    match &settings.get(key)?.value {
        Value::Switch(on) => Some(*on),
        Value::Choice(_)
        | Value::Number(_)
        | Value::Text(_)
        | Value::List(_)
        | Value::Info(_)
        | Value::Secret { .. } => None,
    }
}

/// The setting as the core has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frost {
    /// Percent, 0 to 100.
    pub percent: u8,
    /// Set by the box's configuration (or read-only): the control can't change it.
    pub fixed: bool,
}

/// The frost in the core's settings; none when they lack it (or hold it as something other
/// than a number).
pub fn frost(settings: &Snapshot) -> Option<Frost> {
    let s = settings.get(KEY)?;
    let Value::Number(n) = s.value else {
        return None;
    };
    let fixed = match s.lock {
        Lock::Open | Lock::Auto => false,
        Lock::Fixed { .. } | Lock::ReadOnly => true,
    };
    Some(Frost {
        percent: n.clamp(0, 100) as u8,
        fixed,
    })
}

/// A frost (0.0 to 1.0) as the percent the setting keeps.
#[cfg(test)]
pub fn percent(frost: f32) -> u8 {
    (frost.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// One step less frost: down to the step below (a value between steps goes to the one
/// under it), never under 0.
pub fn less(p: u8) -> u8 {
    let p = p.min(100);
    p.div_ceil(STEP_PERCENT).saturating_sub(1) * STEP_PERCENT
}

/// One step more: up to the step above, never over 100.
pub fn more(p: u8) -> u8 {
    ((p.min(100) / STEP_PERCENT + 1) * STEP_PERCENT).min(100)
}

/// How the blur the glass samples is made for a frost. The background drawn at a quarter of
/// the frame is level 0; each level goes down a size (the dual filter's down pass) and comes
/// back up. The deepest up pass is blended over what its target held (the level above, not
/// blurred further) by `weight`, so the blur grows smoothly between levels:
///
/// - `levels` 0: the quarter-size background as it is (no pass);
/// - 1: down to 1/8, up to 1/4 blended by `weight` (2 passes);
/// - 2: down to 1/8 and 1/16, up to 1/8 blended by `weight`, up to 1/4 (4 passes, as at 100
///   with `weight` 1: the full blur, exactly the passes Home made before the setting).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurPlan {
    pub levels: u8,
    pub weight: f32,
}

#[cfg(test)]
impl BlurPlan {
    /// The passes it draws.
    pub fn passes(self) -> u8 {
        2 * self.levels
    }
}

pub fn blur_plan(frost: f32) -> BlurPlan {
    let f = if frost.is_finite() {
        frost.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if f <= 0.0 {
        BlurPlan {
            levels: 0,
            weight: 0.0,
        }
    } else if f <= 0.5 {
        BlurPlan {
            levels: 1,
            weight: f / 0.5,
        }
    } else {
        BlurPlan {
            levels: 2,
            weight: (f - 0.5) / 0.5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_cores_setting() {
        let mut snap = tern_api::fake::FakeCore::new().settings();
        assert_eq!(
            frost(&snap),
            Some(Frost {
                percent: DEFAULT_PERCENT,
                fixed: false
            })
        );
        let Some(s) = snap.settings.iter_mut().find(|s| s.key.as_str() == KEY) else {
            panic!("the fake core has the setting");
        };
        s.value = Value::Number(130);
        s.lock = Lock::Fixed {
            variable: "TERN_UI_GLASS_FROST".to_string(),
            value: "130".to_string(),
        };
        assert_eq!(
            frost(&snap),
            Some(Frost {
                percent: 100,
                fixed: true
            })
        );
        snap.settings.retain(|s| s.key.as_str() != KEY);
        assert_eq!(frost(&snap), None);
        assert_eq!(percent(-1.0), 0);
        assert_eq!(percent(0.55), 55);
        assert_eq!(percent(2.0), 100);
    }

    #[test]
    fn it_reads_the_cores_switches_and_keeps_its_default_without_them() {
        let mut snap = tern_api::fake::FakeCore::new().settings();
        assert_eq!(switch(&snap, BLUR_KEY), Some(true));
        assert_eq!(switch(&snap, OVERLAY_KEY), Some(false));
        assert_eq!(switch(&snap, KEY), None, "a number isn't a switch");
        if let Some(s) = snap
            .settings
            .iter_mut()
            .find(|s| s.key.as_str() == BLUR_KEY)
        {
            s.value = Value::Switch(false);
        }
        assert_eq!(switch(&snap, BLUR_KEY), Some(false));
        snap.settings.retain(|s| s.key.as_str() != BLUR_KEY);
        assert_eq!(switch(&snap, BLUR_KEY), None);
    }

    #[test]
    fn steps_are_tens_and_stop_at_the_ends() {
        assert_eq!(less(50), 40);
        assert_eq!(more(50), 60);
        assert_eq!(less(55), 50);
        assert_eq!(more(55), 60);
        assert_eq!(less(0), 0);
        assert_eq!(less(5), 0);
        assert_eq!(more(100), 100);
        assert_eq!(more(95), 100);
        assert_eq!(more(250), 100);
        let mut p = 0;
        for want in (10..=100).step_by(10) {
            p = more(p);
            assert_eq!(p, want);
        }
    }

    #[test]
    fn the_full_frost_is_the_full_blur_and_none_is_no_pass() {
        assert_eq!(
            blur_plan(1.0),
            BlurPlan {
                levels: 2,
                weight: 1.0
            }
        );
        assert_eq!(blur_plan(1.0).passes(), 4);
        assert_eq!(blur_plan(0.0).passes(), 0);
        assert_eq!(blur_plan(f32::NAN), blur_plan(1.0));
    }

    #[test]
    fn less_frost_never_takes_more_passes_and_the_blur_grows_smoothly() {
        let mut last = blur_plan(0.0);
        for i in 1..=100 {
            let p = blur_plan(i as f32 / 100.0);
            assert!(p.passes() >= last.passes(), "{i}");
            assert!(p.passes() <= blur_plan(1.0).passes());
            // the blur's amount: levels and the blend into the deepest one, never going back
            let amount = |b: BlurPlan| match b.levels {
                0 => 0.0,
                l => f32::from(l - 1) + b.weight,
            };
            assert!(amount(p) >= amount(last), "{i}");
            assert!(amount(p) - amount(last) <= 0.021, "{i}: a jump");
            last = p;
        }
        // where the levels meet, the same blur: one level fully, or two with nothing blended
        assert_eq!(blur_plan(0.5).weight, 1.0);
        assert!(blur_plan(0.501).weight < 0.01);
    }
}
