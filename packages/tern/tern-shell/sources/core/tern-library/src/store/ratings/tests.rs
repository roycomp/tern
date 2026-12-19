// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Ratings and Explore's lists on scratch files (made-up titles).

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::store::meta::{TitleKind, TitleMeta, TitleRecord};
use crate::store::{Order, PlaceId};
use crate::testutil::{Scratch, no_sqlite};
use std::path::Path;

const DAY: i64 = 24 * 3600;
const NOW: i64 = 1_900_000_000;

fn add(lib: &mut Library, place: PlaceId, rel: &str, seen: i64) -> FileId {
    let id = lib
        .add_file(place, rel.as_bytes(), 1000, 0, seen)
        .expect("add");
    lib.put_recognised(id, &recognise(rel, PlaceKind::Auto))
        .expect("recognised");
    id
}

fn record(tmdb: i64, title: &str) -> TitleRecord {
    TitleRecord {
        tmdb,
        imdb: None,
        title: title.into(),
        original_title: None,
        year: Some(2011),
        date: None,
        overview: None,
        runtime: None,
        genres: Vec::new(),
        certification: None,
        poster: None,
        backdrop: None,
        logo: None,
        cast: Vec::new(),
        directors: Vec::new(),
        writers: Vec::new(),
        collection: None,
    }
}

fn s(value: u8, votes: Option<u32>) -> Option<ScoreRecord> {
    Some(ScoreRecord { value, votes })
}

/// A film (tmdb 501) and a show (701) matched, and a film not matched.
fn library(tag: &str) -> (Scratch, Library, FileId, FileId) {
    let sc = Scratch::new(tag);
    let mut lib = Library::open(&sc.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    let film = add(&mut lib, place, "The Paper Boat (2011).mkv", 1);
    let ep = add(
        &mut lib,
        place,
        "Harbour Lights/Harbour Lights S01E01.mkv",
        2,
    );
    add(&mut lib, place, "Unknown Thing (1999).mkv", 3);
    for t in lib.groups_to_match(NOW, "en-US", 10).expect("tasks") {
        let (kind, tmdb, name) = match t.name.as_str() {
            "The Paper Boat" => (TitleKind::Film, 501, "The Paper Boat"),
            "Harbour Lights" => (TitleKind::Show, 701, "Harbour Lights"),
            _ => continue,
        };
        let id = lib
            .put_title(kind, &record(tmdb, name), "en-US", NOW)
            .expect("title");
        lib.set_matched(t.id, id, NOW).expect("matched");
    }
    (sc, lib, film, ep)
}

#[test]
fn ratings_are_due_kept_read_with_items_and_dropped() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, film, ep) = library("ratings-due");
    assert_eq!(lib.ratings_due(TitleKind::Film, NOW, 10), Ok(vec![501]));
    assert_eq!(lib.ratings_due(TitleKind::Show, NOW, 10), Ok(vec![701]));
    let r = RatingsRecord {
        imdb: s(74, Some(48_210)),
        rt_critics: s(93, None),
        rt_audience: None,
    };
    lib.put_ratings(TitleKind::Film, 501, &r, NOW).expect("put");
    lib.put_ratings(TitleKind::Show, 701, &RatingsRecord::default(), NOW)
        .expect("put none");
    // kept: not due until 6 days on, a title MDBList has nothing for included
    assert_eq!(lib.ratings_due(TitleKind::Film, NOW + DAY, 10), Ok(vec![]));
    assert_eq!(lib.ratings_due(TitleKind::Show, NOW + DAY, 10), Ok(vec![]));
    assert_eq!(
        lib.ratings_due(TitleKind::Film, NOW + 6 * DAY + 1, 10),
        Ok(vec![501])
    );
    assert_eq!(lib.ratings_tally(NOW + DAY), Ok((0, 0, 2)));
    // read with the film's item, the show's episodes and the show's row
    let (item, _) = lib.item(film).expect("read").expect("there");
    assert_eq!(item.title.expect("title").ratings, r);
    let (item, _) = lib.item(ep).expect("read").expect("there");
    assert!(item.title.expect("title").ratings.is_empty());
    lib.put_ratings(
        TitleKind::Show,
        701,
        &RatingsRecord {
            rt_audience: s(61, Some(3)),
            ..RatingsRecord::default()
        },
        NOW,
    )
    .expect("again");
    let shows = lib.show_list(Order::Title, 10).expect("shows");
    let show = shows[0].title.as_ref().expect("matched");
    assert_eq!(show.ratings.rt_audience, s(61, Some(3)));
    assert_eq!(lib.ratings_of(TitleKind::Film, 501), Ok(Some(r)));
    assert_eq!(lib.ratings_of(TitleKind::Film, 9), Ok(None));
    // MDBList's terms: none kept past 7 days
    assert_eq!(lib.drop_old_ratings(NOW + 7 * DAY), Ok(0));
    assert_eq!(lib.drop_old_ratings(NOW + 7 * DAY + 1), Ok(2));
    let (item, _) = lib.item(film).expect("read").expect("there");
    assert!(item.title.expect("title").ratings.is_empty());
}

/// An answer that leaves a source out (or gives it null) keeps the score had; one that gives
/// it replaces it; a score no answer carried for 7 days goes (MDBList's terms).
#[test]
fn an_answer_without_a_source_keeps_its_score() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, _, _) = library("ratings-keep");
    let first = RatingsRecord {
        imdb: s(72, Some(600_000)),
        rt_critics: s(74, Some(250)),
        rt_audience: s(72, Some(25_000)),
    };
    lib.put_ratings(TitleKind::Film, 501, &first, NOW)
        .expect("first");
    // the second answer: IMDb only (Rotten Tomatoes' left out, or null)
    let imdb_only = RatingsRecord {
        imdb: s(73, Some(601_000)),
        ..RatingsRecord::default()
    };
    lib.put_ratings(TitleKind::Film, 501, &imdb_only, NOW + 6 * DAY)
        .expect("second");
    assert_eq!(
        lib.ratings_of(TitleKind::Film, 501),
        Ok(Some(RatingsRecord {
            imdb: s(73, Some(601_000)),
            ..first
        }))
    );
    // kept with the row's new time: not due, not dropped
    assert_eq!(
        lib.ratings_due(TitleKind::Film, NOW + 7 * DAY, 10),
        Ok(vec![])
    );
    assert_eq!(lib.drop_old_ratings(NOW + 8 * DAY), Ok(0));
    // a new critics' score replaces the one kept; the audience's, last given at NOW, still
    // kept 7 days on
    let new_rt = RatingsRecord {
        imdb: s(73, Some(602_000)),
        rt_critics: s(73, Some(260)),
        rt_audience: None,
    };
    lib.put_ratings(TitleKind::Film, 501, &new_rt, NOW + 7 * DAY)
        .expect("third");
    assert_eq!(
        lib.ratings_of(TitleKind::Film, 501),
        Ok(Some(RatingsRecord {
            rt_audience: first.rt_audience,
            ..new_rt
        }))
    );
    // past 7 days since it came, the audience's goes; the critics' (given at 7 days) stays
    lib.put_ratings(TitleKind::Film, 501, &imdb_only, NOW + 7 * DAY + 1)
        .expect("past 7 days");
    let got = lib.ratings_of(TitleKind::Film, 501).expect("read");
    assert_eq!(got.and_then(|r| r.rt_audience), None);
    assert_eq!(got.and_then(|r| r.rt_critics), new_rt.rt_critics);
    // an answer with nothing for the title keeps all it had within 7 days
    let nothing = RatingsRecord::default();
    lib.put_ratings(TitleKind::Film, 501, &nothing, NOW + 8 * DAY)
        .expect("nothing");
    assert_eq!(
        lib.ratings_of(TitleKind::Film, 501),
        Ok(Some(RatingsRecord {
            imdb: imdb_only.imdb,
            rt_critics: new_rt.rt_critics,
            rt_audience: None,
        }))
    );
    // and none past them
    lib.put_ratings(TitleKind::Film, 501, &nothing, NOW + 15 * DAY)
        .expect("nothing again");
    assert_eq!(lib.ratings_of(TitleKind::Film, 501), Ok(Some(nothing)));
}

#[test]
fn explore_lists_are_kept_with_their_library_film_and_pictures_apart() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, film, _) = library("explore-kept");
    let pic = |p: &str, size: &'static str| {
        Some(PictureRef {
            path: p.into(),
            size,
        })
    };
    let items = [
        ExploreRecord {
            tmdb: 910_001,
            title: "Glass Harbour".into(),
            year: Some(2026),
            overview: Some("A lighthouse keeper's last winter.".into()),
            poster: pic("/gh.jpg", "w342"),
            backdrop: pic("/ghb.jpg", "original"),
        },
        ExploreRecord {
            tmdb: 501,
            title: "The Paper Boat".into(),
            year: Some(2011),
            ..ExploreRecord::default()
        },
    ];
    assert_eq!(lib.explore_list("popular"), Ok(None));
    lib.put_explore(TitleKind::Film, "popular", "en-US", None, NOW, &items)
        .expect("put");
    lib.put_ratings(
        TitleKind::Film,
        910_001,
        &RatingsRecord {
            imdb: s(81, Some(900)),
            ..RatingsRecord::default()
        },
        NOW,
    )
    .expect("ratings");
    let kept = lib.explore_list("popular").expect("read").expect("there");
    assert_eq!(
        (kept.fetched, kept.language.as_str(), kept.by),
        (NOW, "en-US", None)
    );
    let got: Vec<_> = kept
        .items
        .iter()
        .map(|i| (i.rank, i.tmdb, i.title.as_str(), i.in_library))
        .collect();
    assert_eq!(
        got,
        [
            (1, 910_001, "Glass Harbour", None),
            (2, 501, "The Paper Boat", Some(InLibrary::Film(film)))
        ]
    );
    assert_eq!(kept.kind, TitleKind::Film);
    assert_eq!(kept.items[0].ratings.imdb, s(81, Some(900)));
    assert!(kept.items[0].poster.is_some() && kept.items[1].poster.is_none());
    // its pictures aren't any title's: fetched only when asked
    assert!(lib.pictures_to_fetch(NOW, 10).expect("due").is_empty());
    // known for another list in the same language, not in another
    let known = lib
        .explore_known(TitleKind::Film, 910_001, "en-US")
        .expect("known")
        .expect("there");
    assert_eq!(known, items[0]);
    assert_eq!(
        lib.explore_known(TitleKind::Film, 910_001, "de-DE"),
        Ok(None)
    );
    // replaced whole, a score's list apart
    lib.put_explore(
        TitleKind::Film,
        "popular",
        "en-US",
        None,
        NOW + 10,
        &items[1..],
    )
    .expect("again");
    assert_eq!(
        lib.explore_list("popular")
            .expect("read")
            .expect("there")
            .items
            .len(),
        1
    );
    lib.put_explore(
        TitleKind::Film,
        "top/week/imdb",
        "en-US",
        Some("imdb"),
        NOW,
        &items,
    )
    .expect("top");
    let top = lib
        .explore_list("top/week/imdb")
        .expect("read")
        .expect("there");
    assert_eq!(top.by.as_deref(), Some("imdb"));
    // a backdrop moved to another size: the list follows it
    let b = top.items[0].backdrop.expect("a backdrop");
    let (moved, _) = lib.resize_picture(b, "w1280").expect("resize");
    let after = lib
        .explore_list("top/week/imdb")
        .expect("read")
        .expect("there");
    assert_eq!(after.items[0].backdrop, moved.or(Some(b)));
    // dropped with ratings past 7 days
    lib.drop_old_ratings(NOW + 7 * DAY + 11).expect("drop");
    assert_eq!(lib.explore_list("popular"), Ok(None));
    assert_eq!(lib.film_of_tmdb(501), Ok(Some(film)));
    assert_eq!(lib.film_of_tmdb(910_001), Ok(None));
}

/// A list of shows kept as the films': its kind, its shows' ratings (a film's of the same TMDB
/// id not taken), the library's show linked by its group, known for another list of shows
/// only.
#[test]
fn explore_lists_of_shows_are_kept_by_their_kind() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, _, ep) = library("explore-shows");
    let (stored, _) = lib.item(ep).expect("read").expect("there");
    let (group, _) = stored.group.expect("its show's group");
    let items = [
        ExploreRecord {
            tmdb: 920_001,
            title: "Tidewater Station".into(),
            year: Some(2026),
            poster: Some(PictureRef {
                path: "/ts.jpg".into(),
                size: "w342",
            }),
            ..ExploreRecord::default()
        },
        ExploreRecord {
            tmdb: 701,
            title: "Harbour Lights".into(),
            year: Some(2011),
            ..ExploreRecord::default()
        },
        // a film's TMDB id: not the film
        ExploreRecord {
            tmdb: 501,
            title: "A Show Numbered as the Film".into(),
            ..ExploreRecord::default()
        },
    ];
    let key = crate::explore::List::Popular(TitleKind::Show).key();
    lib.put_explore(TitleKind::Show, &key, "en-US", None, NOW, &items)
        .expect("put");
    let rated = |v| RatingsRecord {
        imdb: s(v, Some(900)),
        ..RatingsRecord::default()
    };
    lib.put_ratings(TitleKind::Show, 920_001, &rated(80), NOW)
        .expect("ratings");
    lib.put_ratings(TitleKind::Film, 920_001, &rated(30), NOW)
        .expect("a film's");
    let kept = lib.explore_list(&key).expect("read").expect("there");
    assert_eq!(kept.kind, TitleKind::Show);
    let got: Vec<_> = kept
        .items
        .iter()
        .map(|i| (i.tmdb, i.in_library, i.ratings.imdb.map(|s| s.value)))
        .collect();
    assert_eq!(
        got,
        [
            (920_001, None, Some(80)),
            (701, Some(InLibrary::Show(group)), None),
            (501, None, None)
        ]
    );
    assert_eq!(lib.show_of_tmdb(701), Ok(Some(group)));
    assert_eq!(lib.show_of_tmdb(501), Ok(None));
    // known for a list of shows, not for the films'
    assert!(
        lib.explore_known(TitleKind::Show, 920_001, "en-US")
            .expect("known")
            .is_some()
    );
    assert_eq!(
        lib.explore_known(TitleKind::Film, 920_001, "en-US"),
        Ok(None)
    );
    // the films' list of the same name apart
    assert_eq!(lib.explore_list("popular"), Ok(None));
    // the show's episode gone: no longer the library's
    lib.set_missing(ep, NOW).expect("missing");
    assert_eq!(lib.show_of_tmdb(701), Ok(None));
}

#[test]
fn mdblist_s_requests_are_counted_by_day() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, _, _) = library("mdblist-count");
    let day = NOW / DAY;
    assert_eq!(lib.mdblist_used(day), Ok(0));
    lib.mdblist_count(day).expect("count");
    lib.mdblist_count(day).expect("count");
    assert_eq!(lib.mdblist_used(day), Ok(2));
    assert_eq!(lib.mdblist_used(day + 1), Ok(0), "a new day starts at 0");
    lib.mdblist_count(day + 1).expect("count");
    assert_eq!(lib.mdblist_used(day + 1), Ok(1));
}

/// Made-up films and shows for "Top of the year" and the order by rating, at [`NOW`]
/// (2030-03-17): the name in a file, its TMDB id and kind, its date, year and ratings.
type Rated = (
    &'static str,
    i64,
    TitleKind,
    Option<&'static str>,
    u16,
    RatingsRecord,
);

fn imdb(value: u8, votes: Option<u32>) -> RatingsRecord {
    RatingsRecord {
        imdb: s(value, votes),
        ..RatingsRecord::default()
    }
}

fn rated_library(tag: &str) -> (Scratch, Library, Vec<FileId>) {
    let sc = Scratch::new(tag);
    let mut lib = Library::open(&sc.0).expect("open");
    let place = lib.place(Path::new("/m")).expect("place");
    let names = [
        "Alder Run (2029) part1.mkv",
        "Alder Run (2029) part2.mkv",
        "Birch Hollow (2029).mkv",
        "Cedar Line (2029).mkv",
        "Dune Path (2030).mkv",
        "Elm Quay (2030).mkv",
        "Fir Gate (2029).mkv",
        "Gorse Bank (2030).mkv",
        "Hazel Moor (2029).mkv",
        "Ivy Lane (2029).mkv",
        "Juniper Sound/Juniper Sound S01E01.mkv",
        "Kestrel Point/Kestrel Point S01E01.mkv",
        "Linden Wharf/Linden Wharf S01E01.mkv",
        "Moss Harbour/Moss Harbour S01E01.mkv",
    ];
    let files = names
        .iter()
        .enumerate()
        .map(|(i, n)| add(&mut lib, place, n, i as i64))
        .collect();
    let rt_only = RatingsRecord {
        rt_critics: s(88, Some(40)),
        ..RatingsRecord::default()
    };
    let titles: [Rated; 12] = [
        (
            "Alder Run",
            601,
            TitleKind::Film,
            Some("2029-09-01"),
            2029,
            imdb(81, Some(1200)),
        ),
        (
            "Birch Hollow",
            602,
            TitleKind::Film,
            Some("2029-03-20"),
            2029,
            imdb(81, Some(5000)),
        ),
        // a day before the 12 months
        (
            "Cedar Line",
            603,
            TitleKind::Film,
            Some("2029-03-16"),
            2029,
            imdb(70, Some(100)),
        ),
        // no IMDb score: no rank
        (
            "Dune Path",
            604,
            TitleKind::Film,
            Some("2030-01-10"),
            2030,
            rt_only,
        ),
        // a year only, this year's
        ("Elm Quay", 605, TitleKind::Film, None, 2030, imdb(60, None)),
        (
            "Fir Gate",
            606,
            TitleKind::Film,
            Some("2029-12-01"),
            2029,
            imdb(81, Some(1200)),
        ),
        // not out yet
        (
            "Gorse Bank",
            607,
            TitleKind::Film,
            Some("2030-04-01"),
            2030,
            imdb(90, Some(300)),
        ),
        // the first day of the 12 months
        (
            "Ivy Lane",
            609,
            TitleKind::Film,
            Some("2029-03-17"),
            2029,
            imdb(50, Some(10)),
        ),
        (
            "Juniper Sound",
            711,
            TitleKind::Show,
            Some("2029-10-01"),
            2029,
            imdb(77, Some(900)),
        ),
        (
            "Kestrel Point",
            712,
            TitleKind::Show,
            Some("2028-05-01"),
            2028,
            imdb(95, Some(80)),
        ),
        (
            "Linden Wharf",
            713,
            TitleKind::Show,
            Some("2030-02-01"),
            2030,
            rt_only,
        ),
        // Hazel Moor and Moss Harbour stay unmatched
        ("", 0, TitleKind::Film, None, 0, RatingsRecord::default()),
    ];
    for t in lib.groups_to_match(NOW, "en-US", 50).expect("tasks") {
        let Some((name, tmdb, kind, date, year, _)) = titles.iter().find(|r| r.0 == t.name) else {
            continue;
        };
        let rec = TitleRecord {
            date: date.map(str::to_string),
            year: Some(*year),
            ..record(*tmdb, name)
        };
        let id = lib.put_title(*kind, &rec, "en-US", NOW).expect("title");
        lib.set_matched(t.id, id, NOW).expect("matched");
    }
    assert_eq!(lib.ratings_kept(TitleKind::Film), Ok(false));
    for (name, tmdb, kind, _, _, r) in &titles {
        if !name.is_empty() {
            lib.put_ratings(*kind, *tmdb, r, NOW).expect("ratings");
        }
    }
    (sc, lib, files)
}

fn names_of(items: &[crate::store::Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| match &i.title {
            Some(t) => t.title.clone(),
            None => format!("({})", i.path.display()),
        })
        .collect()
}

#[test]
fn the_year_s_best_are_the_matched_with_a_score_out_in_the_last_12_months() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, files) = rated_library("top-of-year");
    assert_eq!(lib.ratings_kept(TitleKind::Film), Ok(true));
    assert_eq!(lib.ratings_kept(TitleKind::Show), Ok(true));
    let top = lib.top_films(NOW, 20).expect("films");
    // the best first; among equals more votes first, then by title; one item a film, its
    // first part
    assert_eq!(
        names_of(&top),
        [
            "Birch Hollow",
            "Alder Run",
            "Fir Gate",
            "Elm Quay",
            "Ivy Lane"
        ]
    );
    assert_eq!(top[1].file, files[0]);
    assert_eq!(
        names_of(&lib.top_films(NOW, 2).expect("two")),
        ["Birch Hollow", "Alder Run"]
    );
    let shows: Vec<_> = lib
        .top_shows(NOW, 20)
        .expect("shows")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(shows, ["Juniper Sound"]);
    // a year on, the window has moved past them all
    assert!(
        lib.top_films(NOW + 400 * DAY, 20)
            .expect("later")
            .is_empty()
    );
}

/// "Top rated" by window and score: the year's as the 12 months' (365 days back here), all
/// time with no date limit (a title not out yet too), a shorter window empty here, another
/// score another order; a year only counts in the year's window alone.
#[test]
fn top_rated_is_by_the_window_and_the_setting_s_score() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, files) = rated_library("top-rated");
    let films =
        |lib: &mut Library, w, by| names_of(&lib.top_rated_films(NOW, w, by, 20).expect("films"));
    let shows = |lib: &mut Library, w, by| -> Vec<String> {
        lib.top_rated_shows(NOW, w, by, 20)
            .expect("shows")
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    let year = films(&mut lib, Window::Year, RatingSource::Imdb);
    assert_eq!(
        year,
        [
            "Birch Hollow",
            "Alder Run",
            "Fir Gate",
            "Elm Quay",
            "Ivy Lane"
        ]
    );
    assert_eq!(
        year,
        names_of(&lib.top_films(NOW, 20).expect("the 12 months'"))
    );
    assert_eq!(
        films(&mut lib, Window::AllTime, RatingSource::Imdb),
        [
            "Gorse Bank",
            "Birch Hollow",
            "Alder Run",
            "Fir Gate",
            "Cedar Line",
            "Elm Quay",
            "Ivy Lane"
        ]
    );
    let top = lib
        .top_rated_films(NOW, Window::AllTime, RatingSource::Imdb, 3)
        .expect("three");
    assert_eq!(top.len(), 3);
    assert_eq!(top[2].file, files[0], "one item a film: its first part");
    assert!(films(&mut lib, Window::Month, RatingSource::Imdb).is_empty());
    assert!(films(&mut lib, Window::Week, RatingSource::Imdb).is_empty());
    assert_eq!(
        films(&mut lib, Window::AllTime, RatingSource::RtCritics),
        ["Dune Path"]
    );
    assert!(films(&mut lib, Window::AllTime, RatingSource::RtAudience).is_empty());
    assert_eq!(
        shows(&mut lib, Window::AllTime, RatingSource::Imdb),
        ["Kestrel Point", "Juniper Sound"]
    );
    assert_eq!(
        shows(&mut lib, Window::Year, RatingSource::Imdb),
        ["Juniper Sound"]
    );
    assert_eq!(
        shows(&mut lib, Window::AllTime, RatingSource::RtCritics),
        ["Linden Wharf"]
    );
    // a week on from Gorse Bank's day: in the week's window, and the month's
    let later = NOW + 20 * DAY;
    let week = lib
        .top_rated_films(later, Window::Week, RatingSource::Imdb, 20)
        .expect("week");
    assert_eq!(names_of(&week), ["Gorse Bank"]);
    let month = lib
        .top_rated_films(later, Window::Month, RatingSource::Imdb, 20)
        .expect("month");
    assert_eq!(
        names_of(&month),
        ["Gorse Bank"],
        "Elm Quay's year only: not a month's"
    );
}

#[test]
fn the_list_by_rating_puts_those_without_a_score_last_by_title() {
    if no_sqlite() {
        return;
    }
    let (_s, mut lib, _) = rated_library("by-rating");
    let films = lib
        .list(crate::store::Kind::Films, Order::Rating, 50)
        .expect("films");
    let names: Vec<String> = films
        .iter()
        .map(|i| match (&i.title, &i.what) {
            (Some(t), _) => t.title.clone(),
            (None, crate::recognise::Recognised::Film(f)) => f.title.clone(),
            (None, other) => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        names,
        [
            "Gorse Bank",
            "Birch Hollow",
            "Alder Run",
            "Alder Run",
            "Fir Gate",
            "Cedar Line",
            "Elm Quay",
            "Ivy Lane",
            "Dune Path",
            "Hazel Moor",
        ]
    );
    let shows: Vec<_> = lib
        .show_list(Order::Rating, 50)
        .expect("shows")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        shows,
        [
            "Kestrel Point",
            "Juniper Sound",
            "Linden Wharf",
            "Moss Harbour"
        ]
    );
}

#[test]
fn the_past_year_runs_from_the_same_day_a_year_before() {
    let past = PastYear::at(NOW);
    assert_eq!(
        (past.since.as_str(), past.until.as_str(), past.year),
        ("2029-03-17", "2030-03-17", 2030)
    );
    // 29 February: the same day a year before doesn't exist, and compares as text all the
    // same (from 1 March)
    let feb29 = PastYear::at(1_961_625_600 + 3600);
    assert_eq!(
        (feb29.since.as_str(), feb29.until.as_str()),
        ("2031-02-29", "2032-02-29")
    );
    let title = |date: Option<&str>, year| TitleMeta {
        id: 1,
        kind: TitleKind::Film,
        tmdb: 1,
        imdb: None,
        title: "Made Up".into(),
        original_title: None,
        year: Some(year),
        date: date.map(str::to_string),
        overview: None,
        runtime: None,
        genres: Vec::new(),
        certification: None,
        poster: None,
        backdrop: None,
        logo: None,
        cast: Vec::new(),
        directors: Vec::new(),
        writers: Vec::new(),
        ratings: RatingsRecord::default(),
    };
    assert!(feb29.holds(&title(Some("2031-03-01"), 2031)));
    assert!(!feb29.holds(&title(Some("2031-02-28"), 2031)));
    assert!(feb29.holds(&title(None, 2032)));
    assert!(!feb29.holds(&title(None, 2031)));
}
