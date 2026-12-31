// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Up next and Skip intro (docs/decisions/0022-up-next-and-skip-intro.md): what an episode
//! offers over the video, by its marks ([`Marks`], the core's) and where playback is.
//!
//! - **Skip intro** shows while the position is in the title sequence, until under
//!   [`SKIP_LEAST`] of it is left: OK seeks to its end, Back puts it away for the session.
//! - **Up next** shows from the credits on, when there is a next episode: OK plays it at once,
//!   Back puts it away for the session. Left alone, or never seen, the next one plays once the
//!   file has finished; put away, it doesn't.
//! - OK is either's only [`OFFER_READY`] after it came up; until then it pauses as ever: it was
//!   meant for the video.
//! - Neither shows while the overlay does, nor while the file is paused; every key but OK and
//!   Back keeps its meaning.
//!
//! With nothing over the video nothing is drawn and the loop sleeps: where playback is, is
//! reckoned from the core's last progress ([`Player::position`]), which is asked once more
//! [`LOOK_BEFORE`] ahead of the mark it runs to (a stall may have held it back) and else only
//! every [`LOOK_EVERY`] while the clock doesn't run or an offer shows.

use std::time::Duration;

use tern_api::library::{Item as LibItem, Marks};
use tern_api::playback::PlaybackRequest;
use tern_api::playback::status::PlayState;

use super::{Out, Player, SAMPLE_EVERY};

/// The least of the title sequence worth a button.
pub const SKIP_LEAST: Duration = Duration::from_secs(3);
/// The progress is asked this long before the position is reckoned to reach a mark.
pub const LOOK_BEFORE: Duration = Duration::from_secs(2);
/// The progress is asked this often while an offer shows alone, or while a mark is ahead and
/// the clock doesn't run.
pub const LOOK_EVERY: Duration = Duration::from_secs(5);
/// An answer this close to when the progress would be asked is as good.
const LOOK_SLACK: Duration = Duration::from_millis(500);
/// The countdown goes back a second only when more than this much came back (a seek, a stall):
/// not for the little by which two answers differ.
const COUNT_SLACK: Duration = Duration::from_millis(500);

/// How long an offer is up before OK is its own, each time it comes up.
pub const OFFER_READY: Duration = Duration::from_secs(1);

/// What shows at the bottom right of the video, drawn focused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Offer {
    /// The button that skips the title sequence.
    Intro,
    /// The card of the next episode.
    Next,
}

/// An episode's marks, and what the person did with what they offer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Offers {
    marks: Option<Box<Marks>>,
    /// Back put the button, the card away.
    intro_away: bool,
    next_away: bool,
    /// The title sequence was skipped by the button: where the seek lands (a little before
    /// its end, at the worst) doesn't bring the button back; the person's own seek may.
    skipped: bool,
    /// When the progress was last asked.
    pub asked: Option<Duration>,
    /// What showed when the time was last looked at, and the seconds the card said.
    seen: Option<Offer>,
    /// Since when what shows has been up.
    since: Option<Duration>,
    left: Option<u64>,
}

impl Offers {
    fn intro(&self) -> Option<(Duration, Duration)> {
        self.marks
            .as_deref()?
            .intro
            .filter(|_| !self.intro_away && !self.skipped)
    }

    fn next(&self) -> Option<&LibItem> {
        self.marks
            .as_deref()?
            .next
            .as_ref()
            .filter(|_| !self.next_away)
    }

    fn credits(&self) -> Option<Duration> {
        self.next()?;
        self.marks.as_deref()?.credits
    }

    /// The person sought, or the button's seek was refused: the title sequence is offered
    /// again where it plays.
    pub fn sought(&mut self) {
        self.skipped = false;
    }
}

impl Player {
    /// The core said the episode's marks.
    pub fn set_marks(&mut self, marks: Box<Marks>) {
        self.offers.marks = Some(marks);
    }

    /// What is offered over the video at `now`.
    pub fn offer(&self, now: Duration) -> Option<Offer> {
        if self.phase != PlayState::Playing || self.overlay_visible(now) {
            return None;
        }
        let at = self.position(now)?;
        if self.offers.credits().is_some_and(|c| at >= c) {
            return Some(Offer::Next);
        }
        let (from, to) = self.offers.intro()?;
        (at >= from && at.saturating_add(SKIP_LEAST) <= to).then_some(Offer::Intro)
    }

    /// The episode that plays after this one, unless it was put away.
    pub fn up_next(&self) -> Option<&LibItem> {
        self.offers.next()
    }

    /// The seconds until it starts by itself, as the card says them.
    pub fn starts_in(&self) -> Option<u64> {
        self.offers.left
    }

    /// Whether OK is the offer's at `now`: not before it has been up for [`OFFER_READY`].
    pub(super) fn takes_ok(&self, offer: Offer, now: Duration) -> bool {
        self.offers.seen == Some(offer)
            && self
                .offers
                .since
                .is_some_and(|t| now.saturating_sub(t) >= OFFER_READY)
    }

    /// OK on what is offered.
    pub(super) fn take_offer(&mut self, offer: Offer, now: Duration) -> Out {
        // a skip that waits goes with this file, or for the seek to the sequence's end
        self.count = None;
        match offer {
            Offer::Next => Out {
                next: self.up_next().cloned().map(Box::new),
                ..Out::default()
            },
            Offer::Intro => {
                let Some((_, to)) = self.offers.intro() else {
                    return Out::default();
                };
                let by = to.saturating_sub(self.skip_from(now));
                self.offers.skipped = true;
                self.aim(to, now);
                Out::ask(PlaybackRequest::SeekBy {
                    session: self.session,
                    millis: i64::try_from(by.as_millis()).unwrap_or(i64::MAX),
                })
            }
        }
    }

    /// Back on what is offered: away for this session.
    pub(super) fn put_away(&mut self, offer: Offer) {
        match offer {
            Offer::Intro => self.offers.intro_away = true,
            Offer::Next => self.offers.next_away = true,
        }
    }

    /// Whether the clock runs, as the last progress said: the position is reckoned from it.
    fn runs(&self) -> bool {
        self.skips.is_none() && self.progress().is_some_and(|p| p.advancing)
    }

    /// The next position at which what is offered changes, after the one at `now`.
    fn next_mark(&self, now: Duration) -> Option<Duration> {
        let at = self.position(now)?;
        let intro = self.offers.intro().map(|(from, to)| {
            [
                from,
                to.saturating_sub(SKIP_LEAST) + Duration::from_millis(1),
            ]
        });
        intro
            .into_iter()
            .flatten()
            .chain(self.offers.credits())
            .filter(|m| *m > at)
            .min()
    }

    /// When the position is reckoned to reach the next mark.
    fn mark_at(&self, now: Duration) -> Option<Duration> {
        let at = self.position(now).filter(|_| self.runs())?;
        Some(now + self.next_mark(now)?.saturating_sub(at))
    }

    /// When the progress is to be asked for the offers' sake; none while the overlay or the
    /// bar shows (they ask it each second) or with nothing left to offer.
    fn look_at(&self, now: Duration) -> Option<Duration> {
        if self.phase != PlayState::Playing || self.panel_shows(now) {
            return None;
        }
        let offer = self.offer(now);
        let known = self.position(now).is_some();
        let marks = self.offers.intro().is_some() || self.offers.credits().is_some();
        if !marks || (known && offer.is_none() && self.next_mark(now).is_none()) {
            return None;
        }
        let last = self.sampled.as_ref().map(|(_, at)| *at);
        let Some(last) = last.max(self.offers.asked) else {
            return Some(now);
        };
        if offer.is_some() {
            // the countdown stands still until the clock runs again: looked for sooner
            let every = if self.runs() {
                LOOK_EVERY
            } else {
                SAMPLE_EVERY
            };
            return Some(last + every);
        }
        match self.mark_at(now) {
            Some(mark) => {
                let look = mark.saturating_sub(LOOK_BEFORE);
                (last + LOOK_SLACK < look).then_some(look)
            }
            None => Some(last + LOOK_EVERY),
        }
    }

    /// Until the file's end at `now`.
    fn left(&self, now: Duration) -> Option<Duration> {
        Some(self.duration()?.saturating_sub(self.position(now)?))
    }

    /// The seconds the card says at `now`: what is left, a second begun counted whole.
    fn count(&self, now: Duration) -> Option<u64> {
        let left = self.left(now)?;
        let whole = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        match self.offers.left {
            Some(was) if whole == was + 1 && left < Duration::from_secs(was) + COUNT_SLACK => {
                Some(was)
            }
            Some(_) | None => Some(whole),
        }
    }

    /// The time moved on: whether what is offered changed, and whether the progress is to be
    /// asked for it.
    pub(super) fn tick_offers(&mut self, now: Duration) -> (bool, bool) {
        let offer = self.offer(now);
        let left = self.count(now).filter(|_| offer == Some(Offer::Next));
        let changed = offer != self.offers.seen || left != self.offers.left;
        if offer != self.offers.seen {
            self.offers.since = offer.map(|_| now);
        }
        self.offers.seen = offer;
        self.offers.left = left;
        (changed, self.look_at(now).is_some_and(|t| now >= t))
    }

    /// When to look again for the offers: the next mark, the progress to ask, the card's next
    /// second.
    pub(super) fn offers_deadline(&self, now: Duration) -> Option<Duration> {
        if self.phase != PlayState::Playing {
            return None;
        }
        let second = self
            .offers
            .left
            .filter(|n| *n > 0 && self.runs())
            .and_then(|n| Some(now + self.left(now)?.saturating_sub(Duration::from_secs(n - 1))));
        [self.mark_at(now), self.look_at(now), second]
            .into_iter()
            .flatten()
            .min()
            .map(|t| t.max(now))
    }
}
