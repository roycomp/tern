// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Some seasons of a show asked of a stand-in Sonarr that keeps its series as the real one
//! would (a PUT changes what the next GET gives): invented answers in the shape its API v3
//! gives (ids, titles and paths made up). Every test checks that nothing was deleted and no
//! flag went from monitored to not.

use tern_core::json::{self, Value};
use tern_core::prefs::{ArrInstance, ArrUrl};

use super::super::http::{ArrRequest, ArrTransport, Method};
use super::*;
use crate::tmdb::http::{NetError, Response};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const TVDB: u32 = 81_189;

/// The lookup's show, Sonarr not having it: specials and two seasons.
const LOOKUP: &str = r#"[{"title":"An Invented Show","tvdbId":81189,"tmdbId":1396,"year":2008,"seasons":[{"seasonNumber":0,"monitored":false},{"seasonNumber":1,"monitored":true},{"seasonNumber":2,"monitored":true}],"images":[]}]"#;
/// The lookup's show, Sonarr having it as 42.
const LOOKUP_THERE: &str = r#"[{"title":"An Invented Show","tvdbId":81189,"id":42,"seasons":[]}]"#;
/// Sonarr's series 42: season 1 monitored and there, season 2 not, the specials not.
const SERIES: &str = r#"{"title":"An Invented Show","sortTitle":"invented show","status":"ended","overview":"Made up.","network":"None","airTime":"21:00","images":[{"coverType":"poster","url":"/MediaCover/42/poster.jpg"}],"seasons":[{"seasonNumber":0,"monitored":false,"statistics":{"episodeFileCount":0,"episodeCount":0,"totalEpisodeCount":3,"sizeOnDisk":0,"percentOfEpisodes":0.0}},{"seasonNumber":1,"monitored":true,"statistics":{"episodeFileCount":7,"episodeCount":7,"totalEpisodeCount":7,"sizeOnDisk":7340032000,"percentOfEpisodes":100.0}},{"seasonNumber":2,"monitored":false,"statistics":{"episodeFileCount":0,"episodeCount":0,"totalEpisodeCount":13,"sizeOnDisk":0,"percentOfEpisodes":0.0}}],"year":2008,"path":"/tv/An Invented Show","qualityProfileId":4,"seasonFolder":true,"monitored":true,"monitorNewItems":"all","useSceneNumbering":false,"runtime":47,"tvdbId":81189,"tvRageId":0,"tvMazeId":0,"seriesType":"standard","cleanTitle":"inventedshow","titleSlug":"an-invented-show","rootFolderPath":"/tv/","genres":["Drama"],"tags":[],"added":"2026-01-02T03:04:05Z","ratings":{"votes":1200,"value":8.3},"statistics":{"seasonCount":2,"episodeFileCount":7,"episodeCount":7,"totalEpisodeCount":23,"sizeOnDisk":7340032000,"percentOfEpisodes":100.0},"id":42}"#;
const PROFILES: &str = r#"[{"id":4,"name":"HD-1080p"}]"#;
const FOLDERS: &str = r#"[{"id":1,"path":"/tv/","freeSpace":1000000}]"#;

fn ok(status: u16, body: &str) -> Result<Response, NetError> {
    Ok(Response {
        status,
        body: body.as_bytes().to_vec(),
        ..Response::default()
    })
}

/// A stand-in Sonarr: the lookup's answer, its series 42 (a PUT replaces it unless
/// `deaf`), and every request kept.
struct Sonarr {
    lookup: &'static str,
    series: Value,
    deaf: bool,
    command: u16,
    seen: Vec<ArrRequest>,
}

impl Sonarr {
    fn new(lookup: &'static str, series: &str) -> Sonarr {
        Sonarr {
            lookup,
            series: json::parse(series.as_bytes()).expect("JSON"),
            deaf: false,
            command: 201,
            seen: Vec::new(),
        }
    }

    fn sent(&self, method: Method) -> Vec<(String, Value)> {
        self.seen
            .iter()
            .filter(|r| r.method == method)
            .map(|r| {
                let body = r.body.as_deref().unwrap_or(b"null");
                (r.target.clone(), json::parse(body).expect("JSON"))
            })
            .collect()
    }

    /// Nothing deleted, and no PUT clears a flag the series had set.
    fn harmless(&self, before: &Value) {
        assert!(self.seen.iter().all(|r| r.method != Method::Delete));
        for (_, put) in self.sent(Method::Put) {
            assert!(
                cleared(before, &put).is_empty(),
                "{:?}",
                cleared(before, &put)
            );
        }
    }
}

impl ArrTransport for Sonarr {
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
        self.seen.push(req.clone());
        match (req.method, req.path()) {
            (Method::Get, "/api/v3/series/lookup") => ok(200, self.lookup),
            (Method::Get, "/api/v3/series/42") => ok(200, &self.series.to_text()),
            (Method::Put, "/api/v3/series/42") => {
                if !self.deaf {
                    let body = req.body.as_deref().unwrap_or_default();
                    self.series = json::parse(body).expect("JSON");
                }
                ok(202, r#"{"id":42}"#)
            }
            (Method::Post, "/api/v3/command") => ok(self.command, r#"{"id":9}"#),
            (Method::Get, "/api/v3/qualityprofile") => ok(200, PROFILES),
            (Method::Get, "/api/v3/rootfolder") => ok(200, FOLDERS),
            (Method::Get, "/api/v3/languageprofile") => ok(404, ""),
            (Method::Post, "/api/v3/series") => ok(201, "{}"),
            _ => ok(404, ""),
        }
    }

    fn authority(&self) -> String {
        "192.0.2.11:8989".into()
    }
}

/// The `monitored` flags set in `before` and not in `after` (the show's, and its seasons'
/// by number).
fn cleared(before: &Value, after: &Value) -> Vec<String> {
    let on = |v: &Value| v.get("monitored").and_then(Value::as_bool) == Some(true);
    let mut out = Vec::new();
    if on(before) && !on(after) {
        out.push("show".to_string());
    }
    let seasons = |v: &Value| -> Vec<(Option<u32>, bool)> {
        v.get("seasons")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .map(|s| (s.get("seasonNumber").and_then(Value::as_u32), on(s)))
            .collect()
    };
    let now = seasons(after);
    for (n, was) in seasons(before) {
        if was && !now.iter().any(|(m, is)| *m == n && *is) {
            out.push(format!("season {n:?}"));
        }
    }
    out
}

/// `v` without its seasons' `monitored` flags and the show's.
fn without_flags(v: &Value) -> Value {
    let mut v = v.clone();
    v.remove("monitored");
    if let Value::Object(m) = &mut v
        && let Some((_, Value::Array(seasons))) = m.iter_mut().find(|(k, _)| k == "seasons")
    {
        for s in seasons.iter_mut() {
            s.remove("monitored");
        }
    }
    v
}

/// The seasons' numbers set monitored in `v`.
fn monitored_seasons(v: &Value) -> Vec<u32> {
    v.get("seasons")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter(|s| s.get("monitored").and_then(Value::as_bool) == Some(true))
        .filter_map(|s| s.get("seasonNumber").and_then(Value::as_u32))
        .collect()
}

fn instance(search: bool) -> ArrInstance {
    ArrInstance {
        url: ArrUrl::parse("http://192.0.2.11:8989"),
        api_key: Some(KEY.into()),
        search_on_add: search,
        ..ArrInstance::default()
    }
}

fn series() -> Value {
    json::parse(SERIES.as_bytes()).expect("JSON")
}

#[test]
fn a_show_not_there_is_added_with_one_season_monitored() {
    let mut t = Sonarr::new(LOOKUP, SERIES);
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![1]));
    assert_eq!(got, Ok(Outcome::Added));
    let posted = t.sent(Method::Post);
    let [(target, body)] = posted.as_slice() else {
        panic!("{posted:?}")
    };
    assert_eq!(target, "/api/v3/series");
    assert_eq!(monitored_seasons(body), vec![1]);
    assert_eq!(body.get("monitored"), Some(&Value::Bool(true)));
    assert_eq!(
        body.get("monitorNewItems").and_then(Value::as_str),
        Some("none")
    );
    let options = body.get("addOptions").expect("addOptions");
    assert_eq!(options.get("monitor"), None, "the seasons' own flags");
    assert_eq!(
        options
            .get("searchForMissingEpisodes")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        options.get("ignoreEpisodesWithFiles"),
        Some(&Value::Bool(false))
    );
    assert!(t.sent(Method::Put).is_empty());
    t.harmless(&series());
}

#[test]
fn the_specials_are_monitored_only_when_picked() {
    let mut t = Sonarr::new(LOOKUP, SERIES);
    let got = request_seasons(&mut t, &instance(false), TVDB, &Pick::Only(vec![2, 0]));
    assert_eq!(got, Ok(Outcome::Added));
    let posted = t.sent(Method::Post);
    assert_eq!(monitored_seasons(&posted[0].1), vec![0, 2]);
    let options = posted[0].1.get("addOptions").expect("addOptions");
    assert_eq!(
        options
            .get("searchForMissingEpisodes")
            .and_then(Value::as_bool),
        Some(false)
    );
}

#[test]
fn a_show_not_there_with_none_of_the_seasons_is_no_match_and_nothing_sent() {
    let mut t = Sonarr::new(LOOKUP, SERIES);
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![7]));
    assert_eq!(got, Err(Fail::NoMatch));
    assert!(t.seen.iter().all(|r| r.method == Method::Get));
}

#[test]
fn all_seasons_of_a_show_not_there_is_the_whole_show_s_request() {
    let mut t = Sonarr::new(LOOKUP, SERIES);
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::All);
    assert_eq!(got, Ok(Outcome::Added));
    let body = &t.sent(Method::Post)[0].1;
    let options = body.get("addOptions").expect("addOptions");
    assert_eq!(options.get("monitor").and_then(Value::as_str), Some("all"));
    assert_eq!(
        body.get("monitorNewItems").and_then(Value::as_str),
        Some("all"),
        "and the seasons to come"
    );
    // the lookup's own flags are left to Sonarr's `monitor: all`
    assert_eq!(monitored_seasons(body), vec![1, 2]);
}

#[test]
fn a_show_there_gains_a_season_and_nothing_else_changes() {
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    let before = series();
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![2]));
    assert_eq!(got, Ok(Outcome::Added));
    let puts = t.sent(Method::Put);
    let [(target, put)] = puts.as_slice() else {
        panic!("{puts:?}")
    };
    assert_eq!(
        target, "/api/v3/series/42",
        "no moveFiles, nothing else asked"
    );
    // only season 2's flag differs, every other member as Sonarr gave it
    assert_eq!(without_flags(put), without_flags(&before));
    assert_eq!(monitored_seasons(put), vec![1, 2]);
    assert_eq!(put.get("monitored"), Some(&Value::Bool(true)));
    // the GET, the PUT, the read-back, then the season's search
    let order: Vec<(Method, String)> = t
        .seen
        .iter()
        .map(|r| (r.method, r.target.clone()))
        .collect();
    assert_eq!(
        order,
        vec![
            (
                Method::Get,
                "/api/v3/series/lookup?term=tvdb%3A81189".into()
            ),
            (Method::Get, "/api/v3/series/42".into()),
            (Method::Put, "/api/v3/series/42".into()),
            (Method::Get, "/api/v3/series/42".into()),
            (Method::Post, "/api/v3/command".into()),
        ]
    );
    let command = &t.sent(Method::Post)[0].1;
    assert_eq!(
        command.to_text(),
        r#"{"name":"SeasonSearch","seriesId":42,"seasonNumber":2}"#
    );
    t.harmless(&before);
}

#[test]
fn all_seasons_of_a_show_there_leave_the_specials_and_search_the_whole_show() {
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    let before = series();
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::All);
    assert_eq!(got, Ok(Outcome::Added));
    let put = &t.sent(Method::Put)[0].1;
    assert_eq!(monitored_seasons(put), vec![1, 2]);
    assert_eq!(without_flags(put), without_flags(&before));
    assert_eq!(
        t.sent(Method::Post)[0].1.to_text(),
        r#"{"name":"SeriesSearch","seriesId":42}"#
    );
    t.harmless(&before);
}

#[test]
fn a_show_not_monitored_is_monitored_with_its_season() {
    let unmonitored = SERIES.replace(
        r#""monitorNewItems":"all","#,
        r#""monitorNewItems":"all","monitored":false,"#,
    );
    // the first `monitored` of the object is the show's: the later one is a duplicate
    let mut v = json::parse(unmonitored.as_bytes()).expect("JSON");
    v.set("monitored", Value::Bool(false));
    let mut t = Sonarr::new(LOOKUP_THERE, &v.to_text());
    let got = request_seasons(&mut t, &instance(false), TVDB, &Pick::Only(vec![1]));
    assert_eq!(got, Ok(Outcome::Added));
    let put = &t.sent(Method::Put)[0].1;
    assert_eq!(put.get("monitored"), Some(&Value::Bool(true)));
    assert_eq!(monitored_seasons(put), vec![1]);
    assert!(
        t.sent(Method::Post).is_empty(),
        "no search: the setting's off"
    );
    t.harmless(&v);
}

#[test]
fn seasons_monitored_already_are_searched_or_already_there() {
    // the setting says search: no change, a search
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![1]));
    assert_eq!(got, Ok(Outcome::Added));
    assert!(t.sent(Method::Put).is_empty());
    assert_eq!(t.sent(Method::Post).len(), 1);
    // it doesn't: nothing to do at all
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    let got = request_seasons(&mut t, &instance(false), TVDB, &Pick::Only(vec![1]));
    assert_eq!(got, Ok(Outcome::AlreadyThere));
    assert!(t.seen.iter().all(|r| r.method == Method::Get));
    // seasons it hasn't
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![5, 6]));
    assert_eq!(got, Err(Fail::NoMatch));
    assert!(t.seen.iter().all(|r| r.method == Method::Get));
}

#[test]
fn a_change_not_read_back_is_not_searched_for() {
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    t.deaf = true;
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![2]));
    assert_eq!(got, Err(Fail::Unreachable));
    assert!(t.sent(Method::Post).is_empty());
    t.harmless(&series());
}

#[test]
fn many_seasons_are_one_search_of_the_show() {
    let mut v = series();
    if let Value::Object(m) = &mut v
        && let Some((_, Value::Array(seasons))) = m.iter_mut().find(|(k, _)| k == "seasons")
    {
        for n in 3..=8 {
            seasons.push(Value::Object(vec![
                ("seasonNumber".into(), Value::Number(f64::from(n))),
                ("monitored".into(), Value::Bool(false)),
            ]));
        }
    }
    let mut t = Sonarr::new(LOOKUP_THERE, &v.to_text());
    let pick = Pick::Only((2..=8).collect());
    assert_eq!(
        request_seasons(&mut t, &instance(true), TVDB, &pick),
        Ok(Outcome::Added)
    );
    let posts = t.sent(Method::Post);
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0].1.get("name").and_then(Value::as_str),
        Some("SeriesSearch")
    );
    assert_eq!(
        monitored_seasons(&t.sent(Method::Put)[0].1),
        (1..=8).collect::<Vec<u32>>()
    );
    t.harmless(&v);
}

#[test]
fn a_refused_command_gives_its_message() {
    let mut t = Sonarr::new(LOOKUP_THERE, SERIES);
    t.command = 400;
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::Only(vec![1]));
    assert_eq!(got, Err(Fail::Refused("400".into())));
}

/// `SERIES` with its `monitorNewItems` as given (none: the field taken out, as Sonarr v3).
fn series_with_new_items(value: Option<&str>) -> Value {
    let mut v = series();
    match value {
        Some(x) => v.set("monitorNewItems", Value::String(x.into())),
        None => v.remove("monitorNewItems"),
    }
    v
}

#[test]
fn all_seasons_of_a_show_added_one_season_at_a_time_take_the_seasons_to_come() {
    // a one-season add left `none`: All sets `all`, with the seasons' flags and nothing else
    let before = series_with_new_items(Some("none"));
    let mut t = Sonarr::new(LOOKUP_THERE, &before.to_text());
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::All);
    assert_eq!(got, Ok(Outcome::Added));
    let put = &t.sent(Method::Put)[0].1;
    assert_eq!(
        put.get("monitorNewItems").and_then(Value::as_str),
        Some("all")
    );
    assert_eq!(monitored_seasons(put), vec![1, 2]);
    let mut a = without_flags(put);
    let mut b = without_flags(&before);
    a.remove("monitorNewItems");
    b.remove("monitorNewItems");
    assert_eq!(a, b, "only the flags and monitorNewItems differ");
    // read back before the search
    let methods: Vec<Method> = t.seen.iter().map(|r| r.method).collect();
    assert_eq!(
        methods,
        vec![
            Method::Get,
            Method::Get,
            Method::Put,
            Method::Get,
            Method::Post
        ]
    );
    t.harmless(&before);
    // every season monitored already, the seasons to come not: still a PUT of that alone
    let mut v = series_with_new_items(Some("none"));
    if let Value::Object(m) = &mut v
        && let Some((_, Value::Array(seasons))) = m.iter_mut().find(|(k, _)| k == "seasons")
    {
        for s in seasons.iter_mut().skip(1) {
            s.set("monitored", Value::Bool(true));
        }
    }
    let mut t = Sonarr::new(LOOKUP_THERE, &v.to_text());
    let got = request_seasons(&mut t, &instance(false), TVDB, &Pick::All);
    assert_eq!(got, Ok(Outcome::Added));
    let put = &t.sent(Method::Put)[0].1;
    let mut expected = v.clone();
    expected.set("monitorNewItems", Value::String("all".into()));
    assert_eq!(put, &expected);
    // the change not read back: no search
    let mut t = Sonarr::new(LOOKUP_THERE, &before.to_text());
    t.deaf = true;
    let got = request_seasons(&mut t, &instance(true), TVDB, &Pick::All);
    assert_eq!(got, Err(Fail::Unreachable));
    assert!(t.sent(Method::Post).is_empty());
}

#[test]
fn some_seasons_leave_the_seasons_to_come_and_a_v3_series_gets_no_new_field() {
    // Only: `none` kept as it was
    let before = series_with_new_items(Some("none"));
    let mut t = Sonarr::new(LOOKUP_THERE, &before.to_text());
    let got = request_seasons(&mut t, &instance(false), TVDB, &Pick::Only(vec![2]));
    assert_eq!(got, Ok(Outcome::Added));
    let put = &t.sent(Method::Put)[0].1;
    assert_eq!(
        put.get("monitorNewItems").and_then(Value::as_str),
        Some("none")
    );
    assert_eq!(without_flags(put), without_flags(&before));
    // Sonarr v3 (no such field): All adds none, and the read-back doesn't ask for it
    let before = series_with_new_items(None);
    let mut t = Sonarr::new(LOOKUP_THERE, &before.to_text());
    let got = request_seasons(&mut t, &instance(false), TVDB, &Pick::All);
    assert_eq!(got, Ok(Outcome::Added));
    let put = &t.sent(Method::Put)[0].1;
    assert_eq!(put.get("monitorNewItems"), None);
    assert_eq!(without_flags(put), without_flags(&before));
}
