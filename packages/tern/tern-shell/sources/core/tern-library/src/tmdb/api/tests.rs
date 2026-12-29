// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! TMDB's answers written by hand, with made-up titles and people, in the shapes the API
//! documents (docs/logs/2026-12-15-library-research.md, A); none copied from a real answer.

use super::*;

pub(crate) const V3_KEY: &str = "0123456789abcdef0123456789abcdef";

pub(crate) fn ctx(language: &str) -> Context {
    Context {
        key: Key::parse(V3_KEY).expect("a key"),
        language: language.into(),
        adult: false,
        backdrop: BackdropSize::Original,
        region: "US".into(),
        english_only: true,
    }
}

pub(crate) const SEARCH: &str = r#"{"page":1,"total_pages":1,"total_results":3,"results":[
 {"id":501,"title":"The Paper Boat","original_title":"Le Bateau de Papier","release_date":"2011-04-02","popularity":12.5,"adult":false},
 {"id":502,"title":"The Paper Boat","original_title":"The Paper Boat","release_date":"1987-09-30","popularity":3.25},
 {"id":503,"title":"Paper Boats Forever","release_date":"","popularity":1},
 {"id":"x","title":"Broken"},
 {"title":"No id"}
]}"#;

pub(crate) const MOVIE: &str = r#"{
 "id":501,"imdb_id":"tt0000501","title":"The Paper Boat","original_title":"Le Bateau de Papier",
 "release_date":"2011-04-02","runtime":104,"overview":"A child folds a boat that sails to the sea.",
 "genres":[{"id":18,"name":"Drama"},{"id":12,"name":"Adventure"}],
 "poster_path":"/fallbackposter.jpg","backdrop_path":"/fallbackbackdrop.jpg",
 "release_dates":{"results":[
   {"iso_3166_1":"FR","release_dates":[{"type":3,"certification":"U"}]},
   {"iso_3166_1":"US","release_dates":[{"type":1,"certification":""},{"type":4,"certification":"PG"},{"type":3,"certification":"PG-13"}]},
   {"iso_3166_1":"DE","release_dates":[{"type":5,"certification":"6"}]}
 ]},
 "credits":{"cast":[
   {"id":91,"name":"Ada Marlow","character":"Pilot","order":1,"profile_path":null},
   {"id":90,"name":"Ben Ortiz","character":"The Child","order":0,"profile_path":"/ben.jpg"},
   {"id":90,"name":"Ben Ortiz","character":"Older Child","order":2,"profile_path":"/ben.jpg"},
   {"id":92,"name":"Cleo Vance","order":3,"profile_path":"/cleo.jpg"}
 ],"crew":[
   {"id":95,"name":"Dara Quill","job":"Director"},
   {"id":96,"name":"Eli Stone","job":"Writer"},
   {"id":95,"name":"Dara Quill","job":"Director"},
   {"id":93,"name":"Hana Roe","job":"Novel"},
   {"id":94,"name":"Ivo Lund","job":"Screenplay"},
   {"id":95,"name":"Dara Quill","job":"Screenplay"},
   {"id":96,"name":"Eli Stone","job":"Screenplay"}
 ]},
 "images":{
   "posters":[
     {"file_path":"/posteren.jpg","iso_639_1":"en","vote_average":5.0,"vote_count":3},
     {"file_path":"/posterfr.jpg","iso_639_1":"fr","vote_average":4.0,"vote_count":1},
     {"file_path":"/posternone.jpg","iso_639_1":null,"vote_average":9.0},
     {"file_path":"/posteren2.jpg","iso_639_1":"en","vote_average":6.5,"vote_count":2},
     {"file_path":"/posterde.jpg","iso_639_1":"de","vote_average":10}
   ],
   "backdrops":[{"file_path":"/backdropnone.jpg","iso_639_1":null}],
   "logos":[{"file_path":"/logo.png","iso_639_1":"en"},{"file_path":"/../bad.png","iso_639_1":"en","vote_average":10}]
 },
 "external_ids":{"imdb_id":"tt0000501"}
}"#;

pub(crate) const TV: &str = r#"{
 "id":701,"name":"Harbour Lights","original_name":"Harbour Lights","first_air_date":"2019-01-15",
 "overview":"A lighthouse keeper and her neighbours.","episode_run_time":[0,42],
 "genres":[{"name":"Drama"}],"created_by":[{"id":97,"name":"Fen Hale"}],
 "content_ratings":{"results":[{"iso_3166_1":"US","rating":"TV-14"},{"iso_3166_1":"JP","rating":"PG12"}]},
 "credits":{"cast":[{"id":98,"name":"Gil Park","character":"Keeper","order":0}]},
 "images":{"posters":[],"backdrops":[],"logos":[]},
 "poster_path":"/tvposter.jpg",
 "external_ids":{"imdb_id":"tt0000701"}
}"#;

pub(crate) const SEASON: &str = r#"{
 "season_number":1,"name":"Season 1","overview":"The first winter.","air_date":"2019-01-15",
 "poster_path":"/s1.jpg",
 "episodes":[
   {"episode_number":1,"name":"Fog","overview":"The light fails.","air_date":"2019-01-15","runtime":44,"still_path":"/e1.jpg"},
   {"episode_number":2,"name":"Tide","air_date":"2019-01-22","runtime":null,"still_path":null},
   {"episode_number":-1,"name":"Broken"}
 ]
}"#;

#[test]
fn keys_by_their_shape() {
    assert_eq!(
        Key::parse(&format!(" {V3_KEY} ")),
        Some(Key::ApiKey(V3_KEY.into()))
    );
    assert!(matches!(
        Key::parse("eyJhbGciOiJIUzI1NiJ9.e30.sig"),
        Some(Key::Bearer(_))
    ));
    assert!(matches!(
        Key::parse("0123456789abcdef0123456789abcdeg"),
        Some(Key::Bearer(_))
    ));
    assert_eq!(Key::parse("  "), None);
    assert!(!format!("{:?}", Key::parse(V3_KEY)).contains("0123"));
}

#[test]
fn requests_carry_the_name_the_year_and_nothing_else() {
    let c = ctx("en-US");
    let r = c.search_movie("Paper Boat", Some(2011), true);
    assert_eq!(r.host, API_HOST);
    assert_eq!(
        r.target,
        format!(
            "/3/search/movie?query=Paper%20Boat&include_adult=false&language=en-US&page=1&\
             primary_release_year=2011&api_key={V3_KEY}"
        )
    );
    assert_eq!(r.bearer, None);
    assert!(!r.redacted().contains(V3_KEY));
    let r = c.search_movie("Paper Boat", Some(2011), false);
    assert!(!r.target.contains("2011"));
    let r = c.search_tv("Harbour Lights", Some(2019), true);
    assert!(r.target.starts_with("/3/search/tv?query=Harbour%20Lights&"));
    assert!(r.target.contains("first_air_date_year=2019"));
    let bearer = Context {
        key: Key::Bearer("tok".into()),
        ..ctx("fr-FR")
    };
    let r = bearer.movie(501);
    assert_eq!(
        r.target,
        "/3/movie/501?language=fr-FR&append_to_response=release_dates%2Ccredits%2Cimages%2C\
         external_ids&include_image_language=fr%2Cen%2Cnull"
    );
    assert_eq!(r.bearer.as_deref(), Some("tok"));
    assert!(
        bearer
            .tv(701)
            .target
            .contains("content_ratings%2Ccredits%2Cimages%2Cexternal_ids")
    );
    assert!(
        c.tv(701)
            .target
            .contains("include_image_language=en%2Cnull")
    );
    assert!(
        c.season(701, 3)
            .target
            .starts_with("/3/tv/701/season/3?language=en-US")
    );
    assert!(
        c.find_imdb("tt0000501/../x")
            .target
            .starts_with("/3/find/tt0000501x?")
    );
    let adult = Context {
        adult: true,
        ..ctx("en")
    };
    assert!(
        adult
            .search_movie("x", None, true)
            .target
            .contains("include_adult=true")
    );
}

#[test]
fn pictures_only_by_tmdb_s_own_paths() {
    let r = picture(POSTER, "/abc_D-9.jpg").expect("a path");
    assert_eq!(
        (r.host, r.target.as_str(), r.bearer),
        (IMAGE_HOST, "/t/p/w342/abc_D-9.jpg", None)
    );
    for bad in [
        "abc.jpg",
        "/../x.jpg",
        "/a/b.jpg",
        "/",
        "/.x",
        "/a b.jpg",
        "/a?.jpg",
    ] {
        assert_eq!(picture(POSTER, bad), None, "{bad}");
    }
    assert_eq!(picture("w342/..", "/a.jpg"), None);
    // a logo that is a drawing: the image server's .png of it
    let drawn = picture(LOGO, "/abc.svg").expect("a path");
    assert_eq!(drawn.target, "/t/p/w500/abc.png");
    // the sizes the library uses, the underscores of the 4K box among them; no other
    for (size, segment) in [
        (backdrop(BackdropSize::P720), "w1280"),
        (backdrop(BackdropSize::P1080), "w1920"),
        (backdrop(BackdropSize::Uhd), "w3840_and_h2160_bestv2"),
        (backdrop(BackdropSize::Original), "original"),
        (BACKDROP_PREVIEW, "w780"),
        (LOGO, "w500"),
        (STILL, "w300"),
    ] {
        let r = picture(size, "/b.jpg").expect("a size the library uses");
        assert_eq!(r.target, format!("/t/p/{segment}/b.jpg"));
    }
    for bad in [
        "w92",
        "w3840",
        "w1920_and_h1080_bestv2",
        "",
        "W342",
        "w342 ",
    ] {
        assert_eq!(picture(bad, "/a.jpg"), None, "{bad}");
    }
    assert!(may_refuse("w1920") && may_refuse("w3840_and_h2160_bestv2"));
    assert!(!may_refuse("w1280") && !may_refuse("original") && !may_refuse("w342"));
}

#[test]
fn search_results_are_read_and_broken_ones_skipped() {
    let r = read_search(TitleKind::Film, SEARCH.as_bytes()).expect("read");
    assert_eq!(r.len(), 3);
    assert_eq!(
        r[0],
        Found {
            id: 501,
            title: "The Paper Boat".into(),
            original_title: Some("Le Bateau de Papier".into()),
            year: Some(2011),
            popularity: 12.5
        }
    );
    assert_eq!(r[2].year, None);
    assert_eq!(
        read_search(TitleKind::Film, b"{\"status_code\":7}"),
        Err(ReadError::Shape("no results"))
    );
    assert!(matches!(
        read_search(TitleKind::Film, b"{\"results\":["),
        Err(ReadError::Json(_))
    ));
    let tv = r#"{"results":[{"id":701,"name":"Harbour Lights","first_air_date":"2019-01-15"}]}"#;
    let r = read_search(TitleKind::Show, tv.as_bytes()).expect("tv");
    assert_eq!((r[0].id, r[0].year), (701, Some(2019)));
    let find = r#"{"movie_results":[{"id":501,"title":"The Paper Boat"}],"tv_results":[]}"#;
    assert_eq!(
        read_find(TitleKind::Film, find.as_bytes()).map(|f| f.map(|f| f.id)),
        Ok(Some(501))
    );
    assert_eq!(read_find(TitleKind::Show, find.as_bytes()), Ok(None));
}

#[test]
fn a_film_s_details_people_certification_and_pictures() {
    let t = read_movie(MOVIE.as_bytes(), &ctx("en-US")).expect("read");
    assert_eq!(t.tmdb, 501);
    assert_eq!(t.imdb.as_deref(), Some("tt0000501"));
    assert_eq!(t.title, "The Paper Boat");
    assert_eq!(t.original_title.as_deref(), Some("Le Bateau de Papier"));
    assert_eq!(
        (t.year, t.date.as_deref()),
        (Some(2011), Some("2011-04-02"))
    );
    assert_eq!(t.runtime, Some(104));
    assert_eq!(t.genres, ["Drama", "Adventure"]);
    assert_eq!(
        t.certification.as_deref(),
        Some("PG-13"),
        "the theatrical one"
    );
    // billing order, each person once
    let portrait = |p: &str| {
        Some(PictureRef {
            path: p.into(),
            size: PROFILE,
        })
    };
    assert_eq!(
        t.cast,
        vec![
            (
                90,
                "Ben Ortiz".to_string(),
                Some("The Child".to_string()),
                portrait("/ben.jpg")
            ),
            (
                91,
                "Ada Marlow".to_string(),
                Some("Pilot".to_string()),
                None
            ),
            (92, "Cleo Vance".to_string(), None, portrait("/cleo.jpg")),
        ]
    );
    assert_eq!(t.directors, vec![(95, "Dara Quill".to_string())]);
    // the screenplay's and the writers', each once, in TMDB's order; not a novel's
    assert_eq!(
        t.writers,
        vec![
            (96, "Eli Stone".to_string()),
            (94, "Ivo Lund".to_string()),
            (95, "Dara Quill".to_string()),
        ]
    );
    // English (the best voted), the one without text, then the details' own
    assert_eq!(
        t.poster.as_ref().map(|p| (p.path.as_str(), p.size)),
        Some(("/posteren2.jpg", "w342"))
    );
    assert_eq!(
        t.backdrop.as_ref().map(|p| (p.path.as_str(), p.size)),
        Some(("/backdropnone.jpg", "original"))
    );
    assert_eq!(t.logo.as_ref().map(|p| p.path.as_str()), Some("/logo.png"));

    let fr = read_movie(MOVIE.as_bytes(), &ctx("fr-FR")).expect("fr");
    assert_eq!(fr.poster.map(|p| p.path), Some("/posterfr.jpg".into()));
    assert_eq!(fr.certification.as_deref(), Some("U"));
    let de = read_movie(MOVIE.as_bytes(), &ctx("de-DE")).expect("de");
    assert_eq!(de.certification.as_deref(), Some("6"), "the first given");
    let it = read_movie(MOVIE.as_bytes(), &ctx("it")).expect("it");
    assert_eq!(it.certification.as_deref(), Some("PG-13"), "the US one");
    assert_eq!(it.poster.map(|p| p.path), Some("/posteren2.jpg".into()));

    let bare = r#"{"id":9,"title":"Quiet","runtime":0,"poster_path":"/p.jpg","imdb_id":"nope"}"#;
    let t = read_movie(bare.as_bytes(), &ctx("en-US")).expect("bare");
    assert_eq!((t.runtime, t.imdb, t.original_title), (None, None, None));
    assert_eq!(t.poster.map(|p| p.path), Some("/p.jpg".into()));
    assert_eq!(
        read_movie(b"{\"success\":false}", &ctx("en")),
        Err(ReadError::Shape("no id"))
    );
}

#[test]
fn a_show_and_its_season() {
    let t = read_tv(TV.as_bytes(), &ctx("ja-JP")).expect("read");
    assert_eq!(
        (t.tmdb, t.title.as_str(), t.year),
        (701, "Harbour Lights", Some(2019))
    );
    assert_eq!(t.original_title, None, "the same as the title");
    assert_eq!(t.runtime, Some(42));
    assert_eq!(t.certification.as_deref(), Some("PG12"));
    assert_eq!(
        t.directors,
        vec![(97, "Fen Hale".to_string())],
        "its creators"
    );
    assert!(t.writers.is_empty());
    assert_eq!(t.poster.map(|p| p.path), Some("/tvposter.jpg".into()));
    assert_eq!(t.logo, None);
    assert_eq!(t.imdb.as_deref(), Some("tt0000701"));
    let s = read_season(SEASON.as_bytes(), &ctx("ja-JP")).expect("season");
    assert_eq!((s.number, s.name.as_deref()), (1, Some("Season 1")));
    assert_eq!(s.episodes.len(), 2);
    assert_eq!(
        s.episodes[0]
            .still
            .as_ref()
            .map(|p| (p.path.as_str(), p.size)),
        Some(("/e1.jpg", STILL))
    );
    assert_eq!(
        (s.episodes[1].runtime, s.episodes[1].still.as_ref()),
        (None, None)
    );
    assert_eq!(s.poster.map(|p| p.path), Some("/s1.jpg".into()));
}

/// Explore's lists and briefs of shows: a show's name and first air date where a film has
/// its title and release date; a show's seasons and, once it has ended, its last year.
#[test]
fn explore_s_shows_are_read_as_its_films() {
    let c = ctx("en-US");
    let body = br#"{"page":1,"results":[
        {"id":920001,"name":"Tidewater Station","first_air_date":"2026-03-12",
         "overview":"Made up.","poster_path":"/s.jpg","backdrop_path":"/b.jpg"},
        {"id":920002,"title":"A Film's Shape","release_date":"2026-01-01"},
        {"id":-4,"name":"Bad Id"}]}"#;
    let shows = read_list(TitleKind::Show, body, &c).expect("read");
    assert_eq!(shows.len(), 1);
    assert_eq!(
        (shows[0].tmdb, shows[0].title.as_str(), shows[0].year),
        (920_001, "Tidewater Station", Some(2026))
    );
    assert!(shows[0].poster.is_some() && shows[0].backdrop.is_some());
    let films = read_list(TitleKind::Film, body, &c).expect("read");
    assert_eq!(films.len(), 1);
    assert_eq!(films[0].title, "A Film's Shape");
    let brief = read_brief(
        TitleKind::Show,
        br#"{"id":5,"name":"Copper Valley","first_air_date":""}"#,
        &c,
    )
    .expect("read");
    assert_eq!((brief.title.as_str(), brief.year), ("Copper Valley", None));
    assert!(read_brief(TitleKind::Show, br#"{"id":5,"title":"Not a show"}"#, &c).is_err());
    assert_eq!(
        read_tv_span(
            br#"{"number_of_seasons":4,"status":"Canceled","last_air_date":"2023-05-01"}"#
        ),
        Ok((Some(4), Some(2023)))
    );
    assert_eq!(
        read_tv_span(
            br#"{"number_of_seasons":2,"status":"Returning Series","last_air_date":"2026-05-01"}"#
        ),
        Ok((Some(2), None))
    );
    assert_eq!(
        read_tv_span(br#"{"number_of_seasons":"x","status":"Ended"}"#),
        Ok((None, None))
    );
    assert!(read_tv_span(b"<html>").is_err());
    // the requests: TMDB's `tv` paths
    assert!(
        c.brief(TitleKind::Show, 5)
            .target
            .starts_with("/3/tv/5?language=en-US")
    );
}

/// 2026-12-17 at noon, UTC.
const DAY: i64 = 1_797_465_600 + 12 * 3600;

/// A request's target without the key.
fn target(r: &Request) -> String {
    r.target.replace(&format!("&api_key={V3_KEY}"), "")
}

/// Explore's `discover` calls, parameter for parameter: films on a service or to rent or
/// buy, films released on disc or as a download in the last 548 days, shows on a service;
/// popular or the best voted of a window; English only or not; the country asked.
#[test]
fn explore_s_discover_calls_ask_what_is_available_in_the_country() {
    use crate::explore::Source;
    let jp = Context {
        region: "JP".into(),
        ..ctx("ja-JP")
    };
    assert_eq!(
        target(&jp.discover(TitleKind::Film, Source::Watch, Discover::Popular, DAY, 1)),
        "/3/discover/movie?language=ja-JP&sort_by=popularity.desc&include_adult=false\
         &include_video=false&watch_region=JP\
         &with_watch_monetization_types=flatrate%7Cfree%7Cads%7Crent%7Cbuy\
         &with_original_language=en&page=1"
    );
    assert_eq!(
        target(&jp.discover(TitleKind::Film, Source::Release, Discover::Popular, DAY, 2)),
        "/3/discover/movie?language=ja-JP&sort_by=popularity.desc&include_adult=false\
         &include_video=false&region=JP&with_release_type=5%7C4\
         &release_date.gte=2025-06-17&release_date.lte=2026-12-17\
         &with_original_language=en&page=2"
    );
    assert_eq!(
        target(&jp.discover(TitleKind::Show, Source::Watch, Discover::Popular, DAY, 1)),
        "/3/discover/tv?language=ja-JP&sort_by=popularity.desc&include_adult=false\
         &include_null_first_air_dates=false&watch_region=JP\
         &with_watch_monetization_types=flatrate%7Cfree%7Cads%7Crent%7Cbuy\
         &with_original_language=en&page=1"
    );
    let week = Discover::Top {
        from: Some("2026-12-10"),
        to: "2026-12-17",
        votes: 20,
    };
    assert_eq!(
        target(&jp.discover(TitleKind::Film, Source::Watch, week, DAY, 1)),
        "/3/discover/movie?language=ja-JP&sort_by=vote_average.desc&vote_count.gte=20\
         &without_genres=99%2C10755&include_adult=false&include_video=false\
         &primary_release_date.lte=2026-12-17&primary_release_date.gte=2026-12-10\
         &watch_region=JP&with_watch_monetization_types=flatrate%7Cfree%7Cads%7Crent%7Cbuy\
         &with_original_language=en&page=1"
    );
    assert_eq!(
        target(&jp.discover(TitleKind::Film, Source::Release, week, DAY, 1)),
        "/3/discover/movie?language=ja-JP&sort_by=vote_average.desc&vote_count.gte=20\
         &without_genres=99%2C10755&include_adult=false&include_video=false\
         &primary_release_date.lte=2026-12-17&primary_release_date.gte=2026-12-10\
         &region=JP&with_release_type=5%7C4&release_date.gte=2025-06-17\
         &release_date.lte=2026-12-17&with_original_language=en&page=1"
    );
    // all time, shows, every language, another country, adult titles
    let any = Context {
        region: "DE".into(),
        english_only: false,
        adult: true,
        ..ctx("de-DE")
    };
    let all = Discover::Top {
        from: None,
        to: "2026-12-17",
        votes: 200,
    };
    assert_eq!(
        target(&any.discover(TitleKind::Show, Source::Watch, all, DAY, 2)),
        "/3/discover/tv?language=de-DE&sort_by=vote_average.desc&vote_count.gte=200\
         &include_adult=true&include_null_first_air_dates=false\
         &first_air_date.lte=2026-12-17&watch_region=DE\
         &with_watch_monetization_types=flatrate%7Cfree%7Cads%7Crent%7Cbuy&page=2"
    );
    assert!(
        !any.discover(TitleKind::Film, Source::Release, Discover::Popular, DAY, 1)
            .target
            .contains("with_original_language")
    );
    assert_eq!(jp.explore_scope(), "ja-JP/JP/en");
    assert_eq!(any.explore_scope(), "de-DE/DE/any");
}

/// A `discover` page read with each title's popularity and vote (none: 0).
#[test]
fn a_discover_page_carries_popularity_and_vote() {
    let c = ctx("en-US");
    let body = br#"{"page":1,"results":[
        {"id":910001,"title":"Glass Harbour","release_date":"2026-03-01","popularity":81.5,"vote_average":7.9},
        {"id":910002,"title":"Odd Numbers","popularity":"lots","vote_average":null},
        {"id":0,"title":"No Id","popularity":5}]}"#;
    let got = read_discover(TitleKind::Film, body, &c).expect("read");
    let seen: Vec<(i64, f64, f64)> = got
        .iter()
        .map(|f| (f.title.tmdb, f.popularity, f.vote))
        .collect();
    assert_eq!(seen, [(910_001, 81.5, 7.9), (910_002, 0.0, 0.0)]);
    assert!(read_discover(TitleKind::Film, b"{}", &c).is_err());
}

/// Search keeps every title, those first made in English first, each part in TMDB's order.
#[test]
fn search_ranks_english_titles_first_and_keeps_the_rest() {
    let c = ctx("en-US");
    let body = r#"{"page":1,"results":[
     {"media_type":"movie","id":81,"title":"Lantern Night","original_language":"ko","popularity":90},
     {"media_type":"tv","id":82,"name":"Lantern Row","original_language":"en","popularity":40},
     {"media_type":"movie","id":83,"title":"Lanterns","original_language":"fr","popularity":30},
     {"media_type":"movie","id":84,"title":"The Lantern","original_language":"EN","popularity":20},
     {"media_type":"movie","id":85,"title":"Lantern Lake","popularity":10}
    ]}"#;
    let found = read_search_multi(body.as_bytes(), &c).expect("read");
    let ids: Vec<i64> = found.iter().map(|f| f.title.tmdb).collect();
    assert_eq!(ids, [82, 84, 81, 83, 85]);
    assert_eq!(found[1].original_language.as_deref(), Some("en"));
    assert_eq!(found[4].original_language, None);
}

#[test]
fn hostile_answers_are_errors_never_panics() {
    let c = ctx("en-US");
    for doc in [MOVIE, TV, SEASON, SEARCH] {
        let b = doc.as_bytes();
        for n in (0..b.len()).step_by(7) {
            let _ = read_movie(&b[..n], &c);
            let _ = read_tv(&b[..n], &c);
            let _ = read_season(&b[..n], &c);
            let _ = read_search(TitleKind::Film, &b[..n]);
        }
    }
    for odd in [
        r#"{"id":1,"title":"x","genres":"no","credits":[],"images":{"posters":{}}}"#,
        r#"{"id":1,"title":"x","release_dates":{"results":[{"iso_3166_1":7}]}}"#,
        r#"{"id":1e300,"title":"x"}"#,
        r#"[]"#,
        r#"{"id":1,"title":"x","runtime":-5,"release_date":"20x1-01-01"}"#,
    ] {
        let _ = read_movie(odd.as_bytes(), &c);
    }
    let t = read_movie(
        br#"{"id":1,"title":"x","runtime":-5,"release_date":"20x1-01-01"}"#,
        &c,
    )
    .expect("read");
    assert_eq!((t.runtime, t.year, t.date), (None, None, None));
    assert_eq!(year_of(Some("1799-01-01")), None);
    assert_eq!(year_of(Some("2200-12-31")), Some(2200));
}

#[test]
fn a_search_of_films_and_shows_at_once() {
    let c = ctx("fr-FR");
    let r = c.search_multi("l'été & co");
    assert_eq!(
        r.target,
        format!(
            "/3/search/multi?query=l%27%C3%A9t%C3%A9%20%26%20co&include_adult=false&\
             language=fr-FR&page=1&api_key={V3_KEY}"
        )
    );
    assert!(
        !r.redacted().contains("%C3%A9t"),
        "the text left out of logs"
    );
    let body = r#"{"page":1,"results":[
     {"media_type":"tv","id":71,"name":"Salt Harbour","original_name":"Port de Sel","first_air_date":"2018-03-01","poster_path":"/sh.jpg","vote_average":7.46,"vote_count":120},
     {"media_type":"person","id":72,"name":"Ada Marlow","known_for":[]},
     {"media_type":"movie","id":73,"title":"Salt Road","original_title":"Salt Road","release_date":"2003-11-20","backdrop_path":"/sr.jpg","vote_average":0,"vote_count":0},
     {"media_type":"movie","id":74,"title":"Salt Moon","vote_average":11.2,"vote_count":3,"poster_path":"../x.jpg"},
     {"media_type":"collection","id":75,"name":"Salt Films"},
     {"media_type":"movie","title":"No id"}
    ]}"#;
    let found = read_search_multi(body.as_bytes(), &c).expect("read");
    let ids: Vec<(TitleKind, i64)> = found.iter().map(|f| (f.kind, f.title.tmdb)).collect();
    assert_eq!(
        ids,
        [
            (TitleKind::Show, 71),
            (TitleKind::Film, 73),
            (TitleKind::Film, 74)
        ]
    );
    assert_eq!(found[0].title.title, "Salt Harbour");
    assert_eq!(found[0].title.year, Some(2018));
    assert_eq!(found[0].original_title.as_deref(), Some("Port de Sel"));
    assert_eq!(found[0].vote, Some((75, 120)));
    assert_eq!(
        found[0].title.poster.as_ref().map(|p| p.path.as_str()),
        Some("/sh.jpg")
    );
    // the same original title isn't repeated; nobody voted: no vote
    assert_eq!(
        (found[1].original_title.as_deref(), found[1].vote),
        (None, None)
    );
    // a mean past TMDB's scale is held to it; a path that isn't TMDB's is no picture
    assert_eq!(found[2].vote, Some((100, 3)));
    assert_eq!(found[2].title.poster, None);
    assert!(read_search_multi(b"{}", &c).is_err());
    assert!(read_search_multi(b"[", &c).is_err());
}

/// A film's pictures in every language class, ties within a class (made up): `images` of
/// its details, and the whole answer of its `/images`.
const PICTURES: &str = r#"{
   "posters":[
     {"file_path":"/p_none.jpg","iso_639_1":null,"vote_average":9.0,"vote_count":9},
     {"file_path":"/p_en.jpg","iso_639_1":"en","vote_average":5.0,"vote_count":2},
     {"file_path":"/p_fr.jpg","iso_639_1":"fr","vote_average":1.0,"vote_count":1}
   ],
   "backdrops":[
     {"file_path":"/b_en.jpg","iso_639_1":"en","vote_average":9.5,"vote_count":40},
     {"file_path":"/b_fr.jpg","iso_639_1":"fr","vote_average":9.0,"vote_count":30},
     {"file_path":"/b_none_few.jpg","iso_639_1":null,"vote_average":5.5,"vote_count":2},
     {"file_path":"/b_none_best.jpg","iso_639_1":null,"vote_average":6.0,"vote_count":1},
     {"file_path":"/b_none_many.jpg","iso_639_1":null,"vote_average":5.5,"vote_count":12},
     {"file_path":"/b_fr2.jpg","iso_639_1":"fr","vote_average":9.0,"vote_count":31},
     {"file_path":"/b_de.jpg","iso_639_1":"de","vote_average":10.0,"vote_count":99},
     {"file_path":"/b_none_best.jpg","iso_639_1":null,"vote_average":6.0,"vote_count":1}
   ],
   "logos":[{"file_path":"/l_none.png","iso_639_1":null,"vote_average":9},{"file_path":"/l_fr.png","iso_639_1":"fr"}]
}"#;

fn details(name_key: &str, images: &str) -> String {
    format!(
        r#"{{"id":601,"{name_key}":"Salt Roads","poster_path":"/defaultposter.jpg","backdrop_path":"/defaultbackdrop.jpg","images":{images}}}"#
    )
}

/// Backdrops without text first (TMDB tags those with the title drawn on them with a
/// language), then the library's language, then English, each by its votes then its count;
/// posters and logos keep the language first. The chooser's list in the same order.
#[test]
fn backdrops_without_text_come_first() {
    let fr = ctx("fr-FR");
    let t = read_movie(details("title", PICTURES).as_bytes(), &fr).expect("film");
    assert_eq!(t.backdrop.map(|p| p.path), Some("/b_none_best.jpg".into()));
    assert_eq!(t.poster.map(|p| p.path), Some("/p_fr.jpg".into()));
    assert_eq!(t.logo.map(|p| p.path), Some("/l_fr.png".into()));
    let s = read_tv(details("name", PICTURES).as_bytes(), &fr).expect("show");
    assert_eq!(s.backdrop.map(|p| p.path), Some("/b_none_best.jpg".into()));
    assert_eq!(s.poster.map(|p| p.path), Some("/p_fr.jpg".into()));

    // each path once, another language's left out
    let (posters, backdrops) = read_images(PICTURES.as_bytes(), &fr).expect("images");
    fn paths(l: &[PictureRef]) -> Vec<&str> {
        l.iter().map(|p| p.path.as_str()).collect()
    }
    assert_eq!(
        paths(&backdrops),
        [
            "/b_none_best.jpg",
            "/b_none_many.jpg",
            "/b_none_few.jpg",
            "/b_fr2.jpg",
            "/b_fr.jpg",
            "/b_en.jpg"
        ]
    );
    assert!(backdrops.iter().all(|p| p.size == "original"));
    assert_eq!(paths(&posters), ["/p_fr.jpg", "/p_en.jpg", "/p_none.jpg"]);

    // English as the library's language: without text, then English
    let (_, en) = read_images(PICTURES.as_bytes(), &ctx("en-US")).expect("images");
    assert_eq!(paths(&en)[3..], ["/b_en.jpg"]);
}

/// A title with no backdrop without text: the language's, then English, then the details'
/// own `backdrop_path`.
#[test]
fn without_a_textless_backdrop_the_language_then_english_then_the_default() {
    let fr = ctx("fr-FR");
    let both = r#"{"backdrops":[
     {"file_path":"/b_en.jpg","iso_639_1":"en","vote_average":9.0,"vote_count":5},
     {"file_path":"/b_fr.jpg","iso_639_1":"fr","vote_average":2.0,"vote_count":1}]}"#;
    let t = read_movie(details("title", both).as_bytes(), &fr).expect("film");
    assert_eq!(t.backdrop.map(|p| p.path), Some("/b_fr.jpg".into()));
    let en = r#"{"backdrops":[
     {"file_path":"/b_de.jpg","iso_639_1":"de","vote_average":9.0},
     {"file_path":"/b_en.jpg","iso_639_1":"en","vote_average":1.0}]}"#;
    let t = read_movie(details("title", en).as_bytes(), &fr).expect("film");
    assert_eq!(t.backdrop.map(|p| p.path), Some("/b_en.jpg".into()));
    let other = r#"{"backdrops":[{"file_path":"/b_de.jpg","iso_639_1":"de"}]}"#;
    let t = read_tv(details("name", other).as_bytes(), &fr).expect("show");
    assert_eq!(
        t.backdrop.map(|p| p.path),
        Some("/defaultbackdrop.jpg".into())
    );
    let t = read_movie(details("title", "{}").as_bytes(), &fr).expect("film");
    assert_eq!(
        t.backdrop.map(|p| p.path),
        Some("/defaultbackdrop.jpg".into())
    );
}

#[test]
fn a_key_check_asks_the_configuration_with_the_key_as_its_form_says() {
    let v3 = key_check(&Key::ApiKey("0123456789abcdef0123456789abcdef".into()));
    assert_eq!(v3.host, API_HOST);
    assert_eq!(
        v3.target,
        "/3/configuration?api_key=0123456789abcdef0123456789abcdef"
    );
    assert_eq!(v3.bearer, None);
    assert!(!v3.redacted().contains("0123456789abcdef"));
    let v4 = key_check(&Key::Bearer("eyJhbGciOi.token".into()));
    assert_eq!(v4.target, "/3/configuration");
    assert_eq!(v4.bearer.as_deref(), Some("eyJhbGciOi.token"));
}

#[test]
fn a_show_s_seasons_from_its_details() {
    let body = br#"{"id":1396,"number_of_seasons":2,"seasons":[
        {"air_date":"2009-01-20","episode_count":13,"id":3577,"name":"Season 2","season_number":2},
        {"air_date":"2008-01-20","episode_count":7,"id":3572,"name":"Season 1","season_number":1},
        {"air_date":null,"episode_count":4,"id":3578,"name":"Specials","season_number":0},
        {"name":"Season 2 again","season_number":2,"episode_count":1},
        {"name":"Announced","season_number":3},
        {"name":"Odd","season_number":-1,"episode_count":2}]}"#;
    assert_eq!(
        read_tv_seasons(body, 10),
        Ok(vec![(0, 4), (1, 7), (2, 13), (3, 0)])
    );
    assert_eq!(read_tv_seasons(body, 2), Ok(vec![(0, 4), (1, 7)]));
    assert_eq!(read_tv_seasons(br#"{"id":1}"#, 10), Ok(vec![]));
    assert!(read_tv_seasons(b"<html>", 10).is_err());
}

/// A film's collection from its details, and a collection's own details and pictures
/// (ADR-0018); the requests carry the collection's id, the language and nothing else.
#[test]
fn a_film_s_collection_and_the_collection_s_details() {
    let c = ctx("en-US");
    assert_eq!(
        target(&c.collection(9001)),
        "/3/collection/9001?language=en-US"
    );
    assert_eq!(
        target(&c.collection_images(9001)),
        "/3/collection/9001/images?include_image_language=en%2Cnull"
    );
    let film = r#"{"id":611,"title":"Loft One","belongs_to_collection":{"id":9001,
        "name":"Loft Collection","poster_path":"/cp.jpg","backdrop_path":"/cb.jpg"}}"#;
    let t = read_movie(film.as_bytes(), &c).expect("read");
    let k = t.collection.expect("its collection");
    assert_eq!((k.tmdb, k.name.as_str()), (9001, "Loft Collection"));
    assert_eq!(
        k.poster.map(|p| (p.path, p.size)),
        Some(("/cp.jpg".to_string(), POSTER))
    );
    assert_eq!(
        k.backdrop.map(|p| (p.path, p.size)),
        Some(("/cb.jpg".to_string(), "original"))
    );
    for none in [
        r#"{"id":611,"title":"Loft One","belongs_to_collection":null}"#,
        r#"{"id":611,"title":"Loft One"}"#,
        r#"{"id":611,"title":"Loft One","belongs_to_collection":{"name":"No id"}}"#,
        r#"{"id":611,"title":"Loft One","belongs_to_collection":{"id":0,"name":"Zero"}}"#,
        r#"{"id":611,"title":"Loft One","belongs_to_collection":{"id":5}}"#,
    ] {
        let t = read_movie(none.as_bytes(), &c).expect("read");
        assert_eq!(t.collection, None, "{none}");
    }
    let details = r#"{"id":9001,"name":"The Loft Films","overview":"Three films in one house.",
        "poster_path":"/own.jpg","backdrop_path":"/ownb.jpg",
        "parts":[{"id":611,"title":"Loft One","release_date":"2001-05-01"},
                 {"id":612,"title":"Loft Two","release_date":"2004-06-01"},
                 {"id":613,"title":"Loft Three","release_date":"2009-01-01"}]}"#;
    let images = r#"{"posters":[{"file_path":"/pde.jpg","iso_639_1":"de"},
        {"file_path":"/pen.jpg","iso_639_1":"en","vote_average":5}],
        "backdrops":[{"file_path":"/btext.jpg","iso_639_1":"en","vote_average":9},
        {"file_path":"/bnone.jpg","iso_639_1":null,"vote_average":2}],
        "logos":[{"file_path":"/l.png","iso_639_1":"en"}]}"#;
    let k = read_collection(details.as_bytes(), Some(images.as_bytes()), &c).expect("read");
    assert_eq!(
        (k.tmdb, k.name.as_str(), k.parts),
        (9001, "The Loft Films", 3)
    );
    assert_eq!(k.overview.as_deref(), Some("Three films in one house."));
    assert_eq!(k.poster.map(|p| p.path), Some("/pen.jpg".into()));
    assert_eq!(k.backdrop.map(|p| p.path), Some("/bnone.jpg".into()));
    assert_eq!(k.logo.map(|p| p.path), Some("/l.png".into()));
    // without the images' answer: its own paths, no logo
    let k = read_collection(details.as_bytes(), None, &c).expect("read");
    assert_eq!(k.poster.map(|p| p.path), Some("/own.jpg".into()));
    assert_eq!(k.backdrop.map(|p| p.path), Some("/ownb.jpg".into()));
    assert_eq!(k.logo, None);
    let k = read_collection(details.as_bytes(), Some(b"not json"), &c).expect("read");
    assert_eq!(k.poster.map(|p| p.path), Some("/own.jpg".into()));
    assert_eq!(
        read_collection(br#"{"id":1}"#, None, &c),
        Err(ReadError::Shape("no name"))
    );
    assert!(read_collection(b"[", None, &c).is_err());
}
