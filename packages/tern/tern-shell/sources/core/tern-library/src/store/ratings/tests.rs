// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Ratings and Explore's lists on scratch files (made-up titles).

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::store::meta::{TitleKind, TitleRecord};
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
    lib.put_explore("popular", "en-US", None, NOW, &items)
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
            (2, 501, "The Paper Boat", Some(film))
        ]
    );
    assert_eq!(kept.items[0].ratings.imdb, s(81, Some(900)));
    assert!(kept.items[0].poster.is_some() && kept.items[1].poster.is_none());
    // its pictures aren't any title's: fetched only when asked
    assert!(lib.pictures_to_fetch(NOW, 10).expect("due").is_empty());
    // known for another list in the same language, not in another
    let known = lib
        .explore_known(910_001, "en-US")
        .expect("known")
        .expect("there");
    assert_eq!(known, items[0]);
    assert_eq!(lib.explore_known(910_001, "de-DE"), Ok(None));
    // replaced whole, a score's list apart
    lib.put_explore("popular", "en-US", None, NOW + 10, &items[1..])
        .expect("again");
    assert_eq!(
        lib.explore_list("popular")
            .expect("read")
            .expect("there")
            .items
            .len(),
        1
    );
    lib.put_explore("top/week/imdb", "en-US", Some("imdb"), NOW, &items)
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
