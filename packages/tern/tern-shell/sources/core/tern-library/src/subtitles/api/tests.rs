// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::tmdb::http::{SUBTITLES_FILE_HOST, request_bytes};

fn key() -> Key {
    Key::parse(" inventedKEY ").expect("a key")
}

fn target(title: &Title, hash: Option<&str>, forced: bool, page: u32) -> Option<String> {
    let q = Query {
        title,
        hash,
        languages: &["pt-br"],
        forced,
        page,
    };
    search(&key(), &q).map(|r| {
        assert_eq!(r.host, SUBTITLES_HOST);
        assert!(r.body.is_none() && r.bearer.is_none());
        r.target
    })
}

#[test]
fn a_key_a_header_can_hold() {
    assert!(Key::parse("  ").is_none());
    assert!(Key::parse("a b").is_none());
    assert!(Key::parse("a\r\nX: y").is_none());
    assert_eq!(format!("{:?}", key()), "Key(…)");
}

/// The parameters in order of their names, lower case, no default given, and nothing of the
/// file but its fingerprint.
#[test]
fn what_a_search_asks() {
    const H: Option<&str> = Some("0123456789abcdef");
    assert_eq!(
        target(&Title::Film { tmdb: 77 }, H, false, 1).as_deref(),
        Some(
            "/api/v1/subtitles?foreign_parts_only=exclude&languages=pt-br\
             &moviehash=0123456789abcdef&tmdb_id=77"
        )
    );
    let e = Title::Episode {
        show_tmdb: 5,
        season: 2,
        episode: 11,
    };
    assert_eq!(
        target(&e, None, true, 2).as_deref(),
        Some(
            "/api/v1/subtitles?episode_number=11&foreign_parts_only=only&languages=pt-br\
             &page=2&parent_tmdb_id=5&season_number=2"
        )
    );
    let named = Title::FilmNamed {
        title: " Paper & Boat ".into(),
        year: Some(2020),
    };
    assert_eq!(
        target(&named, H, false, 1).as_deref(),
        Some(
            "/api/v1/subtitles?foreign_parts_only=exclude&languages=pt-br\
             &moviehash=0123456789abcdef&query=paper%20%26%20boat&type=movie&year=2020"
        )
    );
    let named = Title::EpisodeNamed {
        show: "A Show".into(),
        season: 1,
        episode: 2,
    };
    assert_eq!(
        target(&named, None, false, 1).as_deref(),
        Some(
            "/api/v1/subtitles?episode_number=2&foreign_parts_only=exclude&languages=pt-br\
             &query=a%20show&season_number=1&type=episode"
        )
    );
    // a file nothing is known of: by its fingerprint, or not at all
    assert_eq!(
        target(&Title::Unknown, H, false, 1).as_deref(),
        Some(
            "/api/v1/subtitles?foreign_parts_only=exclude&languages=pt-br\
             &moviehash=0123456789abcdef&moviehash_match=only"
        )
    );
    assert_eq!(target(&Title::Unknown, None, false, 1), None);
    // two codes of one language
    let q = Query {
        title: &Title::Film { tmdb: 1 },
        hash: None,
        languages: &["es", "sp"],
        forced: false,
        page: 1,
    };
    let r = search(&key(), &q).expect("a request");
    assert!(r.target.contains("languages=es%2Csp&"), "{}", r.target);
}

#[test]
fn a_login_and_a_download_in_their_bodies_only() {
    let r = login(&key(), "someone", "p\"w d");
    assert_eq!(
        (r.host, r.target.as_str()),
        (SUBTITLES_HOST, "/api/v1/login")
    );
    assert_eq!(
        r.body.as_deref(),
        Some(&br#"{"username":"someone","password":"p\"w d"}"#[..])
    );
    let shown = format!("{r:?}");
    assert!(
        !shown.contains("someone") && !shown.contains("p\"w"),
        "{shown}"
    );
    let l = Login {
        token: "tok.en".into(),
        host: SUBTITLES_VIP_HOST,
    };
    assert!(!format!("{l:?}").contains("tok"));
    let r = download(&key(), Some(&l), 9_000_000_001);
    assert_eq!(r.host, SUBTITLES_VIP_HOST);
    let sent = String::from_utf8(request_bytes(&r)).expect("text");
    assert!(sent.starts_with("POST /api/v1/download HTTP/1.1\r\n"));
    assert!(sent.contains("Authorization: Bearer tok.en\r\n"));
    assert!(sent.contains("Api-Key: inventedKEY\r\n"));
    assert!(sent.ends_with(r#"{"file_id":9000000001,"sub_format":"srt"}"#));
    let guest = download(&key(), None, 5);
    assert_eq!((guest.host, guest.bearer), (SUBTITLES_HOST, None));
}

#[test]
fn a_page_read_tolerantly() {
    let body = br#"{"total_pages":3,"total_count":120,"per_page":50,"page":1,"data":[
      {"id":"1","type":"subtitle","attributes":{"language":"pt-BR","download_count":1234,
       "hearing_impaired":false,"fps":23.976,"from_trusted":true,"foreign_parts_only":false,
       "ai_translated":false,"machine_translated":false,"release":"Paper.Boat.2020.WEB-GRP",
       "nb_cd":1,"moviehash_match":true,
       "feature_details":{"tmdb_id":77,"season_number":null},
       "files":[{"file_id":501,"cd_number":1,"file_name":"Paper.Boat.srt"}]}},
      {"attributes":{"language":"en","files":[{"file_id":"502"}],"fps":0,"download_count":"7"}},
      {"attributes":{"language":"en","nb_cd":2,"files":[{"file_id":503},{"file_id":504}],
       "feature_details":{"parent_tmdb_id":5,"season_number":0,"episode_number":3}}},
      {"attributes":{"language":"en","files":[]}},
      {"attributes":{"files":[{"file_id":505}]}},
      {"attributes":{"language":"en","files":[{"file_id":-3}]}},
      {"attributes":{"language":"en","files":[{"file_id":"9007199254740993"}]}},
      {"attributes":{"language":"en","files":[{"file_id":1.5}]}},
      {"attributes":null}, null, 7, "x"
    ]}"#;
    let p = read_page(body).expect("read");
    assert_eq!(p.pages, 3);
    assert_eq!(p.entries.len(), 3);
    assert_eq!(
        p.entries[0],
        Entry {
            file: 501,
            language: "pt-br".into(),
            hash_match: true,
            release: "Paper.Boat.2020.WEB-GRP".into(),
            file_name: "Paper.Boat.srt".into(),
            fps: Some(23.976),
            trusted: true,
            downloads: 1234,
            discs: 1,
            tmdb: Some(77),
            ..Entry::default()
        }
    );
    assert_eq!((p.entries[1].file, p.entries[1].fps), (502, None));
    assert_eq!(p.entries[1].downloads, 7);
    let e = &p.entries[2];
    assert_eq!((e.discs, e.show_tmdb), (2, Some(5)));
    assert_eq!((e.season, e.episode), (Some(0), Some(3)));
    assert_eq!(read_page(br#"{"data":[]}"#).map(|p| p.entries.len()), Ok(0));
}

#[test]
fn hostile_pages_are_cut_or_nonsense() {
    for bad in [
        &b""[..],
        b"<html>blocked</html>",
        b"{}",
        b"[]",
        br#"{"data":{}}"#,
        br#"{"data":"x"}"#,
        br#"{"data":[{"#,
    ] {
        assert_eq!(read_page(bad).err(), Some(Fault::Nonsense));
        assert!(read_login(bad).is_err());
        assert!(read_link(bad, 0).is_err());
    }
    let long = "é".repeat(5000);
    let one = format!(
        r#"{{"attributes":{{"language":"en","release":"{long}","files":[{{"file_id":1,"file_name":"{long}"}}]}}}}"#
    );
    let many = format!(r#"{{"data":[{}]}}"#, vec![one; 300].join(","));
    let p = read_page(many.as_bytes()).expect("read");
    assert_eq!(p.entries.len(), MAX_ENTRIES);
    assert_eq!(p.entries[0].release.chars().count(), MAX_TEXT);
    assert_eq!(p.entries[0].file_name.chars().count(), MAX_TEXT);
}

#[test]
fn a_login_s_token_and_host() {
    let l = read_login(br#"{"user":{"allowed_downloads":20},"base_url":"vip-api.opensubtitles.com","token":"a.b.c","status":200}"#)
        .expect("read");
    assert_eq!((l.token.as_str(), l.host), ("a.b.c", SUBTITLES_VIP_HOST));
    for (host, taken) in [
        ("api.opensubtitles.com", SUBTITLES_HOST),
        ("evil.example.org", SUBTITLES_HOST),
        ("vip-api.opensubtitles.com.example.org", SUBTITLES_HOST),
        ("", SUBTITLES_HOST),
    ] {
        let body = format!(r#"{{"token":"t","base_url":"{host}"}}"#);
        assert_eq!(read_login(body.as_bytes()).map(|l| l.host), Ok(taken));
    }
    for bad in [
        r#"{"token":""}"#.to_string(),
        r#"{"token":"a\r\nX: y"}"#.to_string(),
        r#"{"token":7}"#.to_string(),
        format!(r#"{{"token":"{}"}}"#, "a".repeat(5000)),
    ] {
        assert_eq!(read_login(bad.as_bytes()).err(), Some(Fault::Nonsense));
    }
}

#[test]
fn a_link_only_to_the_provider_s_hosts() {
    let read = |link: &str| {
        read_link(
            format!(r#"{{"link":"{link}","remaining":4}}"#).as_bytes(),
            0,
        )
    };
    let l = read("https://www.opensubtitles.com/download/ABC/x.srt").expect("its own");
    assert_eq!(l.left, Some(4));
    assert_eq!(l.request.host, SUBTITLES_FILE_HOST);
    assert_eq!(l.request.target, "/download/ABC/x.srt");
    assert!(l.request.api_key.is_none() && l.request.bearer.is_none());
    for bad in [
        "http://www.opensubtitles.com/x.srt",
        "https://example.org/x.srt",
        "https://image.tmdb.org/x.srt",
        "https://api.mdblist.com/x.srt",
        "https://127.0.0.1/x.srt",
        "https://www.opensubtitles.com@example.org/x.srt",
        "https://www.opensubtitles.com.example.org/x.srt",
        "file:///storage/x.srt",
        "//www.opensubtitles.com/x.srt",
    ] {
        assert_eq!(read(bad).err(), Some(Fault::Nonsense), "{bad}");
    }
    assert_eq!(
        read_link(
            br#"{"link":"https://www.opensubtitles.com/a","remaining":-1}"#,
            0
        )
        .map(|l| l.left),
        Ok(Some(0))
    );
    assert_eq!(
        read_link(br#"{"link":"https://www.opensubtitles.com/a"}"#, 0).map(|l| l.left),
        Ok(None)
    );
}

/// 2026-12-22 16:30:00 UTC.
const NOW: i64 = 1_797_957_000;

#[test]
fn a_day_s_limit_and_its_end() {
    let limit = |body: &str| {
        let r = Response {
            status: 406,
            body: body.as_bytes().to_vec(),
            ..Response::default()
        };
        match fault(Asked::Download, &r, NOW) {
            Some(Fault::Limit { resets_in }) => resets_in.map(|d| d.as_secs()),
            other => panic!("{other:?}"),
        }
    };
    let end = r#"{"requests":21,"remaining":-1,"message":"…","reset_time":"07 hours and 30 minutes","reset_time_utc":"2026-12-23T00:00:00.000Z"}"#;
    assert_eq!(limit(end), Some(27_000));
    assert_eq!(
        limit(r#"{"reset_time":"7 hours and 30 minutes"}"#),
        Some(27_000)
    );
    assert_eq!(
        limit(r#"{"reset_time":"1 hour, 1 minute and 5 seconds"}"#),
        Some(3_665)
    );
    // the box's clock is wrong: the words still say it
    assert_eq!(
        limit(r#"{"reset_time_utc":"2031-01-01T00:00:00.000Z","reset_time":"2 hours"}"#),
        Some(7_200)
    );
    for unsaid in [
        "",
        "{}",
        r#"{"reset_time_utc":"2026-12-01T00:00:00Z"}"#,
        r#"{"reset_time_utc":"tomorrow","reset_time":"soon"}"#,
        r#"{"reset_time":"900 hours"}"#,
        r#"{"reset_time":"hours"}"#,
        r#"{"reset_time_utc":"2026-13-41T99:99:99.000Z"}"#,
        r#"{"reset_time_utc":"2026-12-2é00:00:00"}"#,
    ] {
        assert_eq!(limit(unsaid), None, "{unsaid}");
    }
    // told with a success's status and no link
    assert_eq!(
        read_link(br#"{"remaining":0,"reset_time":"2 hours"}"#, NOW).err(),
        Some(Fault::Limit {
            resets_in: Some(Duration::from_secs(7_200))
        })
    );
    assert_eq!(
        read_link(br#"{"remaining":3}"#, NOW).err(),
        Some(Fault::Nonsense)
    );
}

#[test]
fn times_since_the_epoch() {
    for (t, s) in [
        ("1970-01-01T00:00:00Z", 0),
        ("2000-02-29T12:00:00Z", 951_825_600),
        ("2026-12-22T16:30:00.000Z", NOW),
    ] {
        assert_eq!(utc_seconds(t), Some(s), "{t}");
    }
}

#[test]
fn what_each_status_means() {
    let f = |asked, status| {
        fault(
            asked,
            &Response {
                status,
                retry_after: Some(Duration::from_secs(2)),
                ..Response::default()
            },
            NOW,
        )
    };
    use Asked::*;
    for asked in [Search, Login, Download, Link] {
        assert_eq!(f(asked, 200), None);
        assert_eq!(
            f(asked, 429),
            Some(Fault::Busy {
                wait: Some(Duration::from_secs(2))
            })
        );
        assert_eq!(f(asked, 502), Some(Fault::Down));
        assert_eq!(f(asked, 400), Some(Fault::Nonsense));
    }
    assert_eq!(f(Search, 401), Some(Fault::Key));
    assert_eq!(f(Search, 403), Some(Fault::Key));
    assert_eq!(f(Login, 401), Some(Fault::Login));
    assert_eq!(f(Login, 403), Some(Fault::Key));
    assert_eq!(f(Download, 401), Some(Fault::Login));
    assert_eq!(f(Download, 403), Some(Fault::Key));
    assert_eq!(f(Download, 406), Some(Fault::Limit { resets_in: None }));
    assert_eq!(f(Link, 410), Some(Fault::Gone));
    assert_eq!(f(Link, 404), Some(Fault::Gone));
    assert_eq!(f(Search, 406), Some(Fault::Nonsense));
    for (e, want) in [
        (NetError::Connect("x".into()), Fault::Network),
        (NetError::Timeout, Fault::Network),
        (NetError::Io("x".into()), Fault::Network),
        (NetError::TooLarge, Fault::TooLarge),
        (NetError::Redirect, Fault::Nonsense),
        (NetError::BadResponse("x"), Fault::Nonsense),
        (NetError::Refused, Fault::Nonsense),
    ] {
        assert_eq!(Fault::from(e), want);
    }
}

/// What is sent of a file: its match's id, else an id its name holds, else its title; never a
/// name that isn't one.
#[test]
fn what_a_file_is_to_the_provider() {
    use TitleKind::{Film, Show};
    let of = |path: &str, matched| Title::of(&recognise(path, PlaceKind::Auto), matched);
    let film = "Paper Boat (2020)/Paper.Boat.2020.1080p.BluRay.x264-GRP.mkv";
    assert_eq!(of(film, Some((Film, 77))), Title::Film { tmdb: 77 });
    assert_eq!(
        of(film, None),
        Title::FilmNamed {
            title: "Paper Boat".into(),
            year: Some(2020)
        }
    );
    // a match of another kind, or an id that is none
    for bad in [(Show, 77), (Film, 0), (Film, -4), (Film, i64::MAX)] {
        assert!(matches!(of(film, Some(bad)), Title::FilmNamed { .. }));
    }
    assert_eq!(
        of("Paper Boat (2020) [tmdbid-9].mkv", None),
        Title::Film { tmdb: 9 }
    );
    let episode = "A Show/Season 2/A.Show.S02E03E04.720p.mkv";
    assert_eq!(
        of(episode, Some((Show, 5))),
        Title::Episode {
            show_tmdb: 5,
            season: 2,
            episode: 3
        }
    );
    assert_eq!(
        of(episode, None),
        Title::EpisodeNamed {
            show: "A Show".into(),
            season: 2,
            episode: 3
        }
    );
    assert_eq!(
        of("A Show/A Show - 2021-03-14.mkv", Some((Show, 5))),
        Title::Unknown
    );
    let unknown = Recognised::Unknown {
        name: "private words".into(),
    };
    assert_eq!(Title::of(&unknown, None), Title::Unknown);
}
