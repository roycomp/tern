// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A round's MDBList and Explore parts against a fake MDBList and TMDB (hand-written answers,
//! made-up titles, an invented key): the ratings after TMDB's work, refusals, limits and the
//! budget, batches refused, Explore's lists (the catalogue, `202`, `403` and TMDB instead) and
//! a film's details.

use super::*;
use crate::explore::{List, Window};
use crate::mdblist::{self, Key};
use crate::store::ratings::{InLibrary, RatingsRecord, ScoreRecord};
use tern_core::prefs::RatingSource;

const KEY: &str = "invented-mdb-KEY";

/// MDBList's ratings of the made-up titles (a JSON array of ratings).
fn ratings_of(kind: &str, id: i64) -> &'static str {
    match (kind, id) {
        ("movie", 501) => {
            r#"[{"source":"imdb","value":7.4,"votes":48210},{"source":"tomatoes","value":93,"votes":61},
                {"source":"popcorn","value":88,"votes":2500},{"source":"letterboxd","value":4.1}]"#
        }
        ("movie", 910_001) => {
            r#"[{"source":"imdb","value":8.1,"votes":900},{"source":"tomatoes","value":55,"votes":40}]"#
        }
        ("movie", 910_003) => {
            r#"[{"source":"imdb","value":6.2,"votes":700},{"source":"popcorn","value":97,"votes":300}]"#
        }
        ("show", 701) => {
            r#"[{"source":"imdb","value":8.2,"votes":5000},{"source":"tomatoes","value":100,"votes":12}]"#
        }
        ("show", 920_001) => r#"[{"source":"imdb","value":8.6,"votes":1200}]"#,
        ("show", 920_003) => {
            r#"[{"source":"imdb","value":7.0,"votes":800},{"source":"tomatoes","value":90,"votes":20}]"#
        }
        _ => "[]",
    }
}

fn digits(s: &str) -> i64 {
    s.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

fn json(body: String) -> Response {
    ok(body.as_bytes())
}

/// MDBList's answer by default: the ratings asked for, the catalogue.
pub(super) fn answer(req: &Request) -> Response {
    let t = req.target.as_str();
    if t.starts_with("/catalog/movie?") {
        return json(
            r#"{"movies":[
              {"title":"Low Vote Wonder","year":2030,"ids":{"tmdbid":910007},
               "ratings":[{"source":"imdb","value":9.6,"votes":12}]},
              {"title":"Glass Harbour","year":2030,"ids":{"tmdbid":910001},
               "ratings":[{"source":"imdb","value":8.1,"votes":900}]},
              {"title":"North of Nowhere","year":2030,"ids":{"tmdbid":"910005"}},
              {"title":"The Salt Road","year":2030,"ids":{"tmdbid":910003},
               "ratings":[{"source":"imdb","value":6.2,"votes":700}]}],
             "pagination":{"has_more":false}}"#
                .to_string(),
        );
    }
    if t.starts_with("/catalog/show?") {
        return json(
            r#"{"shows":[
              {"title":"Few Votes Show","year":2030,"ids":{"tmdbid":920007},
               "ratings":[{"source":"imdb","value":9.8,"votes":15}]},
              {"title":"Tidewater Station","year":2030,"ids":{"tmdbid":920001},
               "ratings":[{"source":"imdb","value":8.6,"votes":1200}]},
              {"title":"Harbour Lights","year":2019,"ids":{"tmdbid":701},
               "ratings":[{"source":"imdb","value":8.2,"votes":5000}]},
              {"title":"The Long Ledger","year":2030,"ids":{"tmdbid":920003}}],
             "pagination":{"has_more":false}}"#
                .to_string(),
        );
    }
    for kind in ["movie", "show"] {
        let batch = format!("/tmdb/{kind}?");
        let one = format!("/tmdb/{kind}/");
        if t.starts_with(&batch) {
            let body = req
                .body
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let ids = body
                .trim_start_matches("{\"ids\":[")
                .trim_end_matches("]}")
                .split(',')
                .filter_map(|i| i.parse::<i64>().ok());
            let items: Vec<String> = ids
                .map(|id| {
                    format!(
                        r#"{{"title":"T","ids":{{"tmdb":{id}}},"ratings":{}}}"#,
                        ratings_of(kind, id)
                    )
                })
                .collect();
            return json(format!("[{}]", items.join(",")));
        }
        if let Some(rest) = t.strip_prefix(&one) {
            let id = digits(rest);
            return json(format!(
                r#"{{"title":"T","ids":{{"tmdb":"{id}"}},"ratings":{}}}"#,
                ratings_of(kind, id)
            ));
        }
    }
    status(404)
}

fn film(id: i64) -> String {
    let title = match id {
        910_001 => "Glass Harbour",
        910_003 => "The Salt Road",
        910_005 => "North of Nowhere",
        910_007 => "Low Vote Wonder",
        _ => "The Paper Boat",
    };
    format!(
        r#"{{"id":{id},"title":"{title}","overview":"Made up.","release_date":"2030-03-01",
            "poster_path":"/p{id}.jpg","backdrop_path":"/b{id}.jpg","runtime":99,
            "genres":[{{"id":18,"name":"Drama"}}],
            "credits":{{"cast":[{{"id":1,"name":"Ada Vale","character":"Keeper","order":0}}],
                        "crew":[{{"id":2,"name":"Ivo Penn","job":"Director"}}]}}}}"#
    )
}

fn results(ids: &[i64]) -> String {
    let list: Vec<String> = ids.iter().map(|i| film(*i)).collect();
    format!(r#"{{"page":1,"results":[{}]}}"#, list.join(","))
}

/// A made-up show as TMDB has it (a list's entry, or its details with what is appended):
/// one has ended.
fn show(id: i64) -> String {
    let (name, status, last) = match id {
        920_001 => ("Tidewater Station", "Returning Series", "2030-03-15"),
        920_003 => ("The Long Ledger", "Ended", "2029-11-02"),
        701 => ("Harbour Lights", "Returning Series", "2030-03-01"),
        _ => ("Copper Valley", "In Production", "2030-02-01"),
    };
    format!(
        r#"{{"id":{id},"name":"{name}","overview":"Made up.","first_air_date":"2026-03-12",
            "last_air_date":"{last}","status":"{status}","number_of_seasons":3,
            "poster_path":"/s{id}.jpg","backdrop_path":"/sb{id}.jpg","episode_run_time":[50],
            "genres":[{{"id":18,"name":"Drama"}}],"created_by":[{{"id":3,"name":"Ola Brin"}}],
            "credits":{{"cast":[{{"id":4,"name":"Ena Moss","character":"Stationmaster","order":0}}]}}}}"#
    )
}

fn shows(ids: &[i64]) -> String {
    let list: Vec<String> = ids.iter().map(|i| show(*i)).collect();
    format!(r#"{{"page":1,"results":[{}]}}"#, list.join(","))
}

/// TMDB's answers for Explore: its popular films, its films of a window, a film.
pub(super) fn tmdb_answer(t: &str) -> Option<String> {
    let page2 = t.contains("page=2");
    if t.starts_with("/3/movie/popular?") {
        return Some(if page2 {
            results(&[910_005])
        } else {
            results(&[910_001, 501, 910_003])
        });
    }
    if t.starts_with("/3/discover/movie?") {
        return Some(if page2 {
            results(&[])
        } else {
            results(&[910_005, 910_001, 910_003])
        });
    }
    if t.starts_with("/3/tv/popular?") {
        return Some(if page2 {
            shows(&[920_005])
        } else {
            shows(&[920_001, 701, 920_003])
        });
    }
    if t.starts_with("/3/discover/tv?") {
        return Some(if page2 {
            shows(&[])
        } else {
            shows(&[920_005, 920_001, 920_003])
        });
    }
    if let Some(rest) = t.strip_prefix("/3/tv/920") {
        return Some(show(920_000 + digits(rest)));
    }
    let rest = t.strip_prefix("/3/movie/910")?;
    Some(film(910_000 + digits(rest)))
}

fn keyed(names: &[&str]) -> World {
    // a store and a cache of its own each (tests run at once)
    static WORLDS: AtomicU64 = AtomicU64::new(0);
    let n = WORLDS.fetch_add(1, Ordering::SeqCst);
    let mut w = world(&format!("mdb-{}-{n}", names.len()), names);
    w.mdb = Mdb::new(Key::parse(KEY));
    w
}

fn mdb_asked(w: &World) -> Vec<String> {
    w.asked()
        .into_iter()
        .filter(|(h, _, _)| h == "api.mdblist.com")
        .map(|(_, t, _)| t.replace(KEY, "KEY"))
        .collect()
}

/// The Paper Boat's title as the store has it now.
fn paper(w: &mut World) -> store::meta::TitleMeta {
    w.lib
        .list(Kind::Films, Order::Title, 10)
        .expect("list")
        .into_iter()
        .find_map(|i| i.title.filter(|t| t.tmdb == 501))
        .expect("matched")
}

fn s(value: u8, votes: Option<u32>) -> Option<ScoreRecord> {
    Some(ScoreRecord { value, votes })
}

fn the_round(w: &mut World) -> (Outcome, FakeControl) {
    let mut ctl = FakeControl::new(w.clock.clone());
    let o = w.round(&mut ctl, true, 1 << 30);
    (o, ctl)
}

#[test]
fn ratings_come_after_tmdb_s_work_in_batches_and_are_kept() {
    if no_sqlite() {
        return;
    }
    let mut w = keyed(NAMES);
    let (o, ctl) = the_round(&mut w);
    assert_eq!(o, Outcome::Done);
    let asked = w.asked();
    let first_mdb = asked
        .iter()
        .position(|(h, _, _)| h == "api.mdblist.com")
        .expect("MDBList asked");
    assert!(
        asked[first_mdb..]
            .iter()
            .all(|(h, _, _)| h == "api.mdblist.com"),
        "after all of TMDB's work"
    );
    assert_eq!(
        mdb_asked(&w),
        ["/tmdb/movie?apikey=KEY", "/tmdb/show?apikey=KEY"]
    );
    assert_eq!(
        w.net.bodies,
        [
            Some(r#"{"ids":[501]}"#.into()),
            Some(r#"{"ids":[701]}"#.into())
        ]
    );
    assert!(ctl.news.contains(&News::Ratings {
        kind: TitleKind::Film
    }));
    assert!(ctl.news.contains(&News::Ratings {
        kind: TitleKind::Show
    }));
    let paper = paper(&mut w);
    assert_eq!(
        paper.ratings,
        RatingsRecord {
            imdb: s(74, Some(48_210)),
            rt_critics: s(93, Some(61)),
            rt_audience: s(88, Some(2_500)),
        }
    );
    // the round's account for the journal: the sources' names, never the key
    let round = w.mdb.take_round();
    assert_eq!((round.requests, round.stored), (2, 2));
    let names: Vec<&str> = round.sources.iter().map(String::as_str).collect();
    assert_eq!(names, ["imdb", "letterboxd", "popcorn", "tomatoes"]);
    assert!(!format!("{round:?} {:?}", w.mdb).contains(KEY));
    // the next round: nothing due, nothing asked
    let before = mdb_asked(&w).len();
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), before);
    // the count is kept by day
    let day = crate::explore::utc_day(NOW);
    assert_eq!(w.lib.mdblist_used(day), Ok(2));
}

#[test]
fn without_a_tmdb_key_the_matched_titles_are_still_rated() {
    if no_sqlite() {
        return;
    }
    let mut w = world("mdb-no-tmdb", NAMES);
    the_round(&mut w);
    assert!(mdb_asked(&w).is_empty(), "no MDBList key: nothing asked");
    w.mdb = Mdb::new(Key::parse(KEY));
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, false, 1 << 30), Outcome::NoKey);
    assert_eq!(mdb_asked(&w).len(), 2);
}

#[test]
fn a_refused_key_stops_mdblist_and_not_the_round() {
    if no_sqlite() {
        return;
    }
    let mut w = keyed(NAMES);
    w.net.mdb_queue.push(Ok(status(401)));
    let (o, _) = the_round(&mut w);
    assert_eq!(o, Outcome::Done, "TMDB's round isn't MDBList's");
    assert!(w.mdb.refused());
    assert_eq!(mdb_asked(&w).len(), 1);
    assert!(paper(&mut w).ratings.is_empty());
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), 1, "nothing more until the key changes");
    w.mdb.set_key(Key::parse("another-invented-key"));
    assert!(!w.mdb.refused());
}

#[test]
fn a_429_is_waited_out_when_short_and_stops_mdblist_when_long() {
    if no_sqlite() {
        return;
    }
    let mut w = keyed(NAMES);
    w.net.mdb_queue.push(Ok(Response {
        retry_after: Some(Duration::from_secs(2)),
        ..status(429)
    }));
    let (_, ctl) = the_round(&mut w);
    assert!(ctl.sleeps.contains(&Duration::from_secs(2)));
    assert_eq!(mdb_asked(&w).len(), 3, "asked again, then the shows");
    assert!(!paper(&mut w).ratings.is_empty());

    let mut w = keyed(&NAMES[..2]);
    w.net.mdb_queue.push(Ok(Response {
        retry_after: Some(Duration::from_secs(3600)),
        ..status(429)
    }));
    let (o, ctl) = the_round(&mut w);
    assert_eq!(o, Outcome::Done);
    assert!(!ctl.sleeps.contains(&Duration::from_secs(3600)));
    let round = w.mdb.take_round();
    let why = round.stopped.expect("stopped");
    assert!(why.contains("429") && !why.contains(KEY), "{why}");
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), 1, "not asked until the wait is over");
}

#[test]
fn the_rate_limit_s_headers_and_the_day_s_budget_are_kept() {
    if no_sqlite() {
        return;
    }
    let mut w = keyed(NAMES);
    let r = answer(&mdblist::batch(
        &Key::parse(KEY).expect("key"),
        TitleKind::Film,
        &[501],
    ));
    w.net.mdb_queue.push(Ok(Response {
        rate: crate::tmdb::http::RateLimit {
            limit: Some(1000),
            remaining: Some(5),
            reset: Some(3600),
        },
        ..r
    }));
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), 1, "the shows wait for the reset");
    assert!(!paper(&mut w).ratings.is_empty());

    let mut w = keyed(NAMES);
    let day = crate::explore::utc_day(NOW);
    for _ in 0..super::super::ratings::DAILY_BUDGET {
        w.lib.mdblist_count(day).expect("count");
    }
    the_round(&mut w);
    assert!(mdb_asked(&w).is_empty(), "the day's budget is spent");
}

#[test]
fn a_refused_batch_asks_title_by_title() {
    if no_sqlite() {
        return;
    }
    let mut w = keyed(NAMES);
    w.net.mdb_queue.push(Ok(status(405)));
    the_round(&mut w);
    assert_eq!(
        mdb_asked(&w),
        [
            "/tmdb/movie?apikey=KEY",
            "/tmdb/movie/501?apikey=KEY",
            "/tmdb/show/701?apikey=KEY"
        ]
    );
    assert_eq!(paper(&mut w).ratings.imdb, s(74, Some(48_210)));
}

/// A world whose library is matched (TMDB's round done), MDBList's key given or not.
fn matched(tag: &str, key: bool) -> World {
    let mut w = world(tag, NAMES);
    if key {
        w.mdb = Mdb::new(Key::parse(KEY));
    }
    the_round(&mut w);
    w.net.bodies.clear();
    w.asked.lock().expect("lock").clear();
    w
}

fn wish(w: &mut World, wishes: Vec<ExploreWish>) -> (Outcome, FakeControl) {
    let mut ctl = FakeControl::new(w.clock.clone());
    ctl.explore = wishes;
    let o = w.round(&mut ctl, true, 1 << 30);
    (o, ctl)
}

fn tmdb_ids(w: &mut World, key: &str) -> Vec<i64> {
    w.lib
        .explore_list(key)
        .expect("read")
        .expect("kept")
        .items
        .iter()
        .map(|i| i.tmdb)
        .collect()
}

#[test]
fn popular_is_tmdb_s_with_mdblist_s_ratings_and_the_library_s_film() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-popular", true);
    let (o, ctl) = wish(
        &mut w,
        vec![ExploreWish::List(List::Popular(TitleKind::Film))],
    );
    assert_eq!(o, Outcome::Done);
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list: List::Popular(TitleKind::Film),
            result: Ok(())
        }]
    );
    let tmdb: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    assert!(tmdb[0].starts_with("/3/movie/popular?language=en-US&page=1"));
    assert!(tmdb[1].starts_with("/3/movie/popular?language=en-US&page=2"));
    // the library's film was rated in the round before: reused, not asked again (48 h)
    assert_eq!(
        w.net.bodies,
        [Some(r#"{"ids":[910001,910003,910005]}"#.into())]
    );
    let kept = w.lib.explore_list("popular").expect("read").expect("kept");
    let paper = w.lib.film_of_tmdb(501).expect("read");
    assert!(paper.is_some());
    let got: Vec<_> = kept
        .items
        .iter()
        .map(|i| (i.tmdb, i.in_library, i.ratings.imdb.map(|s| s.value)))
        .collect();
    assert_eq!(
        got,
        [
            (910_001, None, Some(81)),
            (501, paper.map(InLibrary::Film), Some(74)),
            (910_003, None, Some(62)),
            (910_005, None, None)
        ]
    );
    assert!(kept.items[0].poster.is_some() && kept.by.is_none());
    // their pictures aren't fetched until a UI asks
    assert!(!w.asked().iter().any(|(h, _, _)| h == IMAGE_HOST));
    // fetched again a few hours on: TMDB's list again, the ratings as kept
    w.clock.0.fetch_add(5 * 3600 * 1000, Ordering::SeqCst);
    wish(
        &mut w,
        vec![ExploreWish::List(List::Popular(TitleKind::Film))],
    );
    assert_eq!(w.net.bodies.len(), 1, "no MDBList request");
    let kept = w.lib.explore_list("popular").expect("read").expect("kept");
    assert_eq!(kept.items[0].ratings.imdb.map(|s| s.value), Some(81));
}

#[test]
fn top_rated_comes_from_the_catalogue_with_its_vote_floor() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-catalog", true);
    let list = List::TopRated {
        kind: TitleKind::Film,
        window: Window::Week,
        by: RatingSource::Imdb,
    };
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list,
            result: Ok(())
        }]
    );
    let mdb = mdb_asked(&w);
    assert_eq!(
        mdb[0],
        "/catalog/movie?released_from=2030-03-10&released_to=2030-03-17&sort=imdbrating\
         &sort_order=desc&append_to_response=ratings_all&limit=100&apikey=KEY"
    );
    // the one without IMDb's score asked in a batch
    assert_eq!(w.net.bodies[1].as_deref(), Some(r#"{"ids":[910005]}"#));
    // too few votes: left out; then by the score, none last
    assert_eq!(tmdb_ids(&mut w, &list.key()), [910_001, 910_003, 910_005]);
    let kept = w
        .lib
        .explore_list(&list.key())
        .expect("read")
        .expect("kept");
    assert_eq!(kept.by.as_deref(), Some("imdb"));
    assert_eq!(kept.items[0].title, "Glass Harbour");
    // each film's text from TMDB, once: another list reuses it
    let briefs = |w: &World| {
        w.asked()
            .iter()
            .filter(|(_, t, _)| t.starts_with("/3/movie/910"))
            .count()
    };
    assert_eq!(briefs(&w), 3);
    let month = List::TopRated {
        kind: TitleKind::Film,
        window: Window::Month,
        by: RatingSource::Imdb,
    };
    wish(&mut w, vec![ExploreWish::List(month)]);
    assert_eq!(briefs(&w), 3);
}

#[test]
fn a_catalogue_being_built_is_asked_again_and_refused_falls_back_to_tmdb() {
    if no_sqlite() {
        return;
    }
    let list = List::TopRated {
        kind: TitleKind::Film,
        window: Window::Week,
        by: RatingSource::RtAudience,
    };
    // 202 once: waited for, asked again
    let mut w = matched("mdb-202", true);
    w.net.mdb_queue.push(Ok(Response {
        retry_after: Some(Duration::from_secs(4)),
        ..status(202)
    }));
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert!(ctl.sleeps.contains(&Duration::from_secs(4)));
    assert_eq!(
        mdb_asked(&w)
            .iter()
            .filter(|t| t.starts_with("/catalog/"))
            .count(),
        2
    );
    assert_eq!(ctl.explored.len(), 1);
    // 202 every time: TMDB's films of the window instead
    let mut w = matched("mdb-202s", true);
    for _ in 0..3 {
        w.net.mdb_queue.push(Ok(status(202)));
    }
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert!(
        w.asked()
            .iter()
            .any(|(_, t, _)| t.starts_with("/3/discover/movie?"))
    );
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list,
            result: Ok(())
        }]
    );
    // 403 (its query limit): TMDB's, with the window's vote floor, sorted on the box by the
    // audience's score (none last); the catalogue not asked again that day
    let mut w = matched("mdb-403", true);
    w.net.mdb_queue.push(Ok(Response {
        body: br#"{"error":"query limit"}"#.to_vec(),
        ..status(403)
    }));
    let month = List::TopRated {
        kind: TitleKind::Film,
        window: Window::Month,
        by: RatingSource::RtAudience,
    };
    let (_, ctl) = wish(
        &mut w,
        vec![ExploreWish::List(month), ExploreWish::List(list)],
    );
    assert_eq!(ctl.explored.len(), 2);
    let discover: Vec<String> = w
        .asked()
        .into_iter()
        .map(|(_, t, _)| t)
        .filter(|t| t.starts_with("/3/discover/movie?"))
        .collect();
    assert!(discover[0].contains("vote_count.gte=20"), "{}", discover[0]);
    assert!(
        discover[0].contains("without_genres=99%2C10755"),
        "{}",
        discover[0]
    );
    assert!(discover[0].contains("primary_release_date.gte=2030-03-10"));
    assert!(discover.iter().any(|t| t.contains("vote_count.gte=50")));
    assert_eq!(
        mdb_asked(&w)
            .iter()
            .filter(|t| t.starts_with("/catalog/"))
            .count(),
        1
    );
    assert_eq!(tmdb_ids(&mut w, &list.key()), [910_003, 910_005, 910_001]);
    let kept = w
        .lib
        .explore_list(&list.key())
        .expect("read")
        .expect("kept");
    assert_eq!(kept.by.as_deref(), Some("rt_audience"));
    assert_eq!(w.mdb.take_round().catalog_refused, Some(403));
}

#[test]
fn without_mdblist_top_rated_is_tmdb_s_order() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-none", false);
    let list = List::TopRated {
        kind: TitleKind::Film,
        window: Window::AllTime,
        by: RatingSource::Imdb,
    };
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list,
            result: Ok(())
        }]
    );
    let d: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    assert!(d[0].contains("vote_count.gte=200") && !d[0].contains("primary_release_date.gte"));
    assert_eq!(tmdb_ids(&mut w, &list.key()), [910_005, 910_001, 910_003]);
    let kept = w
        .lib
        .explore_list(&list.key())
        .expect("read")
        .expect("kept");
    assert_eq!(kept.by, None);
}

#[test]
fn a_film_s_details_are_always_answered() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-details", true);
    let (_, ctl) = wish(
        &mut w,
        vec![
            ExploreWish::Details(TitleKind::Film, 910_999),
            ExploreWish::Details(TitleKind::Film, 910_001),
        ],
    );
    let [
        ExploreDone::Details {
            kind: TitleKind::Film,
            tmdb: 910_001,
            result: Ok(got),
        },
        ExploreDone::Details {
            tmdb: 910_999,
            result: Ok(other),
            ..
        },
    ] = ctl.explored.as_slice()
    else {
        panic!("{:?}", ctl.explored);
    };
    let meta = &got.meta;
    assert_eq!((got.seasons, got.last_year), (None, None));
    assert_eq!(
        (meta.title.as_str(), meta.runtime),
        ("Glass Harbour", Some(99))
    );
    assert_eq!(meta.genres, ["Drama"]);
    assert_eq!(meta.cast[0].name, "Ada Vale");
    assert_eq!(meta.directors, ["Ivo Penn"]);
    assert_eq!(meta.ratings.imdb, s(81, Some(900)));
    assert!(meta.poster.is_some() && meta.id == 0);
    assert_eq!(other.meta.tmdb, 910_999);
    // not found: answered so
    let (_, ctl) = wish(&mut w, vec![ExploreWish::Details(TitleKind::Film, 404)]);
    assert!(matches!(
        ctl.explored.as_slice(),
        [ExploreDone::Details {
            kind: TitleKind::Film,
            tmdb: 404,
            result: Err(ExploreFail::Unreachable(_))
        }]
    ));
    // no answer at all: answered, and the round ends offline
    w.net.broken.push(("/3/movie/910002", NetError::Timeout));
    let (o, ctl) = wish(&mut w, vec![ExploreWish::Details(TitleKind::Film, 910_002)]);
    assert!(matches!(o, Outcome::Offline(_)));
    assert!(matches!(
        ctl.explored.as_slice(),
        [ExploreDone::Details {
            result: Err(ExploreFail::Unreachable(_)),
            ..
        }]
    ));
}

/// The library's show (701) as the store has it: its group.
fn harbour(w: &mut World) -> Option<store::meta::GroupId> {
    w.lib.show_of_tmdb(701).expect("read")
}

/// Popular shows as the films: TMDB's, MDBList's ratings of shows in one batch (the library's
/// show's reused), the library's show linked by its group.
#[test]
fn popular_shows_are_tmdb_s_with_their_ratings_and_the_library_s_show() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-popular-shows", true);
    let list = List::Popular(TitleKind::Show);
    let (o, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(o, Outcome::Done);
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list,
            result: Ok(())
        }]
    );
    let tmdb: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    assert!(tmdb[0].starts_with("/3/tv/popular?language=en-US&page=1"));
    assert!(tmdb[1].starts_with("/3/tv/popular?language=en-US&page=2"));
    assert_eq!(mdb_asked(&w), ["/tmdb/show?apikey=KEY"]);
    assert_eq!(
        w.net.bodies,
        [Some(r#"{"ids":[920001,920003,920005]}"#.into())]
    );
    let kept = w
        .lib
        .explore_list("shows/popular")
        .expect("read")
        .expect("kept");
    assert_eq!(kept.kind, TitleKind::Show);
    let group = harbour(&mut w).expect("the library's show");
    let got: Vec<_> = kept
        .items
        .iter()
        .map(|i| {
            (
                i.tmdb,
                i.title.as_str(),
                i.in_library,
                i.ratings.imdb.map(|s| s.value),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (920_001, "Tidewater Station", None, Some(86)),
            (
                701,
                "Harbour Lights",
                Some(InLibrary::Show(group)),
                Some(82)
            ),
            (920_003, "The Long Ledger", None, Some(70)),
            (920_005, "Copper Valley", None, None)
        ]
    );
    assert_eq!(kept.items[0].year, Some(2026), "its first air date's year");
    assert!(kept.items[0].poster.is_some() && kept.by.is_none());
    // the films' list untouched, and none of the shows' ratings taken as a film's
    assert_eq!(w.lib.explore_list("popular"), Ok(None));
    assert_eq!(w.lib.ratings_of(TitleKind::Film, 920_001), Ok(None));
}

/// Top rated shows from the shows' catalogue as the films' from theirs: its vote floor, the
/// missing score asked in a batch of shows, each show's text from TMDB's `/tv/`, sorted.
#[test]
fn top_rated_shows_come_from_their_catalogue() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-catalog-shows", true);
    let list = List::TopRated {
        kind: TitleKind::Show,
        window: Window::Week,
        by: RatingSource::Imdb,
    };
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list,
            result: Ok(())
        }]
    );
    let mdb = mdb_asked(&w);
    assert_eq!(
        mdb[0],
        "/catalog/show?released_from=2030-03-10&released_to=2030-03-17&sort=imdbrating\
         &sort_order=desc&append_to_response=ratings_all&limit=100&apikey=KEY"
    );
    assert_eq!(mdb[1], "/tmdb/show?apikey=KEY");
    assert_eq!(w.net.bodies[1].as_deref(), Some(r#"{"ids":[920003]}"#));
    assert_eq!(list.key(), "shows/top/week/imdb");
    assert_eq!(tmdb_ids(&mut w, &list.key()), [920_001, 701, 920_003]);
    let briefs: Vec<String> = w
        .asked()
        .into_iter()
        .map(|(_, t, _)| t)
        .filter(|t| t.starts_with("/3/tv/"))
        .collect();
    assert_eq!(briefs.len(), 3, "{briefs:?}");
    let kept = w
        .lib
        .explore_list(&list.key())
        .expect("read")
        .expect("kept");
    let group = harbour(&mut w);
    assert_eq!(kept.items[1].in_library, group.map(InLibrary::Show));
    assert_eq!(kept.items[2].ratings.imdb.map(|s| s.value), Some(70));
    assert_eq!(
        w.lib.ratings_of(TitleKind::Show, 920_003).expect("read"),
        Some(RatingsRecord {
            imdb: s(70, Some(800)),
            rt_critics: s(90, Some(20)),
            rt_audience: None
        })
    );
}

/// The shows' catalogue refused: TMDB's shows first aired in the window with its vote floor
/// (no genre left out), sorted on the box; without an MDBList key, TMDB's order.
#[test]
fn top_rated_shows_fall_back_to_tmdb_s_discover() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-403-shows", true);
    w.net.mdb_queue.push(Ok(Response {
        body: br#"{"error":"query limit"}"#.to_vec(),
        ..status(403)
    }));
    let list = List::TopRated {
        kind: TitleKind::Show,
        window: Window::Month,
        by: RatingSource::Imdb,
    };
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(ctl.explored.len(), 1);
    let discover: Vec<String> = w
        .asked()
        .into_iter()
        .map(|(_, t, _)| t)
        .filter(|t| t.starts_with("/3/discover/tv?"))
        .collect();
    let d = &discover[0];
    assert!(d.contains("vote_count.gte=50"), "{d}");
    assert!(d.contains("first_air_date.gte=2030-02-15"), "{d}");
    assert!(d.contains("first_air_date.lte=2030-03-17"), "{d}");
    assert!(d.contains("include_null_first_air_dates=false"), "{d}");
    assert!(
        !d.contains("without_genres") && !d.contains("primary_release"),
        "{d}"
    );
    assert_eq!(tmdb_ids(&mut w, &list.key()), [920_001, 920_003, 920_005]);
    // without MDBList: TMDB's order, no score
    let mut w = matched("mdb-none-shows", false);
    let all = List::TopRated {
        kind: TitleKind::Show,
        window: Window::AllTime,
        by: RatingSource::Imdb,
    };
    wish(&mut w, vec![ExploreWish::List(all)]);
    let d: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    assert!(d[0].starts_with("/3/discover/tv?") && d[0].contains("vote_count.gte=200"));
    assert!(!d[0].contains("first_air_date.gte"));
    assert_eq!(tmdb_ids(&mut w, &all.key()), [920_005, 920_001, 920_003]);
    let kept = w.lib.explore_list(&all.key()).expect("read").expect("kept");
    assert_eq!(kept.by, None);
}

/// A show's details as the library's show's (cast, creators, genres, overview), with its
/// seasons and its years; its ratings asked of MDBList's shows; not found: answered so.
#[test]
fn a_show_s_details_are_always_answered() {
    if no_sqlite() {
        return;
    }
    let mut w = matched("mdb-show-details", true);
    let (_, ctl) = wish(
        &mut w,
        vec![
            ExploreWish::Details(TitleKind::Show, 920_001),
            ExploreWish::Details(TitleKind::Show, 920_003),
        ],
    );
    let [
        ExploreDone::Details {
            kind: TitleKind::Show,
            tmdb: 920_003,
            result: Ok(ended),
        },
        ExploreDone::Details {
            tmdb: 920_001,
            result: Ok(runs),
            ..
        },
    ] = ctl.explored.as_slice()
    else {
        panic!("{:?}", ctl.explored);
    };
    let m = &ended.meta;
    assert_eq!(m.kind, TitleKind::Show);
    assert_eq!((m.title.as_str(), m.year), ("The Long Ledger", Some(2026)));
    assert_eq!((ended.seasons, ended.last_year), (Some(3), Some(2029)));
    assert_eq!((runs.seasons, runs.last_year), (Some(3), None));
    assert_eq!(m.runtime, Some(50));
    assert_eq!(m.genres, ["Drama"]);
    assert_eq!(m.cast[0].name, "Ena Moss");
    assert_eq!(m.directors, ["Ola Brin"], "its creators");
    assert_eq!(m.ratings.rt_critics, s(90, Some(20)));
    assert!(m.poster.is_some() && m.id == 0);
    let asked: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    assert!(asked.iter().any(|t| t.starts_with("/3/tv/920003?")));
    assert!(mdb_asked(&w).iter().all(|t| t.starts_with("/tmdb/show")));
    // not found: answered so
    let (_, ctl) = wish(&mut w, vec![ExploreWish::Details(TitleKind::Show, 404)]);
    assert!(matches!(
        ctl.explored.as_slice(),
        [ExploreDone::Details {
            kind: TitleKind::Show,
            tmdb: 404,
            result: Err(ExploreFail::Unreachable(_))
        }]
    ));
}

/// Asked one by one, a title is kept with no score only when MDBList says so (a `200` read,
/// a `404`); a `403` is the key refused (nothing stored, nothing more asked: a transport
/// that refuses everything costs two requests), another refusal stops MDBList until the
/// next day, nothing stored.
#[test]
fn a_refusal_asked_alone_is_never_stored_as_nothing() {
    if no_sqlite() {
        return;
    }
    let unrated = |w: &mut World, id| w.lib.ratings_of(TitleKind::Film, id).expect("read");
    // 403 to everything
    let mut w = keyed(NAMES);
    for _ in 0..20 {
        w.net.mdb_queue.push(Ok(status(403)));
    }
    let (o, _) = the_round(&mut w);
    assert_eq!(o, Outcome::Done);
    assert_eq!(
        mdb_asked(&w),
        ["/tmdb/movie?apikey=KEY", "/tmdb/movie/501?apikey=KEY"]
    );
    assert!(w.mdb.refused());
    assert_eq!(unrated(&mut w, 501), None, "not stored as nothing");
    let why = w.mdb.take_round().stopped.expect("stopped");
    assert!(why.contains("403") && !why.contains(KEY), "{why}");
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), 2, "nothing more until the key changes");
    // another refusal: until the next day, nothing stored
    let mut w = keyed(NAMES);
    w.net.mdb_queue.push(Ok(status(405)));
    w.net.mdb_queue.push(Ok(status(400)));
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), 2);
    assert!(!w.mdb.refused());
    assert_eq!(unrated(&mut w, 501), None);
    the_round(&mut w);
    assert_eq!(mdb_asked(&w).len(), 2, "not before the next day");
    let next = super::super::ratings::next_day(NOW);
    w.clock
        .0
        .store(((next - NOW) as u64 + 1) * 1000, Ordering::SeqCst);
    the_round(&mut w);
    assert_eq!(
        mdb_asked(&w)[2..],
        ["/tmdb/movie/501?apikey=KEY", "/tmdb/show/701?apikey=KEY"]
    );
    assert!(unrated(&mut w, 501).is_some_and(|r| !r.is_empty()));
    // a 404: nothing for it, kept so; an answer that can't be read: not stored, stopped
    let mut w = keyed(NAMES);
    w.net.mdb_queue.push(Ok(status(405)));
    w.net.mdb_queue.push(Ok(status(404)));
    w.net.mdb_queue.push(Ok(ok(b"not json")));
    the_round(&mut w);
    assert_eq!(unrated(&mut w, 501), Some(RatingsRecord::default()));
    assert_eq!(w.lib.ratings_of(TitleKind::Show, 701).expect("read"), None);
    assert_eq!(mdb_asked(&w).len(), 3);
}

/// `X-RateLimit-Reset` (and a long `Retry-After`) is taken at most to the next UTC day and
/// its margin: a value in another unit (a reset in the year 50000) doesn't leave MDBList
/// unasked until the program restarts.
#[test]
fn a_reset_far_off_is_the_next_day_at_most() {
    if no_sqlite() {
        return;
    }
    use super::super::ratings::{RESET_MARGIN, next_day};
    let latest = next_day(NOW) + RESET_MARGIN;
    let at = |w: &World, t: i64| {
        w.clock.0.store(((t - NOW) as u64) * 1000, Ordering::SeqCst);
    };
    for far in [
        Response {
            rate: crate::tmdb::http::RateLimit {
                limit: Some(1000),
                remaining: Some(5),
                // the year 50000, in seconds since the epoch
                reset: Some(1_515_683_000_000),
            },
            ..answer(&mdblist::batch(
                &Key::parse(KEY).expect("key"),
                TitleKind::Film,
                &[501],
            ))
        },
        Response {
            rate: crate::tmdb::http::RateLimit {
                limit: None,
                remaining: None,
                reset: Some(i64::MAX),
            },
            ..status(429)
        },
        Response {
            retry_after: Some(Duration::from_secs(24 * 3600)),
            ..status(429)
        },
    ] {
        let mut w = keyed(NAMES);
        w.net.mdb_queue.push(Ok(far));
        the_round(&mut w);
        let asked = mdb_asked(&w).len();
        assert_eq!(asked, 1);
        at(&w, latest - 1);
        the_round(&mut w);
        assert_eq!(mdb_asked(&w).len(), asked, "still waiting");
        at(&w, latest);
        the_round(&mut w);
        assert!(mdb_asked(&w).len() > asked, "asked again the next day");
    }
}

/// The round's account keeps at most `SOURCES_KEPT` source names.
#[test]
fn the_sources_named_are_capped() {
    let mut mdb = Mdb::new(Key::parse(KEY));
    let many: std::collections::BTreeSet<String> = (0..200).map(|i| format!("s{i:03}")).collect();
    mdb.note_sources(many);
    mdb.note_sources(["another".to_string()].into());
    assert_eq!(
        mdb.take_round().sources.len(),
        super::super::ratings::SOURCES_KEPT
    );
}

/// The catalogue's answer with none of its films over the vote floor (its best by IMDb's
/// score are those few rated): "Top rated" comes from TMDB's films of the window, never
/// kept empty; a list TMDB gives no film for is the wish's failure, not kept.
#[test]
fn a_catalogue_under_the_vote_floor_falls_back_and_no_list_is_kept_empty() {
    if no_sqlite() {
        return;
    }
    let low: Vec<String> = (0..60)
        .map(|i| {
            format!(
                r#"{{"title":"Few Rated {i}","ids":{{"tmdbid":{}}},
                   "ratings":[{{"source":"imdb","value":9.9,"votes":{}}}]}}"#,
                920_000 + i,
                i % 7
            )
        })
        .collect();
    let body = format!(r#"{{"movies":[{}]}}"#, low.join(","));
    let mut w = matched("mdb-low-votes", true);
    w.net.mdb_queue.push(Ok(ok(body.as_bytes())));
    let list = List::TopRated {
        kind: TitleKind::Film,
        window: Window::Year,
        by: RatingSource::Imdb,
    };
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(
        ctl.explored,
        [ExploreDone::List {
            list,
            result: Ok(())
        }]
    );
    assert!(
        w.asked()
            .iter()
            .any(|(_, t, _)| t.starts_with("/3/discover/movie?"))
    );
    assert_eq!(tmdb_ids(&mut w, &list.key()), [910_001, 910_003, 910_005]);
    // a few over the floor of many: the same
    let mut some = low.clone();
    some[0] = r#"{"title":"Glass Harbour","ids":{"tmdbid":910001},
                 "ratings":[{"source":"imdb","value":8.1,"votes":900}]}"#
        .to_string();
    let body = format!(r#"{{"movies":[{}]}}"#, some.join(","));
    let mut w = matched("mdb-few-votes", true);
    w.net.mdb_queue.push(Ok(ok(body.as_bytes())));
    wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(tmdb_ids(&mut w, &list.key()), [910_001, 910_003, 910_005]);
    assert!(
        w.asked()
            .iter()
            .any(|(_, t, _)| t.starts_with("/3/discover/movie?"))
    );
    // TMDB's list empty: failed, nothing kept
    let mut w = matched("mdb-empty", true);
    w.net.queued.push(Ok(ok(br#"{"page":1,"results":[]}"#)));
    let (o, ctl) = wish(
        &mut w,
        vec![ExploreWish::List(List::Popular(TitleKind::Film))],
    );
    assert_eq!(o, Outcome::Done);
    assert!(matches!(
        ctl.explored.as_slice(),
        [ExploreDone::List {
            result: Err(ExploreFail::Unreachable(_)),
            ..
        }]
    ));
    assert_eq!(w.lib.explore_list("popular"), Ok(None));
}

/// When too few of the catalogue's films are left to make a list of.
#[test]
fn too_few_of_the_catalogue() {
    use super::super::explore::{CATALOG_FEWEST, too_few};
    assert!(too_few(0, 0) && too_few(0, 4));
    assert!(!too_few(3, 4), "a quiet week: most of it left");
    assert!(too_few(1, 4));
    assert!(too_few(CATALOG_FEWEST - 1, 40));
    assert!(!too_few(CATALOG_FEWEST, 40));
}

/// A `202`'s wait is read from its body (`retry_after`) before its header, at most
/// `BUILD_WAIT`.
#[test]
fn a_202_s_wait_is_read_from_its_body() {
    if no_sqlite() {
        return;
    }
    let list = List::TopRated {
        kind: TitleKind::Film,
        window: Window::Week,
        by: RatingSource::Imdb,
    };
    let building = |body: &str, header: Option<u64>| Response {
        body: body.as_bytes().to_vec(),
        retry_after: header.map(Duration::from_secs),
        ..status(202)
    };
    let mut w = matched("mdb-202-body", true);
    w.net.mdb_queue.push(Ok(building(
        r#"{"error":"Catalog is being built. Please retry shortly.","retry_after":5}"#,
        Some(12),
    )));
    w.net
        .mdb_queue
        .push(Ok(building(r#"{"retry_after":3600}"#, None)));
    let (_, ctl) = wish(&mut w, vec![ExploreWish::List(list)]);
    assert_eq!(
        ctl.sleeps
            .iter()
            .filter(|d| **d >= Duration::from_secs(1))
            .copied()
            .collect::<Vec<_>>(),
        [Duration::from_secs(5), super::super::explore::BUILD_WAIT]
    );
    assert_eq!(
        mdblist::read_retry_after(br#"{"retry_after":"7"}"#),
        Some(Duration::from_secs(7))
    );
    assert_eq!(mdblist::read_retry_after(br#"{"retry_after":-1}"#), None);
    assert_eq!(mdblist::read_retry_after(b"[]"), None);
}
