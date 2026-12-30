// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Where an episode's title sequence and its end credits are, for "Up next" and "Skip intro"
//! (docs/decisions/0022-up-next-and-skip-intro.md, points 1 and 2): decided from what is known
//! of the file (its chapters, its length) and of its show (the times people gave for its
//! episodes, [`Segment`]: IntroDB's data, kept on the box).
//!
//! - **The credits' start** is the first there is of: a chapter named so
//!   ([`names_credits`]); the times given for the episode; the show's usual length of credits
//!   (the median of [`ENOUGH`] or more of its other episodes', its season's if those are
//!   enough) counted from the file's end; a set time from the end by the file's length
//!   ([`set_time`]). The first three count only in the file's last quarter and at least
//!   [`BEFORE_THE_END`] before its end, so a file whose length is known always has a start.
//! - **The title sequence** is the first there is of: a chapter named so ([`names_intro`]),
//!   to the next chapter; the times given for the episode. Only one that starts in the file's
//!   first half and lasts [`INTRO_AT_LEAST`] to [`INTRO_AT_MOST`]; never guessed.
//!
//! The end given for credits isn't used to judge them: it is often not the file's, with the
//! start right.

use std::time::Duration;

use crate::chapters::Chapter;

/// Credits start at least this long before the file's end.
pub const BEFORE_THE_END: Duration = Duration::from_secs(5);
/// How short and how long a title sequence may be.
pub const INTRO_AT_LEAST: Duration = Duration::from_secs(5);
pub const INTRO_AT_MOST: Duration = Duration::from_secs(5 * 60);
/// How many other episodes' credits give a show's usual length.
pub const ENOUGH: usize = 3;

/// What a time given is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Intro,
    Credits,
}

/// A time given for an episode of a show: from where to where, on its file's timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Segment {
    pub season: u16,
    pub episode: u16,
    pub part: Part,
    pub start: Duration,
    pub end: Duration,
}

/// Which episodes a file holds: its season and their numbers (more than one in a double
/// episode's file). Without a season (one known by its date) no times are looked up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Which {
    pub season: Option<u16>,
    pub episodes: Vec<u16>,
}

/// What was found of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The title sequence, from its start to its end.
    pub intro: Option<(Duration, Duration)>,
    /// Where the end credits start; none only for a file whose length isn't known.
    pub credits: Option<Duration>,
}

/// The marks of the file holding `which` of a show, `length` long (none: not known), from its
/// `chapters` and the times given for the show's episodes (`show`, in any order).
pub fn find(
    chapters: &[Chapter],
    length: Option<Duration>,
    which: &Which,
    show: &[Segment],
) -> Found {
    let Some(length) = length.filter(|l| !l.is_zero()) else {
        return Found::default();
    };
    // the file's own, in its episodes' order
    let own = |part: Part| {
        which.episodes.iter().flat_map(move |n| {
            show.iter().filter(move |s| {
                s.part == part && Some(s.season) == which.season && s.episode == *n
            })
        })
    };
    let intro = chapters
        .iter()
        .filter(|c| names_intro(&c.title))
        .filter_map(|c| Some((c.start, next_chapter(chapters, c.start)?)))
        .chain(own(Part::Intro).map(|s| (s.start, s.end)))
        .find(|i| intro_fits(*i, length));
    let credits = chapters
        .iter()
        .filter(|c| names_credits(&c.title))
        .map(|c| c.start)
        .chain(own(Part::Credits).map(|s| s.start))
        .chain(usual_credits(which, show).and_then(|usual| length.checked_sub(usual)))
        .find(|at| credits_fit(*at, length))
        .unwrap_or_else(|| length.saturating_sub(set_time(length)));
    Found {
        intro,
        credits: Some(credits),
    }
}

/// Whether credits starting at `at` are taken in a file of `length`.
fn credits_fit(at: Duration, length: Duration) -> bool {
    at >= length * 3 / 4 && at + BEFORE_THE_END <= length
}

/// Whether a title sequence from `start` to `end` is taken in a file of `length`.
fn intro_fits((start, end): (Duration, Duration), length: Duration) -> bool {
    let lasts = end.saturating_sub(start);
    start < length / 2 && end <= length && (INTRO_AT_LEAST..=INTRO_AT_MOST).contains(&lasts)
}

/// Where the chapter after the one starting at `start` starts.
fn next_chapter(chapters: &[Chapter], start: Duration) -> Option<Duration> {
    chapters
        .iter()
        .map(|c| c.start)
        .filter(|s| *s > start)
        .min()
}

/// How long the show's credits usually are: the median of its other episodes' (the season's,
/// when [`ENOUGH`] have them; else all of the show's, when those are enough).
fn usual_credits(which: &Which, show: &[Segment]) -> Option<Duration> {
    let others = |season: Option<u16>| {
        show.iter()
            .filter(|s| s.part == Part::Credits)
            .filter(|s| Some(s.season) != which.season || !which.episodes.contains(&s.episode))
            .filter(|s| season.is_none_or(|n| s.season == n))
            .map(|s| s.end.saturating_sub(s.start))
            .filter(|lasts| !lasts.is_zero())
            .collect::<Vec<_>>()
    };
    let season = which.season.and_then(|n| median(others(Some(n))));
    season.or_else(|| median(others(None)))
}

/// The median of [`ENOUGH`] or more (of an even count: the middle two's mean).
fn median(mut of: Vec<Duration>) -> Option<Duration> {
    if of.len() < ENOUGH {
        return None;
    }
    of.sort_unstable();
    let high = *of.get(of.len() / 2)?;
    if of.len() % 2 == 1 {
        return Some(high);
    }
    let low = *of.get(of.len() / 2 - 1)?;
    Some(low + (high - low) / 2)
}

/// How long before the end credits are taken to start when nothing says: by the file's length.
pub fn set_time(length: Duration) -> Duration {
    let minutes = |m: u64| Duration::from_secs(m * 60);
    Duration::from_secs(if length < minutes(15) {
        15
    } else if length < minutes(40) {
        30
    } else if length < minutes(60) {
        45
    } else {
        60
    })
}

/// Whether a chapter's title is one of `names`: the whole title, in any case, the space
/// around it left out.
fn is_one_of(title: &str, names: &[&str]) -> bool {
    let title = title.trim();
    names.iter().any(|n| title.eq_ignore_ascii_case(n))
}

/// Whether a chapter so named is the end credits.
pub fn names_credits(title: &str) -> bool {
    is_one_of(
        title,
        &[
            "credits",
            "end credits",
            "closing credits",
            "end title",
            "end titles",
            "closing title",
            "closing titles",
            "outro",
        ],
    )
}

/// Whether a chapter so named is the title sequence.
pub fn names_intro(title: &str) -> bool {
    is_one_of(
        title,
        &[
            "intro",
            "intro sequence",
            "opening credits",
            "opening title",
            "opening titles",
            "title sequence",
            "title",
            "titles",
            "main title",
            "main titles",
            "theme",
            "theme song",
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// Chapters by their start (s) and title.
    fn chapters(of: &[(u64, &str)]) -> Vec<Chapter> {
        of.iter()
            .map(|(at, title)| Chapter {
                start: s(*at),
                title: title.to_string(),
            })
            .collect()
    }

    fn credits(season: u16, episode: u16, start: u64, end: u64) -> Segment {
        Segment {
            season,
            episode,
            part: Part::Credits,
            start: s(start),
            end: s(end),
        }
    }

    fn intro(season: u16, episode: u16, start: u64, end: u64) -> Segment {
        Segment {
            part: Part::Intro,
            ..credits(season, episode, start, end)
        }
    }

    /// Season 2, episode 5.
    fn which() -> Which {
        Which {
            season: Some(2),
            episodes: vec![5],
        }
    }

    /// 50 minutes: the last quarter from 2250 s, the set time 45 s.
    const LENGTH: Duration = Duration::from_secs(3000);

    fn credits_of(ch: &[(u64, &str)], show: &[Segment]) -> Duration {
        find(&chapters(ch), Some(LENGTH), &which(), show)
            .credits
            .expect("the length is known")
    }

    fn intro_of(ch: &[(u64, &str)], show: &[Segment]) -> Option<(u64, u64)> {
        find(&chapters(ch), Some(LENGTH), &which(), show)
            .intro
            .map(|(a, b)| (a.as_secs(), b.as_secs()))
    }

    #[test]
    fn chapters_are_known_by_their_whole_title_in_any_case() {
        for name in [
            "Credits",
            "end credits",
            "CLOSING CREDITS",
            "End Title",
            "End Titles",
            "closing title",
            "Closing Titles",
            " Outro ",
        ] {
            assert!(names_credits(name), "{name}");
            assert!(!names_intro(name), "{name}");
        }
        for name in [
            "Intro",
            "intro sequence",
            "Opening Credits",
            "opening title",
            "Opening Titles",
            "Title Sequence",
            "title",
            "Titles",
            "Main Title",
            "MAIN TITLES",
            "Theme",
            "theme song ",
        ] {
            assert!(names_intro(name), "{name}");
            assert!(!names_credits(name), "{name}");
        }
        for name in [
            "",
            "Chapter 1",
            "The Credits",
            "Credits roll",
            "Introduction",
            "Title Fight",
            "Post-credits",
        ] {
            assert!(!names_credits(name) && !names_intro(name), "{name}");
        }
    }

    #[test]
    fn the_credits_come_from_the_first_that_says_them() {
        let own = credits(2, 5, 2900, 2990);
        // three others of the season: 60 s long at the median
        let season = [
            credits(2, 1, 2000, 2050),
            credits(2, 2, 2000, 2060),
            credits(2, 3, 2000, 2090),
        ];
        let all = [&[own][..], &season].concat();
        // a chapter, then the episode's own time, then the usual length, then the set time
        assert_eq!(credits_of(&[(0, "A"), (2880, "Credits")], &all), s(2880));
        assert_eq!(credits_of(&[(0, "A"), (2880, "B")], &all), s(2900));
        assert_eq!(credits_of(&[], &season), s(2940));
        assert_eq!(credits_of(&[], &[]), s(2955));
    }

    #[test]
    fn credits_count_in_the_last_quarter_and_5_s_before_the_end() {
        let table = [
            // the last quarter starts at 2250 s
            (2249, None),
            (2250, Some(2250)),
            (2995, Some(2995)),
            (2996, None),
            (3100, None),
        ];
        for (at, taken) in table {
            let taken = taken.map_or(s(2955), s);
            assert_eq!(credits_of(&[(at, "Credits")], &[]), taken, "chapter {at}");
            // its end given beyond the file's (or anywhere) changes nothing
            let own = [credits(2, 5, at, at + 500)];
            assert_eq!(credits_of(&[], &own), taken, "given {at}");
        }
        // a chapter so named at the start (the opening's) leaves the one at the end
        let two = [(30, "Credits"), (2890, "Credits")];
        assert_eq!(credits_of(&two, &[]), s(2890));
        // one out of bounds leaves the next source its turn
        let own = [credits(2, 5, 2900, 2990)];
        assert_eq!(credits_of(&[(100, "Credits")], &own), s(2900));
        // the usual length has the same bounds: 1000 s and 3 s of credits aren't taken
        for lasts in [1000, 3] {
            let others: Vec<Segment> = (1..4).map(|e| credits(2, e, 0, lasts)).collect();
            assert_eq!(credits_of(&[], &others), s(2955), "{lasts} s long");
        }
    }

    #[test]
    fn the_usual_length_is_the_season_s_median_else_the_show_s() {
        let of = |season: u16, lengths: &[u64]| -> Vec<Segment> {
            (10..)
                .zip(lengths)
                .map(|(e, l)| credits(season, e, 1000, 1000 + l))
                .collect()
        };
        let one = of(1, &[100, 100, 100, 100]);
        // three of its season: theirs, not the show's
        let show = [one.clone(), of(2, &[20, 30, 70])].concat();
        assert_eq!(credits_of(&[], &show), s(3000 - 30));
        // two: the show's, those two among them (20, 30, 100, 100, 100, 100)
        let show = [one.clone(), of(2, &[20, 30])].concat();
        assert_eq!(credits_of(&[], &show), s(3000 - 100));
        // an even count: the middle two's mean
        assert_eq!(credits_of(&[], &of(2, &[20, 30, 50, 90])), s(3000 - 40));
        // two in all: not enough
        assert_eq!(credits_of(&[], &of(1, &[100, 100])), s(2955));
        // the episode's own row (out of bounds here) isn't one of the others
        let show = [vec![credits(2, 5, 0, 200)], of(2, &[60, 60])].concat();
        assert_eq!(credits_of(&[], &show), s(2955));
        // an intro is no credits, and an empty row no length
        let show = [
            vec![intro(2, 1, 0, 60), credits(2, 2, 60, 60)],
            of(2, &[60, 60]),
        ]
        .concat();
        assert_eq!(credits_of(&[], &show), s(2955));
        // a file known by its date alone: the show's
        let dated = Which::default();
        let found = find(&[], Some(LENGTH), &dated, &one);
        assert_eq!(found.credits, Some(s(2900)));
    }

    #[test]
    fn nothing_known_is_a_set_time_by_length() {
        let table = [
            (1, 0),
            (14 * 60 + 59, 14 * 60 + 44),
            (15 * 60, 15 * 60 - 30),
            (40 * 60 - 1, 40 * 60 - 31),
            (40 * 60, 40 * 60 - 45),
            (60 * 60 - 1, 60 * 60 - 46),
            (60 * 60, 60 * 60 - 60),
            (3 * 3600, 3 * 3600 - 60),
        ];
        for (length, at) in table {
            let found = find(&[], Some(s(length)), &which(), &[]);
            assert_eq!(found.credits, Some(s(at)), "{length} s long");
            assert_eq!(found.intro, None, "an intro is never guessed");
        }
        // no length: nothing can be judged
        for length in [None, Some(Duration::ZERO)] {
            let known = [credits(2, 5, 2900, 2990), intro(2, 5, 10, 60)];
            let ch = chapters(&[(10, "Intro"), (60, "A"), (2900, "Credits")]);
            assert_eq!(find(&ch, length, &which(), &known), Found::default());
        }
    }

    #[test]
    fn an_intro_is_a_chapter_to_the_next_else_the_time_given() {
        let own = [intro(2, 5, 100, 160)];
        let ch = [(0, "Cold open"), (90, "Intro"), (150, "Part 1")];
        assert_eq!(intro_of(&ch, &own), Some((90, 150)));
        assert_eq!(intro_of(&[(0, "A"), (90, "B")], &own), Some((100, 160)));
        assert_eq!(intro_of(&[], &[]), None);
        // the last chapter has no next: no end, so the time given
        assert_eq!(intro_of(&[(0, "A"), (90, "Theme")], &own), Some((100, 160)));
        // the next by its start, whatever the list's order
        let mixed = [(600, "B"), (90, "Titles"), (130, "A")];
        assert_eq!(intro_of(&mixed, &[]), Some((90, 130)));
        // another episode's, and the credits', aren't its
        assert_eq!(intro_of(&[], &[intro(2, 4, 100, 160)]), None);
        assert_eq!(intro_of(&[], &[intro(1, 5, 100, 160)]), None);
        assert_eq!(intro_of(&[], &[credits(2, 5, 100, 160)]), None);
    }

    #[test]
    fn an_intro_starts_in_the_first_half_and_lasts_5_s_to_5_min() {
        // the first half ends at 1500 s
        let table = [
            ((0, 5), true),
            ((0, 4), false),
            ((100, 400), true),
            ((100, 401), false),
            ((1499, 1560), true),
            ((1500, 1560), false),
            ((60, 60), false),
            ((90, 60), false),
        ];
        for ((from, to), taken) in table {
            let taken = taken.then_some((from, to));
            assert_eq!(
                intro_of(&[], &[intro(2, 5, from, to)]),
                taken,
                "{from} to {to}"
            );
            if to > from {
                let ch = [(from, "Intro"), (to, "A")];
                assert_eq!(intro_of(&ch, &[]), taken, "chapter {from} to {to}");
            }
        }
        // a chapter out of bounds leaves the time given its turn
        let ch = [(0, "Intro"), (900, "A")];
        assert_eq!(intro_of(&ch, &[intro(2, 5, 30, 60)]), Some((30, 60)));
        // past the end of a short file
        let short = find(&[], Some(s(200)), &which(), &[intro(2, 5, 90, 210)]);
        assert_eq!(short.intro, None);
    }

    #[test]
    fn a_file_of_several_episodes_has_any_of_theirs_that_fits() {
        // two episodes of 50 minutes in one file: the first's intro; the credits given for the
        // first's own file are in this one's middle, the usual length is right
        let two = Which {
            season: Some(2),
            episodes: vec![5, 6],
        };
        let show = [
            intro(2, 5, 60, 120),
            intro(2, 6, 30, 90),
            credits(2, 5, 2900, 2990),
            credits(2, 6, 2910, 2990),
            credits(2, 1, 0, 80),
            credits(2, 2, 0, 80),
            credits(2, 3, 0, 80),
        ];
        let found = find(&[], Some(s(6000)), &two, &show);
        assert_eq!(found.intro, Some((s(60), s(120))));
        assert_eq!(found.credits, Some(s(5920)));
        // given for the double episode's file: taken
        let found = find(&[], Some(s(6000)), &two, &[credits(2, 6, 5900, 5990)]);
        assert_eq!(found.credits, Some(s(5900)));
    }
}
