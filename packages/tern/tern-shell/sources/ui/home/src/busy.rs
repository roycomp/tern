// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the box does for the library on its own, as the clock bar's small circles tell it
//! (docs/ui/design.md, "Scanning and downloading"): a scan of the places, and what TMDB is
//! asked for after it (titles matched, pictures fetched). Each a circle that fills as its work
//! goes on, by the counts the core's events give ([`ScanCounts`], [`MatchProgress`]).
//!
//! Kept quiet: a piece of work shows only once it has lasted [`AFTER`] (most scans find nothing
//! new within a second); its circle never goes back, but for the artwork's reset, which starts
//! the downloads over ([`Busy::over`]); it moves by whole [`STEPS`], so a long
//! download draws a frame now and then, not without end; done, it stays full for [`LINGER`]
//! and goes.

use std::time::Duration;

use tern_api::library::{MatchActivity, MatchProgress, ScanCounts};

/// How long work goes on before it shows.
pub const AFTER: Duration = Duration::from_millis(900);
/// How long a circle shows full once its work is done.
pub const LINGER: Duration = Duration::from_millis(700);
/// The parts a circle fills by.
pub const STEPS: f32 = 24.0;
/// The most a circle shows before its work is said to be done.
const NOT_DONE: f32 = (STEPS - 1.0) / STEPS;

/// The circles, from the clock outward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ring {
    /// Titles matched, pictures fetched.
    Fetch,
    /// The places scanned.
    Scan,
}

impl Ring {
    pub const ALL: [Ring; 2] = [Ring::Fetch, Ring::Scan];

    pub fn index(self) -> usize {
        match self {
            Ring::Fetch => 0,
            Ring::Scan => 1,
        }
    }
}

/// One piece of work.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Work {
    /// When it began; none while there is none.
    since: Option<Duration>,
    /// Long enough under way to show.
    shown: bool,
    /// Done (or given up): its circle goes at this time.
    until: Option<Duration>,
    /// How far it is, 0 to 1.
    done: f32,
}

impl Work {
    /// Under way, `done` of it: whether what shows changed.
    fn at(&mut self, done: f32, now: Duration) -> bool {
        let was = self.shows();
        if self.since.is_none() || self.until.is_some() {
            // another one: a circle still showing starts over in its place
            *self = Work {
                since: Some(now),
                shown: self.shown,
                ..Work::default()
            };
        }
        self.done = self.done.max(done.clamp(0.0, NOT_DONE));
        self.step(now);
        was != self.shows()
    }

    /// The part its circle shows; none while there is none.
    fn shows(&self) -> Option<f32> {
        self.shown.then(|| self.part())
    }

    /// At its end, whole if it was carried out: whether what shows changed.
    fn end(&mut self, whole: bool, now: Duration) -> bool {
        if self.since.is_none() || self.until.is_some() {
            return false;
        }
        if !self.shown {
            *self = Work::default();
            return false;
        }
        if whole {
            self.done = 1.0;
        }
        self.until = Some(now + LINGER);
        true
    }

    fn step(&mut self, now: Duration) {
        if self.until.is_some_and(|t| t <= now) {
            // `done` stays as it was for the circle to go as it is
            self.since = None;
            self.until = None;
            self.shown = false;
        } else if self.since.is_some_and(|t| t + AFTER <= now) {
            self.shown = true;
        }
    }

    fn deadline(&self) -> Option<Duration> {
        self.until
            .or(self.since.filter(|_| !self.shown).map(|t| t + AFTER))
    }

    /// The part its circle shows full, in whole steps.
    fn part(&self) -> f32 {
        (self.done * STEPS + 1e-3).floor() / STEPS
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Busy {
    work: [Work; 2],
    /// The files the last whole scan found: what a scan under way is measured by (the first
    /// one by its places).
    files: u64,
    /// What was left to fetch when last told, and how much was fetched since the round began.
    left: u64,
    fetched: u64,
}

impl Busy {
    /// Whether anything of it is under way or showing.
    pub fn idle(&self) -> bool {
        self.work.iter().all(|w| w.since.is_none())
    }

    /// A scan's counts so far: whether what shows changed.
    pub fn scanning(&mut self, c: &ScanCounts, now: Duration) -> bool {
        let of = |n: f64, all: f64| if all > 0.0 { (n / all) as f32 } else { 0.0 };
        let places = of(f64::from(c.places_done), f64::from(c.places));
        let files = of(c.files as f64, self.files as f64);
        self.work[Ring::Scan.index()].at(places.max(files), now)
    }

    /// A scan's end.
    pub fn scanned(&mut self, c: &ScanCounts, now: Duration) -> bool {
        if c.offline == 0 {
            self.files = self.files.max(c.files);
        }
        self.work[Ring::Scan.index()].end(true, now)
    }

    /// Where matching and fetching stand: whether what shows changed.
    pub fn matching(&mut self, p: &MatchProgress, now: Duration) -> bool {
        let left =
            u64::from(p.films.to_do) + u64::from(p.shows.to_do) + u64::from(p.pictures_to_fetch);
        let work = &mut self.work[Ring::Fetch.index()];
        if p.activity != MatchActivity::Running || left == 0 {
            self.left = 0;
            self.fetched = 0;
            let whole = matches!(p.activity, MatchActivity::Running | MatchActivity::Done);
            return work.end(whole, now);
        }
        // a title matched brings its pictures to fetch: what is left may grow
        self.fetched += self.left.saturating_sub(left);
        self.left = left;
        let all = (self.fetched + left) as f64;
        work.at((self.fetched as f64 / all) as f32, now)
    }

    /// The artwork was reset: all of it is fetched again, from nothing.
    pub fn over(&mut self) {
        self.left = 0;
        self.fetched = 0;
        self.work[Ring::Fetch.index()].done = 0.0;
    }

    /// The time has come to `now`.
    pub fn step(&mut self, now: Duration) {
        for w in &mut self.work {
            w.step(now);
        }
    }

    /// When a circle comes or goes by itself.
    pub fn deadline(&self) -> Option<Duration> {
        self.work.iter().filter_map(Work::deadline).min()
    }

    /// Whether a circle shows, and the part of it full.
    pub fn ring(&self, r: Ring) -> (bool, f32) {
        let w = &self.work[r.index()];
        (w.shown, w.part())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::MatchCounts;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn scan(places_done: u32, files: u64) -> ScanCounts {
        ScanCounts {
            places: 4,
            places_done,
            files,
            ..ScanCounts::default()
        }
    }

    fn fetch(activity: MatchActivity, titles: u32, pictures: u32) -> MatchProgress {
        MatchProgress {
            activity,
            films: MatchCounts {
                total: 200,
                to_do: titles,
                ..MatchCounts::default()
            },
            shows: MatchCounts::default(),
            pictures: 0,
            picture_bytes: 0,
            pictures_to_fetch: pictures,
        }
    }

    #[test]
    fn a_short_scan_never_shows() {
        let mut b = Busy::default();
        assert!(b.idle() && b.deadline().is_none());
        assert!(!b.scanning(&scan(0, 0), ms(0)));
        assert_eq!(b.deadline(), Some(AFTER));
        assert!(!b.scanning(&scan(2, 50), ms(300)), "nothing shows yet");
        assert!(!b.scanned(&scan(4, 100), ms(600)));
        assert!(b.idle() && b.deadline().is_none());
        b.step(ms(5000));
        assert!(!b.ring(Ring::Scan).0);
    }

    #[test]
    fn a_longer_scan_s_circle_fills_never_goes_back_and_goes_once_full() {
        let mut b = Busy::default();
        // the first scan: by its places
        b.scanning(&scan(0, 0), ms(0));
        b.step(AFTER);
        assert_eq!(b.ring(Ring::Scan), (true, 0.0));
        assert_eq!(b.deadline(), None, "no frame until something changes");
        assert!(b.scanning(&scan(2, 900), ms(1000)));
        assert_eq!(b.ring(Ring::Scan), (true, 0.5));
        assert!(!b.scanning(&scan(2, 901), ms(1500)), "nothing new to draw");
        assert!(b.scanned(&scan(4, 1000), ms(2000)));
        assert_eq!(b.ring(Ring::Scan), (true, 1.0));
        assert_eq!(b.deadline(), Some(ms(2000) + LINGER));
        b.step(ms(2000) + LINGER);
        assert_eq!(b.ring(Ring::Scan), (false, 1.0), "it goes as it is");
        assert!(b.idle() && b.deadline().is_none());
        // the next: by the files known, and no fuller than nearly done before its end
        b.scanning(&scan(0, 250), ms(10_000));
        b.step(ms(10_000) + AFTER);
        assert_eq!(b.ring(Ring::Scan), (true, 0.25));
        b.scanning(&scan(3, 5000), ms(12_000));
        assert_eq!(b.ring(Ring::Scan), (true, NOT_DONE));
        b.scanning(&scan(0, 0), ms(12_500));
        assert_eq!(b.ring(Ring::Scan), (true, NOT_DONE), "never back");
        // one that begins as the last one's circle still shows takes its place, from the start
        b.scanned(&scan(4, 5000), ms(13_000));
        assert!(b.scanning(&scan(0, 0), ms(13_100)));
        assert_eq!(b.ring(Ring::Scan), (true, 0.0));
    }

    #[test]
    fn fetching_counts_titles_and_their_pictures() {
        use MatchActivity::*;
        let mut b = Busy::default();
        // a round with nothing to do
        assert!(!b.matching(&fetch(Running, 0, 0), ms(0)));
        assert!(b.idle());
        b.matching(&fetch(Running, 10, 0), ms(0));
        b.step(AFTER);
        assert_eq!(b.ring(Ring::Fetch), (true, 0.0));
        // four matched, their pictures found, then half of it all
        b.matching(&fetch(Running, 6, 0), ms(1000));
        let (_, at) = b.ring(Ring::Fetch);
        assert!(at > 0.3);
        b.matching(&fetch(Running, 6, 12), ms(1500));
        assert_eq!(b.ring(Ring::Fetch), (true, at), "more to do: it waits");
        b.matching(&fetch(Running, 0, 5), ms(2000));
        assert!(b.ring(Ring::Fetch).1 > at);
        // TMDB can't be reached: the circle goes as far as it came
        let offline = Offline { retry_in: ms(9) };
        assert!(b.matching(&fetch(offline, 0, 5), ms(2500)));
        assert!(b.ring(Ring::Fetch).1 < 1.0);
        b.step(ms(2500) + LINGER);
        assert!(!b.ring(Ring::Fetch).0);
        assert!(!b.matching(&fetch(Done, 0, 0), ms(4000)));
        // pictures that can't be had stay counted: done is done
        b.matching(&fetch(Running, 0, 5), ms(5000));
        b.step(ms(5000) + AFTER);
        assert!(b.matching(&fetch(Done, 0, 5), ms(7000)));
        assert_eq!(b.ring(Ring::Fetch), (true, 1.0));
    }

    #[test]
    fn an_artwork_reset_starts_the_downloads_circle_over() {
        let mut b = Busy::default();
        b.matching(&fetch(MatchActivity::Running, 0, 400), ms(0));
        b.step(AFTER);
        b.matching(&fetch(MatchActivity::Running, 0, 100), ms(1000));
        assert_eq!(b.ring(Ring::Fetch), (true, 0.75));
        // more to fetch never takes it back, the reset does
        b.matching(&fetch(MatchActivity::Running, 200, 100), ms(1100));
        assert_eq!(b.ring(Ring::Fetch), (true, 0.75));
        b.over();
        assert_eq!(b.ring(Ring::Fetch), (true, 0.0));
        b.matching(&fetch(MatchActivity::Running, 200, 0), ms(1200));
        assert_eq!(b.ring(Ring::Fetch), (true, 0.0));
        b.matching(&fetch(MatchActivity::Running, 100, 0), ms(1300));
        assert_eq!(b.ring(Ring::Fetch), (true, 0.5));
    }
}
