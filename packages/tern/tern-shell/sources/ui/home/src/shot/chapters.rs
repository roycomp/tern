// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of the chapters' marks on the seek bars, over the player's scenes: a film paused
//! with its overlay up or playing with a skip's thin bar, early or late in it, with the film's
//! own chapters or many made-up ones; and Settings on the skip of a video without chapters, on
//! the skips' steps and on their delay.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::playback::status::Chapter;

use super::Shot;
use crate::home::Home;
use crate::player::steps::{DELAY_KEY, STEPS_KEY};

/// What `Shot::Chapters` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChaptersShot {
    /// A seek bar.
    Bar {
        /// The thin bar, else the overlay's.
        thin: bool,
        late: bool,
        /// So many chapters, spread unevenly; none: the film's own.
        many: Option<u16>,
    },
    /// Settings on this setting of the skips, its list open (a number adjusted) or not.
    Setting { key: &'static str, open: bool },
}

impl ChaptersShot {
    /// `chapters-<overlay|thin>-<early|late>[-<how many>]`, `chapters-<setting|steps|delay>[-open]`.
    pub fn parse(s: &str) -> Option<ChaptersShot> {
        let mut it = s.strip_prefix("chapters-")?.split('-');
        let what = it.next()?;
        let mut setting = |key| {
            let open = it.next() == Some("open");
            Some(ChaptersShot::Setting { key, open })
        };
        let thin = match what {
            "overlay" => false,
            "thin" => true,
            "setting" => return setting("player.skip_without_chapters"),
            "steps" => return setting(STEPS_KEY),
            "delay" => return setting(DELAY_KEY),
            _ => return None,
        };
        let late = match it.next()? {
            "early" => false,
            "late" => true,
            _ => return None,
        };
        let many = match it.next() {
            Some(n) => Some(n.parse().ok()?),
            None => None,
        };
        Some(ChaptersShot::Bar { thin, late, many })
    }

    /// The scene it is over.
    pub fn scene(self) -> Shot {
        match self {
            ChaptersShot::Bar { thin: false, .. } => Shot::Playing,
            ChaptersShot::Bar { thin: true, .. } => Shot::PlayerSkip,
            ChaptersShot::Setting { .. } => Shot::Settings,
        }
    }

    /// Where the film stands.
    pub fn position(self) -> Duration {
        let late = matches!(self, ChaptersShot::Bar { late: true, .. });
        Duration::from_secs(if late { 6700 } else { 1330 })
    }

    /// The scene made this one: the chapters many, a late thin bar brought up by Up.
    pub fn show(self, home: &mut Home, now: Duration) {
        match self {
            ChaptersShot::Bar { thin, late, many } => {
                let media = home
                    .playing
                    .as_mut()
                    .and_then(|p| p.facts.media.as_deref_mut());
                if let (Some(n), Some(m)) = (many, media)
                    && let Some(d) = m.duration
                {
                    m.chapters = uneven(n, d);
                }
                if thin && late {
                    home.key(Key::Up, false, now);
                }
            }
            ChaptersShot::Setting { key, open } => {
                super::settings_row(home, key);
                if open {
                    home.key(Key::Select, false, now);
                }
            }
        }
    }
}

/// `n` chapters over `d`, closer together in places.
fn uneven(n: u16, d: Duration) -> Vec<Chapter> {
    (0..n)
        .map(|i| {
            let t = f64::from(i) / f64::from(n.max(1));
            let wave = 0.045 * (t * 19.0).sin();
            Chapter {
                start: d.mul_f64((t + wave * t * (1.0 - t)).clamp(0.0, 1.0)),
                title: String::new(),
            }
        })
        .collect()
}
