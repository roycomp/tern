// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The arrival notice (docs/ui/design.md, "The arrival notice"): something Radarr or Sonarr
//! fetched is in the library now (`tern_api::library::LibraryEvent::Arrived`), said in a small
//! capsule for [`SHOWN_FOR`], one at a time, over Home, Settings, Explore and a file playing;
//! never over the setup wizard, never taking the focus or a key. Its words and its queue
//! here, as data; where it goes and how it fades are `crate::layout`'s and `crate::view`'s.
//!
//! A title asked for through Tern says "Downloaded: Title" (no year; an episode's show and
//! its number); anything else "Added: Title (2024)", "Added: Show S02E05", "Added: Show, 4
//! episodes". Several waiting when one goes: the next, or, from [`SUM_FROM`] waiting, one
//! notice for them all ("3 titles added").

use std::collections::VecDeque;
use std::time::Duration;

use tern_api::library::{Arrival, Kind};

/// How long a notice stays (after it faded in, before it fades out).
pub const SHOWN_FOR: Duration = Duration::from_secs(5);
/// The pause after one goes before the next shows (its fade out, a breath).
pub const GAP: Duration = Duration::from_millis(600);
/// Notices kept waiting at most; more are counted, and said in the sum.
pub const QUEUE: usize = 20;
/// From this many waiting when one goes, they are said in one ("3 titles added").
pub const SUM_FROM: usize = 3;

/// A notice's words: its lead ("Downloaded:", "Added:"; none for a sum) and what came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub lead: &'static str,
    pub text: String,
}

impl Notice {
    /// Its words in one line, as they read.
    #[cfg(test)]
    pub fn line(&self) -> String {
        if self.lead.is_empty() {
            self.text.clone()
        } else {
            format!("{} {}", self.lead, self.text)
        }
    }
}

/// What an arrival says.
pub fn words(a: &Arrival) -> Notice {
    let lead = if a.requested { "Downloaded:" } else { "Added:" };
    let text = match a.kind {
        // the year only for what wasn't asked for (the user: "without the year")
        Kind::Films => match a.year {
            Some(y) if !a.requested => format!("{} ({y})", a.title),
            Some(_) | None => a.title.clone(),
        },
        Kind::Shows => match (a.count, a.episode) {
            (n, _) if n > 1 => format!("{}, {n} episodes", a.title),
            (_, Some((s, e))) => format!("{} S{s:02}E{e:02}", a.title),
            (_, None) => a.title.clone(),
        },
    };
    Notice { lead, text }
}

/// The notices: the one showing, those waiting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notices {
    waiting: VecDeque<Notice>,
    /// Arrivals past [`QUEUE`], counted for the sum.
    more: usize,
    /// The notice showing, and when it goes.
    shown: Option<(Notice, Duration)>,
    /// The next may show from then.
    next_at: Duration,
}

impl Notices {
    /// The notice showing.
    pub fn shown(&self) -> Option<&Notice> {
        self.shown.as_ref().map(|(n, _)| n)
    }

    /// How many wait.
    pub fn waiting(&self) -> usize {
        self.waiting.len() + self.more
    }

    /// An arrival at `now`, queued; shown at once when nothing shows and nothing holds it
    /// (`held`: the wizard shows, the box goes down). Whether what shows changed.
    pub fn arrived(&mut self, a: &Arrival, now: Duration, held: bool) -> bool {
        if self.waiting.len() < QUEUE {
            self.waiting.push_back(words(a));
        } else {
            self.more += 1;
        }
        self.tick(now, held)
    }

    /// The time moved on: the notice showing goes when its time is up; the next shows a
    /// [`GAP`] later unless `held`. Whether what shows changed.
    pub fn tick(&mut self, now: Duration, held: bool) -> bool {
        let mut changed = false;
        if self.shown.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.shown = None;
            self.next_at = now + GAP;
            changed = true;
        }
        if self.shown.is_none() && !held && now >= self.next_at && self.waiting() > 0 {
            let n = self.waiting();
            let next = if n >= SUM_FROM {
                self.waiting.clear();
                self.more = 0;
                Notice {
                    lead: "",
                    text: format!("{n} titles added"),
                }
            } else {
                match self.waiting.pop_front() {
                    Some(n) => n,
                    None => return changed,
                }
            };
            self.shown = Some((next, now + SHOWN_FOR));
            changed = true;
        }
        changed
    }

    /// When something next changes by itself (none while `held` with nothing showing).
    pub fn deadline(&self, held: bool) -> Option<Duration> {
        match &self.shown {
            Some((_, until)) => Some(*until),
            None if !held && self.waiting() > 0 => Some(self.next_at),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::ItemId;

    fn arrival(kind: Kind, title: &str, year: Option<u16>) -> Arrival {
        Arrival {
            kind,
            tmdb_id: 1,
            title: title.to_string(),
            year,
            episode: None,
            count: 1,
            item: ItemId(1),
            requested: false,
        }
    }

    fn line(a: &Arrival) -> String {
        words(a).line()
    }

    #[test]
    fn an_arrival_says_what_came_and_downloaded_only_when_asked_for() {
        let mut film = arrival(Kind::Films, "The Glass Harbour", Some(2024));
        assert_eq!(line(&film), "Added: The Glass Harbour (2024)");
        film.year = None;
        assert_eq!(line(&film), "Added: The Glass Harbour");
        // asked for through Tern: no year
        film.year = Some(2024);
        film.requested = true;
        assert_eq!(line(&film), "Downloaded: The Glass Harbour");
        let mut show = arrival(Kind::Shows, "Tidewater Station", Some(2019));
        show.episode = Some((2, 5));
        assert_eq!(line(&show), "Added: Tidewater Station S02E05");
        show.requested = true;
        assert_eq!(line(&show), "Downloaded: Tidewater Station S02E05");
        show.requested = false;
        show.count = 4;
        assert_eq!(line(&show), "Added: Tidewater Station, 4 episodes");
        // an episode known by its date only: the show
        show.count = 1;
        show.episode = None;
        assert_eq!(line(&show), "Added: Tidewater Station");
    }

    #[test]
    fn notices_show_one_at_a_time_for_five_seconds_and_several_as_one() {
        let s = Duration::from_secs;
        let mut n = Notices::default();
        let a = arrival(Kind::Films, "Low Tide", Some(2020));
        assert!(n.arrived(&a, s(10), false));
        assert_eq!(
            n.shown().map(Notice::line).as_deref(),
            Some("Added: Low Tide (2020)")
        );
        assert_eq!(n.deadline(false), Some(s(15)));
        // a second waits its turn
        let b = arrival(Kind::Films, "Paper Moons", None);
        assert!(!n.arrived(&b, s(11), false));
        assert_eq!(n.waiting(), 1);
        assert!(!n.tick(s(14), false));
        // the first goes; the next a gap later
        assert!(n.tick(s(15), false));
        assert_eq!(n.shown(), None);
        assert_eq!(n.deadline(false), Some(s(15) + GAP));
        assert!(n.tick(s(15) + GAP, false));
        assert_eq!(n.shown().map(|x| x.text.as_str()), Some("Paper Moons"));
        // three waiting when it goes: one notice for them all
        for _ in 0..3 {
            n.arrived(&a, s(16), false);
        }
        n.tick(s(21), false);
        n.tick(s(22), false);
        assert_eq!(
            n.shown().map(Notice::line).as_deref(),
            Some("3 titles added")
        );
        assert_eq!(n.waiting(), 0);
        // past the queue's room they are counted, still said in the sum
        n.tick(s(27), false);
        for _ in 0..QUEUE + 5 {
            n.arrived(&a, s(27), true);
        }
        assert_eq!(n.waiting(), QUEUE + 5);
        // held (the wizard): nothing shows, and nothing is due
        assert!(!n.tick(s(40), true));
        assert_eq!(n.deadline(true), None);
        assert!(n.tick(s(41), false));
        assert_eq!(
            n.shown().map(|x| x.text.clone()),
            Some(format!("{} titles added", QUEUE + 5))
        );
    }
}
