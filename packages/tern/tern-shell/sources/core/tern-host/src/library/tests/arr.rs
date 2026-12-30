// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The requests' thread with a tiny HTTP server on 127.0.0.1 standing in for Radarr or
//! Sonarr (invented answers): a film added, the settings missing, a second request while one
//! runs, the instances' states, a show by its TVDB id from a fake TMDB; a title's state on its
//! instance and an instance's choices (GETs only), and a request going before the states
//! waiting; and nothing of the key, the URL's base path or a title in what the thread says.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use tern_api::library::{
    ArrApp, ArrState, EpisodeCount, InstanceChoices, Kind, QualityProfile, QueryId, RequestError,
    RequestOutcome, RootFolder, TitleState,
};
use tern_core::prefs::{ArrInstance, ArrPrefs, ArrUrl};
use tern_library::arr::http::{Lan, Tcp};
use tern_library::tmdb::http::{NetError, Request, Response, Transport};

/// An invented key, of the instances' shape.
const KEY: &str = "fedcba9876543210fedcba9876543210";
/// The base path the stand-in answers under.
const BASE: &str = "/hidden-base";

/// Answers a request's method and path with a status and a body; none: holds it unanswered.
type Answer = Arc<dyn Fn(&str, &str) -> Option<(u16, String)> + Send + Sync>;

/// The stand-in: one request per connection, answered by `answer`, its raw text kept.
struct StandIn {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StandIn {
    fn start(answer: Answer) -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let addr = listener.local_addr().expect("its address");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (seen.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                // the head, then the body by its length
                let text = loop {
                    let Ok(n) = stream.read(&mut buf) else {
                        break None;
                    };
                    if n == 0 {
                        break None;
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
                            break Some(text);
                        }
                    }
                };
                let Some(text) = text else { continue };
                let line = text.lines().next().unwrap_or_default().to_string();
                let mut parts = line.split(' ');
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                s.lock().expect("seen").push(text);
                match answer(&method, &path) {
                    Some((status, body)) => {
                        let out = format!(
                            "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}",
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
            stop,
            thread: Some(thread),
        }
    }

    fn instance(&self) -> ArrInstance {
        ArrInstance {
            url: ArrUrl::parse(&format!("http://{}{BASE}/", self.addr)),
            api_key: Some(KEY.into()),
            ..ArrInstance::default()
        }
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const PROFILES: &str = r#"[{"id":2,"name":"Any"}]"#;
const FOLDERS: &str = r#"[{"id":1,"path":"/data/media"}]"#;

/// A Radarr and a Sonarr in one: `/system/status` says `app`.
fn instance_answers(app: &'static str) -> Answer {
    Arc::new(move |method, path| {
        let Some(api) = path.strip_prefix(BASE) else {
            return Some((404, String::new()));
        };
        let body = match (method, api) {
            ("GET", "/api/v3/system/status") => {
                format!(r#"{{"appName":"{app}","version":"4.0.0.700"}}"#)
            }
            ("GET", p) if p.starts_with("/api/v3/movie/lookup/tmdb?tmdbId=603") => {
                r#"{"title":"An Invented Film","tmdbId":603,"year":1999}"#.into()
            }
            ("GET", p) if p.starts_with("/api/v3/series/lookup?term=tvdb%3A81189") => {
                r#"[{"title":"An Invented Show","tvdbId":81189,"seasons":[]}]"#.into()
            }
            ("GET", "/api/v3/qualityprofile") => PROFILES.into(),
            ("GET", "/api/v3/rootfolder") => FOLDERS.into(),
            ("GET", "/api/v3/movie?tmdbId=603") => {
                r#"[{"id":7,"tmdbId":603,"hasFile":false,"monitored":true}]"#.into()
            }
            ("GET", "/api/v3/movie?tmdbId=604") => {
                r#"[{"id":8,"tmdbId":604,"hasFile":true,"monitored":true}]"#.into()
            }
            ("GET", "/api/v3/movie?tmdbId=605") => {
                r#"[{"id":9,"tmdbId":605,"hasFile":false,"monitored":false}]"#.into()
            }
            ("GET", p) if p.starts_with("/api/v3/movie?tmdbId=") => "[]".into(),
            ("GET", "/api/v3/queue/details?movieId=7") => {
                r#"[{"movieId":7,"size":2000,"sizeleft":500,"timeleft":"00:01:40"}]"#.into()
            }
            ("GET", p) if p.starts_with("/api/v3/queue/details?") => "[]".into(),
            ("GET", "/api/v3/series?tvdbId=81189") => r#"[{"id":12,"tvdbId":81189,"monitored":true,
                "statistics":{"episodeFileCount":4,"episodeCount":9,"totalEpisodeCount":20}}]"#
                .into(),
            ("GET", "/api/v3/languageprofile") => return Some((404, String::new())),
            ("POST", "/api/v3/movie" | "/api/v3/series") => return Some((201, "{}".into())),
            _ => return Some((404, String::new())),
        };
        Some((200, body))
    })
}

impl Rig {
    fn request(&mut self, kind: Kind, tmdb_id: u64) -> QueryId {
        let id = self.id();
        self.host
            .ask(LibraryRequest::RequestTitle { id, kind, tmdb_id })
            .expect("taken");
        id
    }

    fn requested(&mut self, id: QueryId) -> Result<RequestOutcome, RequestError> {
        self.wait("the request's answer", |n| match n {
            LibraryNote::Event(LibraryEvent::TitleRequested { id: i, result, .. }, _)
                if *i == id =>
            {
                Some(result.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

/// What the requests' thread said since `from`, and every line said ever (other tests'
/// too: none may carry the key).
fn said() -> Vec<String> {
    crate::library::arr::SAID
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default()
}

fn nothing_private_said() {
    for line in said() {
        for hidden in [KEY, BASE, "Invented"] {
            assert!(!line.contains(hidden), "{line:?} carries {hidden}");
        }
        // the titles' ids as numbers of their own: a port the system gave (127.0.0.1:46031)
        // may hold the same digits
        for id in ["603", "81189", "1396"] {
            assert!(!says_number(&line, id), "{line:?} carries {id}");
        }
    }
}

/// Whether `line` has the number `n` with no digit just before or after it.
fn says_number(line: &str, n: &str) -> bool {
    line.match_indices(n).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + n.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_digit()) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

#[test]
fn a_number_said_is_told_from_the_digits_of_another() {
    assert!(says_number("film 603 asked", "603"));
    assert!(says_number("603", "603"));
    assert!(says_number("tmdb=603,", "603"));
    assert!(!says_number("127.0.0.1:46031", "603"));
    assert!(!says_number("16030", "603"));
}

#[test]
fn a_film_is_asked_of_radarr_and_the_answer_comes_back() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let server = StandIn::start(instance_answers("Radarr"));
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.set_arr(ArrPrefs {
        radarr: server.instance(),
        ..ArrPrefs::default()
    });
    let id = r.request(Kind::Films, 603);
    assert_eq!(r.requested(id), Ok(RequestOutcome::Added));
    let seen = server.seen.lock().expect("seen").clone();
    assert_eq!(seen.len(), 4, "lookup, profiles, folders, the add");
    assert!(seen[3].starts_with(&format!("POST {BASE}/api/v3/movie HTTP/1.1\r\n")));
    assert!(
        seen.iter()
            .all(|s| s.contains(&format!("X-Api-Key: {KEY}\r\n")))
    );
    nothing_private_said();
}

#[test]
fn a_title_with_its_instance_not_set_up_is_not_configured_and_nothing_is_asked() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let server = StandIn::start(instance_answers("Radarr"));
    let mut r = Rig::start(config(&scratch, &fs));
    // a URL and no key: not set up either
    r.host.set_arr(ArrPrefs {
        radarr: ArrInstance {
            api_key: None,
            ..server.instance()
        },
        ..ArrPrefs::default()
    });
    let film = r.request(Kind::Films, 603);
    assert_eq!(r.requested(film), Err(RequestError::NotConfigured));
    let show = r.request(Kind::Shows, 1396);
    assert_eq!(r.requested(show), Err(RequestError::NotConfigured));
    assert!(server.seen.lock().expect("seen").is_empty());
}

#[test]
fn a_second_request_while_one_runs_is_busy_and_a_silent_instance_is_unreachable() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let server = StandIn::start(Arc::new(|_, _| None));
    let mut cfg = config(&scratch, &fs);
    cfg.arr = Arc::new(|_, url, key| {
        Box::new(
            Lan::new(url, key, Tcp::new(std::path::Path::new("/none")))
                .with_timeout(Duration::from_millis(400)),
        )
    });
    let mut r = Rig::start(cfg);
    r.host.set_arr(ArrPrefs {
        radarr: server.instance(),
        sonarr: server.instance(),
    });
    let first = r.request(Kind::Films, 603);
    let id = r.id();
    assert_eq!(
        r.host.ask(LibraryRequest::RequestTitle {
            id,
            kind: Kind::Shows,
            tmdb_id: 1396,
        }),
        Err(LibraryError::Busy)
    );
    // the status waits its turn
    let status = r.id();
    r.host
        .ask(LibraryRequest::ArrStatus { id: status })
        .expect("taken");
    assert_eq!(r.requested(first), Err(RequestError::Unreachable));
    let states = r.wait("the states", |n| match n {
        LibraryNote::Event(
            LibraryEvent::ArrStatus {
                id, radarr, sonarr, ..
            },
            _,
        ) if *id == status => Some((radarr.clone(), sonarr.clone())),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(states, (ArrState::Unreachable, ArrState::Unreachable));
    // answered: another may come
    let again = r.request(Kind::Films, 603);
    assert_eq!(r.requested(again), Err(RequestError::Unreachable));
    let lines = said();
    let authority = server.addr.to_string();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("Radarr at") && l.contains(&authority)),
        "a failure names the host and port: {lines:?}"
    );
    nothing_private_said();
}

#[test]
fn the_states_say_connected_off_and_a_wrong_instance() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let radarr = StandIn::start(instance_answers("Radarr"));
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.set_arr(ArrPrefs::default());
    let ask = |r: &mut Rig| {
        let id = r.id();
        r.host.ask(LibraryRequest::ArrStatus { id }).expect("taken");
        r.wait("the states", |n| match n {
            LibraryNote::Event(
                LibraryEvent::ArrStatus {
                    id: i,
                    radarr,
                    sonarr,
                    ..
                },
                _,
            ) if *i == id => Some((radarr.clone(), sonarr.clone())),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    };
    assert_eq!(ask(&mut r), (ArrState::Off, ArrState::Off));
    // the Radarr where the Sonarr should be too
    r.host.set_arr(ArrPrefs {
        radarr: radarr.instance(),
        sonarr: radarr.instance(),
    });
    assert_eq!(
        ask(&mut r),
        (
            ArrState::Connected {
                version: "4.0.0.700".into()
            },
            ArrState::Invalid
        )
    );
    nothing_private_said();
}

/// TMDB, for a show's external ids only.
struct ExternalIds;

impl Transport for ExternalIds {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        let body = if req.target.starts_with("/3/tv/1396/external_ids") {
            r#"{"id":1396,"tvdb_id":81189}"#
        } else if req.target.starts_with("/3/tv/1397/external_ids") {
            r#"{"id":1397,"tvdb_id":null}"#
        } else {
            return Ok(Response {
                status: 404,
                ..Response::default()
            });
        };
        Ok(Response {
            status: 200,
            body: body.as_bytes().to_vec(),
            ..Response::default()
        })
    }
}

#[test]
fn a_show_is_asked_of_sonarr_by_the_tvdb_id_tmdb_gives() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let sonarr = StandIn::start(instance_answers("Sonarr"));
    let mut cfg = config(&scratch, &fs);
    cfg.transport = Arc::new(|| Some(Box::new(ExternalIds) as Box<dyn Transport>));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(super::tmdb::prefs());
    r.host.set_arr(ArrPrefs {
        sonarr: sonarr.instance(),
        ..ArrPrefs::default()
    });
    let id = r.request(Kind::Shows, 1396);
    assert_eq!(r.requested(id), Ok(RequestOutcome::Added));
    let seen = sonarr.seen.lock().expect("seen").clone();
    assert!(
        seen[0].starts_with(&format!(
            "GET {BASE}/api/v3/series/lookup?term=tvdb%3A81189 HTTP/1.1"
        )),
        "{:?}",
        seen[0]
    );
    let post = seen.last().expect("the add");
    assert!(post.starts_with(&format!("POST {BASE}/api/v3/series HTTP/1.1")));
    assert!(post.contains("\"seasonFolder\":true"));
    assert!(!post.contains("languageProfileId"), "v4: none");
    // no TVDB id at TMDB: no match, Sonarr not asked
    let before = seen.len();
    let id = r.request(Kind::Shows, 1397);
    assert_eq!(r.requested(id), Err(RequestError::NoMatch));
    assert_eq!(sonarr.seen.lock().expect("seen").len(), before);
    nothing_private_said();
}

impl Rig {
    fn state(&mut self, kind: Kind, tmdb_id: u64) -> QueryId {
        let id = self.id();
        self.host
            .ask(LibraryRequest::ArrTitleState { id, kind, tmdb_id })
            .expect("taken");
        id
    }

    fn stated(&mut self, id: QueryId) -> Result<TitleState, RequestError> {
        self.wait("the state", |n| match n {
            LibraryNote::Event(LibraryEvent::ArrTitleState { id: i, state, .. }, _) if *i == id => {
                Some(state.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn choices(&mut self, app: ArrApp) -> Result<InstanceChoices, RequestError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::ArrChoices { id, app })
            .expect("taken");
        self.wait("the choices", |n| match n {
            LibraryNote::Event(LibraryEvent::ArrChoices { id: i, choices, .. }, _) if *i == id => {
                Some(choices.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

/// Every request the stand-in saw was a GET.
fn only_gets(server: &StandIn) {
    let seen = server.seen.lock().expect("seen").clone();
    assert!(!seen.is_empty());
    for s in &seen {
        assert!(s.starts_with(&format!("GET {BASE}/api/v3/")), "{s:?}");
    }
}

#[test]
fn a_film_s_state_is_radarr_s_own_read_with_gets() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let server = StandIn::start(instance_answers("Radarr"));
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.set_arr(ArrPrefs {
        radarr: server.instance(),
        ..ArrPrefs::default()
    });
    let id = r.state(Kind::Films, 603);
    assert_eq!(
        r.stated(id),
        Ok(TitleState::Downloading {
            percent: 75,
            eta: Some(Duration::from_secs(100)),
            episodes: None
        })
    );
    let id = r.state(Kind::Films, 604);
    assert_eq!(r.stated(id), Ok(TitleState::Downloaded { episodes: None }));
    let id = r.state(Kind::Films, 605);
    assert_eq!(r.stated(id), Ok(TitleState::Unmonitored));
    // removed in Radarr: not there, whatever was asked of it before
    let id = r.state(Kind::Films, 606);
    assert_eq!(r.stated(id), Ok(TitleState::NotThere));
    // Sonarr not set up
    let id = r.state(Kind::Shows, 1396);
    assert_eq!(r.stated(id), Err(RequestError::NotConfigured));
    only_gets(&server);
    let seen = server.seen.lock().expect("seen").clone();
    assert_eq!(seen.len(), 6, "two calls, one, two, one");
    assert!(
        seen.iter()
            .all(|s| s.contains(&format!("X-Api-Key: {KEY}\r\n")))
    );
    nothing_private_said();
}

#[test]
fn a_show_s_state_comes_by_the_tvdb_id_tmdb_gives_once() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let sonarr = StandIn::start(instance_answers("Sonarr"));
    let mut cfg = config(&scratch, &fs);
    cfg.transport = Arc::new(|| Some(Box::new(ExternalIds) as Box<dyn Transport>));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(super::tmdb::prefs());
    r.host.set_arr(ArrPrefs {
        sonarr: sonarr.instance(),
        ..ArrPrefs::default()
    });
    let downloaded = Ok(TitleState::Downloaded {
        episodes: Some(EpisodeCount {
            files: 4,
            episodes: 9,
        }),
    });
    let id = r.state(Kind::Shows, 1396);
    assert_eq!(r.stated(id), downloaded);
    let id = r.state(Kind::Shows, 1396);
    assert_eq!(r.stated(id), downloaded);
    // no TVDB id at TMDB: no Sonarr has it, and Sonarr isn't asked
    let before = sonarr.seen.lock().expect("seen").len();
    let id = r.state(Kind::Shows, 1397);
    assert_eq!(r.stated(id), Ok(TitleState::NotThere));
    assert_eq!(sonarr.seen.lock().expect("seen").len(), before);
    only_gets(&sonarr);
    nothing_private_said();
}

#[test]
fn a_state_and_the_choices_say_the_key_refused_unreachable_and_busy() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let refusing = StandIn::start(Arc::new(|_, _| Some((401, String::new()))));
    let silent = StandIn::start(Arc::new(|_, _| None));
    let mut cfg = config(&scratch, &fs);
    cfg.arr = Arc::new(|_, url, key| {
        Box::new(
            Lan::new(url, key, Tcp::new(std::path::Path::new("/none")))
                .with_timeout(Duration::from_millis(400)),
        )
    });
    let mut r = Rig::start(cfg);
    r.host.set_arr(ArrPrefs {
        radarr: refusing.instance(),
        sonarr: silent.instance(),
    });
    let id = r.state(Kind::Films, 603);
    assert_eq!(r.stated(id), Err(RequestError::KeyRefused));
    assert_eq!(r.choices(ArrApp::Radarr), Err(RequestError::KeyRefused));
    only_gets(&refusing);
    // Sonarr silent: the choices wait for it; another ask of them meanwhile is busy, a
    // state isn't
    let id = r.id();
    r.host
        .ask(LibraryRequest::ArrChoices {
            id,
            app: ArrApp::Sonarr,
        })
        .expect("taken");
    let again = r.id();
    assert_eq!(
        r.host.ask(LibraryRequest::ArrChoices {
            id: again,
            app: ArrApp::Sonarr,
        }),
        Err(LibraryError::Busy)
    );
    let film = r.state(Kind::Films, 603);
    let busy = r.id();
    assert_eq!(
        r.host.ask(LibraryRequest::ArrTitleState {
            id: busy,
            kind: Kind::Films,
            tmdb_id: 604,
        }),
        Err(LibraryError::Busy),
        "one state at a time"
    );
    let choices = r.wait("the choices", |n| match n {
        LibraryNote::Event(LibraryEvent::ArrChoices { id: i, choices, .. }, _) if *i == id => {
            Some(choices.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(choices, Err(RequestError::Unreachable));
    assert_eq!(r.stated(film), Err(RequestError::KeyRefused));
    // answered: asked again, taken
    let id = r.state(Kind::Films, 604);
    assert_eq!(r.stated(id), Err(RequestError::KeyRefused));
    nothing_private_said();
}

#[test]
fn a_request_goes_before_the_states_and_choices_waiting() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let silent = StandIn::start(Arc::new(|_, _| None));
    let mut cfg = config(&scratch, &fs);
    cfg.arr = Arc::new(|_, url, key| {
        Box::new(
            Lan::new(url, key, Tcp::new(std::path::Path::new("/none")))
                .with_timeout(Duration::from_millis(300)),
        )
    });
    let mut r = Rig::start(cfg);
    r.host.set_arr(ArrPrefs {
        radarr: silent.instance(),
        ..ArrPrefs::default()
    });
    // a hook preview runs (held by the silent instance); a state and the choices wait; then a
    // request comes and is answered before them
    let hook = r.id();
    r.host
        .ask(LibraryRequest::ArrHookPreview {
            id: hook,
            app: ArrApp::Radarr,
        })
        .expect("taken");
    std::thread::sleep(Duration::from_millis(50));
    let state = r.state(Kind::Films, 603);
    let choices = r.id();
    r.host
        .ask(LibraryRequest::ArrChoices {
            id: choices,
            app: ArrApp::Radarr,
        })
        .expect("taken");
    let request = r.request(Kind::Films, 603);
    let order: Vec<QueryId> = (0..4)
        .map(|_| {
            r.wait("an answer", |n| match n {
                LibraryNote::Event(
                    LibraryEvent::ArrHookPreview { id, .. }
                    | LibraryEvent::ArrTitleState { id, .. }
                    | LibraryEvent::ArrChoices { id, .. }
                    | LibraryEvent::TitleRequested { id, .. },
                    _,
                ) => Some(*id),
                LibraryNote::Event(..)
                | LibraryNote::Resolved { .. }
                | LibraryNote::Follows { .. } => None,
            })
        })
        .collect();
    assert_eq!(order, vec![hook, request, state, choices]);
}

#[test]
fn the_choices_are_the_instance_s_profiles_and_folders() {
    let scratch = Scratch::new(line!());
    let fs = library();
    let server = StandIn::start(instance_answers("Radarr"));
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.set_arr(ArrPrefs {
        radarr: server.instance(),
        ..ArrPrefs::default()
    });
    assert_eq!(
        r.choices(ArrApp::Radarr),
        Ok(InstanceChoices {
            profiles: vec![QualityProfile {
                id: 2,
                name: "Any".into()
            }],
            folders: vec![RootFolder {
                path: "/data/media".into(),
                free_bytes: None
            }],
        })
    );
    assert_eq!(r.choices(ArrApp::Sonarr), Err(RequestError::NotConfigured));
    only_gets(&server);
    nothing_private_said();
}

/// TMDB for a show's ids and its seasons: 1396 is Sonarr's (TVDB 81189), 1398 isn't
/// (TVDB 81190), with specials and two seasons.
struct WithSeasons;

impl Transport for WithSeasons {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        let body = if req.target.starts_with("/3/tv/1396/external_ids") {
            r#"{"id":1396,"tvdb_id":81189}"#
        } else if req.target.starts_with("/3/tv/1398/external_ids") {
            r#"{"id":1398,"tvdb_id":81190}"#
        } else if req.target.starts_with("/3/tv/1398?") {
            r#"{"id":1398,"name":"Invented Too","seasons":[
                {"season_number":0,"episode_count":2},{"season_number":1,"episode_count":8},
                {"season_number":2,"episode_count":6}]}"#
        } else {
            return Ok(Response {
                status: 404,
                ..Response::default()
            });
        };
        Ok(Response {
            status: 200,
            body: body.as_bytes().to_vec(),
            ..Response::default()
        })
    }
}

/// Sonarr's series 12 (season 1 monitored and there, season 2 not); once a PUT came, as the
/// PUT made it (season 2 monitored).
fn seasons_answers() -> Answer {
    let put = Arc::new(AtomicBool::new(false));
    Arc::new(move |method, path| {
        let Some(api) = path.strip_prefix(BASE) else {
            return Some((404, String::new()));
        };
        let second = if put.load(Ordering::SeqCst) {
            "true"
        } else {
            "false"
        };
        let series = format!(
            r#"{{"id":12,"tvdbId":81189,"title":"Invented","monitored":true,"seasons":[
            {{"seasonNumber":0,"monitored":false,"statistics":{{"episodeFileCount":0,"episodeCount":0,"totalEpisodeCount":2}}}},
            {{"seasonNumber":1,"monitored":true,"statistics":{{"episodeFileCount":6,"episodeCount":6,"totalEpisodeCount":6}}}},
            {{"seasonNumber":2,"monitored":{second},"statistics":{{"episodeFileCount":0,"episodeCount":0,"totalEpisodeCount":9}}}}],
            "statistics":{{"episodeFileCount":6,"episodeCount":6,"totalEpisodeCount":17}}}}"#
        );
        let body = match (method, api) {
            ("GET", "/api/v3/series/lookup?term=tvdb%3A81189") => {
                r#"[{"title":"Invented","tvdbId":81189,"id":12,"seasons":[]}]"#.into()
            }
            ("GET", "/api/v3/series/lookup?term=tvdb%3A81190") => {
                r#"[{"title":"Invented Too","tvdbId":81190,"seasons":[
                    {"seasonNumber":0,"monitored":false},{"seasonNumber":1,"monitored":true},
                    {"seasonNumber":2,"monitored":true}]}]"#
                    .into()
            }
            ("GET", "/api/v3/series?tvdbId=81189") => format!("[{series}]"),
            ("GET", "/api/v3/series?tvdbId=81190") => "[]".into(),
            ("GET", "/api/v3/series/12") => series,
            ("PUT", "/api/v3/series/12") => {
                put.store(true, Ordering::SeqCst);
                return Some((202, r#"{"id":12}"#.into()));
            }
            ("POST", "/api/v3/command") => return Some((201, r#"{"id":5}"#.into())),
            ("GET", "/api/v3/qualityprofile") => PROFILES.into(),
            ("GET", "/api/v3/rootfolder") => FOLDERS.into(),
            ("GET", p) if p.starts_with("/api/v3/queue/details?") => "[]".into(),
            ("POST", "/api/v3/series") => return Some((201, "{}".into())),
            _ => return Some((404, String::new())),
        };
        Some((200, body))
    })
}

impl Rig {
    fn ask_seasons(&mut self, tmdb_id: u64, seasons: tern_api::library::SeasonPick) -> QueryId {
        let id = self.id();
        self.host
            .ask(LibraryRequest::RequestSeasons {
                id,
                tmdb_id,
                seasons,
            })
            .expect("taken");
        id
    }

    /// A show's state and its seasons by number: (monitored, complete).
    #[allow(clippy::type_complexity)]
    fn seasons_stated(
        &mut self,
        id: QueryId,
    ) -> (Result<TitleState, RequestError>, Vec<(u16, bool, bool)>) {
        self.wait("the state", |n| match n {
            LibraryNote::Event(
                LibraryEvent::ArrTitleState {
                    id: i,
                    state,
                    seasons,
                    ..
                },
                _,
            ) if *i == id => Some((
                state.clone(),
                seasons
                    .iter()
                    .map(|s| (s.number, s.monitored, s.complete))
                    .collect(),
            )),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

#[test]
fn a_show_s_seasons_are_told_with_its_state_and_asked_for_one_by_one() {
    use tern_api::library::SeasonPick;
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let sonarr = StandIn::start(seasons_answers());
    let mut cfg = config(&scratch, &fs);
    cfg.transport = Arc::new(|| Some(Box::new(WithSeasons) as Box<dyn Transport>));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(super::tmdb::prefs());
    r.host.set_arr(ArrPrefs {
        sonarr: sonarr.instance(),
        ..ArrPrefs::default()
    });
    // Sonarr's show: its seasons, season 2 to request
    let id = r.state(Kind::Shows, 1396);
    let (state, seasons) = r.seasons_stated(id);
    assert!(
        matches!(state, Ok(TitleState::Downloaded { .. })),
        "{state:?}"
    );
    assert_eq!(
        seasons,
        vec![(0, false, false), (1, true, true), (2, false, false)]
    );
    only_gets(&sonarr);
    // season 2 asked for: monitored (the PUT), read back, searched for
    let id = r.ask_seasons(1396, SeasonPick::Only(vec![2]));
    assert_eq!(r.requested(id), Ok(RequestOutcome::Added));
    let seen = sonarr.seen.lock().expect("seen").clone();
    let n = seen.len();
    assert!(seen[n - 3].starts_with(&format!("PUT {BASE}/api/v3/series/12 HTTP/1.1")));
    assert!(seen[n - 2].starts_with(&format!("GET {BASE}/api/v3/series/12 HTTP/1.1")));
    assert!(seen[n - 1].starts_with(&format!("POST {BASE}/api/v3/command HTTP/1.1")));
    assert!(seen[n - 1].ends_with(r#"{"name":"SeasonSearch","seriesId":12,"seasonNumber":2}"#));
    assert!(seen.iter().all(|s| !s.starts_with("DELETE")));
    // a show Sonarr hasn't: TMDB's seasons, none complete; added with season 1 only
    let id = r.state(Kind::Shows, 1398);
    let (state, seasons) = r.seasons_stated(id);
    assert_eq!(state, Ok(TitleState::NotThere));
    assert_eq!(
        seasons,
        vec![(0, false, false), (1, false, false), (2, false, false)]
    );
    let id = r.ask_seasons(1398, SeasonPick::Only(vec![1]));
    assert_eq!(r.requested(id), Ok(RequestOutcome::Added));
    let seen = sonarr.seen.lock().expect("seen").clone();
    let post = seen.last().expect("the add");
    assert!(post.starts_with(&format!("POST {BASE}/api/v3/series HTTP/1.1")));
    assert!(post.contains(r#""monitorNewItems":"none""#));
    assert!(post.contains(r#"{"seasonNumber":1,"monitored":true}"#));
    assert!(post.contains(r#"{"seasonNumber":2,"monitored":false}"#));
    nothing_private_said();
}
