// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Which episode follows, on scratch files (a made-up show), and what is kept of IntroDB's
//! data.

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::store::meta::{EpisodeRecord, SeasonRecord, TitleKind, TitleRecord};
use crate::store::{FileId, Order};
use crate::testutil::{Scratch, no_sqlite};
use std::path::Path;

const NOW: i64 = 1_900_000_000;

/// The show's files (`names`: what comes after its name), in one group.
fn show(tag: &str, names: &[&str]) -> (Scratch, Library) {
    let sc = Scratch::new(tag);
    let mut lib = Library::open(&sc.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    lib.set_place_kind(place, PlaceKind::Shows).expect("set");
    for (n, name) in (1..).zip(names) {
        let rel = format!("Harbour Lights/Harbour Lights {name}.mkv");
        let id = lib
            .add_file(place, rel.as_bytes(), 1000, n, n)
            .expect("add");
        lib.put_recognised(id, &recognise(&rel, PlaceKind::Shows))
            .expect("recognised");
    }
    (sc, lib)
}

/// The show matched, TMDB's lists of its seasons being `seasons`: each a number and its
/// episodes'.
fn matched(lib: &mut Library, imdb: Option<&str>, seasons: &[(u16, &[u16])]) {
    let title = TitleRecord {
        tmdb: 701,
        imdb: imdb.map(Into::into),
        title: "Harbour Lights".into(),
        ..TitleRecord::default()
    };
    let t = lib
        .put_title(TitleKind::Show, &title, "en-US", NOW)
        .expect("title");
    let g = lib.show_list(Order::Title, 10).expect("shows")[0].group;
    lib.set_matched(g, t, NOW).expect("matched");
    for (number, episodes) in seasons {
        let record = SeasonRecord {
            number: *number,
            episodes: episodes
                .iter()
                .map(|n| EpisodeRecord {
                    number: *n,
                    ..EpisodeRecord::default()
                })
                .collect(),
            ..SeasonRecord::default()
        };
        lib.put_season(t, &record, "en-US", NOW).expect("season");
    }
}

/// What follows each file, by what comes after the show's name: `S01E01: S01E02`.
fn all_following(lib: &mut Library) -> Vec<String> {
    let name = |i: &Item| {
        let stem = i.path.file_stem().map(|n| n.to_string_lossy().into_owned());
        let stem = stem.unwrap_or_default();
        stem.trim_start_matches("Harbour Lights ").to_string()
    };
    let mut out = Vec::new();
    let mut id = 1;
    while let Ok(Some((item, _))) = lib.item(FileId(id)) {
        let next = lib.following(&item).expect("asked");
        out.push(format!(
            "{}: {}",
            name(&item),
            next.as_ref().map_or("-".into(), name)
        ));
        id += 1;
    }
    out
}

/// A show's files, TMDB's lists of its seasons, and what follows each file.
type Case<'a> = (
    &'a str,
    &'a [&'a str],
    &'a [(u16, &'a [u16])],
    &'a [&'a str],
);

#[test]
fn the_next_number_or_the_next_season_s_first() {
    if no_sqlite() {
        return;
    }
    let table: [Case; 10] = [
        (
            "in order, without TMDB's lists",
            &["S01E01", "S01E02", "S02E01"],
            &[],
            &["S01E01: S01E02", "S01E02: S02E01", "S02E01: -"],
        ),
        (
            "the season's last is TMDB's",
            &["S01E01", "S01E02", "S02E01"],
            &[(1, &[1, 2, 3]), (2, &[1, 2])],
            &["S01E01: S01E02", "S01E02: -", "S02E01: -"],
        ),
        (
            "and with all of it there, on to the next season",
            &["S01E01", "S01E02", "S02E01"],
            &[(1, &[0, 1, 2]), (2, &[0, 1, 2])],
            &["S01E01: S01E02", "S01E02: S02E01", "S02E01: -"],
        ),
        (
            "never over a gap: in a season, before the next's first, a season missing",
            &["S01E01", "S01E03", "S02E02", "S04E01"],
            &[],
            &["S01E01: -", "S01E03: -", "S02E02: -", "S04E01: -"],
        ),
        (
            "a second file of the same episode is skipped",
            &["S01E01 1080p", "S01E01 2160p", "S01E02"],
            &[],
            &["S01E01 1080p: S01E02", "S01E01 2160p: S01E02", "S01E02: -"],
        ),
        (
            "a file of several counts from its last, and is found by its first",
            &["S01E01E02", "S01E03E04", "S01E05"],
            &[(1, &[1, 2, 3, 4, 5])],
            &["S01E01E02: S01E03E04", "S01E03E04: S01E05", "S01E05: -"],
        ),
        (
            "one that starts with the number before one that holds it",
            &["S01E01", "S01E01E02", "S01E02"],
            &[],
            &["S01E01: S01E02", "S01E01E02: -", "S01E02: -"],
        ),
        (
            "none for specials, nor on from them",
            &["S00E01", "S00E02", "S01E01"],
            &[],
            &["S00E01: -", "S00E02: -", "S01E01: -"],
        ),
        (
            "a season whose numbers go on from the last's",
            &["S01E02", "S02E03", "S02E04"],
            &[(1, &[1, 2]), (2, &[3, 4])],
            &["S01E02: S02E03", "S02E03: S02E04", "S02E04: -"],
        ),
        (
            "numbers past TMDB's list are no season's end",
            &["S01E02", "S01E09", "S02E01"],
            &[(1, &[1, 2])],
            &["S01E02: -", "S01E09: S02E01", "S02E01: -"],
        ),
    ];
    for (n, (why, files, seasons, follows)) in table.into_iter().enumerate() {
        let (_s, mut lib) = show(&format!("following-{n}"), files);
        if !seasons.is_empty() {
            matched(&mut lib, None, seasons);
        }
        assert_eq!(all_following(&mut lib), follows, "{why}");
    }
}

/// A film, a file gone missing, and a show known by its dates.
#[test]
fn nothing_follows_what_is_no_numbered_episode() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib) = show(
        "following-none",
        &["2015-03-02", "2015-03-09", "S01E01", "S01E02"],
    );
    assert_eq!(
        all_following(&mut lib),
        [
            "2015-03-02: -",
            "2015-03-09: -",
            "S01E01: S01E02",
            "S01E02: -"
        ]
    );
    // missing now: not on the box
    lib.set_missing(FileId(4), NOW).expect("missing");
    assert_eq!(all_following(&mut lib)[2], "S01E01: -");
    let place = lib.place(Path::new("/films")).expect("place");
    let rel = "The Paper Boat (2011).mkv";
    let film = lib
        .add_file(place, rel.as_bytes(), 1, 1, 1)
        .expect("a film");
    lib.put_recognised(film, &recognise(rel, PlaceKind::Films))
        .expect("recognised");
    let (film, _) = lib.item(film).expect("read").expect("there");
    assert_eq!(lib.following(&film), Ok(None));
}

#[test]
fn a_show_s_imdb_id_and_where_the_data_stands() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib) = show("introdb-state", &["S01E01"]);
    assert_eq!(lib.has_show_ids(), Ok(false));
    matched(&mut lib, None, &[]);
    assert_eq!(lib.has_show_ids(), Ok(false));
    matched(&mut lib, Some("tt0000001"), &[]);
    assert_eq!(lib.has_show_ids(), Ok(true));

    assert_eq!(lib.introdb(), Ok(Standing::default()));
    let standing = Standing {
        fetched: Some(NOW),
        bytes: 1234,
        sorted: true,
        failed: None,
    };
    lib.set_introdb(&standing).expect("kept");
    assert_eq!(lib.introdb(), Ok(standing));
    let failed = Standing {
        failed: Some(NOW + 5),
        ..standing
    };
    lib.set_introdb(&failed).expect("kept");
    assert_eq!(lib.introdb(), Ok(failed));
}
