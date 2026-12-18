// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A title's state and an instance's choices against a scripted transport: invented answers
//! in the shape Radarr's and Sonarr's API v3 gives (ids, names, paths and sizes made up), and
//! nothing but GETs sent.

use super::*;
use crate::arr::http::Method;
use crate::tmdb::http::{NetError, Response};

/// Answers each request by its path and query (the first rule that starts it), and keeps
/// every request.
struct Scripted {
    rules: Vec<(&'static str, Result<Response, NetError>)>,
    seen: Vec<ArrRequest>,
}

fn ok(status: u16, body: &str) -> Result<Response, NetError> {
    Ok(Response {
        status,
        body: body.as_bytes().to_vec(),
        ..Response::default()
    })
}

impl Scripted {
    fn new(rules: Vec<(&'static str, Result<Response, NetError>)>) -> Scripted {
        Scripted {
            rules,
            seen: Vec::new(),
        }
    }

    fn targets(&self) -> Vec<String> {
        self.seen.iter().map(|r| r.target.clone()).collect()
    }

    fn only_gets(&self) -> bool {
        self.seen
            .iter()
            .all(|r| r.method == Method::Get && r.body.is_none())
    }
}

impl ArrTransport for Scripted {
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
        self.seen.push(req.clone());
        self.rules
            .iter()
            .find(|(p, _)| req.target.starts_with(p))
            .map(|(_, r)| r.clone())
            .unwrap_or_else(|| ok(404, ""))
    }

    fn authority(&self) -> String {
        "192.0.2.10:7878".into()
    }
}

const FILM: u64 = 603;
const TVDB: u32 = 81_189;

fn film(json: &str, queue: &str) -> (Result<State, Fail>, Scripted) {
    let mut t = Scripted::new(vec![
        ("/api/v3/movie?tmdbId=603", ok(200, json)),
        ("/api/v3/queue/details?movieId=7", ok(200, queue)),
    ]);
    let s = film_state(&mut t, FILM);
    assert!(t.only_gets(), "{:?}", t.seen);
    (s, t)
}

#[test]
fn a_film_s_states_on_radarr() {
    // not there: one call
    let (s, t) = film("[]", "[]");
    assert_eq!(s, Ok(State::NotThere));
    assert_eq!(t.targets(), vec!["/api/v3/movie?tmdbId=603"]);
    // another film's answer is no answer of this one
    let (s, _) = film(r#"[{"id":7,"tmdbId":604,"hasFile":true}]"#, "[]");
    assert_eq!(s, Ok(State::NotThere));
    // a file: downloaded, the queue not asked
    let (s, t) = film(
        r#"[{"id":7,"tmdbId":603,"hasFile":true,"monitored":true}]"#,
        "[]",
    );
    assert_eq!(s, Ok(State::Downloaded { episodes: None }));
    assert_eq!(t.seen.len(), 1);
    // no hasFile, a movieFile: downloaded
    let (s, _) = film(r#"[{"id":7,"tmdbId":603,"movieFile":{"id":3}}]"#, "[]");
    assert_eq!(s, Ok(State::Downloaded { episodes: None }));
    // monitored, nothing queued: wanted, after asking the queue by its id
    let (s, t) = film(
        r#"[{"id":7,"tmdbId":603,"hasFile":false,"monitored":true}]"#,
        "[]",
    );
    assert_eq!(s, Ok(State::Wanted));
    assert_eq!(
        t.targets(),
        vec![
            "/api/v3/movie?tmdbId=603",
            "/api/v3/queue/details?movieId=7"
        ]
    );
    let (s, _) = film(
        r#"[{"id":7,"tmdbId":603,"hasFile":false,"monitored":false}]"#,
        "[]",
    );
    assert_eq!(s, Ok(State::Unmonitored));
    // downloading: 1 - sizeleft/size, the time left
    let (s, _) = film(
        r#"[{"id":7,"tmdbId":603,"hasFile":false,"monitored":true}]"#,
        r#"[{"id":40,"movieId":7,"size":4000000000,"sizeleft":1000000000,
             "timeleft":"00:12:30","status":"downloading","trackedDownloadState":"downloading"}]"#,
    );
    assert_eq!(
        s,
        Ok(State::Downloading {
            percent: 75,
            eta: Some(Duration::from_secs(750)),
            episodes: None
        })
    );
    // an unmonitored film being downloaded is downloading; a failed download doesn't count
    let (s, _) = film(
        r#"[{"id":7,"tmdbId":603,"hasFile":false,"monitored":false}]"#,
        r#"[{"movieId":7,"size":0,"sizeLeft":0,"status":"queued"}]"#,
    );
    assert_eq!(
        s,
        Ok(State::Downloading {
            percent: 0,
            eta: None,
            episodes: None
        })
    );
    let (s, _) = film(
        r#"[{"id":7,"tmdbId":603,"hasFile":false,"monitored":true}]"#,
        r#"[{"movieId":7,"size":10,"sizeleft":5,"trackedDownloadState":"failedPending"},
            {"movieId":8,"size":10,"sizeleft":5}]"#,
    );
    assert_eq!(s, Ok(State::Wanted), "failed, and another film's");
}

#[test]
fn a_show_s_states_on_sonarr_say_how_many_episodes() {
    let show = |json: &str, queue: &str| {
        let mut t = Scripted::new(vec![
            ("/api/v3/series?tvdbId=81189", ok(200, json)),
            ("/api/v3/queue/details?seriesId=12", ok(200, queue)),
        ]);
        let s = show_state(&mut t, TVDB);
        assert!(t.only_gets());
        (s, t.targets())
    };
    let (s, seen) = show("[]", "[]");
    assert_eq!(s, Ok(State::NotThere));
    assert_eq!(seen, vec!["/api/v3/series?tvdbId=81189"]);
    let stats = |files: u32, of: u32, monitored: bool| {
        format!(
            r#"[{{"id":12,"tvdbId":81189,"tmdbId":1396,"monitored":{monitored},
                "statistics":{{"episodeFileCount":{files},"episodeCount":{of},"totalEpisodeCount":62}}}}]"#
        )
    };
    let n = |files, episodes| Some(Episodes { files, episodes });
    // every episode there: downloaded, the queue not asked
    let (s, seen) = show(&stats(10, 10, true), "[]");
    assert_eq!(
        s,
        Ok(State::Downloaded {
            episodes: n(10, 10)
        })
    );
    assert_eq!(seen.len(), 1);
    // some: downloaded, so many of so many
    let (s, seen) = show(&stats(3, 10, true), "[]");
    assert_eq!(s, Ok(State::Downloaded { episodes: n(3, 10) }));
    assert_eq!(seen[1], "/api/v3/queue/details?seriesId=12");
    // two episodes downloading: their bytes together, the longest time left
    let (s, _) = show(
        &stats(3, 10, true),
        r#"[{"seriesId":12,"episodeId":1,"size":1000,"sizeleft":500,"timeleft":"1.02:00:00"},
            {"seriesId":12,"episodeId":2,"size":1000,"sizeleft":0,"timeleft":"00:00:00"}]"#,
    );
    assert_eq!(
        s,
        Ok(State::Downloading {
            percent: 75,
            eta: Some(Duration::from_secs(26 * 3600)),
            episodes: n(3, 10)
        })
    );
    let (s, _) = show(&stats(0, 10, true), "[]");
    assert_eq!(s, Ok(State::Wanted));
    let (s, _) = show(&stats(0, 0, false), "[]");
    assert_eq!(s, Ok(State::Unmonitored));
}

/// A series of Sonarr's (v4's shape, invented): specials not monitored, season 1 there,
/// season 2 monitored and partly there, season 3 not monitored and not there.
const SEASONS: &str = r#"[{"id":12,"tvdbId":81189,"tmdbId":1396,"monitored":true,
    "seasons":[
      {"seasonNumber":2,"monitored":true,"statistics":{"previousAiring":"2026-11-01T02:00:00Z","episodeFileCount":4,"episodeCount":8,"totalEpisodeCount":10,"sizeOnDisk":4000000000,"releaseGroups":["GRP"],"percentOfEpisodes":50.0}},
      {"seasonNumber":0,"monitored":false,"statistics":{"episodeFileCount":0,"episodeCount":0,"totalEpisodeCount":3,"sizeOnDisk":0,"percentOfEpisodes":0.0}},
      {"seasonNumber":1,"monitored":true,"statistics":{"episodeFileCount":10,"episodeCount":10,"totalEpisodeCount":10,"sizeOnDisk":9000000000,"percentOfEpisodes":100.0}},
      {"seasonNumber":3,"monitored":false,"statistics":{"episodeFileCount":0,"episodeCount":0,"totalEpisodeCount":12,"sizeOnDisk":0,"percentOfEpisodes":0.0}}],
    "statistics":{"seasonCount":3,"episodeFileCount":14,"episodeCount":18,"totalEpisodeCount":35}}]"#;

#[test]
fn a_show_s_seasons_with_what_each_has_and_downloads() {
    let mut t = Scripted::new(vec![
        ("/api/v3/series?tvdbId=81189", ok(200, SEASONS)),
        (
            "/api/v3/queue/details?seriesId=12",
            ok(
                200,
                r#"[{"seriesId":12,"episodeId":51,"seasonNumber":2,"size":10,"sizeleft":5},
                    {"seriesId":12,"episodeId":51,"seasonNumber":2,"size":10,"sizeleft":5},
                    {"seriesId":12,"episodeId":52,"episode":{"seasonNumber":2},"size":10},
                    {"seriesId":12,"episodeId":53,"seasonNumber":2,"status":"failed"},
                    {"seriesId":12,"episodeId":61,"seasonNumber":3,"trackedDownloadState":"importPending"},
                    {"seriesId":13,"episodeId":71,"seasonNumber":1}]"#,
            ),
        ),
    ]);
    let (state, seasons) = show(&mut t, TVDB).expect("an answer");
    assert!(t.only_gets());
    assert!(matches!(state, State::Downloading { .. }), "{state:?}");
    let season = |number, episodes, total, files, monitored, downloading| Season {
        number,
        episodes,
        total,
        files,
        monitored,
        downloading,
    };
    assert_eq!(
        seasons,
        vec![
            season(0, 0, 3, 0, false, 0),
            season(1, 10, 10, 10, true, 0),
            season(2, 8, 10, 4, true, 2),
            season(3, 0, 12, 0, false, 1),
        ]
    );
    let open: Vec<u16> = seasons
        .iter()
        .filter(|s| !s.complete())
        .map(|s| s.number)
        .collect();
    assert_eq!(open, vec![0, 2, 3]);
}

#[test]
fn a_show_s_seasons_when_all_is_there_or_sonarr_hasn_t_it() {
    // all there: the queue not read, none downloading
    let there = SEASONS.replace(
        r#""episodeFileCount":14,"episodeCount":18"#,
        r#""episodeFileCount":18,"episodeCount":18"#,
    );
    let mut t = Scripted::new(vec![("/api/v3/series?tvdbId=81189", ok(200, &there))]);
    let (state, seasons) = show(&mut t, TVDB).expect("an answer");
    assert!(matches!(state, State::Downloaded { .. }));
    assert_eq!(t.targets().len(), 1);
    assert!(seasons.iter().all(|s| s.downloading == 0));
    assert_eq!(seasons.len(), 4);
    // not Sonarr's: no seasons (TMDB's are the core's to ask)
    let mut t = Scripted::new(vec![("/api/v3/series?tvdbId=81189", ok(200, "[]"))]);
    assert_eq!(show(&mut t, TVDB), Ok((State::NotThere, Vec::new())));
    // a season without statistics or a number it can't be
    let odd = r#"[{"id":12,"tvdbId":81189,"seasons":[{"seasonNumber":1},{"seasonNumber":70000,"monitored":true},{"monitored":true}],
        "statistics":{"episodeFileCount":0,"episodeCount":0}}]"#;
    let mut t = Scripted::new(vec![
        ("/api/v3/series?tvdbId=81189", ok(200, odd)),
        ("/api/v3/queue/details", ok(200, "[]")),
    ]);
    let (_, seasons) = show(&mut t, TVDB).expect("an answer");
    assert_eq!(
        seasons,
        vec![Season {
            number: 1,
            ..Season::default()
        }]
    );
    assert!(seasons[0].complete(), "nothing listed: nothing missing");
    // TMDB's season of a show Sonarr hasn't: nothing there, never complete with episodes
    assert!(!Season::of_tmdb(1, 8).complete());
}

#[test]
fn the_key_refused_and_an_instance_that_doesn_t_answer() {
    for (answer, fail) in [
        (ok(401, ""), Fail::KeyRefused),
        (ok(403, ""), Fail::KeyRefused),
        (ok(500, ""), Fail::Unreachable),
        (ok(200, "<html>"), Fail::Unreachable),
        (ok(200, "{}"), Fail::Unreachable),
        (Err(NetError::Timeout), Fail::Unreachable),
    ] {
        let mut t = Scripted::new(vec![("/api/v3/", answer)]);
        assert_eq!(film_state(&mut t, FILM), Err(fail.clone()));
        assert_eq!(show_state(&mut t, TVDB), Err(fail.clone()));
        assert_eq!(choices(&mut t), Err(fail));
    }
    // the film there, its queue unanswered: no state rather than a wrong one
    let mut t = Scripted::new(vec![
        (
            "/api/v3/movie?tmdbId=603",
            ok(200, r#"[{"id":7,"tmdbId":603,"hasFile":false}]"#),
        ),
        ("/api/v3/queue", Err(NetError::Timeout)),
    ]);
    assert_eq!(film_state(&mut t, FILM), Err(Fail::Unreachable));
}

#[test]
fn the_choices_are_the_profiles_and_folders_a_setting_can_hold() {
    let long = "x".repeat(201);
    let profiles = format!(
        r#"[{{"id":1,"name":"Any","items":[{{"quality":{{"id":1}}}}]}},
            {{"id":4,"name":" HD-1080p "}},{{"id":0,"name":"no id"}},{{"name":"none"}},
            {{"id":6,"name":"{long}"}},{{"id":7,"name":"bad\u0007"}}]"#
    );
    let mut t = Scripted::new(vec![
        ("/api/v3/qualityprofile", ok(200, &profiles)),
        (
            "/api/v3/rootfolder",
            ok(
                200,
                r#"[{"id":1,"path":"/data/movies","accessible":true,"freeSpace":5000,"unmappedFolders":[]},
                    {"id":2,"path":"/data/uhd/"},{"id":3,"path":"/data/x","freeSpace":-1}]"#,
            ),
        ),
    ]);
    let c = choices(&mut t).expect("the choices");
    assert_eq!(
        c.profiles,
        vec![(1, "Any".to_string()), (4, "HD-1080p".to_string())]
    );
    assert_eq!(
        c.folders,
        vec![
            ("/data/movies".to_string(), Some(5000)),
            ("/data/uhd/".to_string(), None),
            ("/data/x".to_string(), None),
        ]
    );
    assert!(t.only_gets());
    assert_eq!(
        t.targets(),
        vec!["/api/v3/qualityprofile", "/api/v3/rootfolder"]
    );
    // a hundred at most
    let many: Vec<String> = (1..=150)
        .map(|i| format!(r#"{{"id":{i},"name":"P{i}"}}"#))
        .collect();
    let many = format!("[{}]", many.join(","));
    let mut t = Scripted::new(vec![
        ("/api/v3/qualityprofile", ok(200, &many)),
        ("/api/v3/rootfolder", ok(200, "[]")),
    ]);
    assert_eq!(
        choices(&mut t).expect("the choices").profiles.len(),
        MAX_CHOICES
    );
}

#[test]
fn a_time_span_as_dotnet_writes_it() {
    assert_eq!(span("00:12:30"), Some(Duration::from_secs(750)));
    assert_eq!(span("1.02:03:04"), Some(Duration::from_secs(93_784)));
    assert_eq!(span("00:00:01.5000000"), Some(Duration::from_secs(1)));
    for bad in [
        "",
        "12:30",
        "-00:00:01",
        "00:60:00",
        "a:b:c",
        "1:2:3:4",
        "24:00:00",
    ] {
        assert_eq!(span(bad), None, "{bad:?}");
    }
}
