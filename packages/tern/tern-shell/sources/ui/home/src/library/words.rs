// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's words: what an item is called on a tile, in the hero and in a message; its
//! state; what TMDB says of it (its facts and overview, in TMDB's words once matched); why the
//! library didn't do something; a scan's counts.

use std::time::Duration;

use tern_api::library::{
    Awaited, Collection, Details, Item, Kind, LibraryError, NotYet, ScanCounts, Season, Sort,
    Title, UserState,
};

use crate::clock::{Day, Today};
use crate::player::words::{clock, refusal as playback_refusal};

/// An episode's number as people write it: `S01E02`, `S01E02-E03`, `E05` without a season;
/// none when the name gave none.
pub fn episode_code(season: Option<u16>, episodes: &[u16]) -> Option<String> {
    let first = episodes.first();
    let last = episodes.last().filter(|_| episodes.len() > 1);
    let mut s = match (season, first) {
        (Some(s), Some(e)) => format!("S{s:02}E{e:02}"),
        (None, Some(e)) => format!("E{e:02}"),
        (Some(s), None) => format!("Season {s}"),
        (None, None) => return None,
    };
    if let Some(l) = last {
        s.push_str(&format!("-E{l:02}"));
    }
    Some(s)
}

/// A film's name with its edition and part: `Ten Lanterns (Director's Cut), part 2`.
fn film_name(title: &str, edition: Option<&str>, part: Option<u8>) -> String {
    let mut s = title.to_string();
    if let Some(e) = edition {
        s.push_str(&format!(" ({e})"));
    }
    if let Some(p) = part {
        s.push_str(&format!(", part {p}"));
    }
    s
}

/// A date's day and month: `5 March`.
pub fn day_month(d: tern_api::library::Date) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let month = MONTHS
        .get(usize::from(d.month).saturating_sub(1))
        .copied()
        .unwrap_or("");
    format!("{} {month}", d.day)
}

/// A date as people write it in most places: `5 March 2024`.
pub fn date(d: tern_api::library::Date) -> String {
    format!("{} {}", day_month(d), d.year)
}

/// When a series' next episode comes, `today` where the box is (none before its clock is
/// set): `Next episode today`, `tomorrow`, `Monday` within the week, `14 January` past it
/// (its year too, when it is another); once its day has passed with it not on the box yet,
/// `Episode 3 came out Monday`. The day is its air time's where the box is, when Sonarr
/// says it, else TMDB's date.
pub fn awaited(a: &Awaited, today: Option<&Today>) -> String {
    const WEEKDAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let Some(today) = today else {
        return format!("Next episode {}", date(a.date));
    };
    let day = a.at.map_or_else(|| Day::of(a.date), |t| today.day_of(t));
    let away = day.0 - today.day.0;
    let when = match away {
        0 => "today".to_string(),
        1 => "tomorrow".to_string(),
        -6..=6 => WEEKDAYS
            .get(day.weekday())
            .copied()
            .unwrap_or_default()
            .to_string(),
        _ if day.date().year == today.day.date().year => day_month(day.date()),
        _ => date(day.date()),
    };
    if away < 0 {
        format!("Episode {} came out {when}", a.episode)
    } else {
        format!("Next episode {when}")
    }
}

/// The episode a series waits for, which its last one watched stands in Continue for: what
/// its tile and the hero say of it. Its show's names, pictures and details; none of the
/// watched episode's, nor its mark (there is nothing of it to go on with).
pub fn awaited_face(item: &Item, a: &Awaited) -> Item {
    let mut face = item.clone();
    if let Title::Episode { show, .. } = &item.title {
        face.title = Title::Episode {
            show: show.clone(),
            season: Some(a.season),
            episodes: vec![a.episode],
            hint: a.name.clone(),
            aired: None,
        };
    }
    face.details = None;
    face.state = UserState::default();
    if let Some(a) = face.artwork.as_mut() {
        a.still = None;
    }
    face
}

/// The show an item of its own or one of its episodes stands for, as far as the item says
/// it: its name, its pictures and what TMDB says of it, nothing of the episode's.
pub fn show_face(item: &Item) -> Item {
    let Title::Episode { show, .. } = &item.title else {
        return item.clone();
    };
    let mut face = item.clone();
    face.title = Title::Show {
        name: show.clone(),
        episodes: 0,
        seasons: 0,
    };
    face.details = item.show_details.clone();
    face.show_details = None;
    face.state = UserState::default();
    if let Some(a) = face.artwork.as_mut() {
        a.still = None;
    }
    face
}

/// An episode's line under its show: its number, or its date, and the title its name hints.
fn episode_line(
    season: Option<u16>,
    episodes: &[u16],
    hint: Option<&str>,
    aired: Option<tern_api::library::Date>,
) -> Option<String> {
    let number = episode_code(season, episodes).or_else(|| aired.map(date));
    match (number, hint) {
        (Some(n), Some(h)) => Some(format!("{n} \u{b7} {h}")),
        (Some(n), None) => Some(n),
        (None, Some(h)) => Some(h.to_string()),
        (None, None) => None,
    }
}

/// TMDB's name of a matched item (a film's, an episode's own), when it has one.
fn tmdb_title(d: Option<&Details>) -> Option<&str> {
    d.map(|d| d.title.as_str()).filter(|t| !t.trim().is_empty())
}

/// A tile's two lines: a film's name and its year; a show and the episode's number and title;
/// a file not recognised by its name alone. Once matched, TMDB's names (the library's
/// language): a film's title, an episode's and its show's.
pub fn tile_lines(item: &Item) -> (String, Option<String>) {
    match &item.title {
        Title::Film {
            title,
            edition,
            part,
        } => (
            film_name(
                tmdb_title(item.details.as_deref()).unwrap_or(title),
                // a film of several versions is the film, not the version standing for it
                edition.as_deref().filter(|_| item.versions().is_empty()),
                *part,
            ),
            match item.collection() {
                Some(c) => Some(collection_films(c)),
                None => item.year.map(|y| y.to_string()),
            },
        ),
        Title::Episode {
            show,
            season,
            episodes,
            hint,
            aired,
        } => (
            tmdb_title(item.show_details.as_deref())
                .unwrap_or(show)
                .to_string(),
            episode_line(
                *season,
                episodes,
                tmdb_title(item.details.as_deref()).or(hint.as_deref()),
                *aired,
            ),
        ),
        // a show (step 2's TV list): its name and how many episodes
        Title::Show { name, episodes, .. } => (
            tmdb_title(item.details.as_deref())
                .unwrap_or(name)
                .to_string(),
            Some(episodes_word(*episodes)),
        ),
        Title::Unknown { name } => (name.clone(), None),
    }
}

/// A collection's films on the box: `2 films`, or `2 of 3 films` when TMDB counts more.
pub fn collection_films(c: &Collection) -> String {
    let word = |n: u32| if n == 1 { "film" } else { "films" };
    match c.parts.filter(|p| *p > c.films) {
        Some(all) => format!("{} of {all} {}", c.films, word(all)),
        None => format!("{} {}", c.films, word(c.films)),
    }
}

/// `1 episode`, `12 episodes`.
pub fn episodes_word(n: u32) -> String {
    format!("{n} {}", if n == 1 { "episode" } else { "episodes" })
}

/// A length as a listing says it: `1 h 52 min`, `45 min`.
pub fn runtime(d: Duration) -> String {
    let m = (d.as_secs() + 30) / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// What TMDB says of the title an item belongs to (a film's own; an episode's show's), and
/// of the item itself (a film's; an episode's own).
fn about(item: &Item) -> (Option<&Details>, Option<&Details>) {
    match item.title {
        Title::Episode { .. } => (item.show_details.as_deref(), item.details.as_deref()),
        Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => {
            (item.details.as_deref(), item.details.as_deref())
        }
    }
}

/// The hero's line under its title: an episode's number and title, then the year, the
/// length, the certification and the genres (TMDB's, once matched; the rating comes with
/// ratings), and where the user is, apart by dots.
pub fn hero_facts(item: &Item) -> String {
    let (title, own) = about(item);
    let mut parts = Vec::new();
    // a collection: what it is, and how many of its films are here
    if let Some(c) = item.collection() {
        parts.push("Collection".to_string());
        parts.push(collection_films(c));
    }
    if let Title::Episode { .. } = item.title
        && let (_, Some(line)) = tile_lines(item)
    {
        parts.push(line);
    }
    if let Some(y) = title.and_then(|d| d.year).or(item.year) {
        parts.push(y.to_string());
    }
    if let Some(r) = own
        .and_then(|d| d.runtime)
        .or(title.and_then(|d| d.runtime))
    {
        parts.push(runtime(r));
    }
    if let Some(c) = title
        .and_then(|d| d.certification.as_deref())
        .filter(|c| !c.trim().is_empty())
    {
        parts.push(c.to_string());
    }
    if let Some(d) = title
        && !d.genres.is_empty()
    {
        parts.push(
            d.genres
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    parts.extend(state(&item.state));
    if parts.is_empty() {
        return "Not recognised: shown by its file's name".to_string();
    }
    parts.join("  \u{b7}  ")
}

/// An Explore title's facts line: a film's year, length, certification and first genres
/// (`2026 · 1h 58m · 12 · Drama, Mystery`); a show's seasons, years, certification and
/// genres (`3 seasons · 2019–2023 · 12 · Drama`, `2024–` while it runs). Before its fuller
/// details came, the year the list carried.
pub fn explore_facts(kind: Kind, year: Option<u16>, d: Option<&Details>) -> String {
    let mut parts = Vec::new();
    if kind == Kind::Shows
        && let Some(n) = d.and_then(|d| d.seasons).filter(|n| *n > 0)
    {
        parts.push(if n == 1 {
            "1 season".to_string()
        } else {
            format!("{n} seasons")
        });
    }
    if let Some(y) = d.and_then(|d| d.year).or(year) {
        match (kind, d) {
            (Kind::Shows, Some(d)) => match d.last_year {
                Some(last) if last != y => parts.push(format!("{y}\u{2013}{last}")),
                Some(_) => parts.push(y.to_string()),
                None => parts.push(format!("{y}\u{2013}")),
            },
            (Kind::Films, _) | (Kind::Shows, None) => parts.push(y.to_string()),
        }
    }
    if kind == Kind::Films
        && let Some(r) = d.and_then(|d| d.runtime)
    {
        parts.push(runtime(r));
    }
    if let Some(c) = d
        .and_then(|d| d.certification.as_deref())
        .filter(|c| !c.trim().is_empty())
    {
        parts.push(c.to_string());
    }
    if let Some(d) = d
        && !d.genres.is_empty()
    {
        parts.push(
            d.genres
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    parts.join("  \u{b7}  ")
}

/// The overview the hero shows: an episode's own, else its show's; a film's.
pub fn overview(item: &Item) -> Option<&str> {
    let (title, own) = about(item);
    own.and_then(|d| d.overview.as_deref())
        .or(title.and_then(|d| d.overview.as_deref()))
        .filter(|o| !o.trim().is_empty())
}

/// The whole show's overview, for an item of its own or any of its episodes.
pub fn show_overview(item: &Item) -> Option<&str> {
    about(item)
        .0
        .and_then(|d| d.overview.as_deref())
        .filter(|o| !o.trim().is_empty())
}

/// A season's name in its chooser: TMDB's, else `Season 2`, `Specials`, `Other episodes`.
pub fn season_name(s: &Season) -> String {
    if let Some(n) = s.name.as_deref().filter(|n| !n.trim().is_empty()) {
        return n.to_string();
    }
    match s.number {
        Some(0) => "Specials".to_string(),
        Some(n) => format!("Season {n}"),
        None => "Other episodes".to_string(),
    }
}

/// An episode's line in a show's list: its number and title (TMDB's once matched).
pub fn episode_heading(item: &Item) -> String {
    tile_lines(item).1.unwrap_or_else(|| tile_lines(item).0)
}

/// What an episode's list row says under its heading: its length and its air date.
pub fn episode_facts(item: &Item) -> String {
    let d = item.details.as_deref();
    let mut parts = Vec::new();
    if let Some(r) = d.and_then(|d| d.runtime).or(item.state.duration) {
        parts.push(runtime(r));
    }
    let aired = d.and_then(|d| d.date).or(match &item.title {
        Title::Episode { aired, .. } => *aired,
        Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => None,
    });
    if let Some(a) = aired {
        parts.push(date(a));
    }
    parts.extend(state(&item.state));
    parts.join("  \u{b7}  ")
}

/// An item's name in one line, for the player and messages: `Ten Lanterns (1999)`,
/// `Harbour Lights S01E02`.
pub fn full_title(item: &Item) -> String {
    match &item.title {
        Title::Film {
            title,
            edition,
            part,
        } => {
            let name = film_name(title, edition.as_deref(), *part);
            match item.year {
                Some(y) => format!("{name} ({y})"),
                None => name,
            }
        }
        Title::Episode {
            show,
            season,
            episodes,
            aired,
            ..
        } => match episode_code(*season, episodes).or_else(|| aired.map(date)) {
            Some(n) => format!("{show} {n}"),
            None => show.clone(),
        },
        Title::Show { name, .. } => match item.year {
            Some(y) => format!("{name} ({y})"),
            None => name.clone(),
        },
        Title::Unknown { name } => name.clone(),
    }
}

/// The hero's title: a film's name, an episode's show.
pub fn hero_title(item: &Item) -> String {
    tile_lines(item).0
}

/// What the caption under a focused poster says: its name, and under it its year, an
/// episode's number and title, or a show's episodes.
pub fn caption(item: &Item) -> (String, Option<String>) {
    tile_lines(item)
}

/// Where the user is with an item, if anywhere: `Resumes at 40:00`, `Watched`.
pub fn state(s: &UserState) -> Option<String> {
    if s.watched {
        return Some("Watched".to_string());
    }
    let r = s.resume?;
    Some(match s.duration {
        Some(d) if !d.is_zero() => format!("Resumes at {} of {}", clock(r), clock(d)),
        Some(_) | None => format!("Resumes at {}", clock(r)),
    })
}

/// How far into an item the user is (0 to 1), for a tile's bar: only with a resume point and
/// a known length.
pub fn progress(s: &UserState) -> Option<f32> {
    if s.watched {
        return None;
    }
    let (r, d) = (s.resume?, s.duration?);
    if d.is_zero() {
        return None;
    }
    Some((r.as_secs_f32() / d.as_secs_f32()).clamp(0.02, 1.0))
}

/// What a shelf's "Top rated" row says when nothing of its window is rated: `No films
/// rated from this week`, `No shows rated yet` (all time).
pub fn top_empty(kind: Kind, w: tern_api::library::Window) -> String {
    use tern_api::library::Window;
    let what = match kind {
        Kind::Films => "films",
        Kind::Shows => "shows",
    };
    match w {
        Window::Week => format!("No {what} from the last 7 days are rated."),
        Window::Month => format!("No {what} from the last 30 days are rated."),
        Window::Year => format!("No {what} from the last 12 months are rated."),
        Window::AllTime => format!("No {what} are rated yet."),
    }
}

/// What an Explore list or title of `kind` that can't be had says, as a sentence that says
/// what to do.
pub fn explore_refusal(kind: Kind, e: tern_api::library::ExploreError) -> String {
    use tern_api::library::ExploreError as E;
    match e {
        E::Loading => "Asking TMDB\u{2026}".to_string(),
        E::NoKey => {
            let what = match kind {
                Kind::Films => "films",
                Kind::Shows => "shows",
            };
            format!("Explore's {what} come from TMDB: set a TMDB key in Settings, Media, Library.")
        }
        E::KeyRefused => "TMDB refused the key: check it in Settings, Media, Library.".to_string(),
        E::Unreachable => {
            "TMDB can't be reached just now: check the network; Explore asks again when you \
             come back."
                .to_string()
        }
        E::Library(e) => format!("The library can't answer: {}.", refusal(e)),
    }
}

/// Why the library didn't do it, as a clause.
pub fn refusal(e: LibraryError) -> &'static str {
    match e {
        LibraryError::NotYet(NotYet::Ratings) => {
            "that needs ratings, which haven't been fetched yet"
        }
        LibraryError::NotYet(NotYet::Details) => "that needs the titles' details, which come later",
        LibraryError::NotYet(NotYet::Episodes) => {
            "that needs seasons and episodes, which come later"
        }
        LibraryError::NotYet(NotYet::Picture) => "its picture is still being fetched",
        LibraryError::NoPicture => "there is no picture of it",
        LibraryError::Unreachable => "TMDB can't be reached just now",
        LibraryError::NoLibrary => "the library isn't available on this box",
        LibraryError::Store { .. } => "the library couldn't be read",
        LibraryError::Busy | LibraryError::Backlog => "Tern is busy, try again in a moment",
        LibraryError::NoSuchItem => "it is no longer in the library",
        LibraryError::Missing => "its file isn't there (is its share or drive offline?)",
        LibraryError::Playback(r) => playback_refusal(r),
        LibraryError::Probe(_) => "its file couldn't be read",
    }
}

/// The shelf's word for its items, one or many.
pub fn items_word(kind: Kind, n: usize) -> String {
    let word = match (kind, n) {
        (Kind::Films, 1) => "film",
        (Kind::Films, _) => "films",
        (Kind::Shows, 1) => "show",
        (Kind::Shows, _) => "shows",
    };
    format!("{n} {word}")
}

/// A sort's word in the chooser.
pub fn sort_word(s: Sort) -> &'static str {
    match s {
        Sort::Title => "Title",
        Sort::Year => "Year",
        Sort::DateAdded => "Date added",
        Sort::Rating => "Rating",
        Sort::Runtime => "Runtime",
    }
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A running scan's counts so far: `120 videos in 14 folders so far, 1 of 2 places done`.
pub fn scanning(c: &ScanCounts) -> String {
    let mut s = format!(
        "{} in {} so far",
        plural(c.files, "video", "videos"),
        plural(c.folders, "folder", "folders")
    );
    if c.places > 1 {
        s.push_str(&format!(", {} of {} places done", c.places_done, c.places));
    }
    s
}

/// The reset of the artwork done: `Artwork reset: 412 titles`.
pub fn artwork_reset(titles: u32) -> String {
    format!(
        "Artwork reset: {}",
        plural(u64::from(titles), "title", "titles")
    )
}

/// A scan's end, for the message after Update library: `Library updated: 8 videos, 2 new`.
pub fn scanned(c: &ScanCounts) -> String {
    let mut parts = vec![plural(c.files, "video", "videos")];
    for (n, word) in [
        (c.new, "new"),
        (c.changed, "changed"),
        (c.moved, "moved"),
        (c.missing, "missing"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    if c.offline > 0 {
        parts.push(format!(
            "{} offline",
            plural(u64::from(c.offline), "place", "places")
        ));
    }
    format!("Library updated: {}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tern_api::library::{Date, ItemId};

    use super::*;

    fn item(title: Title, year: Option<u16>) -> Item {
        Item {
            id: ItemId(1),
            title,
            year,
            state: UserState::default(),
            artwork: None,
            show: None,
            matched: tern_api::library::MatchState::NotAsked,
            details: None,
            show_details: None,
        }
    }

    fn episode(season: Option<u16>, episodes: Vec<u16>, hint: Option<&str>) -> Title {
        Title::Episode {
            show: "Harbour Lights".into(),
            season,
            episodes,
            hint: hint.map(str::to_string),
            aired: None,
        }
    }

    #[test]
    fn films_and_episodes_read_as_people_write_them() {
        let film = item(
            Title::Film {
                title: "Ten Lanterns".into(),
                edition: Some("Director's Cut".into()),
                part: Some(2),
            },
            Some(1999),
        );
        assert_eq!(
            tile_lines(&film),
            (
                "Ten Lanterns (Director's Cut), part 2".to_string(),
                Some("1999".to_string())
            )
        );
        assert_eq!(
            full_title(&film),
            "Ten Lanterns (Director's Cut), part 2 (1999)"
        );
        let e = item(episode(Some(1), vec![2], Some("The Pier")), Some(2015));
        assert_eq!(
            tile_lines(&e),
            (
                "Harbour Lights".to_string(),
                Some("S01E02 \u{b7} The Pier".to_string())
            )
        );
        assert_eq!(full_title(&e), "Harbour Lights S01E02");
        assert_eq!(
            episode_code(Some(1), &[2, 3]).as_deref(),
            Some("S01E02-E03")
        );
        assert_eq!(episode_code(None, &[5]).as_deref(), Some("E05"));
        assert_eq!(episode_code(None, &[]), None);
        let dated = item(
            Title::Episode {
                show: "Evening News".into(),
                season: None,
                episodes: Vec::new(),
                hint: None,
                aired: Some(Date {
                    year: 2024,
                    month: 3,
                    day: 5,
                }),
            },
            None,
        );
        assert_eq!(tile_lines(&dated).1.as_deref(), Some("5 March 2024"));
        let unknown = item(
            Title::Unknown {
                name: "[Grp] [1080p]".into(),
            },
            None,
        );
        assert_eq!(tile_lines(&unknown), ("[Grp] [1080p]".to_string(), None));
        assert!(hero_facts(&unknown).contains("file's name"));
    }

    #[test]
    fn a_series_next_episode_is_told_by_its_day_from_today() {
        use tern_api::library::Date;
        let date = |year, month, day| Date { year, month, day };
        let coming = |date| Awaited {
            season: 1,
            episode: 3,
            name: None,
            date,
            at: None,
        };
        // Tuesday 29 December 2026
        let noon = Day::of(date(2026, 12, 29)).0 * 86_400 + 43_200;
        let today = Today::at(noon, std::sync::Arc::default());
        for (day, line) in [
            (date(2026, 12, 29), "Next episode today"),
            (date(2026, 12, 30), "Next episode tomorrow"),
            (date(2026, 12, 31), "Next episode Thursday"),
            (date(2027, 1, 4), "Next episode Monday"),
            // a week on: the weekday would be today's
            (date(2027, 1, 5), "Next episode 5 January 2027"),
            // its day passed
            (date(2026, 12, 28), "Episode 3 came out Monday"),
            (date(2026, 12, 23), "Episode 3 came out Wednesday"),
            (date(2026, 12, 22), "Episode 3 came out 22 December"),
        ] {
            assert_eq!(awaited(&coming(day), Some(&today)), line);
        }
        let summer = Today::at(noon - 200 * 86_400, std::sync::Arc::default());
        assert_eq!(
            awaited(&coming(date(2026, 12, 14)), Some(&summer)),
            "Next episode 14 December"
        );
        // the clock not set yet: the date alone
        assert_eq!(
            awaited(&coming(date(2027, 1, 4)), None),
            "Next episode 4 January 2027"
        );
    }

    #[test]
    fn a_waiting_series_tile_says_the_coming_episode_and_nothing_of_the_watched_one() {
        let d = tern_api::library::Date {
            year: 2027,
            month: 1,
            day: 4,
        };
        let item = crate::testing::waiting(502, 7, d, None);
        let a = item.show_details.as_ref().and_then(|d| d.awaited.clone());
        let face = awaited_face(&item, &a.expect("it waits"));
        let (name, line) = caption(&face);
        assert_eq!(name, "Show 7");
        assert_eq!(line.as_deref(), Some("S01E03 \u{b7} Part 3"));
        assert_eq!(state(&face.state), None);
        assert_eq!(progress(&face.state), None);
        // and the show's face nothing of any episode
        let show = show_face(&item);
        assert_eq!(hero_facts(&show), "2024  \u{b7}  Drama");
        assert_eq!(overview(&show), Some("What the series is about."));
    }

    #[test]
    fn the_state_and_progress_follow_the_resume_point() {
        let m = |s: u64| Duration::from_secs(s * 60);
        let mut s = UserState {
            resume: Some(m(40)),
            duration: Some(m(120)),
            watched: false,
        };
        assert_eq!(state(&s).as_deref(), Some("Resumes at 40:00 of 2:00:00"));
        assert!(progress(&s).is_some_and(|p| (p - 1.0 / 3.0).abs() < 0.01));
        s.duration = None;
        assert_eq!(state(&s).as_deref(), Some("Resumes at 40:00"));
        assert_eq!(progress(&s), None, "no length: no bar");
        s.watched = true;
        assert_eq!(state(&s).as_deref(), Some("Watched"));
        assert_eq!(state(&UserState::default()), None);
    }

    #[test]
    fn tmdb_s_facts_read_in_one_line_and_its_names_win_once_matched() {
        let lib = tern_api::library::fake::FakeLibrary::new();
        let items = lib.items();
        let film = &items[0];
        assert_eq!(
            hero_facts(film),
            "1999  \u{b7}  1 h 52 min  \u{b7}  12  \u{b7}  Drama, Romance  \u{b7}  Resumes at 40:00 of 2:11:07"
        );
        assert!(overview(film).is_some_and(|o| o.starts_with("A lamplighter")));
        let episode = &items[5];
        let (show, line) = tile_lines(episode);
        assert_eq!(show, "Harbour Lights");
        assert_eq!(line.as_deref(), Some("S01E02 \u{b7} The Keeper"));
        assert!(
            hero_facts(episode)
                .starts_with("S01E02 \u{b7} The Keeper  \u{b7}  2015  \u{b7}  45 min")
        );
        assert_eq!(overview(episode), Some("Made up for the fake library."));
        assert_eq!(tile_lines(&lib.show()).1.as_deref(), Some("3 episodes"));
        assert_eq!(runtime(Duration::from_secs(3600)), "1 h");
        assert_eq!(runtime(Duration::from_secs(45 * 60 + 10)), "45 min");
        let s = Season {
            number: Some(0),
            name: None,
            poster: None,
            episodes: Vec::new(),
        };
        assert_eq!(season_name(&s), "Specials");
        assert!(episode_facts(episode).starts_with("45 min  \u{b7}  14 March 2015"));
    }

    #[test]
    fn a_scan_says_its_counts() {
        let c = ScanCounts {
            places: 2,
            places_done: 1,
            folders: 14,
            files: 120,
            ..ScanCounts::default()
        };
        assert_eq!(
            scanning(&c),
            "120 videos in 14 folders so far, 1 of 2 places done"
        );
        let done = ScanCounts {
            files: 8,
            new: 2,
            missing: 1,
            offline: 1,
            ..c
        };
        assert_eq!(
            scanned(&done),
            "Library updated: 8 videos, 2 new, 1 missing, 1 place offline"
        );
        assert_eq!(items_word(Kind::Shows, 1), "1 show");
        assert_eq!(items_word(Kind::Films, 3), "3 films");
    }
}
