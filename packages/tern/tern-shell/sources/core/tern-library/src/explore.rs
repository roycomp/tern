// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Explore's lists (docs/decisions/0013-the-library.md, "Explore"): what is asked, the
//! windows' dates, the keys they are kept under. The fetching is a round's
//! (`tmdb::fetch`, its `explore` part), the keeping the store's (`store::ratings`).
//!
//! - **Popular:** TMDB's popular films, two pages (its order is its popularity), their
//!   ratings from MDBList in one batch (those fetched in the last 48 hours reused:
//!   `store::ratings::RATINGS_REUSED_FOR`).
//! - **Top rated in a window:** MDBList's catalogue of films released in the window, sorted
//!   by the score chosen, its entries with too few votes for that score left out
//!   (`mdblist::min_votes`), each film's title, overview and pictures from TMDB (in the
//!   library's language). Where the catalogue is refused (its query limit, any other refusal,
//!   or still "being built" after a few tries), TMDB's films of the window with a vote floor
//!   ([`vote_floor`]), best voted first, their ratings from MDBList in one batch, sorted on
//!   the box by the score chosen (those without it last); without an MDBList key, TMDB's
//!   order.

use tern_core::prefs::RatingSource;

/// The most films a list keeps (as `tern_api::library::EXPLORE_ITEMS`).
pub const ITEMS: usize = 40;
/// TMDB's pages asked for a list (20 films each).
pub const PAGES: u8 = 2;

/// The time a "Top rated" list covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Window {
    Week,
    Month,
    Year,
    AllTime,
}

impl Window {
    /// Its days back from today; none: all time.
    pub fn days(self) -> Option<i64> {
        match self {
            Window::Week => Some(7),
            Window::Month => Some(30),
            Window::Year => Some(365),
            Window::AllTime => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Window::Week => "week",
            Window::Month => "month",
            Window::Year => "year",
            Window::AllTime => "all",
        }
    }
}

/// A list to fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum List {
    Popular,
    TopRated { window: Window, by: RatingSource },
}

impl List {
    /// The key it is kept under (a "Top rated" list per score: another setting is another
    /// list).
    pub fn key(self) -> String {
        match self {
            List::Popular => "popular".to_string(),
            List::TopRated { window, by } => format!("top/{}/{}", window.word(), by.text()),
        }
    }
}

/// TMDB's vote floor for a window, when its films are asked of TMDB: a film of the last week
/// has had little time to be voted on (TMDB's own "top rated" asks 200, which a week or a
/// month seldom has).
pub fn vote_floor(w: Window) -> u32 {
    match w {
        Window::Week => 20,
        Window::Month => 50,
        Window::Year | Window::AllTime => 200,
    }
}

/// The day (year, month, day) of `days` since 1970-01-01 (the proleptic Gregorian calendar).
pub fn civil(days: i64) -> (i64, u8, u8) {
    // days from 0000-03-01, in eras of 400 years (146,097 days)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        u8::try_from(m).unwrap_or(1),
        u8::try_from(d).unwrap_or(1),
    )
}

/// `YYYY-MM-DD` of the day `secs` (since the epoch, UTC) falls in.
pub fn iso_day(secs: i64) -> String {
    let (y, m, d) = civil(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// The window's first and last days at `now` (UTC): from `days` back (none: all time) to
/// today.
pub fn dates(w: Window, now: i64) -> (Option<String>, String) {
    let from = w.days().map(|d| iso_day(now - d * 86_400));
    (from, iso_day(now))
}

/// The UTC day `secs` falls in (days since the epoch): MDBList's limits start again at its
/// midnight.
pub fn utc_day(secs: i64) -> i64 {
    secs.div_euclid(86_400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_windows() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(iso_day(951_782_400), "2000-02-29");
        assert_eq!(iso_day(1_798_761_600 - 1), "2026-12-31");
        assert_eq!(iso_day(1_798_761_600), "2027-01-01");
        assert_eq!(iso_day(-86_400), "1969-12-31");
        // 2026-12-17 at noon
        let now = 1_797_465_600 + 12 * 3600;
        assert_eq!(iso_day(now), "2026-12-17");
        assert_eq!(
            dates(Window::Week, now),
            (Some("2026-12-10".into()), "2026-12-17".into())
        );
        assert_eq!(dates(Window::Month, now).0.as_deref(), Some("2026-11-17"));
        assert_eq!(dates(Window::Year, now).0.as_deref(), Some("2025-12-17"));
        assert_eq!(dates(Window::AllTime, now), (None, "2026-12-17".into()));
        assert_eq!(
            [Window::Week, Window::Month, Window::Year, Window::AllTime].map(vote_floor),
            [20, 50, 200, 200]
        );
        assert_eq!(List::Popular.key(), "popular");
        assert_eq!(
            List::TopRated {
                window: Window::Month,
                by: RatingSource::RtAudience
            }
            .key(),
            "top/month/rt_audience"
        );
        assert_eq!(utc_day(86_399), 0);
    }
}
