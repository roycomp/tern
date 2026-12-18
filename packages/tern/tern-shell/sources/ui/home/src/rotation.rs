// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A hero's rotation, as data (docs/ui/design.md, "Home" and "Explore"): the heroes shown
//! last, the oldest first (at most [`HISTORY`]), which of them shows, and when the hero last
//! changed or last held the focus. Each move on shows the next of those shown before, else a
//! new pick at random from a pool (the Movies and TV tabs' recently added, an Explore half's
//! Popular), neither the one showing nor, while there are others, one shown lately; each move
//! back the one before. The same for the Movies and TV tabs (by item id) and for Explore's
//! halves (by TMDB id); when it moves is the caller's (`crate::home`).

use std::time::Duration;

/// The heroes Left on Play steps back through.
pub const HISTORY: usize = 10;

/// A number mixed well (splitmix64's finish): a pick from a seed and a count.
pub fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rotation<T> {
    /// The heroes shown last, the oldest first (at most [`HISTORY`]).
    pub history: Vec<T>,
    /// Which of them shows.
    pub at: usize,
    /// When the hero last changed, or last held the focus: it changes the hero's interval
    /// later.
    pub since: Duration,
    /// Heroes picked so far (each pick's number mixes into the next).
    picks: u64,
}

impl<T> Default for Rotation<T> {
    fn default() -> Rotation<T> {
        Rotation {
            history: Vec::new(),
            at: 0,
            since: Duration::ZERO,
            picks: 0,
        }
    }
}

impl<T: Copy + PartialEq> Rotation<T> {
    /// The pool is now `pool` and the hero `hero` (it was `was`): the heroes shown that are
    /// still there kept, a new hero last among them, and that one showing.
    pub fn follow(&mut self, pool: &[T], was: Option<T>, hero: Option<T>) {
        self.history.retain(|id| pool.contains(id));
        if let Some(h) = hero
            && was != Some(h)
        {
            self.history.retain(|id| *id != h);
            self.history.push(h);
            while self.history.len() > HISTORY {
                self.history.remove(0);
            }
        }
        self.at = hero
            .and_then(|h| self.history.iter().position(|id| *id == h))
            .unwrap_or(self.history.len().saturating_sub(1));
    }

    /// The next pick from `pool` (`salt` tells one rotation from another): at random,
    /// neither `hero` nor (while there are others) one shown lately.
    pub fn pick(&self, pool: &[T], hero: Option<T>, salt: u64) -> Option<T> {
        let fresh: Vec<T> = pool
            .iter()
            .copied()
            .filter(|id| !self.history.contains(id))
            .collect();
        let pool: Vec<T> = if fresh.is_empty() {
            pool.iter()
                .copied()
                .filter(|id| Some(*id) != hero)
                .collect()
        } else {
            fresh
        };
        if pool.is_empty() {
            return None;
        }
        let pick = mix(salt ^ (self.picks + 1)) % pool.len() as u64;
        pool.get(pick as usize).copied()
    }

    /// The hero after a move on: the next of those shown, else the next pick (for its
    /// pictures to be fetched ahead).
    pub fn upcoming(&self, pool: &[T], hero: Option<T>, salt: u64) -> Option<T> {
        self.history
            .get(self.at + 1)
            .copied()
            .or_else(|| self.pick(pool, hero, salt))
    }

    /// Moved on at `now`: the next of those shown, else a new pick, remembered. The hero
    /// now, or none when there is no other.
    pub fn on(&mut self, pool: &[T], hero: Option<T>, salt: u64, now: Duration) -> Option<T> {
        let id = match self.history.get(self.at + 1).copied() {
            Some(id) => {
                self.at += 1;
                id
            }
            None => {
                let id = self.pick(pool, hero, salt)?;
                self.picks += 1;
                self.history.push(id);
                while self.history.len() > HISTORY {
                    self.history.remove(0);
                }
                self.at = self.history.len() - 1;
                id
            }
        };
        self.since = now;
        Some(id)
    }

    /// Moved back at `now`: the hero shown before, or none at the first.
    pub fn back(&mut self, now: Duration) -> Option<T> {
        if self.at == 0 || self.history.is_empty() {
            return None;
        }
        self.at = (self.at - 1).min(self.history.len() - 1);
        self.since = now;
        self.history.get(self.at).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_secs(5);

    #[test]
    fn moving_on_picks_new_ones_until_all_were_shown_and_back_retraces_them() {
        let pool = [1_u64, 2, 3, 4];
        let mut r = Rotation::default();
        r.follow(&pool, None, Some(1));
        assert_eq!((r.history.clone(), r.at), (vec![1], 0));
        let mut hero = Some(1);
        for _ in 0..3 {
            hero = r.on(&pool, hero, 7, NOW);
        }
        let mut seen = r.history.clone();
        seen.sort_unstable();
        assert_eq!(seen, vec![1, 2, 3, 4], "each once before any again");
        assert_eq!(r.since, NOW);
        let last = r.history[3];
        assert_eq!(r.back(NOW), Some(r.history[2]));
        assert_eq!(r.on(&pool, hero, 7, NOW), Some(last), "on: the next shown");
        // past all of them: never the one showing
        assert_ne!(r.on(&pool, Some(last), 7, NOW), Some(last));
    }

    #[test]
    fn a_pool_of_one_has_nothing_to_move_to_and_the_history_is_bounded() {
        let mut r = Rotation::default();
        r.follow(&[9_u64], None, Some(9));
        assert_eq!(r.on(&[9], Some(9), 1, NOW), None);
        assert_eq!(r.back(NOW), None);
        let pool: Vec<u64> = (0..40).collect();
        let mut hero = None;
        for _ in 0..30 {
            hero = r.on(&pool, hero, 3, NOW);
        }
        assert_eq!((r.history.len(), r.at), (HISTORY, HISTORY - 1));
    }
}
