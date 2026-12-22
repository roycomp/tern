// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Which of the provider's subtitles to take for a film, the best first (ADR-0021, point 7).
//!
//! **Left out:** another language or title than asked for, machine translations, those in
//! several files, the wrong kind (forced or full), and those made for another cut of the film
//! (its names say so) unless the fingerprint matches.
//!
//! **The order**, each only where the ones before are equal: made by a person (one translated
//! by a newer program only after all of those); the fingerprint; the release ([`Alike`]); the
//! frame rate (the film's, unknown, another); not for the hearing impaired; from a trusted
//! uploader; the downloads; the file's number, so that the order is the same each time.

use std::cmp::Reverse;

use super::api::{Entry, Title};
use super::release::{Alike, Release, named};

/// What the ranking knows of the film.
#[derive(Clone, Debug, PartialEq)]
pub struct Film<'a> {
    pub title: &'a Title,
    /// The provider's codes of the language.
    pub languages: &'a [&'a str],
    pub forced: bool,
    /// Frames a second, when known.
    pub fps: Option<f64>,
    /// What its file's and folder's names say.
    pub release: Release,
}

/// A subtitle that may fit.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub entry: Entry,
    pub alike: Alike,
}

/// Frame rates this close are one (23.976 as 23.98; never 23.976 and 24).
const SAME_FPS: f64 = 0.012;

/// Whether the subtitle's names say it holds forced lines only.
fn says_forced(e: &Entry) -> bool {
    [&e.release, &e.file_name].iter().any(|n| {
        n.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.eq_ignore_ascii_case("forced"))
    })
}

/// Whether what the subtitle says it is for is what was asked for; what it doesn't say, passes.
fn same_title(title: &Title, e: &Entry) -> bool {
    let is = |said: Option<u32>, wanted: u32| said.is_none_or(|s| s == wanted);
    match title {
        Title::Film { tmdb } => is(e.tmdb, *tmdb),
        Title::Episode {
            show_tmdb,
            season,
            episode,
        } => {
            is(e.show_tmdb, *show_tmdb)
                && is(e.season, u32::from(*season))
                && is(e.episode, u32::from(*episode))
        }
        Title::EpisodeNamed {
            season, episode, ..
        } => is(e.season, u32::from(*season)) && is(e.episode, u32::from(*episode)),
        Title::FilmNamed { .. } => true,
        // only the fingerprint says it is this film's
        Title::Unknown => e.hash_match,
    }
}

/// How alike the film's release and the subtitle's are: the best of those it names; another cut
/// only when none of them fits better.
fn alike(film: &Release, e: &Entry) -> Alike {
    let mut releases = named(&e.release);
    if !e.file_name.is_empty() {
        releases.push(Release::read(&e.file_name));
    }
    releases
        .iter()
        // a name that says nothing doesn't speak for the usual cut against one that names another
        .filter(|r| !r.is_empty())
        .map(|r| film.alike(r))
        .max()
        .unwrap_or(Alike::Unknown)
}

/// Those of `entries` that may fit `film`, the best first, each file once.
pub fn ranked(film: &Film<'_>, entries: Vec<Entry>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for e in entries {
        let fits = film.languages.contains(&e.language.as_str())
            && !e.machine
            && e.discs <= 1
            && (e.forced || says_forced(&e)) == film.forced
            && same_title(film.title, &e)
            && !out.iter().any(|c| c.entry.file == e.file);
        if !fits {
            continue;
        }
        let alike = alike(&film.release, &e);
        if alike == Alike::OtherCut && !e.hash_match {
            continue;
        }
        out.push(Candidate { entry: e, alike });
    }
    let rate = |e: &Entry| match (film.fps, e.fps) {
        (Some(a), Some(b)) if (a - b).abs() <= SAME_FPS => 2,
        (Some(_), Some(_)) => 0,
        (None, _) | (_, None) => 1,
    };
    out.sort_by_key(|c| {
        let e = &c.entry;
        Reverse((
            !e.ai,
            e.hash_match,
            c.alike,
            rate(e),
            !e.hearing_impaired,
            e.trusted,
            e.downloads,
            Reverse(e.file),
        ))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: Title = Title::Film { tmdb: 77 };

    fn film(name: &str) -> Film<'static> {
        Film {
            title: &FILM,
            languages: &["en"],
            forced: false,
            fps: Some(24000.0 / 1001.0),
            release: Release::read(name),
        }
    }

    fn sub(file: u64, release: &str) -> Entry {
        Entry {
            file,
            language: "en".into(),
            release: release.into(),
            discs: 1,
            ..Entry::default()
        }
    }

    fn order(f: &Film<'_>, entries: Vec<Entry>) -> Vec<u64> {
        ranked(f, entries).iter().map(|c| c.entry.file).collect()
    }

    const NAME: &str = "Paper.Boat.2020.1080p.BluRay.x264-GRP.mkv";

    #[test]
    fn each_signal_in_its_order() {
        let e = |file, release: &str, change: fn(&mut Entry)| {
            let mut e = sub(file, release);
            change(&mut e);
            e
        };
        // the best first; each beats the next though the next has all the weaker signals
        let best_first = vec![
            e(1, "", |e| e.hash_match = true),
            e(2, "Paper.Boat.2020.720p.BluRay-GRP", |_| {}),
            e(3, "Paper.Boat.2020.720p.BluRay-OTHER", |_| {}),
            e(4, "Paper.Boat.2020.WEB-DL-GRP", |e| e.fps = Some(23.98)),
            e(5, "", |_| {}),
            e(6, "", |e| {
                e.hearing_impaired = true;
                e.trusted = true;
                e.downloads = 1_000_000;
            }),
            e(7, "", |e| {
                e.fps = Some(25.0);
                e.trusted = true;
                e.downloads = 1_000_000;
            }),
            e(8, "Paper.Boat.2020.720p.BluRay-GRP", |e| {
                e.ai = true;
                e.hash_match = true;
            }),
        ];
        let mut shuffled = best_first;
        shuffled.reverse();
        shuffled.swap(1, 5);
        assert_eq!(order(&film(NAME), shuffled), [1, 2, 3, 4, 5, 6, 7, 8]);
        // trusted, then downloads, then the older file
        let mut a = vec![sub(3, ""), sub(2, ""), sub(1, ""), sub(4, ""), sub(4, "")];
        a[0].trusted = true;
        a[1].downloads = 9;
        assert_eq!(order(&film(NAME), a), [3, 2, 1, 4]);
    }

    #[test]
    fn what_is_left_out() {
        let with = |change: fn(&mut Entry)| {
            let mut e = sub(1, "");
            change(&mut e);
            order(&film(NAME), vec![e]).len()
        };
        assert_eq!(with(|_| {}), 1);
        assert_eq!(with(|e| e.language = "fr".into()), 0);
        assert_eq!(with(|e| e.machine = true), 0);
        assert_eq!(with(|e| e.discs = 2), 0);
        assert_eq!(with(|e| e.forced = true), 0);
        assert_eq!(with(|e| e.file_name = "paper.boat.FORCED.srt".into()), 0);
        assert_eq!(with(|e| e.release = "The.Unforced.Error".into()), 1);
        assert_eq!(with(|e| e.tmdb = Some(78)), 0);
        assert_eq!(with(|e| e.tmdb = Some(77)), 1);
        assert_eq!(
            with(|e| e.release = "Paper.Boat.2020.EXTENDED.BluRay".into()),
            0
        );
        assert_eq!(
            with(|e| {
                e.release = "Paper.Boat.2020.EXTENDED.BluRay".into();
                e.hash_match = true;
            }),
            1,
            "the fingerprint knows better than a name"
        );
        // made for both cuts
        assert_eq!(
            with(|e| e.release = "Paper.Boat.2020.EXTENDED.BluRay\nPaper.Boat.2020.BluRay".into()),
            1
        );
        let mut forced = film(NAME);
        forced.forced = true;
        let mut e = sub(2, "");
        e.forced = true;
        assert_eq!(order(&forced, vec![sub(1, ""), e]), [2]);
    }

    #[test]
    fn an_episode_is_the_one_asked_for() {
        let title = Title::Episode {
            show_tmdb: 5,
            season: 1,
            episode: 2,
        };
        let f = Film {
            title: &title,
            ..film("Show.S01E02.720p.HDTV.x264-GRP.mkv")
        };
        let of = |file, show, season, episode| Entry {
            show_tmdb: show,
            season,
            episode,
            ..sub(file, "")
        };
        let all = vec![
            of(1, Some(5), Some(1), Some(2)),
            of(2, None, None, None),
            of(3, Some(5), Some(1), Some(3)),
            of(4, Some(5), Some(2), Some(2)),
            of(5, Some(6), Some(1), Some(2)),
        ];
        assert_eq!(order(&f, all), [1, 2]);
    }

    #[test]
    fn an_unknown_file_only_by_its_fingerprint() {
        let f = Film {
            title: &Title::Unknown,
            ..film("holiday.mkv")
        };
        let mut e = sub(2, "");
        e.hash_match = true;
        assert_eq!(order(&f, vec![sub(1, ""), e]), [2]);
    }

    #[test]
    fn frame_rates_that_are_one() {
        let mut f = film("x.mkv");
        let rates = |f: &Film<'_>| {
            let at = |file, fps| Entry {
                fps: Some(fps),
                ..sub(file, "")
            };
            order(f, vec![at(1, 25.0), at(2, 24.0), at(3, 23.976)])
        };
        assert_eq!(rates(&f)[0], 3);
        f.fps = Some(24.0);
        assert_eq!(rates(&f)[0], 2);
        f.fps = None;
        assert_eq!(rates(&f), [1, 2, 3]);
    }
}
