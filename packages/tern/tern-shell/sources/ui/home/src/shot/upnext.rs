// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of what an episode offers over the video (`crate::player::upnext`): the button that
//! skips its title sequence and the next episode's card, with its still or without, its name
//! short or long, alone or with a skip's thin bar up.

use std::time::Duration;

use tern_api::library::{Marks, Title};

use super::Shot;
use crate::home::Home;
use crate::player::BAR_FOR;

/// What `Shot::Offers` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OffersShot {
    card: bool,
    still: bool,
    long: bool,
    bar: bool,
}

/// How long the card says it is to the next episode.
const LEFT: Duration = Duration::from_secs(41);

impl OffersShot {
    /// `skip-intro[-bar]`, `up-next[-nostill][-long][-bar]`.
    pub fn parse(s: &str) -> Option<OffersShot> {
        let (card, rest) = match s.strip_prefix("up-next") {
            Some(rest) => (true, rest),
            None => (false, s.strip_prefix("skip-intro")?),
        };
        let mut shot = OffersShot {
            card,
            still: true,
            long: false,
            bar: false,
        };
        for word in rest.split('-').skip(1) {
            match word {
                "nostill" if card => shot.still = false,
                "long" if card => shot.long = true,
                "bar" => shot.bar = true,
                _ => return None,
            }
        }
        (rest.is_empty() || rest.starts_with('-')).then_some(shot)
    }

    /// The scene it is over: a file playing, skipped on in.
    pub fn scene(self) -> Shot {
        Shot::PlayerSkip
    }

    /// The scene made this one; the time it is then.
    pub fn show(self, home: &mut Home, now: Duration) -> Duration {
        let now = if self.bar { now } else { now + BAR_FOR };
        let Some(p) = home.playing.as_mut() else {
            return now;
        };
        let at = p.position(now).unwrap_or_default();
        if let Some(m) = p.facts.media.as_deref_mut() {
            m.duration = Some(at + LEFT);
        }
        let mut next = super::art_episodes(100, 1).into_iter().nth(2);
        if let Some(i) = next.as_mut() {
            if !self.still {
                i.artwork = None;
            }
            if self.long
                && let Some(d) = i.details.as_deref_mut()
            {
                d.title =
                    "The Night the Lighthouse Keeper Counted Every Boat Home Again".to_string();
            }
            if let Title::Episode { hint, .. } = &mut i.title {
                *hint = None;
            }
        }
        let marks = Marks {
            intro: (!self.card).then_some((at.saturating_sub(LEFT), at + LEFT)),
            credits: self.card.then_some(at),
            next,
        };
        p.set_marks(Box::new(marks));
        home.tick(now);
        now
    }
}
