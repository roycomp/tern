// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Skipping by steps (the user, 2026-12-31): Left and Right with nothing up, Rewind and Fast
//! forward. The steps and the wait are the core's settings ([`Steps::of`]), followed as they
//! change.
//!
//! - Presses count, on +1 and back -1 from 0, and the skip is the step the count comes to
//!   ([`Steps::total`]): the shortest at one press, the next longer at two, past the longest that
//!   one once more for each. It is the whole way from where the skipping began, not a sum of the
//!   steps; a press the other way takes one off, and at 0 there is nothing to skip.
//! - It is asked of the core once, the setting's delay after the last press ([`Player::tick`]);
//!   until then it waits, and the position shown is where it will land. Without a delay each press
//!   asks at once for what its count adds, and counts on while the presses come within
//!   [`COUNTS_FOR`] of each other.
//! - Any other skip asks the waiting one first; a pause, a list or a track chosen leave it
//!   waiting. It is the player's, so it goes with the session: never asked of another.
//! - A direction without a step on: its keys do nothing.

use std::time::Duration;

use tern_api::playback::PlaybackRequest;
use tern_api::settings::{ListItem, Snapshot, Value};

use super::{Out, Player, SEEK_REPEAT, moved_by};

/// The core's setting for the steps ([`tern_api::settings::SKIP_STEPS`]).
pub const STEPS_KEY: &str = "player.skip_steps";
/// The core's setting for how long after the last press the skip is asked, in milliseconds.
pub const DELAY_KEY: &str = "player.skip_delay";
/// What they are when the core's settings lack them (the core's own defaults).
const STEP_DEFAULT: i64 = 10;
const DELAY_DEFAULT: Duration = Duration::from_millis(750);
/// Without a delay, presses this close to each other count on.
pub const COUNTS_FOR: Duration = Duration::from_secs(1);

/// The steps that are on, and how long a skip waits for another press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Steps {
    /// In seconds, shortest first.
    back: Vec<i64>,
    on: Vec<i64>,
    delay: Duration,
}

impl Default for Steps {
    fn default() -> Steps {
        Steps {
            back: vec![STEP_DEFAULT],
            on: vec![STEP_DEFAULT],
            delay: DELAY_DEFAULT,
        }
    }
}

/// The steps switched on among the setting's items: those back and those on, in seconds,
/// shortest first.
pub fn switched_on(items: &[ListItem]) -> (Vec<i64>, Vec<i64>) {
    let mut all: Vec<i64> = items
        .iter()
        .filter(|i| i.on)
        .filter_map(|i| i.item.parse::<i32>().ok())
        .map(i64::from)
        .collect();
    all.sort_by_key(|s| s.abs());
    all.dedup();
    let back = all.iter().filter(|s| **s < 0).map(|s| -s).collect();
    let on = all.into_iter().filter(|s| *s > 0).collect();
    (back, on)
}

impl Steps {
    /// As the core's settings have them; a setting they lack (or hold as something else) at its
    /// default.
    pub fn of(settings: &Snapshot) -> Steps {
        let mut out = Steps::default();
        if let Some(Value::List(items)) = settings.get(STEPS_KEY).map(|s| &s.value) {
            (out.back, out.on) = switched_on(items);
        }
        if let Some(Value::Number(n)) = settings.get(DELAY_KEY).map(|s| &s.value) {
            out.delay = Duration::from_millis((*n).clamp(0, 10_000) as u64);
        }
        out
    }

    /// The steps the way a count goes.
    fn towards(&self, count: i32) -> &[i64] {
        if count < 0 { &self.back } else { &self.on }
    }

    /// What a count of presses comes to, in milliseconds, back when negative.
    fn total(&self, count: i32) -> i64 {
        let steps = self.towards(count);
        let Some(longest) = steps.last() else {
            return 0;
        };
        let n = count.unsigned_abs() as usize;
        let secs = match n.checked_sub(1) {
            None => 0,
            Some(i) => match steps.get(i) {
                Some(s) => *s,
                None => longest.saturating_mul((n - steps.len() + 1) as i64),
            },
        };
        secs.saturating_mul(1000) * i64::from(count.signum())
    }
}

/// The presses counted so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Count {
    presses: i32,
    /// Of their skip, in milliseconds: what was asked already (without a delay), and what waits
    /// to be asked, at `due`; 0: nothing does.
    asked: i64,
    waits: i64,
    due: Duration,
    /// The last press.
    last: Duration,
}

impl Player {
    /// The skip waiting to be asked, in milliseconds.
    pub(super) fn waiting(&self) -> Option<i64> {
        self.count.map(|c| c.waits).filter(|w| *w != 0)
    }

    /// When it is to be asked.
    pub(super) fn waits_until(&self) -> Option<Duration> {
        self.count.filter(|c| c.waits != 0).map(|c| c.due)
    }

    /// A step key pressed or held, `by` 1 on or -1 back: counted (a held one at most every
    /// [`SEEK_REPEAT`]), the thin bar up unless the overlay shows, on where the skip lands.
    pub(super) fn step(&mut self, by: i32, repeat: bool, now: Duration) -> Out {
        if self.steps.towards(by).is_empty() {
            return Out::default();
        }
        if !self.overlay_visible(now) {
            self.bar_from = Some(now);
        }
        self.bar_chapter = false;
        let due = now + self.steps.delay;
        if repeat && self.held_too_soon(now) {
            // held on: not a press of its own, but not the last one's end either
            if let Some(c) = &mut self.count {
                (c.due, c.last) = (due, now);
            }
            return Out::default();
        }
        self.last_seek = Some(now);
        self.offers.sought();
        let was = self
            .count
            .filter(|c| c.waits != 0 || now.saturating_sub(c.last) <= COUNTS_FOR)
            .unwrap_or_default();
        let presses = was.presses.saturating_add(by);
        let total = self.steps.total(presses);
        let count = Count {
            presses,
            asked: was.asked,
            waits: total - was.asked,
            due,
            last: now,
        };
        self.count = Some(count);
        let mut out = Out::default();
        if self.steps.delay.is_zero() {
            out.requests.extend(self.ask_waiting(now));
            self.count = Some(Count {
                asked: total,
                waits: 0,
                ..count
            });
        }
        out
    }

    /// Whether a held key's repeat at `now` comes too soon after the last skip key to be one.
    pub(super) fn held_too_soon(&self, now: Duration) -> bool {
        self.last_seek
            .is_some_and(|t| now.saturating_sub(t) < SEEK_REPEAT)
    }

    /// The waiting skip asked now, if one waits; the next press counts afresh.
    pub(super) fn ask_waiting(&mut self, now: Duration) -> Option<PlaybackRequest> {
        let waiting = self.waiting();
        self.count = None;
        let millis = waiting?;
        let from = self.skip_from(now);
        self.aim(moved_by(from, millis, self.duration()), now);
        Some(PlaybackRequest::SeekBy {
            session: self.session,
            millis,
        })
    }
}
