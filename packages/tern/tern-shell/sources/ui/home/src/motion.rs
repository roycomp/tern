// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Motion: every moving value is a critically damped spring, stepped by the time between the
//! frames as the display flips them. A spring retargeted mid-way keeps its speed, so a move is
//! interrupted smoothly (a second press while a row still glides), never restarted or queued;
//! and it settles without overshoot, so a focus ring never wobbles past a tile. Stepped by
//! its closed form, so a long frame (a missed flip, a test's jump of the clock) lands where
//! the motion would have been, never unstable.

/// How fast the springs settle, in radians a second: about 6.6/ω seconds to within 1% of the
/// way (the eye's "there"), 11/ω to rest within a twentieth of a pixel.
pub mod speed {
    /// Focus moving, a row or the page scrolling: there in about a third of a second.
    pub const MOVE: f32 = 19.0;
    /// A pill widening to show its word.
    pub const WIDEN: f32 = 17.0;
    /// Fades: a tab's content, a menu, a message.
    pub const FADE: f32 = 14.0;
    /// How many times as long the hero's transitions take as the rest's (a spring's time
    /// goes as 1/ω): Home's Movies and TV hero and Explore's, the same rate of frames.
    pub const HERO_SLOWER: f32 = 1.5;
    /// The hero changing (its backdrop and words cross-fading, on rotation or on the focus
    /// coming to rest on another title).
    pub const HERO_FADE: f32 = FADE / HERO_SLOWER;
    /// The hero's cluster rising and lowering (with the rows under it, which it sits on),
    /// and its buttons lighting under the focus.
    pub const HERO_MOVE: f32 = MOVE / HERO_SLOWER;
}

/// A value moving toward its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    omega: f32,
    /// What counts as "there", in its own units: the distance and the speed under which it
    /// rests on its target.
    rest: (f32, f32),
}

/// Close enough to call a value settled: the distance, and the speed a second. From there it
/// lands on its target in one step, so this is what the last step may be. A size or a place, as
/// a part of its way or a place in a list: under half a pixel of a bubble widening for the longest
/// word, in the frame the fade beside it ends in too (`speed::WIDEN`, `speed::FADE`).
const SETTLE: (f32, f32) = (0.003, 0.055);
/// A fade: where it stops showing (nothing fainter than a hundredth is drawn, `crate::layout`);
/// going on below it would draw frames that change nothing, over a film too.
const SETTLE_FADE: (f32, f32) = (0.01, 0.15);
/// A value in pixels.
const SETTLE_PIXELS: (f32, f32) = (0.05, 1.0);

impl Spring {
    /// At rest at `value`: how far something has grown, widened or moved (0 to 1), or a place
    /// in a list (an index, a column). Not for a light or an opacity ([`Spring::fade`]) or a
    /// value in pixels ([`Spring::pixels`]).
    pub fn new(value: f32, omega: f32) -> Spring {
        Spring {
            value,
            velocity: 0.0,
            target: value,
            omega,
            rest: SETTLE,
        }
    }

    /// As [`Spring::new`], for what fades or lights up (0 to 1).
    pub fn fade(value: f32, omega: f32) -> Spring {
        Spring {
            rest: SETTLE_FADE,
            ..Spring::new(value, omega)
        }
    }

    /// As [`Spring::new`], for a value in pixels (a scroll).
    pub fn pixels(value: f32, omega: f32) -> Spring {
        Spring {
            rest: SETTLE_PIXELS,
            ..Spring::new(value, omega)
        }
    }

    /// As [`Spring::new`], for a fraction (0 to 1) that carries something across hundreds
    /// of pixels (a screen's morph): it rests only within a ten-thousandth of its target (a
    /// tenth of a pixel over 1000), so nothing jumps the last stretch as it comes to rest.
    pub fn fraction(value: f32, omega: f32) -> Spring {
        Spring {
            rest: (1e-4, 2e-3),
            ..Spring::new(value, omega)
        }
    }

    /// Moves toward `target` from where it is, at the speed it has.
    pub fn to(&mut self, target: f32) {
        self.target = target;
    }

    /// Jumps to `value` and rests there.
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// `dt` seconds on: x(t) = target + (c1 + c2 t) e^(-ωt), c1 = x0 - target,
    /// c2 = v0 + ω c1; settled, it rests exactly on its target.
    pub fn step(&mut self, dt: f32) {
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return;
        }
        let dt = dt.max(0.0);
        let w = self.omega;
        let c1 = self.value - self.target;
        let c2 = self.velocity + w * c1;
        let e = (-w * dt).exp();
        self.value = self.target + (c1 + c2 * dt) * e;
        self.velocity = (c2 - w * (c1 + c2 * dt)) * e;
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    pub fn settled(&self) -> bool {
        (self.value - self.target).abs() < self.rest.0 && self.velocity.abs() < self.rest.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps of a 60 Hz display.
    const FRAME: f32 = 1.0 / 60.0;

    fn run(s: &mut Spring, seconds: f32) -> Vec<f32> {
        let mut out = Vec::new();
        let n = (seconds / FRAME).round() as usize;
        for _ in 0..n {
            s.step(FRAME);
            out.push(s.value);
        }
        out
    }

    #[test]
    fn a_move_settles_on_its_target_without_overshoot_within_a_third_of_a_second() {
        let mut s = Spring::pixels(0.0, speed::MOVE);
        s.to(348.0);
        let path = run(&mut s, 0.35);
        assert!(path.windows(2).all(|w| w[1] >= w[0]), "monotonic");
        assert!(path.iter().all(|&v| v <= 348.0), "no overshoot");
        assert!(
            s.value > 348.0 * 0.99,
            "there within a third of a second: {}",
            s.value
        );
        run(&mut s, 0.3);
        assert_eq!(s.value, 348.0, "and at rest soon after");
        assert!(s.settled());
        // most of the way in the first eighth of a second: a quick start, a soft landing
        let mut s = Spring::pixels(0.0, speed::MOVE);
        s.to(100.0);
        let path = run(&mut s, 0.125);
        assert!(*path.last().expect("frames") > 60.0, "{path:?}");
        assert!(path[0] > 1.0 && path[0] < 15.0, "eases in: {}", path[0]);
    }

    #[test]
    fn nothing_comes_to_rest_with_a_jump() {
        // a bubble opening or lighting up (the user, 2027-01-01: "a weird clunk toward the
        // end"): it came to rest from a twentieth of the way off, in one frame
        type Kind = fn(f32, f32) -> Spring;
        let kinds: [(Kind, f32); 2] = [(Spring::new, 0.0045), (Spring::fade, 0.0125)];
        for (kind, most) in kinds {
            for omega in [
                speed::MOVE,
                speed::WIDEN,
                speed::FADE,
                speed::HERO_MOVE,
                speed::HERO_FADE,
            ] {
                for (from, to) in [(0.0, 1.0), (1.0, 0.0), (3.0, 4.0)] {
                    let mut s = kind(from, omega);
                    s.to(to);
                    let (mut was, mut last) = (from, 0.0);
                    let mut frames = 0;
                    while !s.settled() {
                        s.step(FRAME);
                        last = (s.value - was).abs();
                        was = s.value;
                        frames += 1;
                        assert!(frames < 90, "at rest within a second and a half");
                    }
                    assert!(last < most, "{omega}, {from} to {to}: {last} at once");
                }
            }
        }
    }

    #[test]
    fn a_fraction_comes_to_rest_with_no_step_over_a_thousand_pixels() {
        let mut s = Spring::fraction(0.0, speed::HERO_MOVE);
        s.to(1.0);
        let mut was = 0.0;
        for _ in 0..240 {
            s.step(FRAME);
            // never back; and the frame that comes to rest moves under a pixel over 1000
            // (the spring's own step, then a tenth of a pixel onto the target)
            assert!((s.value - was) * 1000.0 >= -0.001);
            if s.settled() {
                assert!((1.0 - was) * 1000.0 < 1.0, "{was}");
                break;
            }
            was = s.value;
        }
        assert!(s.settled(), "at rest within four seconds");
    }

    #[test]
    fn a_retargeted_move_keeps_its_speed() {
        let mut s = Spring::pixels(0.0, speed::MOVE);
        s.to(100.0);
        run(&mut s, 0.05);
        let (v, speed) = (s.value, s.velocity);
        assert!(speed > 0.0);
        s.to(200.0);
        s.step(FRAME);
        assert!(s.value > v, "it goes on from where it was, no jump back");
        assert!(s.value - v < speed * FRAME * 1.6, "and no jump ahead");
        run(&mut s, 0.8);
        assert_eq!(s.value, 200.0);
    }

    #[test]
    fn a_long_frame_lands_where_the_motion_would_be() {
        let mut a = Spring::pixels(0.0, speed::MOVE);
        let mut b = a;
        a.to(50.0);
        b.to(50.0);
        run(&mut a, 0.1);
        b.step(0.1);
        assert!((a.value - b.value).abs() < 0.01);
        b.step(10.0);
        assert_eq!(b.value, 50.0);
        b.step(-1.0);
        assert_eq!(b.value, 50.0, "time never runs back");
    }

    #[test]
    fn the_hero_s_transitions_take_hero_slower_times_as_long() {
        // the time to within 1% of the way, at 60 Hz
        let there = |omega: f32| {
            let mut s = Spring::new(0.0, omega);
            s.to(1.0);
            let mut n = 0;
            while s.value < 0.99 {
                s.step(FRAME);
                n += 1;
            }
            n as f32 * FRAME
        };
        for (hero, rest) in [
            (speed::HERO_FADE, speed::FADE),
            (speed::HERO_MOVE, speed::MOVE),
        ] {
            let ratio = there(hero) / there(rest);
            assert!(
                (ratio - speed::HERO_SLOWER).abs() < 0.1,
                "{ratio} against {}",
                speed::HERO_SLOWER
            );
        }
        assert_eq!(speed::HERO_SLOWER, 1.5);
    }

    #[test]
    fn snapping_rests_at_once() {
        let mut s = Spring::new(3.0, speed::FADE);
        s.to(9.0);
        s.step(FRAME);
        s.snap(1.0);
        assert!(s.settled());
        assert_eq!((s.value, s.velocity, s.target), (1.0, 0.0, 1.0));
    }
}
