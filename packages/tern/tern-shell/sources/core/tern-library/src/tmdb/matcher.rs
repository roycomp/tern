// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Which of a search's results a name is: never a guess.
//!
//! Titles are compared [`normalise`]d (case, accents, punctuation, `&`, a leading article
//! and white space don't count). [`pick`] takes, in order:
//! 1. the one result whose title (or original title) is the name's and whose year is its
//!    year;
//! 2. else the one whose title is the name's and whose year is a year off (a release a year
//!    later in another country);
//! 3. else, with no year to go by, the one whose title is the name's;
//! 4. else the top result if it is clearly ahead: its title close to the name's (one's words
//!    run whole and in order inside the other's, the shorter at least [`CLOSE_WORDS`] words or
//!    [`CLOSE_LETTERS`] letters: "ice" is not in "justice"), its year within one when there is
//!    a year, and either the only result or at least [`AHEAD`] times as popular as the next,
//!    whose popularity is known (above 0: a next result of none says nothing).
//!
//! Two results that fit a step equally (a remake the same year) are told apart only by
//! popularity, [`AHEAD`] times; otherwise none: the title stays unmatched.

use super::api::Found;

/// How much more popular the top result must be than the next to be taken on that alone.
pub const AHEAD: f64 = 3.0;
/// The shorter title of step 4 has at least this many words...
pub const CLOSE_WORDS: usize = 2;
/// ...or this many letters (one word).
pub const CLOSE_LETTERS: usize = 4;

/// Folds what a name may write differently: lower case, Latin letters without their
/// accents, `&` as `and`, everything but letters and digits as one space, a leading `the`,
/// `a` or `an` dropped.
pub fn normalise(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = true;
    for c in s.chars() {
        let folded: Option<&str> = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => {
                Some("a")
            }
            'æ' | 'Æ' => Some("ae"),
            'ç' | 'Ç' => Some("c"),
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => Some("e"),
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => Some("i"),
            'ñ' | 'Ñ' => Some("n"),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => {
                Some("o")
            }
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => Some("u"),
            'ý' | 'ÿ' | 'Ý' => Some("y"),
            'ß' => Some("ss"),
            'œ' | 'Œ' => Some("oe"),
            '&' => Some(" and "),
            _ => None,
        };
        match folded {
            Some(f) => {
                for fc in f.chars() {
                    if fc == ' ' {
                        if !space {
                            out.push(' ');
                            space = true;
                        }
                    } else {
                        out.push(fc);
                        space = false;
                    }
                }
            }
            None if c.is_alphanumeric() => {
                out.extend(c.to_lowercase());
                space = false;
            }
            // an apostrophe joins ("Ocean's" is "oceans")
            None if c == '\'' || c == '’' => {}
            None => {
                if !space {
                    out.push(' ');
                    space = true;
                }
            }
        }
    }
    let t = out.trim_end();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = t.strip_prefix(article)
            && !rest.is_empty()
        {
            return rest.to_string();
        }
    }
    t.to_string()
}

fn same_title(r: &Found, name: &str) -> bool {
    normalise(&r.title) == name
        || r.original_title
            .as_deref()
            .is_some_and(|o| normalise(o) == name)
}

/// Whether two [`normalise`]d titles are close (step 4): the shorter's words, whole and in
/// order, inside the longer's, and the shorter long enough to tell.
fn close(a: &str, b: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.split(' ')
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    let (wa, wb) = (words(a), words(b));
    let (short, long) = if wa.len() <= wb.len() {
        (wa, wb)
    } else {
        (wb, wa)
    };
    let letters: usize = short.iter().map(|w| w.chars().count()).sum();
    if short.is_empty() || (short.len() < CLOSE_WORDS && letters < CLOSE_LETTERS) {
        return false;
    }
    long.windows(short.len()).any(|w| w == short.as_slice())
}

/// The one of `fits`, or the one clearly more popular than the rest.
fn one(fits: &[&Found]) -> Option<i64> {
    match fits {
        [] => None,
        [only] => Some(only.id),
        _ => {
            let mut by: Vec<&&Found> = fits.iter().collect();
            by.sort_by(|a, b| b.popularity.total_cmp(&a.popularity));
            let (top, next) = (by[0], by[1]);
            (top.popularity >= AHEAD * next.popularity && top.popularity > 0.0).then_some(top.id)
        }
    }
}

/// The result `title` (from `year`, if known) is, by the module's rules; none when no
/// answer is clear.
pub fn pick(results: &[Found], title: &str, year: Option<u16>) -> Option<i64> {
    let name = normalise(title);
    if name.is_empty() {
        return None;
    }
    let titled: Vec<&Found> = results.iter().filter(|r| same_title(r, &name)).collect();
    match year {
        Some(y) => {
            let exact: Vec<&Found> = titled
                .iter()
                .copied()
                .filter(|r| r.year == Some(y))
                .collect();
            if !exact.is_empty() {
                return one(&exact);
            }
            let near: Vec<&Found> = titled
                .iter()
                .copied()
                .filter(|r| r.year.is_some_and(|ry| ry.abs_diff(y) == 1))
                .collect();
            if !near.is_empty() {
                return one(&near);
            }
        }
        None => {
            if !titled.is_empty() {
                return one(&titled);
            }
        }
    }
    // the top result, if clearly ahead
    let top = results.first()?;
    let top_name = normalise(&top.title);
    let close = close(&top_name, &name);
    let year_ok = match (year, top.year) {
        (Some(y), Some(ty)) => ty.abs_diff(y) <= 1,
        (Some(_), None) => false,
        (None, _) => true,
    };
    let ahead = match results.get(1) {
        None => true,
        // a next result of no known popularity makes no one ahead
        Some(next) => next.popularity > 0.0 && top.popularity >= AHEAD * next.popularity,
    };
    (close && year_ok && ahead).then_some(top.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(id: i64, title: &str, year: Option<u16>, popularity: f64) -> Found {
        Found {
            id,
            title: title.into(),
            original_title: None,
            year,
            popularity,
        }
    }

    #[test]
    fn names_are_folded() {
        assert_eq!(normalise("The Paper Boat"), "paper boat");
        assert_eq!(normalise("  Café  Lumière!! "), "cafe lumiere");
        assert_eq!(normalise("Salt & Pepper"), "salt and pepper");
        assert_eq!(normalise("Ocean's Glass"), "oceans glass");
        assert_eq!(normalise("Orbit-Station: 2049"), "orbit station 2049");
        assert_eq!(normalise("The"), "the");
        assert_eq!(normalise("A"), "a");
        assert_eq!(normalise("Straße"), "strasse");
        assert_eq!(normalise("東京 Nights"), "東京 nights");
        assert_eq!(normalise("..."), "");
    }

    #[test]
    fn the_title_and_year_first_then_a_year_off() {
        let r = [
            found(1, "Ten Lanterns", Some(2021), 50.0),
            found(2, "Ten Lanterns", Some(1999), 5.0),
            found(3, "Ten Lanterns II", Some(2001), 9.0),
        ];
        assert_eq!(pick(&r, "Ten Lanterns", Some(1999)), Some(2));
        assert_eq!(pick(&r, "ten lanterns", Some(2021)), Some(1));
        // a year off: the later release
        assert_eq!(pick(&r, "Ten Lanterns", Some(2000)), Some(2));
        assert_eq!(pick(&r, "Ten Lanterns", Some(2022)), Some(1));
        // two years off: nothing is close enough
        assert_eq!(pick(&r, "Ten Lanterns", Some(2010)), None);
        // no year: two of that title, one clearly more popular
        assert_eq!(pick(&r, "Ten Lanterns", None), Some(1));
        let even = [
            found(1, "Ten Lanterns", Some(2021), 5.0),
            found(2, "Ten Lanterns", Some(1999), 4.0),
        ];
        assert_eq!(pick(&even, "Ten Lanterns", None), None, "never a guess");
    }

    #[test]
    fn a_remake_the_same_year_is_left_unless_clearly_ahead() {
        let r = [
            found(1, "Quiet Meadow", Some(2004), 6.0),
            found(2, "Quiet Meadow", Some(2004), 5.0),
        ];
        assert_eq!(pick(&r, "Quiet Meadow", Some(2004)), None);
        let r = [
            found(1, "Quiet Meadow", Some(2004), 30.0),
            found(2, "Quiet Meadow", Some(2004), 5.0),
        ];
        assert_eq!(pick(&r, "Quiet Meadow", Some(2004)), Some(1));
    }

    #[test]
    fn the_original_title_counts() {
        let mut f = found(7, "The Little Paper Boat", Some(2009), 2.0);
        f.original_title = Some("Paper Boat".into());
        assert_eq!(pick(&[f], "Paper Boat", Some(2009)), Some(7));
    }

    #[test]
    fn the_top_result_only_when_clearly_ahead() {
        // the only result, its title holding the name's
        let r = [found(
            4,
            "Orbit Station 2049: Director's Cut",
            Some(2019),
            1.0,
        )];
        assert_eq!(pick(&r, "Orbit Station 2049", Some(2019)), Some(4));
        assert_eq!(pick(&r, "Orbit Station 2049", Some(2015)), None, "the year");
        // first of two but not ahead enough
        let r = [
            found(4, "Orbit Station 2049 Extended", Some(2019), 10.0),
            found(5, "Orbit Station", Some(2017), 6.0),
        ];
        assert_eq!(pick(&r, "Orbit Station 2049", Some(2019)), None);
        let r = [
            found(4, "Orbit Station 2049 Extended", Some(2019), 30.0),
            found(5, "Orbit Station", Some(2017), 6.0),
        ];
        assert_eq!(pick(&r, "Orbit Station 2049", Some(2019)), Some(4));
        // a title nothing like it
        let r = [found(9, "Something Else", Some(2019), 100.0)];
        assert_eq!(pick(&r, "Orbit Station 2049", Some(2019)), None);
        assert_eq!(pick(&[], "Orbit Station 2049", Some(2019)), None);
        assert_eq!(pick(&r, "!!!", None), None);
    }

    /// Step 4 compares whole words, the shorter long enough to tell; a next result of no
    /// popularity doesn't put the top one ahead.
    #[test]
    fn close_is_whole_words_and_ahead_needs_a_known_next() {
        // a short name inside another word, or a word too short to tell
        for (name, top) in [
            ("Ice", "Justice Rising"),
            ("Up", "The Pupil"),
            ("Up", "Up North"),
            ("Ark", "Ark of Salt"),
            ("Paper Boat", "Paper Boats"),
        ] {
            let r = [found(3, top, Some(2010), 9.0)];
            assert_eq!(pick(&r, name, Some(2010)), None, "{name} / {top}");
        }
        // whole words in order: close, wherever they are
        for (name, top) in [
            ("Lanterns", "Ten Lanterns Returns"),
            ("Red Harbour", "The Long Red Harbour Night"),
            ("Orbit Station 2049 Extended", "Orbit Station 2049"),
        ] {
            let r = [found(3, top, Some(2010), 9.0)];
            assert_eq!(pick(&r, name, Some(2010)), Some(3), "{name} / {top}");
        }
        // words out of order: not close
        let r = [found(3, "Harbour Red Night", Some(2010), 9.0)];
        assert_eq!(pick(&r, "Red Harbour", Some(2010)), None);
        // the next of popularity 0: nothing is ahead of it
        let r = [
            found(3, "Ten Lanterns Returns", Some(2010), 9.0),
            found(4, "Other", Some(2010), 0.0),
        ];
        assert_eq!(pick(&r, "Lanterns", Some(2010)), None);
        let r = [
            found(3, "Ten Lanterns Returns", Some(2010), 9.0),
            found(4, "Other", Some(2010), 1.0),
        ];
        assert_eq!(pick(&r, "Lanterns", Some(2010)), Some(3));
    }
}
