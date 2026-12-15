// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's words: what an item is called on a tile, in the hero and in a message; its
//! state; why the library didn't do something; a scan's counts.

use tern_api::library::{Item, Kind, LibraryError, NotYet, ScanCounts, Sort, Title, UserState};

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

/// A date as people write it in most places: `5 March 2024`.
fn date(d: tern_api::library::Date) -> String {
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
    format!("{} {month} {}", d.day, d.year).trim().to_string()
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

/// A tile's two lines: a film's name and its year; a show and the episode's number and title;
/// a file not recognised by its name alone.
pub fn tile_lines(item: &Item) -> (String, Option<String>) {
    match &item.title {
        Title::Film {
            title,
            edition,
            part,
        } => (
            film_name(title, edition.as_deref(), *part),
            item.year.map(|y| y.to_string()),
        ),
        Title::Episode {
            show,
            season,
            episodes,
            hint,
            aired,
        } => (
            show.clone(),
            episode_line(*season, episodes, hint.as_deref(), *aired),
        ),
        // a show (step 2's TV list): its name and how many episodes
        Title::Show { name, episodes, .. } => (name.clone(), Some(format!("{episodes} episodes"))),
        Title::Unknown { name } => (name.clone(), None),
    }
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

/// The hero's line under its title: the episode, the year, the state, apart by dots.
pub fn hero_details(item: &Item) -> String {
    let mut parts = Vec::new();
    if let Title::Episode { .. } = item.title
        && let (_, Some(line)) = tile_lines(item)
    {
        parts.push(line);
    }
    if let Some(y) = item.year {
        parts.push(y.to_string());
    }
    parts.extend(state(&item.state));
    if parts.is_empty() {
        return "Not recognised: shown by its file's name".to_string();
    }
    parts.join("  \u{b7}  ")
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

/// Why the library didn't do it, as a clause.
pub fn refusal(e: LibraryError) -> &'static str {
    match e {
        LibraryError::NotYet(NotYet::Ratings) => "that needs ratings, which come later",
        LibraryError::NotYet(NotYet::Details) => "that needs the titles' details, which come later",
        LibraryError::NotYet(NotYet::Episodes) => {
            "that needs seasons and episodes, which come later"
        }
        LibraryError::NotYet(NotYet::Picture) => "its picture is still being fetched",
        LibraryError::NoPicture => "there is no picture of it",
        LibraryError::NoLibrary => "the library isn't available on this box",
        LibraryError::Store { .. } => "the library couldn't be read",
        LibraryError::Busy | LibraryError::Backlog => "Tern is busy, try again in a moment",
        LibraryError::NoSuchItem => "it is no longer in the library",
        LibraryError::Missing => "its file isn't there (is its share or drive offline?)",
        LibraryError::Playback(r) => playback_refusal(r),
    }
}

/// The shelf's word for its items, one or many.
pub fn items_word(kind: Kind, n: usize) -> String {
    let word = match (kind, n) {
        (Kind::Films, 1) => "film",
        (Kind::Films, _) => "films",
        (Kind::Shows, 1) => "episode",
        (Kind::Shows, _) => "episodes",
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
        assert!(hero_details(&unknown).contains("file's name"));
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
        assert_eq!(items_word(Kind::Shows, 1), "1 episode");
        assert_eq!(items_word(Kind::Films, 3), "3 films");
    }
}
