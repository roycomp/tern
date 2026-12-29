// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The requests to Radarr and Sonarr against a scripted transport (each request's path and
//! body seen), then over real TCP to a tiny server in the test standing in for an instance:
//! invented answers in the shape their API v3 gives (the ids, names and paths made up).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_core::json::{self, Value};
use tern_core::prefs::{ArrInstance, ArrUrl};

use super::http::{ArrRequest, ArrTransport, Lan, LanConnector, Method, Tcp};
use super::*;
use crate::tmdb::api::{Context, Key};
use crate::tmdb::http::{NetError, Request, Response, Stream};

/// A key of the instance's shape (32 hexadecimal digits), invented.
const KEY: &str = "0123456789abcdef0123456789abcdef";
const FILM: u64 = 603;
const SHOW_TVDB: u32 = 81_189;

fn ok(status: u16, body: &str) -> Result<Response, NetError> {
    Ok(Response {
        status,
        body: body.as_bytes().to_vec(),
        ..Response::default()
    })
}

/// Answers each request by its method and path (the first rule whose path starts it), and
/// keeps every request.
struct Scripted {
    rules: Vec<(Method, &'static str, Result<Response, NetError>)>,
    seen: Vec<ArrRequest>,
}

impl Scripted {
    fn new(rules: Vec<(Method, &'static str, Result<Response, NetError>)>) -> Scripted {
        Scripted {
            rules,
            seen: Vec::new(),
        }
    }

    fn paths(&self) -> Vec<String> {
        self.seen.iter().map(|r| r.target.clone()).collect()
    }

    fn posted(&self) -> Value {
        let body = self
            .seen
            .iter()
            .find_map(|r| r.body.clone())
            .expect("a POST");
        json::parse(&body).expect("JSON")
    }
}

impl ArrTransport for Scripted {
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
        self.seen.push(req.clone());
        self.rules
            .iter()
            .find(|(m, p, _)| *m == req.method && req.target.starts_with(p))
            .map(|(_, _, r)| r.clone())
            .unwrap_or_else(|| ok(404, ""))
    }

    fn authority(&self) -> String {
        "192.0.2.10:7878".into()
    }
}

const PROFILES: &str =
    r#"[{"id":1,"name":"Any"},{"id":4,"name":"HD-1080p"},{"id":6,"name":"Ultra-HD"}]"#;
const FOLDERS: &str =
    r#"[{"id":1,"path":"/data/films/","freeSpace":1},{"id":2,"path":"/data/kids"}]"#;
const FILM_LOOKUP: &str = r#"{"title":"An Invented Film","tmdbId":603,"year":1999,"folder":"An Invented Film (1999)","images":[],"id":0}"#;

fn radarr(lookup: Result<Response, NetError>, post: Result<Response, NetError>) -> Scripted {
    Scripted::new(vec![
        (Method::Get, "/api/v3/movie/lookup/tmdb", lookup),
        (Method::Get, "/api/v3/qualityprofile", ok(200, PROFILES)),
        (Method::Get, "/api/v3/rootfolder", ok(200, FOLDERS)),
        (Method::Post, "/api/v3/movie", post),
    ])
}

fn instance() -> ArrInstance {
    ArrInstance {
        url: ArrUrl::parse("http://192.0.2.10:7878"),
        api_key: Some(KEY.into()),
        ..ArrInstance::default()
    }
}

#[test]
fn a_film_is_added_with_the_profile_and_folder_named_and_its_options() {
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(201, "{}"));
    let inst = ArrInstance {
        quality_profile: " hd-1080P ".into(),
        root_folder: "/data/kids/".into(),
        search_on_add: false,
        ..instance()
    };
    assert_eq!(add_film(&mut t, &inst, FILM), Ok(Outcome::Added));
    assert_eq!(
        t.paths(),
        [
            "/api/v3/movie/lookup/tmdb?tmdbId=603",
            "/api/v3/qualityprofile",
            "/api/v3/rootfolder",
            "/api/v3/movie",
        ]
    );
    let body = t.posted();
    assert_eq!(body.get("id"), None, "the lookup's id 0 not sent");
    assert_eq!(body.get("tmdbId").and_then(Value::as_i64), Some(603));
    assert_eq!(
        body.get("title").and_then(Value::as_str),
        Some("An Invented Film"),
        "the lookup's object sent back"
    );
    assert_eq!(
        body.get("qualityProfileId").and_then(Value::as_i64),
        Some(4)
    );
    assert_eq!(
        body.get("rootFolderPath").and_then(Value::as_str),
        Some("/data/kids")
    );
    assert_eq!(body.get("monitored"), Some(&Value::Bool(true)));
    assert_eq!(
        body.get("minimumAvailability").and_then(Value::as_str),
        Some("released")
    );
    assert_eq!(
        body.get("addOptions")
            .and_then(|o| o.get("searchForMovie"))
            .and_then(Value::as_bool),
        Some(false)
    );
}

#[test]
fn a_film_with_nothing_named_takes_the_first_profile_and_folder_and_searches() {
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(201, "{}"));
    assert_eq!(add_film(&mut t, &instance(), FILM), Ok(Outcome::Added));
    let body = t.posted();
    assert_eq!(
        body.get("qualityProfileId").and_then(Value::as_i64),
        Some(1)
    );
    assert_eq!(
        body.get("rootFolderPath").and_then(Value::as_str),
        Some("/data/films/"),
        "as the instance has it"
    );
    assert_eq!(
        body.get("addOptions")
            .and_then(|o| o.get("searchForMovie"))
            .and_then(Value::as_bool),
        Some(true)
    );
}

#[test]
fn a_film_radarr_has_is_already_there_and_nothing_is_posted() {
    let there = FILM_LOOKUP.replace("\"id\":0", "\"id\":17");
    let mut t = radarr(ok(200, &there), ok(201, "{}"));
    assert_eq!(
        add_film(&mut t, &instance(), FILM),
        Ok(Outcome::AlreadyThere)
    );
    assert!(t.seen.iter().all(|r| r.method == Method::Get));
}

#[test]
fn a_film_the_tmdb_lookup_misses_is_looked_up_by_term_else_no_match() {
    let mut t = Scripted::new(vec![
        (Method::Get, "/api/v3/movie/lookup/tmdb", ok(404, "")),
        (
            Method::Get,
            "/api/v3/movie/lookup?term=tmdb%3A603",
            ok(200, &format!("[{FILM_LOOKUP}]")),
        ),
        (Method::Get, "/api/v3/qualityprofile", ok(200, PROFILES)),
        (Method::Get, "/api/v3/rootfolder", ok(200, FOLDERS)),
        (Method::Post, "/api/v3/movie", ok(201, "{}")),
    ]);
    assert_eq!(add_film(&mut t, &instance(), FILM), Ok(Outcome::Added));
    let mut t = Scripted::new(vec![
        (Method::Get, "/api/v3/movie/lookup/tmdb", ok(404, "")),
        (Method::Get, "/api/v3/movie/lookup?term", ok(200, "[]")),
    ]);
    assert_eq!(add_film(&mut t, &instance(), FILM), Err(Fail::NoMatch));
    // another film's answer is no match either
    let other = FILM_LOOKUP.replace("603", "604");
    let mut t = Scripted::new(vec![
        (Method::Get, "/api/v3/movie/lookup/tmdb", ok(200, &other)),
        (
            Method::Get,
            "/api/v3/movie/lookup?term",
            ok(200, &format!("[{other}]")),
        ),
    ]);
    assert_eq!(add_film(&mut t, &instance(), FILM), Err(Fail::NoMatch));
}

#[test]
fn the_key_refused_is_said_at_any_step() {
    let mut t = radarr(ok(401, r#"{"error":"Unauthorized"}"#), ok(201, "{}"));
    assert_eq!(add_film(&mut t, &instance(), FILM), Err(Fail::KeyRefused));
    let mut t = Scripted::new(vec![
        (
            Method::Get,
            "/api/v3/movie/lookup/tmdb",
            ok(200, FILM_LOOKUP),
        ),
        (Method::Get, "/api/v3/qualityprofile", ok(403, "")),
    ]);
    assert_eq!(add_film(&mut t, &instance(), FILM), Err(Fail::KeyRefused));
}

#[test]
fn a_profile_or_folder_the_instance_lacks_is_not_configured() {
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(201, "{}"));
    let inst = ArrInstance {
        quality_profile: "Nothing like it".into(),
        ..instance()
    };
    assert_eq!(add_film(&mut t, &inst, FILM), Err(Fail::NotConfigured));
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(201, "{}"));
    let inst = ArrInstance {
        root_folder: "/elsewhere".into(),
        ..instance()
    };
    assert_eq!(add_film(&mut t, &inst, FILM), Err(Fail::NotConfigured));
    let mut t = Scripted::new(vec![
        (
            Method::Get,
            "/api/v3/movie/lookup/tmdb",
            ok(200, FILM_LOOKUP),
        ),
        (Method::Get, "/api/v3/qualityprofile", ok(200, "[]")),
    ]);
    assert_eq!(
        add_film(&mut t, &instance(), FILM),
        Err(Fail::NotConfigured)
    );
}

#[test]
fn a_refused_add_gives_its_first_message_cleaned_and_short() {
    let body = r#"[{"propertyName":"Path","errorMessage":"Folder is not\u0007 writable","errorCode":"FolderWritableValidator"},{"errorMessage":"second"}]"#;
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(400, body));
    assert_eq!(
        add_film(&mut t, &instance(), FILM),
        Err(Fail::Refused("Folder is not writable".into()))
    );
    let long = format!(r#"{{"message":"{}"}}"#, "x".repeat(300));
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(409, &long));
    assert_eq!(
        add_film(&mut t, &instance(), FILM),
        Err(Fail::Refused("x".repeat(MAX_MESSAGE)))
    );
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(400, "not json"));
    assert_eq!(
        add_film(&mut t, &instance(), FILM),
        Err(Fail::Refused("400".into())),
        "no message: the status"
    );
    let mut t = radarr(ok(200, FILM_LOOKUP), ok(500, "{}"));
    assert_eq!(add_film(&mut t, &instance(), FILM), Err(Fail::Unreachable));
}

#[test]
fn an_already_added_refusal_is_already_there() {
    for body in [
        r#"[{"propertyName":"TmdbId","errorMessage":"This movie has already been added","errorCode":"MovieExistsValidator"}]"#,
        r#"[{"errorMessage":"whatever","errorCode":"MovieExistsValidator"}]"#,
        r#"{"message":"This series has already been added"}"#,
    ] {
        let mut t = radarr(ok(200, FILM_LOOKUP), ok(400, body));
        assert_eq!(
            add_film(&mut t, &instance(), FILM),
            Ok(Outcome::AlreadyThere),
            "{body}"
        );
    }
}

const SHOW_LOOKUP: &str = r#"[{"title":"An Invented Show","tvdbId":81189,"tmdbId":1396,"seasons":[{"seasonNumber":1,"monitored":true}],"year":2008}]"#;

fn sonarr(languages: Result<Response, NetError>) -> Scripted {
    Scripted::new(vec![
        (
            Method::Get,
            "/api/v3/series/lookup?term=tvdb%3A81189",
            ok(200, SHOW_LOOKUP),
        ),
        (Method::Get, "/api/v3/qualityprofile", ok(200, PROFILES)),
        (Method::Get, "/api/v3/rootfolder", ok(200, FOLDERS)),
        (Method::Get, "/api/v3/languageprofile", languages),
        (Method::Post, "/api/v3/series", ok(201, "{}")),
    ])
}

#[test]
fn a_show_is_added_by_its_tvdb_id_with_a_language_profile_only_where_one_answers() {
    // Sonarr v3: a language profile
    let mut t = sonarr(ok(200, r#"[{"id":3,"name":"English"}]"#));
    let inst = ArrInstance {
        quality_profile: "Ultra-HD".into(),
        ..instance()
    };
    assert_eq!(add_show(&mut t, &inst, SHOW_TVDB), Ok(Outcome::Added));
    let body = t.posted();
    assert_eq!(body.get("tvdbId").and_then(Value::as_i64), Some(81_189));
    assert_eq!(
        body.get("qualityProfileId").and_then(Value::as_i64),
        Some(6)
    );
    assert_eq!(
        body.get("languageProfileId").and_then(Value::as_i64),
        Some(3)
    );
    assert_eq!(body.get("seasonFolder"), Some(&Value::Bool(true)));
    assert_eq!(body.get("monitored"), Some(&Value::Bool(true)));
    let options = body.get("addOptions").expect("addOptions");
    assert_eq!(options.get("monitor").and_then(Value::as_str), Some("all"));
    assert_eq!(
        options
            .get("searchForMissingEpisodes")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert!(
        t.paths().iter().all(|p| !p.contains("tmdb")),
        "by TVDB only"
    );
    // Sonarr v4: none
    let mut t = sonarr(ok(404, ""));
    assert_eq!(add_show(&mut t, &instance(), SHOW_TVDB), Ok(Outcome::Added));
    assert_eq!(t.posted().get("languageProfileId"), None);
}

#[test]
fn a_show_sonarr_has_or_lacks() {
    let there = SHOW_LOOKUP.replace("\"year\":2008", "\"year\":2008,\"id\":12");
    let mut t = Scripted::new(vec![(
        Method::Get,
        "/api/v3/series/lookup",
        ok(200, &there),
    )]);
    assert_eq!(
        add_show(&mut t, &instance(), SHOW_TVDB),
        Ok(Outcome::AlreadyThere)
    );
    let mut t = Scripted::new(vec![(Method::Get, "/api/v3/series/lookup", ok(200, "[]"))]);
    assert_eq!(add_show(&mut t, &instance(), SHOW_TVDB), Err(Fail::NoMatch));
}

/// TMDB's answers for the TVDB id.
struct Tmdb(Result<Response, NetError>, Vec<String>);

impl crate::tmdb::http::Transport for Tmdb {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        self.1.push(req.redacted());
        self.0.clone()
    }
}

fn context() -> Context {
    Context {
        key: Key::ApiKey(KEY.into()),
        language: "en-US".into(),
        adult: false,
        backdrop: Default::default(),
        region: "US".into(),
        english_only: true,
    }
}

#[test]
fn a_show_s_tvdb_id_comes_from_tmdb_or_there_is_no_match() {
    let mut t = Tmdb(
        ok(200, r#"{"id":1396,"imdb_id":"tt0000001","tvdb_id":81189}"#),
        Vec::new(),
    );
    assert_eq!(tvdb_id(&mut t, &context(), 1396), Ok(SHOW_TVDB));
    assert_eq!(
        t.1,
        ["https://api.themoviedb.org/3/tv/1396/external_ids?api_key=…"]
    );
    let mut t = Tmdb(ok(200, r#"{"id":1396,"tvdb_id":null}"#), Vec::new());
    assert_eq!(tvdb_id(&mut t, &context(), 1396), Err(Fail::NoMatch));
    let mut t = Tmdb(ok(404, "{}"), Vec::new());
    assert_eq!(tvdb_id(&mut t, &context(), 1396), Err(Fail::NoMatch));
    let mut t = Tmdb(Err(NetError::Timeout), Vec::new());
    assert_eq!(tvdb_id(&mut t, &context(), 1396), Err(Fail::Unreachable));
}

#[test]
fn the_status_says_the_version_or_why_not() {
    let status_of = |r: Result<Response, NetError>, s| {
        let mut t = Scripted::new(vec![(Method::Get, "/api/v3/system/status", r)]);
        status(&mut t, s)
    };
    assert_eq!(
        status_of(
            ok(200, r#"{"appName":"Radarr","version":"5.0.0.1\u0000"}"#),
            Service::Radarr
        ),
        Status::Connected("5.0.0.1".into())
    );
    assert_eq!(
        status_of(
            ok(200, r#"{"appName":"Radarr","version":"5.0.0.1"}"#),
            Service::Sonarr
        ),
        Status::Invalid,
        "a Radarr where Sonarr should be"
    );
    assert_eq!(
        status_of(ok(200, "<html>"), Service::Radarr),
        Status::Invalid
    );
    assert_eq!(status_of(ok(302, ""), Service::Radarr), Status::Invalid);
    assert_eq!(status_of(ok(401, ""), Service::Radarr), Status::KeyRefused);
    assert_eq!(
        status_of(Err(NetError::Timeout), Service::Radarr),
        Status::Unreachable
    );
    assert_eq!(
        status_of(Err(NetError::Connect("refused".into())), Service::Sonarr),
        Status::Unreachable
    );
    let long = format!(r#"{{"version":"{}"}}"#, "9".repeat(80));
    assert_eq!(
        status_of(ok(200, &long), Service::Radarr),
        Status::Connected("9".repeat(MAX_VERSION))
    );
}

#[test]
fn no_debug_shows_the_key_the_base_path_or_a_message() {
    let url = ArrUrl::parse("https://media.example.test:8443/private-base").expect("a URL");
    let lan = Lan::new(url.clone(), KEY, Tcp::new(std::path::Path::new("/nowhere")));
    let inst = ArrInstance {
        url: Some(url),
        api_key: Some(KEY.into()),
        quality_profile: "Secret profile".into(),
        root_folder: "/data/private".into(),
        search_on_add: true,
    };
    let req = ArrRequest::get("/api/v3/movie/lookup?term=tmdb%3A603");
    for text in [
        format!("{lan:?}"),
        format!("{inst:?}"),
        format!("{req:?}"),
        format!(
            "{:?}",
            Fail::Refused("Path /data/private/Film exists".into())
        ),
    ] {
        for hidden in [KEY, "private", "Secret", "term", "Film"] {
            assert!(!text.contains(hidden), "{text} shows {hidden}");
        }
    }
    assert_eq!(format!("{lan:?}"), "Lan(media.example.test:8443)");
}

// --- over TCP, to a stand-in instance ---

/// What the stand-in answers a request's method and path with: a status, extra headers, a
/// body; or none to answer nothing (the connection held until the test ends).
type Answer = Box<dyn Fn(&str, &str) -> Option<(u16, String, String)> + Send + Sync>;

/// A tiny HTTP server on 127.0.0.1 standing in for Radarr or Sonarr: each connection one
/// request (its head and its body by `Content-Length`), kept, and answered by `answer`.
struct StandIn {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StandIn {
    fn start(answer: Answer) -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let addr = listener.local_addr().expect("its address");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, c, st) = (seen.clone(), connections.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                c.fetch_add(1, Ordering::SeqCst);
                let Some(raw) = read_request(&mut stream) else {
                    continue;
                };
                let line = raw.lines().next().unwrap_or_default().to_string();
                let mut parts = line.split(' ');
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                s.lock().expect("seen").push(raw);
                match answer(&method, &path) {
                    Some((status, headers, body)) => {
                        let out = format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{headers}\
                             Content-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(out.as_bytes());
                    }
                    None => held.push(stream),
                }
            }
        });
        StandIn {
            addr,
            seen,
            connections,
            stop,
            thread: Some(thread),
        }
    }

    fn url(&self, base: &str) -> ArrUrl {
        ArrUrl::parse(&format!("http://{}{base}", self.addr)).expect("the stand-in's URL")
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("seen").clone()
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // wakes the accept
        let _ = TcpStream::connect(self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A request's head and body, as text.
fn read_request(stream: &mut TcpStream) -> Option<String> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text[..end]
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .and_then(|v| v.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            if raw.len() >= end + 4 + length {
                return Some(text);
            }
        }
    }
}

/// A stand-in Radarr: the film not added yet, its profiles and folders, an add taken.
fn radarr_stand_in() -> StandIn {
    StandIn::start(Box::new(|method, path| {
        let body = match (method, path) {
            (_, p) if !p.starts_with("/radarr/api/v3/") => {
                return Some((404, String::new(), String::new()));
            }
            ("GET", p) if p.contains("/movie/lookup/tmdb") => FILM_LOOKUP.to_string(),
            ("GET", p) if p.ends_with("/qualityprofile") => PROFILES.to_string(),
            ("GET", p) if p.ends_with("/rootfolder") => FOLDERS.to_string(),
            ("GET", p) if p.ends_with("/system/status") => {
                r#"{"appName":"Radarr","version":"5.0.0.1"}"#.to_string()
            }
            ("POST", p) if p.ends_with("/movie") => {
                return Some((201, String::new(), "{\"id\":1}".into()));
            }
            _ => return Some((404, String::new(), String::new())),
        };
        Some((200, String::new(), body))
    }))
}

#[test]
fn a_film_is_added_over_tcp_with_the_key_in_its_header_under_the_base_path() {
    let server = radarr_stand_in();
    let mut lan = Lan::new(
        server.url("/radarr/"),
        KEY,
        Tcp::new(std::path::Path::new("/none")),
    );
    assert_eq!(add_film(&mut lan, &instance(), FILM), Ok(Outcome::Added));
    assert_eq!(
        status(&mut lan, Service::Radarr),
        Status::Connected("5.0.0.1".into())
    );
    let seen = server.seen();
    assert_eq!(seen.len(), 5);
    for raw in &seen {
        assert!(raw.contains(&format!("\r\nX-Api-Key: {KEY}\r\n")), "{raw}");
        assert!(
            raw.contains(&format!("\r\nHost: {}\r\n", server.addr)),
            "{raw}"
        );
        let line = raw.lines().next().unwrap_or_default();
        assert!(line.contains(" /radarr/api/v3/"), "{line}");
        assert!(!line.contains(KEY), "the key never in a URL: {line}");
    }
    assert!(seen[3].starts_with("POST /radarr/api/v3/movie HTTP/1.1\r\n"));
    assert!(seen[3].contains("\"qualityProfileId\":1"));
}

#[test]
fn an_instance_not_listening_is_unreachable() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").expect("a port");
        l.local_addr().expect("its address").port()
    };
    let url = ArrUrl::parse(&format!("http://127.0.0.1:{port}")).expect("a URL");
    let mut lan = Lan::new(url, KEY, Tcp::new(std::path::Path::new("/none")));
    assert_eq!(status(&mut lan, Service::Radarr), Status::Unreachable);
    assert_eq!(
        add_film(&mut lan, &instance(), FILM),
        Err(Fail::Unreachable)
    );
}

#[test]
fn an_instance_that_never_answers_times_out() {
    let server = StandIn::start(Box::new(|_, _| None));
    let mut lan = Lan::new(server.url(""), KEY, Tcp::new(std::path::Path::new("/none")))
        .with_timeout(Duration::from_millis(300));
    let start = Instant::now();
    assert_eq!(status(&mut lan, Service::Sonarr), Status::Unreachable);
    assert_eq!(
        add_show(&mut lan, &instance(), SHOW_TVDB),
        Err(Fail::Unreachable)
    );
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_redirect_is_never_followed_and_https_without_tls_goes_nowhere() {
    let elsewhere = StandIn::start(Box::new(|_, _| Some((200, String::new(), "{}".into()))));
    let target = format!("http://{}/api/v3/system/status", elsewhere.addr);
    let server = StandIn::start(Box::new(move |_, _| {
        Some((302, format!("Location: {target}\r\n"), String::new()))
    }));
    let mut lan = Lan::new(server.url(""), KEY, Tcp::new(std::path::Path::new("/none")));
    assert_eq!(status(&mut lan, Service::Radarr), Status::Invalid);
    assert_eq!(
        add_film(&mut lan, &instance(), FILM),
        Err(Fail::Unreachable)
    );
    assert_eq!(server.seen().len(), 3, "the lookups and nothing more");
    assert_eq!(
        elsewhere.connections.load(Ordering::SeqCst),
        0,
        "never followed"
    );
    // a build without TLS: an https:// instance is unreachable, nothing sent
    #[cfg(not(tern_hw))]
    {
        let url = ArrUrl::parse(&format!("https://{}", server.addr)).expect("a URL");
        let mut lan = Lan::new(url, KEY, Tcp::new(std::path::Path::new("/none")));
        let before = server.connections.load(Ordering::SeqCst);
        assert_eq!(status(&mut lan, Service::Radarr), Status::Unreachable);
        assert_eq!(server.connections.load(Ordering::SeqCst), before);
    }
}

/// A connector that keeps where each connection went.
struct Recording(Tcp, Arc<Mutex<Vec<String>>>);

impl LanConnector for Recording {
    fn connect(&mut self, url: &ArrUrl, deadline: Instant) -> Result<Box<dyn Stream>, NetError> {
        self.1.lock().expect("kept").push(url.authority());
        self.0.connect(url, deadline)
    }
}

#[test]
fn only_the_configured_host_is_ever_contacted() {
    let server = radarr_stand_in();
    let went = Arc::new(Mutex::new(Vec::new()));
    let mut lan = Lan::new(
        server.url("/radarr"),
        KEY,
        Recording(Tcp::new(std::path::Path::new("/none")), went.clone()),
    );
    assert_eq!(add_film(&mut lan, &instance(), FILM), Ok(Outcome::Added));
    let _ = status(&mut lan, Service::Radarr);
    let went = went.lock().expect("kept").clone();
    assert_eq!(went.len(), 5);
    assert!(
        went.iter().all(|a| *a == server.addr.to_string()),
        "{went:?}"
    );
    // a target not of the API's, or with a space, is never sent
    let before = server.connections.load(Ordering::SeqCst);
    assert_eq!(
        lan.send(&ArrRequest::get("//elsewhere/api")),
        Err(NetError::Refused)
    );
    assert_eq!(
        lan.send(&ArrRequest::get("/api/v3/a b")),
        Err(NetError::Refused)
    );
    assert_eq!(server.connections.load(Ordering::SeqCst), before);
}

#[test]
fn the_history_since_the_cursor_is_read_into_events() {
    let rows = r#"[
        {"id":5,"movieId":7,"sourceTitle":"x","date":"2026-12-01T10:00:00Z","eventType":"grabbed","data":{}},
        {"id":6,"movieId":7,"sourceTitle":"x","date":"2026-12-01T10:00:01Z","eventType":"downloadFolderImported","data":{"importedPath":"/data/films/F (2020)/f.mkv"},"movie":{"path":"/data/films/F (2020)","tmdbId":603}}
    ]"#;
    let mut t = Scripted::new(vec![(Method::Get, "/api/v3/history/since", ok(200, rows))]);
    let since = Cursor {
        date: "2026-12-01T09:59:00.5+00:00".into(),
        id: 4,
    };
    let (events, cursor) = history(&mut t, Service::Radarr, &since).expect("read");
    assert_eq!(
        t.paths(),
        ["/api/v3/history/since?date=2026-12-01T09%3A59%3A00.5%2B00%3A00&includeMovie=true"]
    );
    assert!(t.seen[0].large, "a large list");
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        events::ArrEvent::Imported { title, upgrade: false, .. } if title.tmdb == Some(603)
    ));
    assert_eq!(cursor.map(|c| c.id), Some(6));
    // Sonarr's asks for the series, not the episodes
    let mut t = Scripted::new(vec![(Method::Get, "/api/v3/history/since", ok(200, "[]"))]);
    assert_eq!(history(&mut t, Service::Sonarr, &since), Ok((vec![], None)));
    assert!(t.paths()[0].ends_with("&includeSeries=true&includeEpisode=false"));
    // not a list, the key refused, a strange cursor
    let mut t = Scripted::new(vec![(Method::Get, "/api/v3/history/since", ok(200, "{}"))]);
    assert_eq!(
        history(&mut t, Service::Radarr, &since),
        Err(Fail::Unreachable)
    );
    let mut t = Scripted::new(vec![(Method::Get, "/api/v3/history/since", ok(401, ""))]);
    assert_eq!(
        history(&mut t, Service::Radarr, &since),
        Err(Fail::KeyRefused)
    );
    let mut t = Scripted::new(vec![]);
    let odd = Cursor {
        date: "now&x=1".into(),
        id: 0,
    };
    assert_eq!(
        history(&mut t, Service::Radarr, &odd),
        Err(Fail::NotConfigured)
    );
    assert!(t.seen.is_empty(), "never sent");
}

#[test]
fn the_title_list_with_its_root_folders() {
    let mut t = Scripted::new(vec![
        (
            Method::Get,
            "/api/v3/rootfolder",
            ok(200, r#"[{"path":"/data/tv"}]"#),
        ),
        (
            Method::Get,
            "/api/v3/series",
            ok(
                200,
                r#"[{"path":"/data/tv/S","tvdbId":5,"statistics":{"episodeFileCount":2}}]"#,
            ),
        ),
    ]);
    let list = title_list(&mut t, Service::Sonarr).expect("read");
    assert_eq!(t.paths(), ["/api/v3/rootfolder", "/api/v3/series"]);
    assert_eq!((t.seen[0].large, t.seen[1].large), (false, true));
    assert_eq!(list.roots, vec!["/data/tv".to_string()]);
    assert_eq!(list.titles.len(), 1);
    assert_eq!(list.titles[0].tvdb, Some(5));
    let mut t = Scripted::new(vec![(Method::Get, "/api/v3/rootfolder", ok(500, ""))]);
    assert_eq!(title_list(&mut t, Service::Radarr), Err(Fail::Unreachable));
}

#[test]
fn only_a_large_list_may_be_larger_than_the_cap() {
    // a list of 2 MiB: above the cap of every other answer
    let big = format!(
        "[{}]",
        (0..20_000)
            .map(|i| format!(r#"{{"id":{i},"path":"/data/films/{i:0>80}","hasFile":true}}"#))
            .collect::<Vec<_>>()
            .join(",")
    );
    assert!(big.len() > http::MAX_BODY);
    let server = StandIn::start(Box::new(move |_, path| {
        let body = if path.ends_with("/rootfolder") {
            "[]".to_string()
        } else {
            big.clone()
        };
        Some((200, String::new(), body))
    }));
    let mut lan = Lan::new(server.url(""), KEY, Tcp::new(std::path::Path::new("/none")));
    assert_eq!(
        lan.send(&ArrRequest::get("/api/v3/movie"))
            .map(|r| r.status),
        Err(NetError::TooLarge)
    );
    let list = lan
        .send(&ArrRequest::large("/api/v3/movie"))
        .expect("a large list");
    assert!(list.body.len() > http::MAX_BODY);
    let mut lan = Lan::new(server.url(""), KEY, Tcp::new(std::path::Path::new("/none")));
    let titles = title_list(&mut lan, Service::Radarr).expect("read whole");
    assert_eq!(titles.titles.len(), 20_000);
}

#[test]
fn a_show_s_tmdb_id_is_found_by_its_tvdb_id() {
    use crate::tmdb::api::tests::ctx;
    struct Tmdb(Vec<String>, u16, &'static str);
    impl crate::tmdb::http::Transport for Tmdb {
        fn get(&mut self, req: &Request) -> Result<Response, NetError> {
            self.0.push(req.target.clone());
            ok(self.1, self.2)
        }
    }
    let mut t = Tmdb(
        Vec::new(),
        200,
        r#"{"movie_results":[],"tv_results":[{"id":1399,"name":"An Invented Show","popularity":1.0}]}"#,
    );
    assert_eq!(tmdb_of_tvdb(&mut t, &ctx("en-US"), 81189), Ok(1399));
    assert!(
        t.0[0].starts_with("/3/find/81189?") && t.0[0].contains("external_source=tvdb_id"),
        "{:?}",
        t.0
    );
    let mut none = Tmdb(Vec::new(), 200, r#"{"tv_results":[]}"#);
    assert_eq!(
        tmdb_of_tvdb(&mut none, &ctx("en-US"), 5),
        Err(Fail::NoMatch)
    );
    let mut down = Tmdb(Vec::new(), 503, "");
    assert_eq!(
        tmdb_of_tvdb(&mut down, &ctx("en-US"), 5),
        Err(Fail::Unreachable)
    );
}

#[test]
fn the_calendar_s_times_by_the_shows_ids() {
    // 2026-12-29T12:00:00Z
    let now = 1_798_545_600;
    let body = r#"[
        {"seriesId":4,"seasonNumber":1,"episodeNumber":3,"airDateUtc":"2027-01-04T02:00:00Z"},
        {"seriesId":4,"seasonNumber":1,"episodeNumber":4,"airDateUtc":"2027-01-11T02:00:00.5Z"},
        {"seriesId":4,"seasonNumber":1,"episodeNumber":5},
        {"seriesId":5,"seasonNumber":1,"episodeNumber":1,"airDateUtc":"soon"}]"#;
    let target = "/api/v3/calendar?start=2026-12-20&end=2027-04-28&unmonitored=true";
    let mut t = Scripted::new(vec![(Method::Get, target, ok(200, body))]);
    let got = calendar(&mut t, now).expect("read");
    assert_eq!(t.paths(), [target]);
    assert!(t.seen[0].large);
    let time = |episode, at| AirTime {
        series: 4,
        season: 1,
        episode,
        at,
    };
    let third = 1_799_028_000;
    assert_eq!(got, [time(3, third), time(4, third + 7 * 86_400)]);
    let mut t = Scripted::new(vec![(Method::Get, target, ok(200, "{}"))]);
    assert_eq!(calendar(&mut t, now), Err(Fail::Unreachable));
}
