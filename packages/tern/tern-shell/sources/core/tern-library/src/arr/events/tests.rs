// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The events read from invented payloads and history rows in the shape Radarr's and Sonarr's
//! API v3 gives them (names, ids and paths made up).

use super::*;
use tern_core::json;

fn parse(text: &str) -> Value {
    json::parse(text.as_bytes()).expect("JSON")
}

fn webhook(service: Service, text: &str) -> Option<ArrEvent> {
    from_webhook(service, &parse(text))
}

const FILM: &str = r#""movie":{"id":7,"title":"An Invented Film","year":2020,"folderPath":"/data/films/An Invented Film (2020)","tmdbId":603,"imdbId":"tt0000001"}"#;
const SHOW: &str = r#""series":{"id":3,"title":"An Invented Show","path":"/data/tv/An Invented Show","tvdbId":81189,"tmdbId":1399,"type":"standard"}"#;

fn film_title() -> TitleRef {
    TitleRef {
        folder: Some("/data/films/An Invented Film (2020)".into()),
        tmdb: Some(603),
        tvdb: None,
    }
}

fn show_title() -> TitleRef {
    TitleRef {
        folder: Some("/data/tv/An Invented Show".into()),
        tmdb: Some(1399),
        tvdb: Some(81189),
    }
}

#[test]
fn radarr_s_import_and_upgrade_from_a_webhook() {
    let first = format!(
        r#"{{"eventType":"Download",{FILM},"movieFile":{{"id":9,"relativePath":"film.mkv","path":"/data/films/An Invented Film (2020)/film.mkv","sourcePath":"/downloads/x/film.mkv"}},"isUpgrade":false,"instanceName":"Radarr"}}"#
    );
    assert_eq!(
        webhook(Service::Radarr, &first),
        Some(ArrEvent::Imported {
            title: film_title(),
            file: "/data/films/An Invented Film (2020)/film.mkv".into(),
            upgrade: false,
            replaced: vec![],
        })
    );
    let upgrade = format!(
        r#"{{"eventType":"Download",{FILM},"movieFile":{{"path":"/data/films/An Invented Film (2020)/film.2160p.mkv"}},"isUpgrade":true,"deletedFiles":[{{"path":"/data/films/An Invented Film (2020)/film.mkv","recycleBinPath":"/bin/film.mkv"}}]}}"#
    );
    assert_eq!(
        webhook(Service::Radarr, &upgrade),
        Some(ArrEvent::Imported {
            title: film_title(),
            file: "/data/films/An Invented Film (2020)/film.2160p.mkv".into(),
            upgrade: true,
            replaced: vec!["/data/films/An Invented Film (2020)/film.mkv".into()],
        })
    );
}

#[test]
fn radarr_s_rename_and_deletions_from_a_webhook() {
    let rename = format!(
        r#"{{"eventType":"Rename",{FILM},"renamedMovieFiles":[{{"path":"/data/films/An Invented Film (2020)/new.mkv","previousPath":"/data/films/An Invented Film (2020)/old.mkv"}},{{"path":"relative.mkv","previousPath":"/x/y.mkv"}}]}}"#
    );
    assert_eq!(
        webhook(Service::Radarr, &rename),
        Some(ArrEvent::Renamed {
            title: film_title(),
            files: vec![Renamed {
                path: "/data/films/An Invented Film (2020)/new.mkv".into(),
                previous: "/data/films/An Invented Film (2020)/old.mkv".into(),
            }],
        }),
        "a relative path is no path"
    );
    let delete = |reason: &str| {
        format!(
            r#"{{"eventType":"MovieFileDelete",{FILM},"movieFile":{{"path":"/data/films/An Invented Film (2020)/film.mkv"}},"deleteReason":"{reason}"}}"#
        )
    };
    assert_eq!(
        webhook(Service::Radarr, &delete("manual")),
        Some(ArrEvent::FileDeleted {
            title: film_title(),
            file: "/data/films/An Invented Film (2020)/film.mkv".into(),
            reason: DeleteReason::Manual,
        })
    );
    assert!(matches!(
        webhook(Service::Radarr, &delete("missingFromDisk")),
        Some(ArrEvent::FileDeleted {
            reason: DeleteReason::MissingFromDisk,
            ..
        })
    ));
    assert_eq!(
        webhook(Service::Radarr, &delete("upgrade")),
        None,
        "the upgrade's import names it"
    );
    for (files, expected) in [("true", true), ("false", false)] {
        let gone = format!(
            r#"{{"eventType":"MovieDelete",{FILM},"deletedFiles":{files},"movieFolderSize":1}}"#
        );
        assert_eq!(
            webhook(Service::Radarr, &gone),
            Some(ArrEvent::TitleDeleted {
                title: film_title(),
                files_deleted: expected,
            })
        );
    }
}

#[test]
fn a_test_another_event_or_another_app_s_payload_is_none() {
    let test = r#"{"eventType":"Test","movie":{"id":1,"title":"Test Title","year":1970,"folderPath":"C:\\testpath","tags":["test-tag"]},"remoteMovie":{"tmdbId":1234}}"#;
    assert_eq!(webhook(Service::Radarr, test), None);
    let grab = format!(r#"{{"eventType":"Grab",{FILM}}}"#);
    assert_eq!(webhook(Service::Radarr, &grab), None);
    let added = format!(r#"{{"eventType":"MovieAdded",{FILM}}}"#);
    assert_eq!(webhook(Service::Radarr, &added), None);
    // Sonarr's payload to Radarr's endpoint, and the other way round
    let sonarr = format!(
        r#"{{"eventType":"Download",{SHOW},"episodeFile":{{"path":"/data/tv/An Invented Show/Season 01/e01.mkv"}}}}"#
    );
    assert_eq!(webhook(Service::Radarr, &sonarr), None);
    let radarr =
        format!(r#"{{"eventType":"Download",{FILM},"movieFile":{{"path":"/data/films/x.mkv"}}}}"#);
    assert_eq!(webhook(Service::Sonarr, &radarr), None);
    assert_eq!(webhook(Service::Radarr, "[]"), None);
    assert_eq!(webhook(Service::Radarr, r#"{"eventType":7}"#), None);
}

#[test]
fn sonarr_s_events_from_a_webhook() {
    let import = format!(
        r#"{{"eventType":"Download",{SHOW},"episodes":[{{"id":1,"episodeNumber":1,"seasonNumber":1}}],"episodeFile":{{"path":"/data/tv/An Invented Show/Season 01/e01.mkv"}},"isUpgrade":false}}"#
    );
    assert_eq!(
        webhook(Service::Sonarr, &import),
        Some(ArrEvent::Imported {
            title: show_title(),
            file: "/data/tv/An Invented Show/Season 01/e01.mkv".into(),
            upgrade: false,
            replaced: vec![],
        })
    );
    let complete = format!(
        r#"{{"eventType":"Download",{SHOW},"episodeFiles":[{{"path":"/data/tv/An Invented Show/Season 01/e01.mkv"}}],"fileCount":1}}"#
    );
    assert_eq!(
        webhook(Service::Sonarr, &complete),
        None,
        "import-complete form"
    );
    let rename = format!(
        r#"{{"eventType":"Rename",{SHOW},"renamedEpisodeFiles":[{{"path":"/data/tv/An Invented Show/Season 01/S01E01.mkv","previousPath":"/data/tv/An Invented Show/Season 01/e01.mkv"}}]}}"#
    );
    assert!(matches!(
        webhook(Service::Sonarr, &rename),
        Some(ArrEvent::Renamed { files, .. }) if files.len() == 1
    ));
    let delete = format!(
        r#"{{"eventType":"EpisodeFileDelete",{SHOW},"episodeFile":{{"path":"/data/tv/An Invented Show/Season 01/e01.mkv"}},"deleteReason":"manualOverride"}}"#
    );
    assert!(matches!(
        webhook(Service::Sonarr, &delete),
        Some(ArrEvent::FileDeleted {
            reason: DeleteReason::ManualOverride,
            ..
        })
    ));
    let gone = format!(r#"{{"eventType":"SeriesDelete",{SHOW},"deletedFiles":true}}"#);
    assert_eq!(
        webhook(Service::Sonarr, &gone),
        Some(ArrEvent::TitleDeleted {
            title: show_title(),
            files_deleted: true,
        })
    );
    // an id of 0 is none
    let zero = r#"{"eventType":"SeriesDelete","series":{"path":"/data/tv/S","tvdbId":5,"tmdbId":0},"deletedFiles":false}"#;
    assert!(matches!(
        webhook(Service::Sonarr, zero),
        Some(ArrEvent::TitleDeleted {
            title: TitleRef {
                tmdb: None,
                tvdb: Some(5),
                ..
            },
            ..
        })
    ));
}

/// A Radarr's history row.
fn radarr_row(id: i64, kind: &str, data: &str, source: &str) -> String {
    format!(
        r#"{{"id":{id},"movieId":7,"sourceTitle":"{source}","date":"2026-12-01T10:00:{id:02}Z","eventType":"{kind}","data":{{{data}}},{FILM}}}"#
    )
}

#[test]
fn radarr_s_history_in_events_an_upgrade_paired() {
    let dir = "/data/films/An Invented Film (2020)";
    let rows = format!(
        "[{},{},{},{},{},{}]",
        radarr_row(10, "grabbed", r#""indexer":"x""#, "Some.Release"),
        radarr_row(
            11,
            "movieFileDeleted",
            r#""reason":"Upgrade""#,
            &format!("{dir}/old.mkv")
        ),
        radarr_row(
            12,
            "downloadFolderImported",
            &format!(r#""importedPath":"{dir}/new.mkv","droppedPath":"/downloads/new.mkv""#),
            "Some.Release"
        ),
        radarr_row(
            13,
            "movieFileRenamed",
            &format!(r#""path":"{dir}/renamed.mkv","sourcePath":"{dir}/new.mkv""#),
            &format!("{dir}/new.mkv")
        ),
        radarr_row(
            14,
            "movieFileDeleted",
            r#""reason":"Manual""#,
            &format!("{dir}/renamed.mkv")
        ),
        radarr_row(15, "downloadFailed", "", "Other.Release"),
    );
    let (events, cursor) = from_history(Service::Radarr, &parse(&rows), 9);
    assert_eq!(
        events,
        vec![
            ArrEvent::Imported {
                title: film_title(),
                file: format!("{dir}/new.mkv"),
                upgrade: true,
                replaced: vec![format!("{dir}/old.mkv")],
            },
            ArrEvent::Renamed {
                title: film_title(),
                files: vec![Renamed {
                    path: format!("{dir}/renamed.mkv"),
                    previous: format!("{dir}/new.mkv"),
                }],
            },
            ArrEvent::FileDeleted {
                title: film_title(),
                file: format!("{dir}/renamed.mkv"),
                reason: DeleteReason::Manual,
            },
        ]
    );
    assert_eq!(
        cursor,
        Some(Cursor {
            date: "2026-12-01T10:00:15Z".into(),
            id: 15
        })
    );
    // the rows up to the last handled are skipped (the date is taken again: `since` is >=)
    let (again, cursor) = from_history(Service::Radarr, &parse(&rows), 15);
    assert!(again.is_empty());
    assert_eq!(cursor, None);
    let (later, _) = from_history(Service::Radarr, &parse(&rows), 13);
    assert_eq!(later.len(), 1);
}

/// A Sonarr's history row of episode `ep`.
fn sonarr_row(id: i64, ep: i64, kind: &str, data: &str, source: &str) -> String {
    format!(
        r#"{{"id":{id},"seriesId":3,"episodeId":{ep},"sourceTitle":"{source}","date":"2026-12-01T10:00:{id:02}.5Z","eventType":"{kind}","data":{{{data}}},{SHOW}}}"#
    )
}

#[test]
fn sonarr_s_rows_per_episode_tell_each_file_once() {
    let dir = "/data/tv/An Invented Show/Season 01";
    let both = format!("{dir}/S01E01E02.mkv");
    let rows = format!(
        "[{},{},{},{},{},{},{},{}]",
        sonarr_row(
            20,
            101,
            "episodeFileDeleted",
            r#""reason":"Upgrade""#,
            &format!("{dir}/old.mkv")
        ),
        sonarr_row(
            21,
            102,
            "episodeFileDeleted",
            r#""reason":"Upgrade""#,
            &format!("{dir}/old.mkv")
        ),
        sonarr_row(
            22,
            101,
            "downloadFolderImported",
            &format!(r#""importedPath":"{both}""#),
            "x"
        ),
        sonarr_row(
            23,
            102,
            "downloadFolderImported",
            &format!(r#""importedPath":"{both}""#),
            "x"
        ),
        sonarr_row(
            24,
            103,
            "episodeFileDeleted",
            r#""reason":"MissingFromDisk""#,
            &format!("{dir}/e3.mkv")
        ),
        sonarr_row(
            25,
            104,
            "episodeFileDeleted",
            r#""reason":"MissingFromDisk""#,
            &format!("{dir}/e3.mkv")
        ),
        sonarr_row(
            26,
            105,
            "episodeFileRenamed",
            &format!(r#""path":"{dir}/b.mkv","sourcePath":"{dir}/a.mkv""#),
            "x"
        ),
        sonarr_row(
            27,
            106,
            "episodeFileRenamed",
            &format!(r#""path":"{dir}/b.mkv","sourcePath":"{dir}/a.mkv""#),
            "x"
        ),
    );
    let (events, cursor) = from_history(Service::Sonarr, &parse(&rows), 0);
    assert_eq!(
        events,
        vec![
            ArrEvent::Imported {
                title: show_title(),
                file: both.clone(),
                upgrade: true,
                replaced: vec![format!("{dir}/old.mkv")],
            },
            ArrEvent::FileDeleted {
                title: show_title(),
                file: format!("{dir}/e3.mkv"),
                reason: DeleteReason::MissingFromDisk,
            },
            ArrEvent::Renamed {
                title: show_title(),
                files: vec![Renamed {
                    path: format!("{dir}/b.mkv"),
                    previous: format!("{dir}/a.mkv"),
                }],
            },
        ]
    );
    assert_eq!(cursor.map(|c| c.id), Some(27));
}

#[test]
fn an_upgrade_s_deletion_at_the_end_waits_for_its_import() {
    let dir = "/data/tv/An Invented Show/Season 01";
    let rows = format!(
        "[{},{}]",
        sonarr_row(
            30,
            101,
            "downloadFolderImported",
            &format!(r#""importedPath":"{dir}/e1.mkv""#),
            "x"
        ),
        sonarr_row(
            31,
            102,
            "episodeFileDeleted",
            r#""reason":"Upgrade""#,
            &format!("{dir}/e2.mkv")
        ),
    );
    let (events, cursor) = from_history(Service::Sonarr, &parse(&rows), 0);
    assert_eq!(events.len(), 1);
    assert_eq!(cursor.map(|c| c.id), Some(30), "read again next time");
    // with a row after it, the deletion is no event
    let rows = format!(
        "[{},{}]",
        sonarr_row(
            31,
            102,
            "episodeFileDeleted",
            r#""reason":"Upgrade""#,
            &format!("{dir}/e2.mkv")
        ),
        sonarr_row(32, 103, "grabbed", "", "x"),
    );
    let (events, cursor) = from_history(Service::Sonarr, &parse(&rows), 0);
    assert!(events.is_empty());
    assert_eq!(cursor.map(|c| c.id), Some(32));
    // only the deletion: the cursor stays
    let rows = format!(
        "[{}]",
        sonarr_row(
            31,
            102,
            "episodeFileDeleted",
            r#""reason":"Upgrade""#,
            &format!("{dir}/e2.mkv")
        ),
    );
    assert_eq!(
        from_history(Service::Sonarr, &parse(&rows), 0),
        (vec![], None)
    );
}

#[test]
fn a_cursor_is_kept_as_text_and_a_strange_date_is_none() {
    let c = Cursor {
        date: "2026-12-01T10:00:00.1234567Z".into(),
        id: 42,
    };
    assert_eq!(Cursor::from_text(&c.to_text()), Some(c));
    assert_eq!(Cursor::from_text("42 2026-12-01 10:00"), None);
    assert_eq!(Cursor::from_text("x 2026-12-01T10:00:00Z"), None);
    assert!(!valid_date("2026-12-01T10:00:00Z&apikey=x"));
}

#[test]
fn the_instances_lists_of_titles_and_folders() {
    let films = r#"[
        {"id":1,"title":"A","path":"/data/films/A (2001)","tmdbId":11,"hasFile":true,"movieFile":{"path":"/data/films/A (2001)/a.mkv"}},
        {"id":2,"title":"B","path":"/data/films/B (2002)","tmdbId":12,"hasFile":false},
        {"id":3,"title":"No folder","tmdbId":13,"hasFile":true}
    ]"#;
    let t = titles_of(Service::Radarr, &parse(films));
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].file.as_deref(), Some("/data/films/A (2001)/a.mkv"));
    assert_eq!((t[0].tmdb, t[0].has_file), (Some(11), true));
    assert_eq!((t[1].tmdb, t[1].has_file), (Some(12), false));
    let shows = r#"[
        {"id":1,"path":"/data/tv/S","tvdbId":5,"tmdbId":0,"statistics":{"episodeFileCount":0}},
        {"id":2,"path":"/data/tv/T","tvdbId":6,"tmdbId":66,"statistics":{"episodeFileCount":4}},
        {"id":3,"path":"/data/tv/U","tvdbId":7}
    ]"#;
    let t = titles_of(Service::Sonarr, &parse(shows));
    assert_eq!(
        t.iter()
            .map(|t| (t.tvdb, t.tmdb, t.has_file))
            .collect::<Vec<_>>(),
        vec![
            (Some(5), None, false),
            (Some(6), Some(66), true),
            (Some(7), None, true)
        ]
    );
    assert_eq!(
        root_folders(&parse(r#"[{"id":1,"path":"/data/films/"},{"id":2}]"#)),
        vec!["/data/films/".to_string()]
    );
}

#[test]
fn an_event_s_debug_names_no_path_title_or_id() {
    let e = ArrEvent::Imported {
        title: film_title(),
        file: "/data/films/An Invented Film (2020)/film.mkv".into(),
        upgrade: true,
        replaced: vec!["/data/films/An Invented Film (2020)/old.mkv".into()],
    };
    let said = format!("{e:?} {:?}", e.title());
    assert!(
        !said.contains("data") && !said.contains("Invented") && !said.contains("603"),
        "{said}"
    );
}
