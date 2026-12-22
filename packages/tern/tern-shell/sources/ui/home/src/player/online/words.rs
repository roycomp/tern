// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The words of getting subtitles online: the rows, a search's steps, why it found nothing
//! and what to do about it.

use std::time::Duration;

use tern_api::subtitles::{AccountState, Content, FindError, KeyState, Match, Step, Timing};

use super::Trouble;

/// The subtitle list's last row.
pub const GET_MORE: &str = "Get more subs\u{2026}";
/// The languages' title.
pub const GET_MORE_TITLE: &str = "Get more subs";
/// The switch over the languages.
pub const FORCED: &str = "Forced only";
pub const FORCED_DETAIL: &str = "Just signs and foreign parts";
/// Under a language a subtitle was got in already.
pub const GETS_ANOTHER: &str = "Got one: this gets another";

/// Where the key and the account are set, in the box's own words.
const WHERE: &str = "Settings > Media > Library, or from your phone with Settings > System > \
                     Setup wizard";

/// Under "Get more subs…".
pub fn get_more(key: Option<KeyState>) -> &'static str {
    match key {
        None | Some(KeyState::Set) => "From OpenSubtitles.com, in the language you pick",
        Some(KeyState::Missing) => "Needs a free OpenSubtitles.com key",
        Some(KeyState::Refused) => "OpenSubtitles.com refused the key",
    }
}

/// A search's title: its language, and that only the forced ones are asked for.
pub fn searched(language: &str, content: Content) -> String {
    match content {
        Content::Full => language.to_string(),
        Content::ForcedOnly => format!("{language}, forced only"),
    }
}

/// How far a search is.
pub fn working(step: Step) -> (String, String) {
    let head = match step {
        Step::Searching => "Searching\u{2026}",
        Step::Downloading => "Downloading\u{2026}",
        Step::Checking => "Checking that it fits\u{2026}",
    };
    (head.to_string(), "Back cancels".to_string())
}

/// A subtitle on the screen that is surely this file's; short, it shows for a moment.
pub fn shown(matched: Match, timing: Timing) -> &'static str {
    match (matched, timing) {
        (_, Timing::Corrected { .. }) => "Subtitles on, timed to this file",
        (Match::ThisFile, Timing::NotCompared | Timing::InTime) => {
            "Subtitles on, made for this file"
        }
        (Match::SameRelease, Timing::NotCompared | Timing::InTime) => {
            "Subtitles on, made for this release"
        }
        (Match::Likely, Timing::NotCompared | Timing::InTime) => "Subtitles on",
    }
}

/// A subtitle on the screen that is only likely this film's, and how to get another.
pub fn likely(language: &str, timing: Timing, left_today: Option<u32>) -> (String, String) {
    let left = match left_today {
        None => String::new(),
        Some(0) => " No more downloads today.".to_string(),
        Some(1) => " 1 more download today.".to_string(),
        Some(n) => format!(" {n} more downloads today."),
    };
    let how = match timing {
        Timing::NotCompared => "It may be for another version, and out of time.",
        Timing::InTime | Timing::Corrected { .. } => "It is in time with this file.",
    };
    (
        "On now, but only a likely match".to_string(),
        format!("{how} For another, pick {language} again.{left}"),
    )
}

/// `3 h 20 min`, `45 min`, `1 min`: rounded up, never 0.
pub fn wait(d: Duration) -> String {
    let min = d.as_secs().div_ceil(60).max(1);
    match (min / 60, min % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Why there is no new subtitle, and what to do about it.
pub fn trouble(
    t: Trouble,
    language: &str,
    content: Content,
    account: AccountState,
    episode: bool,
) -> (String, String) {
    let what = if episode { "episode" } else { "film" };
    let forced = content == Content::ForcedOnly;
    let (head, more) = match t {
        Trouble::Busy => (
            "Tern is busy".to_string(),
            "Try again in a moment.".to_string(),
        ),
        Trouble::NoSuchLanguage => (
            "Not offered".to_string(),
            format!("OpenSubtitles.com can't be searched in {language}."),
        ),
        Trouble::Find(e) => match e {
            FindError::NoKey => (
                "An OpenSubtitles.com key is needed".to_string(),
                format!("It is free with an account there. Set it in {WHERE}."),
            ),
            FindError::KeyRefused => (
                "OpenSubtitles.com refused the key".to_string(),
                format!("Check it, or set another, in {WHERE}."),
            ),
            FindError::AccountNeeded => match account {
                AccountState::None | AccountState::Set => (
                    "An OpenSubtitles.com account is needed".to_string(),
                    format!(
                        "This key downloads only with one. Set its user name and password in \
                         {WHERE}."
                    ),
                ),
                AccountState::Refused => (
                    "OpenSubtitles.com refused the account".to_string(),
                    format!("Check its user name and password in {WHERE}."),
                ),
            },
            FindError::NoNetwork => (
                "OpenSubtitles.com can't be reached".to_string(),
                "Check that the box is connected to the internet, then try again.".to_string(),
            ),
            FindError::NothingFound if forced => (
                format!("No forced ones in {language}"),
                format!(
                    "OpenSubtitles.com has none for this {what}. With Forced only off, the full \
                     ones are searched."
                ),
            ),
            FindError::NothingFound => (
                format!("None in {language}"),
                format!("OpenSubtitles.com has none for this {what} in that language."),
            ),
            FindError::AllTried => (
                format!("No others in {language}"),
                format!(
                    "Every one OpenSubtitles.com has for this {what} was tried. Those that \
                     fitted are in the subtitle list."
                ),
            ),
            FindError::DailyLimit { resets_in } => {
                let when = match resets_in {
                    Some(d) => format!("More in {}.", wait(d)),
                    None => "Try again later today, or tomorrow.".to_string(),
                };
                let raise = match account {
                    AccountState::None => {
                        " With an account set the limit is higher: Settings > Media > Library."
                    }
                    AccountState::Refused => {
                        " The account was refused, so the lower limit counts: check it in \
                         Settings > Media > Library."
                    }
                    AccountState::Set => "",
                };
                (
                    "No more downloads today".to_string(),
                    format!("{when}{raise}"),
                )
            }
            FindError::Service => (
                "OpenSubtitles.com isn't working now".to_string(),
                "It fails or is too busy. Try again in a few minutes.".to_string(),
            ),
            FindError::NoneFits => (
                "None of those fitted".to_string(),
                format!("What came didn't go with this {what}. There may be others to try."),
            ),
            FindError::Unreadable => (
                "The file couldn't be read".to_string(),
                format!(
                    "Its start and end tell which subtitles fit the {what}. Check the share it \
                     is on, then try again."
                ),
            ),
            FindError::Failed => (
                "Couldn't show it".to_string(),
                "It was downloaded, but Tern couldn't keep it or show it.".to_string(),
            ),
            // ended by the person or with the file: never on screen
            FindError::Cancelled | FindError::SessionOver => {
                ("Cancelled".to_string(), String::new())
            }
        },
    };
    (head, more)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_reads_as_people_say_it() {
        let s = Duration::from_secs;
        assert_eq!(wait(s(0)), "1 min");
        assert_eq!(wait(s(61)), "2 min");
        assert_eq!(wait(s(3600)), "1 h");
        assert_eq!(wait(s(3 * 3600 + 20 * 60)), "3 h 20 min");
        assert_eq!(wait(Duration::MAX).split(' ').nth(1), Some("h"));
    }

    #[test]
    fn a_likely_match_says_how_to_get_another() {
        let (_, more) = likely("English", Timing::NotCompared, Some(3));
        assert!(more.contains("out of time") && more.contains("pick English again"));
        assert!(more.ends_with("3 more downloads today."));
        let fixed = Timing::Corrected {
            shift_millis: 900,
            rate: false,
        };
        let (_, more) = likely("English", fixed, None);
        assert!(more.contains("in time") && more.contains("pick English again"));
    }
}
