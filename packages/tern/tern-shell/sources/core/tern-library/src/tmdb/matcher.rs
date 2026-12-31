// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Which of a search's results a name is: never a guess.
//!
//! Titles are compared [`normalise`]d (case, accents, punctuation, `&`, a leading article,
//! a possessive's lost apostrophe and white space don't count). A name is tried as several
//! [`candidates`] (each side of an `AKA`, sequel numbers as TMDB may write them), each
//! through the same steps. [`pick`] takes, in order:
//! 1. the one result whose title (or original title) is the name's and whose year is its
//!    year; unless one of that title a year off is at least [`FAR_AHEAD`] times as popular as
//!    every one of them, all of known popularity (a file dated by its festival year beside an
//!    obscure namesake of that year): that one;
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
/// How much more popular a result of the name's title a year off must be than those of its
/// very year to be taken before them (step 1).
pub const FAR_AHEAD: f64 = 10.0;
/// A result less popular than this may have a namesake a year off [`FAR_AHEAD`] of it
/// ([`little_known`]); one as popular isn't an obscure one.
pub const WELL_KNOWN: f64 = 10.0;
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
            'ā' | 'ă' | 'ą' | 'Ā' | 'Ă' | 'Ą' => Some("a"),
            'ć' | 'č' | 'ĉ' | 'ċ' | 'Ć' | 'Č' => Some("c"),
            'ď' | 'đ' | 'Ď' | 'Đ' => Some("d"),
            'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'Ē' | 'Ė' | 'Ę' | 'Ě' => Some("e"),
            'ğ' | 'ģ' | 'Ğ' => Some("g"),
            'ī' | 'į' | 'ı' | 'Ī' | 'İ' => Some("i"),
            'ł' | 'ľ' | 'ļ' | 'Ł' => Some("l"),
            'ń' | 'ň' | 'ņ' | 'Ń' | 'Ň' => Some("n"),
            'ō' | 'ő' | 'Ō' | 'Ő' => Some("o"),
            'ř' | 'Ř' => Some("r"),
            'ś' | 'š' | 'ş' | 'ș' | 'Ś' | 'Š' | 'Ş' | 'Ș' => Some("s"),
            'ť' | 'ţ' | 'ț' | 'Ť' | 'Ț' => Some("t"),
            'ū' | 'ů' | 'ű' | 'ų' | 'Ū' | 'Ů' | 'Ű' => Some("u"),
            'ź' | 'ž' | 'ż' | 'Ź' | 'Ž' | 'Ż' => Some("z"),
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
    // a lone `s` is a possessive whose apostrophe a file name lost ("Keeper_s Rest"): joined,
    // as "Keeper's" is
    let out = out.trim_end().replace(" s ", "s ");
    let out = match out.strip_suffix(" s") {
        Some(head) => format!("{head}s"),
        None => out,
    };
    let t = out.as_str();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = t.strip_prefix(article)
            && !rest.is_empty()
        {
            return rest.to_string();
        }
    }
    t.to_string()
}

/// At most this many names are tried for one title.
pub const MAX_CANDIDATES: usize = 8;

const ROMAN: [&str; 9] = ["II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];

/// A sequel's number, 2 to 10, written in digits or Roman numerals.
fn numeral(word: &str) -> Option<usize> {
    if let Ok(n) = word.parse::<usize>() {
        return (2..=10).contains(&n).then_some(n);
    }
    ROMAN
        .iter()
        .position(|r| r.eq_ignore_ascii_case(word))
        .map(|p| p + 2)
}

/// The names to try for `name`, itself first, at most [`MAX_CANDIDATES`]: each side of an
/// `AKA` ("O Farol AKA The Lighthouse"); a lone `s` as a possessive ("Keeper s
/// Rest": "Keeper's Rest"); and, since TMDB writes a sequel's number its own way, the name with
/// its numbers 2 to 10 in the other notation ("Harbour Lights 2": "Harbour Lights
/// II"), without an "Episode N" ("Star Saga Episode VII The Long Night") and without a
/// number that isn't its last word ("Harbour Lights 5 Low Tide"). Each is still
/// matched by [`pick`]'s steps: a candidate is another spelling to look up, never a guess.
pub fn candidates(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |out: &mut Vec<String>, s: String| {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if !s.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&s)) {
            out.push(s);
        }
    };
    let words: Vec<&str> = name.split_whitespace().collect();
    let mut bases: Vec<Vec<&str>> = vec![words.clone()];
    if let Some(at) = words.iter().position(|w| w.eq_ignore_ascii_case("aka"))
        && at > 0
        && at + 1 < words.len()
    {
        // the second is usually the English one, which TMDB's search knows best
        bases.push(words[at + 1..].to_vec());
        bases.push(words[..at].to_vec());
    }
    for base in &bases {
        add(&mut out, base.join(" "));
    }
    for base in &bases {
        // a possessive
        if base.iter().skip(1).any(|w| *w == "s") {
            let mut s = String::new();
            for (i, w) in base.iter().enumerate() {
                if i > 0 && *w == "s" {
                    s.push_str("'s");
                } else {
                    if i > 0 {
                        s.push(' ');
                    }
                    s.push_str(w);
                }
            }
            add(&mut out, s);
        }
        let numbered = base.iter().skip(1).any(|w| numeral(w).is_some());
        // the other notation
        if numbered {
            let other: Vec<String> = base
                .iter()
                .enumerate()
                .map(|(i, w)| match numeral(w).filter(|_| i > 0) {
                    Some(n) if w.parse::<usize>().is_ok() => ROMAN[n - 2].to_string(),
                    Some(n) => n.to_string(),
                    None => (*w).to_string(),
                })
                .collect();
            add(&mut out, other.join(" "));
        }
        // without "Episode N" (the first one's too: "Episode I", "Episode 1")
        let mut no_episode: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < base.len() {
            if base[i].eq_ignore_ascii_case("episode")
                && base.get(i + 1).is_some_and(|w| {
                    numeral(w).is_some() || w.eq_ignore_ascii_case("i") || *w == "1"
                })
            {
                i += 2;
                continue;
            }
            no_episode.push(base[i]);
            i += 1;
        }
        if no_episode.len() < base.len() && no_episode.len() >= 2 {
            add(&mut out, no_episode.join(" "));
        }
        if !numbered {
            continue;
        }
        // without a number in its middle
        let inner: Vec<&str> = base
            .iter()
            .enumerate()
            .filter(|(i, w)| !(*i > 0 && *i + 1 < base.len() && numeral(w).is_some()))
            .map(|(_, w)| *w)
            .collect();
        if inner.len() < base.len() && inner.len() >= 2 {
            add(&mut out, inner.join(" "));
        }
    }
    out.truncate(MAX_CANDIDATES);
    out
}

/// A [`normalise`]d title's sequel number when it ends with one (2 to 10, either
/// notation; never a title's only word), and its words without that number, without a
/// number that words follow ("Harbour Lights 5 Low Tide": a subtitle's) and without the
/// word "episode".
fn core(s: &str) -> (Option<usize>, String) {
    let n = normalise(s);
    let mut words: Vec<&str> = n.split(' ').filter(|w| !w.is_empty()).collect();
    let last = match words.as_slice() {
        [_, .., w] => numeral(w),
        _ => None,
    };
    if last.is_some() {
        words.pop();
    }
    let kept: Vec<&str> = words
        .iter()
        .enumerate()
        .filter(|(i, w)| !(*i > 0 && numeral(w).is_some()) && **w != "episode")
        .map(|(_, w)| *w)
        .collect();
    (last, kept.join(" "))
}

/// Whether a folder's title `alt` names the same work as `name`: the same words as one of
/// the name's [`candidates`] and the same sequel number at the end (in either notation, or
/// none on both sides); a number that words follow doesn't count ("Harbour Lights 5 Low
/// Tide" is "Harbour Lights Low Tide"). A folder named for the series ("Harbour Lights"
/// over "Harbour Lights 3"), for another of its entries, or that only holds the file (a
/// show's, for one of its bonus features; a collection's) names something else, and is
/// never tried for it.
pub fn same_work(name: &str, alt: &str) -> bool {
    let alt = core(alt);
    !alt.1.is_empty() && candidates(name).iter().any(|c| core(c) == alt)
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

/// Whether `r` is far more popular than `than` ([`FAR_AHEAD`]), the popularity of both known.
fn far_ahead(r: &Found, than: &Found) -> bool {
    than.popularity > 0.0 && r.popularity >= FAR_AHEAD * than.popularity
}

/// Whether the result `id` of the year's own search is little known ([`WELL_KNOWN`]): one of
/// its title a year off, which that search leaves out, may be the one meant.
pub fn little_known(results: &[Found], id: i64) -> bool {
    results
        .iter()
        .any(|r| r.id == id && r.popularity < WELL_KNOWN)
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
            let near: Vec<&Found> = titled
                .iter()
                .copied()
                .filter(|r| r.year.is_some_and(|ry| ry.abs_diff(y) == 1))
                .collect();
            if !exact.is_empty() {
                let far: Vec<&Found> = near
                    .into_iter()
                    .filter(|n| exact.iter().all(|e| far_ahead(n, e)))
                    .collect();
                return one(&far).or_else(|| one(&exact));
            }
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
    fn a_name_is_tried_in_the_spellings_tmdb_may_use() {
        assert_eq!(candidates("Paper Boat"), vec!["Paper Boat"]);
        // a sequel's number in the other notation; a number in the middle may go
        assert_eq!(
            candidates("Harbour Lights 2"),
            vec!["Harbour Lights 2", "Harbour Lights II"]
        );
        assert_eq!(candidates("harbour lights iii")[1], "harbour lights 3");
        assert_eq!(
            candidates("Harbour Lights 5 Low Tide"),
            vec![
                "Harbour Lights 5 Low Tide",
                "Harbour Lights V Low Tide",
                "Harbour Lights Low Tide"
            ]
        );
        // "Episode N" goes, the first one's too ("I" is no sequel number)
        assert!(
            candidates("Star Saga Episode VII The Long Night")
                .contains(&"Star Saga The Long Night".to_string())
        );
        assert_eq!(
            candidates("Star Saga Episode I The Quiet Shore"),
            vec![
                "Star Saga Episode I The Quiet Shore",
                "Star Saga The Quiet Shore"
            ]
        );
        assert_eq!(
            candidates("Star Saga Episode 1 The Quiet Shore")[1],
            "Star Saga The Quiet Shore"
        );
        // with a sequel number elsewhere in it too
        assert!(candidates("Star Saga 2 Episode I Dust").contains(&"Star Saga 2 Dust".to_string()));
        // "Episode" with no number after it stays
        assert_eq!(
            candidates("The Last Episode Ever"),
            vec!["The Last Episode Ever"]
        );
        // each side of an AKA, the second first
        assert_eq!(
            candidates("O Farol AKA The Lighthouse"),
            vec!["O Farol AKA The Lighthouse", "The Lighthouse", "O Farol"]
        );
        // a possessive that lost its apostrophe
        assert_eq!(candidates("Keeper s Rest")[1], "Keeper's Rest");
        // a title's own leading number stays; never more than the cap
        assert_eq!(candidates("2 Lanes"), vec!["2 Lanes"]);
        assert!(candidates("A 2 B 3 C 4 AKA D 5 E 6 F 7").len() <= MAX_CANDIDATES);
    }

    #[test]
    fn a_folder_names_the_same_work_or_is_not_tried() {
        assert!(same_work("Harbour Lights 2", "harbour lights ii"));
        assert!(same_work(
            "Harbour Lights 5 Low Tide",
            "harbour lights low tide"
        ));
        assert!(same_work("O Farol AKA The Lighthouse", "the lighthouse"));
        assert!(same_work("Keeper s Rest", "keepers rest"));
        assert!(same_work("fog", "Fog"));
        // a show's folder over one of its bonus features; a collection's over a film
        assert!(!same_work("FOG Bloopers", "Fog"));
        assert!(!same_work("A Recap", "Fog"));
        assert!(!same_work("Paper Boat", "Boat Films"));
        assert!(!same_work("Paper Boat", ""));
        // a sequel's number must be on both sides, the same: a folder named for the series,
        // or for another of its entries, is another work
        assert!(!same_work("Harbour Lights 3", "Harbour Lights"));
        assert!(!same_work("Harbour Lights", "Harbour Lights 3"));
        assert!(!same_work("Harbour Lights 3", "Harbour Lights 2"));
        assert!(same_work("Harbour Lights 3", "Harbour Lights III"));
        assert!(same_work("Harbour Lights III", "harbour lights 3"));
        // a number words follow is a subtitle's: it doesn't count, but the end's does
        assert!(!same_work("Harbour Lights 5 Low Tide", "Harbour Lights 5"));
        assert!(same_work(
            "Star Saga Episode VII The Long Night",
            "Star Saga The Long Night"
        ));
        // a title that is only a number keeps it
        assert!(same_work("9", "9"));
        assert!(!same_work("9", "10"));
    }

    #[test]
    fn a_lost_apostrophe_and_more_accents_fold() {
        assert_eq!(normalise("Keeper s Rest"), normalise("Keeper's Rest"));
        assert_eq!(normalise("The Keepers"), "keepers");
        assert_eq!(normalise("Sābūn"), "sabun");
        assert_eq!(normalise("Łódź Żuraw"), "lodz zuraw");
        let r = [found(1, "Sābūn", Some(2025), 2.0)];
        assert_eq!(pick(&r, "Sabun", Some(2025)), Some(1));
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

    /// A film whose name gives the year before its release, beside an obscure namesake of
    /// that very year: the well-known one, only when it is far ahead and nothing is guessed.
    #[test]
    fn a_namesake_a_year_off_wins_only_when_far_more_popular() {
        let short = found(1, "Ten Lanterns", Some(2019), 0.5);
        let film = found(2, "Ten Lanterns", Some(2020), 5.0);
        let two = [short.clone(), film.clone()];
        assert_eq!(pick(&two, "Ten Lanterns", Some(2019)), Some(2));
        // either way round, and a year after as before
        let two = [film.clone(), short.clone()];
        assert_eq!(pick(&two, "Ten Lanterns", Some(2019)), Some(2));
        let before = found(2, "Ten Lanterns", Some(2018), 5.0);
        assert_eq!(
            pick(&[short.clone(), before.clone()], "Ten Lanterns", Some(2019)),
            Some(2)
        );
        // the year's own stays: the other less than ten times ahead, of another title, two
        // years off, or its own popularity not known
        for other in [
            found(2, "Ten Lanterns", Some(2020), 4.9),
            found(2, "Ten Lanterns Returns", Some(2020), 90.0),
            found(2, "Ten Lanterns", Some(2021), 90.0),
        ] {
            let r = [short.clone(), other];
            assert_eq!(pick(&r, "Ten Lanterns", Some(2019)), Some(1), "{r:?}");
        }
        let unknown = found(1, "Ten Lanterns", Some(2019), 0.0);
        assert_eq!(
            pick(&[unknown, film.clone()], "Ten Lanterns", Some(2019)),
            Some(1)
        );
        // two far ahead and not told apart: neither, the year's own
        let r = [
            short.clone(),
            film.clone(),
            found(3, "Ten Lanterns", Some(2018), 6.0),
        ];
        assert_eq!(pick(&r, "Ten Lanterns", Some(2019)), Some(1));
        // the film's own year: itself
        assert_eq!(
            pick(&[short.clone(), film], "Ten Lanterns", Some(2020)),
            Some(2)
        );
        // which answers of the year's search are looked at again
        assert!(little_known(&[short], 1));
        assert!(!little_known(
            &[found(1, "Ten Lanterns", Some(2019), 10.0)],
            1
        ));
        assert!(!little_known(&[], 1));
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
