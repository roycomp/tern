// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Explore's lists (docs/decisions/0013-the-library.md, "Explore"): what is asked, the
//! windows' dates, the keys they are kept under. The fetching is a round's
//! (`tmdb::fetch`, its `explore` part), the keeping the store's (`store::ratings`).
//!
//! Films and shows alike ([`List::kind`]; a show's window is the one it was first aired in).
//!
//! **Only what can be had now** in the list's country ([`Context`]'s region, the setting
//! `explore.region` or worked out by `tern-host`: [`auto_region`]): each list is the union of
//! TMDB's `discover` answers ([`Source`]), as docs/logs/2026-12-17-tmdb-availability-research.md
//! (section 3) found them:
//! - [`Source::Watch`], films and shows: offered there on a streaming service (with a
//!   subscription, free, with ads) or to rent or buy as a download (`watch_region` with
//!   `with_watch_monetization_types` [`MONETIZATION`], any of them). TMDB has these offers
//!   from JustWatch.
//! - [`Source::Release`], films only (TMDB has no such dates of shows): released there on
//!   disc or as a download ([`RELEASE_TYPES`]: physical, digital) in the last
//!   [`RELEASED_DAYS`] (`region` with `with_release_type` and `release_date.*`), for what is
//!   in the shops though no service lists it.
//!
//! Each title once (by its TMDB id; the kind is the list's), in the list's order ([`merge`]),
//! the first [`ITEMS`]. With `explore.english_only` (on by default) every call asks only
//! titles first made in English (`with_original_language=en`). A list is kept with its scope
//! ([`scope`]: the language, the country, the English switch): a list of another scope is
//! not shown, but fetched again.
//!
//! - **Popular:** both sources by TMDB's popularity, [`PAGES`] pages each, merged by
//!   popularity (most popular first); their ratings from MDBList in one batch (those fetched
//!   in the last 48 hours reused: `store::ratings::RATINGS_REUSED_FOR`).
//! - **Top rated in a window:** both sources' titles released (first aired) in the window
//!   with a vote floor ([`vote_floor`]), best voted first, [`PAGES`] pages each, merged by
//!   TMDB's vote; their ratings from MDBList in one batch, sorted on the box by the score
//!   chosen (those without it last); without an MDBList key, TMDB's order. MDBList's own
//!   catalogue isn't asked: it can't say what is available where.

use tern_core::prefs::{DEFAULT_EXPLORE_REGION, RatingSource, parse_region};

use crate::store::meta::TitleKind;
use crate::store::ratings::ExploreRecord;

#[cfg(doc)]
use crate::tmdb::api::Context;

/// The most films (shows) a list keeps (as `tern_api::library::EXPLORE_ITEMS`).
pub const ITEMS: usize = 40;
/// TMDB's pages asked of each source of a list (20 titles each).
pub const PAGES: u8 = 2;
/// [`Source::Watch`]'s offers, any of them (TMDB's `|` is "or"): with a subscription, free,
/// with ads, to rent, to buy as a download.
pub const MONETIZATION: &str = "flatrate|free|ads|rent|buy";
/// [`Source::Release`]'s releases, either (`|`): on disc (5), as a download (4).
pub const RELEASE_TYPES: &str = "5|4";
/// [`Source::Release`]: released on disc or as a download this many days back at most
/// (about 18 months: what is still in the shops).
pub const RELEASED_DAYS: i64 = 548;
/// The language [`scope`] and the calls ask for with `explore.english_only`.
pub const ENGLISH: &str = "en";

/// Where a list's titles are found available ([`List::sources`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// On a streaming service, or to rent or buy as a download, in the country (TMDB's
    /// watch data, from JustWatch).
    Watch,
    /// Released on disc or as a download in the country lately (films only).
    Release,
}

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

/// A list to fetch, of films or of shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum List {
    Popular(TitleKind),
    TopRated {
        kind: TitleKind,
        window: Window,
        by: RatingSource,
    },
}

impl List {
    /// Films or shows.
    pub fn kind(self) -> TitleKind {
        match self {
            List::Popular(kind) | List::TopRated { kind, .. } => kind,
        }
    }

    /// The sources its titles come from, in the order they are merged: a film's both, a
    /// show's its offers only.
    pub fn sources(self) -> &'static [Source] {
        match self.kind() {
            TitleKind::Film => &[Source::Watch, Source::Release],
            TitleKind::Show => &[Source::Watch],
        }
    }

    /// Whether its titles are in TMDB's vote's order (a "Top rated" list), else its
    /// popularity's.
    pub fn by_vote(self) -> bool {
        matches!(self, List::TopRated { .. })
    }

    /// The key it is kept under (a "Top rated" list per score: another setting is another
    /// list); a show's list's under `shows/` (the films' keys are as they were before shows).
    pub fn key(self) -> String {
        let list = match self {
            List::Popular(_) => "popular".to_string(),
            List::TopRated { window, by, .. } => format!("top/{}/{}", window.word(), by.text()),
        };
        match self.kind() {
            TitleKind::Film => list,
            TitleKind::Show => format!("shows/{list}"),
        }
    }
}

/// TMDB's vote floor for a window, when its films (shows) are asked of TMDB: a title of the
/// last week has had little time to be voted on (TMDB's own "top rated" asks 200 of a film
/// and of a show alike, which a week or a month seldom has).
pub fn vote_floor(w: Window) -> u32 {
    match w {
        Window::Week => 20,
        Window::Month => 50,
        Window::Year | Window::AllTime => 200,
    }
}

/// A title of a source's answer, with what the lists are ordered by.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub title: ExploreRecord,
    /// TMDB's popularity (0 when it gives none).
    pub popularity: f64,
    /// TMDB's users' mean vote, 0 to 10 (0 when it gives none).
    pub vote: f64,
}

/// The sources' answers as one list: each title once (its first source's), the most popular
/// first (`by_vote`: the best voted first), equals in the order they came (a source before
/// the next, each in its own order: the sources interleaved), the first [`ITEMS`].
pub fn merge(sources: Vec<Vec<Found>>, by_vote: bool) -> Vec<ExploreRecord> {
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<Found> = sources
        .into_iter()
        .flatten()
        .filter(|f| seen.insert(f.title.tmdb))
        .collect();
    let key = |f: &Found| if by_vote { f.vote } else { f.popularity };
    // stable: equals keep their order
    all.sort_by(|a, b| key(b).total_cmp(&key(a)));
    all.into_iter().take(ITEMS).map(|f| f.title).collect()
}

/// What a list kept on the box was fetched for: the language, the country, and whether
/// only English titles (`ja-JP/JP/en`, `en-US/US/any`); a list of another scope is fetched
/// again.
pub fn scope(language: &str, region: &str, english_only: bool) -> String {
    let only = if english_only { ENGLISH } else { "any" };
    format!("{language}/{region}/{only}")
}

/// The country of a language as TMDB takes it (`JP` of `ja-JP`); none without one.
pub fn region_of_language(language: &str) -> Option<String> {
    let (_, country) = language.split_once('-')?;
    parse_region(country).filter(|c| !c.is_empty())
}

/// The country of the time zone `zone` (`Asia/Tokyo`) by tzdata's `zone1970.tab` (its
/// text, `table`): the first of the countries its line names (`JP`); none when no
/// line names the zone.
pub fn region_of_zone(table: &str, zone: &str) -> Option<String> {
    table
        .lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|line| {
            let mut cols = line.split('\t');
            let codes = cols.next()?;
            let name = cols.nth(1)?.trim();
            (name == zone).then_some(codes)
        })
        .and_then(|codes| codes.split(',').next())
        .and_then(parse_region)
        .filter(|c| !c.is_empty())
}

/// The country Explore's lists are of when `explore.region` is empty (automatic): the
/// language's (`ja-JP`: JP), else the time zone's (`zone`, by `zone1970.tab`'s text
/// `table`), else [`DEFAULT_EXPLORE_REGION`].
pub fn auto_region(language: &str, zone: Option<&str>, table: Option<&str>) -> String {
    region_of_language(language)
        .or_else(|| region_of_zone(table?, zone?))
        .unwrap_or_else(|| DEFAULT_EXPLORE_REGION.to_string())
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
        assert_eq!(List::Popular(TitleKind::Film).key(), "popular");
        assert_eq!(List::Popular(TitleKind::Show).key(), "shows/popular");
        let top = |kind| List::TopRated {
            kind,
            window: Window::Month,
            by: RatingSource::RtAudience,
        };
        assert_eq!(top(TitleKind::Film).key(), "top/month/rt_audience");
        assert_eq!(top(TitleKind::Show).key(), "shows/top/month/rt_audience");
        assert_eq!(top(TitleKind::Show).kind(), TitleKind::Show);
        assert_eq!(utc_day(86_399), 0);
    }

    fn found(tmdb: i64, popularity: f64, vote: f64) -> Found {
        Found {
            title: ExploreRecord {
                tmdb,
                title: format!("Made-up {tmdb}"),
                ..ExploreRecord::default()
            },
            popularity,
            vote,
        }
    }

    fn ids(v: &[ExploreRecord]) -> Vec<i64> {
        v.iter().map(|r| r.tmdb).collect()
    }

    /// The sources merged: each title once, by popularity (or vote), equals in the order
    /// they came, the first `ITEMS`.
    #[test]
    fn sources_are_merged_each_title_once_in_the_list_s_order() {
        let watch = vec![
            found(1, 90.0, 6.0),
            found(2, 50.0, 8.5),
            found(3, 10.0, 7.0),
        ];
        let release = vec![
            found(4, 70.0, 7.5),
            found(2, 50.0, 8.5),
            found(5, 50.0, 9.0),
        ];
        let both = || vec![watch.clone(), release.clone()];
        // Popular: interleaved by popularity, 2 once, 2 before 5 (equals: the first source's
        // first)
        assert_eq!(ids(&merge(both(), false)), [1, 4, 2, 5, 3]);
        // Top rated: by TMDB's vote
        assert_eq!(ids(&merge(both(), true)), [5, 2, 4, 3, 1]);
        assert_eq!(merge(vec![Vec::new(), Vec::new()], false), []);
        let many: Vec<Found> = (1..=100).map(|i| found(i, 100.0 - i as f64, 5.0)).collect();
        let kept = merge(vec![many], false);
        assert_eq!(kept.len(), ITEMS);
        assert_eq!(kept[0].tmdb, 1);
        let film = List::Popular(TitleKind::Film);
        assert_eq!(film.sources(), [Source::Watch, Source::Release]);
        assert_eq!(List::Popular(TitleKind::Show).sources(), [Source::Watch]);
        assert!(!film.by_vote());
        let top = List::TopRated {
            kind: TitleKind::Show,
            window: Window::Year,
            by: RatingSource::Imdb,
        };
        assert!(top.by_vote());
    }

    /// The country when `explore.region` is automatic: the language's, else the time
    /// zone's (by an invented `zone1970.tab`), else US.
    #[test]
    fn the_automatic_region_falls_back_from_the_language_to_the_zone_to_us() {
        let table = "# tzdb timezone descriptions\n\
            #codes\tcoordinates\tTZ\tcomments\n\
            AD\t+4230+00131\tEurope/Andorra\n\
            JP\t+353916+1394441\tAsia/Tokyo\n\
            DE,DK,NO,SE,SJ\t+5230+01322\tEurope/Berlin\tmost of Germany\n\
            XYZ\t+0000+00000\tEtc/Odd\n";
        assert_eq!(
            auto_region("ja-JP", Some("Europe/Berlin"), Some(table)),
            "JP"
        );
        assert_eq!(auto_region("pt-br", None, None), "BR");
        assert_eq!(auto_region("en", Some("Asia/Tokyo"), Some(table)), "JP");
        assert_eq!(auto_region("de", Some("Europe/Berlin"), Some(table)), "DE");
        assert_eq!(auto_region("en", Some("Asia/Nowhere"), Some(table)), "US");
        assert_eq!(auto_region("en", Some("Etc/Odd"), Some(table)), "US");
        assert_eq!(auto_region("en", None, Some(table)), "US");
        assert_eq!(auto_region("en", Some("Asia/Tokyo"), None), "US");
        assert_eq!(auto_region("en-1X", None, None), "US");
        assert_eq!(
            region_of_zone(table, "Europe/Andorra").as_deref(),
            Some("AD")
        );
        assert_eq!(scope("ja-JP", "JP", true), "ja-JP/JP/en");
        assert_eq!(scope("fr", "FR", false), "fr/FR/any");
    }
}
