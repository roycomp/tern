// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! MDBList's requests and answers, read tolerantly (hand-written answers, made-up titles and
//! an invented key).

use super::*;

const KEY: &str = "invented-mdblist-KEY";

fn key() -> Key {
    Key::parse(KEY).expect("a key")
}

fn s(value: u8, votes: Option<u32>) -> Option<ScoreRecord> {
    Some(ScoreRecord { value, votes })
}

#[test]
fn requests_carry_ids_a_window_and_a_sort_only() {
    let b = batch(&key(), TitleKind::Film, &[11, 12, 13]);
    assert_eq!(b.host, "api.mdblist.com");
    assert_eq!(b.target, format!("/tmdb/movie?apikey={KEY}"));
    assert_eq!(b.body.as_deref(), Some(&br#"{"ids":[11,12,13]}"#[..]));
    assert_eq!(b.redacted(), "https://api.mdblist.com/tmdb/movie?apikey=…");
    assert!(
        !format!("{b:?} {:?}", key()).contains(KEY),
        "never in a log"
    );
    let ids: Vec<i64> = (1..=250).collect();
    let big = batch(&key(), TitleKind::Show, &ids);
    assert!(big.target.starts_with("/tmdb/show?"));
    let body = String::from_utf8(big.body.expect("a body")).expect("text");
    assert_eq!(body.matches(',').count(), BATCH - 1, "at most 200 ids");
    let one = single(&key(), TitleKind::Show, 21);
    assert_eq!(one.target, format!("/tmdb/show/21?apikey={KEY}"));
    assert_eq!(one.body, None);
    let c = catalog(
        &key(),
        TitleKind::Film,
        Some("2026-12-10"),
        "2026-12-17",
        RatingSource::RtCritics,
    );
    assert_eq!(
        c.redacted(),
        "https://api.mdblist.com/catalog/movie?released_from=2026-12-10&released_to=2026-12-17\
         &sort=rtomatoes&sort_order=desc&append_to_response=ratings_all&limit=100&apikey=…"
    );
    let all = catalog(
        &key(),
        TitleKind::Film,
        None,
        "2026-12-17",
        RatingSource::RtAudience,
    );
    assert!(
        all.target
            .starts_with("/catalog/movie?released_to=2026-12-17&sort=rtaudience")
    );
    // a show's: the same query of its catalogue
    let shows = catalog(
        &key(),
        TitleKind::Show,
        Some("2026-12-10"),
        "2026-12-17",
        RatingSource::Imdb,
    );
    assert_eq!(
        shows.redacted(),
        "https://api.mdblist.com/catalog/show?released_from=2026-12-10&released_to=2026-12-17\
         &sort=imdbrating&sort_order=desc&append_to_response=ratings_all&limit=100&apikey=…"
    );
    assert_eq!(sort_of(RatingSource::Imdb), "imdbrating");
    assert_eq!(Key::parse("  "), None);
}

/// The batch's answer as the old documentation shows it, with what the community has seen:
/// numbers as strings, nulls, an empty list, unknown sources, the audience under any of its
/// three names, ids as numbers or strings.
#[test]
fn ratings_are_read_tolerantly() {
    let body = br#"[
      {"title":"Ten Lanterns","ids":{"imdb":"tt9900101","tmdb":11,"trakt":5},
       "ratings":[
         {"source":"imdb","value":7.4,"score":74,"votes":48210,"url":"/x"},
         {"source":"metacritic","value":81,"score":81,"votes":30},
         {"source":"tomatoes","value":93,"score":93,"votes":61},
         {"source":"popcorn","value":88,"score":88,"votes":2500},
         {"source":"letterboxd","value":4.1,"score":82,"votes":null}]},
      {"title":"Quiet Meadow","ids":{"tmdb":"12"},
       "ratings":[
         {"source":"imdb","value":"6.4","votes":"9,120"},
         {"source":"tomatoes","value":"55%","votes":23},
         {"source":"tomatoesaudience","value":null,"score":null,"votes":null}]},
      {"title":"Paper Boat","ids":{"tmdb":13},
       "ratings":[{"source":"imdb","value":null,"score":71,"votes":15400},
                  {"source":"audience","value":59}]},
      {"title":"Orbit Station","ids":{"tmdb":14},"ratings":[]},
      {"title":"No id","ids":{"imdb":"tt1"},"ratings":[{"source":"imdb","value":9}]},
      {"title":"Odd","ids":{"tmdb":15},"ratings":[{"source":"imdb","value":"N/A"},
         {"source":"tomatoes","value":140},{"source":"imdb","value":-1},
         {"value":50},{"source":7,"value":50}]}
    ]"#;
    let read = read_rated(body).expect("read");
    let by: Vec<(i64, RatingsRecord)> = read.titles.iter().map(|r| (r.tmdb, r.ratings)).collect();
    assert_eq!(
        by,
        [
            (
                11,
                RatingsRecord {
                    imdb: s(74, Some(48_210)),
                    rt_critics: s(93, Some(61)),
                    rt_audience: s(88, Some(2_500)),
                }
            ),
            (
                12,
                RatingsRecord {
                    imdb: s(64, Some(9_120)),
                    rt_critics: s(55, Some(23)),
                    rt_audience: None,
                }
            ),
            (
                13,
                RatingsRecord {
                    imdb: s(71, Some(15_400)),
                    rt_critics: None,
                    rt_audience: s(59, None),
                }
            ),
            (14, RatingsRecord::default()),
            (15, RatingsRecord::default()),
        ]
    );
    let names: Vec<&str> = read.sources.iter().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "audience",
            "imdb",
            "letterboxd",
            "metacritic",
            "popcorn",
            "tomatoes",
            "tomatoesaudience"
        ]
    );
    // one title (a single's answer), an object holding the list, ratings as an object
    let one = read_rated(br#"{"ids":{"tmdb":21},"ratings":[{"source":"imdb","value":8.2}]}"#)
        .expect("one");
    assert_eq!(one.titles[0].ratings.imdb, s(82, None));
    let held = read_rated(
        br#"{"items":[{"tmdbid":22,"ratings":{"imdb":7.0,"tomatoes":{"value":64,"votes":12}}}]}"#,
    )
    .expect("held");
    assert_eq!(held.titles[0].tmdb, 22);
    assert_eq!(
        held.titles[0].ratings,
        RatingsRecord {
            imdb: s(70, None),
            rt_critics: s(64, Some(12)),
            rt_audience: None,
        }
    );
    // not an answer of titles: an error, never a panic
    assert!(read_rated(br#"{"error":"Invalid API key!"}"#).is_err());
    assert!(read_rated(b"<html>").is_err());
    assert!(read_rated(br#"[1, "x", null, {"ids":5}]"#).is_ok_and(|r| r.titles.is_empty()));
    // a source's name that isn't a plain word isn't kept for the journal
    let odd = read_rated(br#"[{"ids":{"tmdb":1},"ratings":[{"source":"a b\n","value":1}]}]"#)
        .expect("read");
    assert!(odd.sources.is_empty());
}

#[test]
fn the_catalogue_is_read_in_its_order_with_its_ids_and_ratings() {
    let body = br#"{"movies":[
       {"title":"Glass Harbour","year":2026,"score":80,
        "ids":{"imdbid":"tt9","tmdbid":910001,"traktid":1},
        "ratings":[{"source":"imdb","value":7.4,"votes":3400},
                   {"source":"tomatoes","value":81,"votes":95}]},
       {"title":"Lantern Moth","year":"2026","ids":{"tmdbid":"910006"}},
       {"title":"No id","year":2026,"ids":{}}],
      "pagination":{"limit":100,"has_more":false,"next_cursor":null}}"#;
    let read = read_catalog(body).expect("read");
    assert_eq!(read.titles.len(), 2);
    assert_eq!(read.titles[0].tmdb, 910_001);
    assert_eq!(read.titles[0].title.as_deref(), Some("Glass Harbour"));
    assert_eq!(read.titles[0].year, Some(2026));
    assert_eq!(read.titles[0].ratings.rt_critics, s(81, Some(95)));
    assert_eq!(read.titles[1].tmdb, 910_006);
    assert!(read.titles[1].ratings.is_empty());
    assert!(
        read_catalog(
            br#"{"error":"Catalog is being built. Please retry shortly.","retry_after":5}"#
        )
        .is_err()
    );
    assert_eq!(min_votes(RatingSource::RtCritics), 10);
    // the shows' catalogue: its list under `shows`
    let shows = read_catalog(
        br#"{"shows":[{"title":"Tidewater Station","year":2026,"ids":{"tmdbid":920001},
             "ratings":[{"source":"imdb","value":8.0,"votes":2100}]}],
            "pagination":{"has_more":false}}"#,
    )
    .expect("read");
    assert_eq!(shows.titles.len(), 1);
    assert_eq!(shows.titles[0].tmdb, 920_001);
    assert_eq!(shows.titles[0].ratings.imdb, s(80, Some(2_100)));
    assert_eq!(
        score(&read.titles[0].ratings, RatingSource::Imdb),
        s(74, Some(3_400))
    );
}
