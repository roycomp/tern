// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Radarr tells, end to end with the library's threads: a stand-in instance (invented
//! answers in API v3's shape, its paths `/data/movies/...` as a container would have them)
//! read by the catch-up, the share in memory, the store in a scratch folder. An import
//! scanned with its id, an upgrade's state carried, a deletion only where the file is known
//! gone, the titles gone from the instance compared away; the history's place kept, from now
//! the first time; the UI told of titles gone from the instance or changed there; nothing
//! private said.

use super::*;
use tern_core::prefs::{ArrInstance, ArrPrefs, ArrUrl};
use tern_library::arr::http::{ArrRequest, ArrTransport, Method};
use tern_library::recognise::Recognised;
use tern_library::store::{Library, TOLD_KEYS};
use tern_library::tmdb::http::{NetError, Response};

/// An invented key, of the instances' shape.
const KEY: &str = "00112233445566778899aabbccddeeff";

/// The stand-in's answers by path, and the targets asked.
#[derive(Clone, Default)]
struct Stand {
    history: Arc<Mutex<String>>,
    movies: Arc<Mutex<String>>,
    /// Sonarr's.
    series: Arc<Mutex<String>>,
    calendar: Arc<Mutex<String>>,
    roots: Arc<Mutex<String>>,
    seen: Arc<Mutex<Vec<String>>>,
    methods: Arc<Mutex<Vec<Method>>>,
}

impl ArrTransport for Stand {
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
        self.seen.lock().expect("seen").push(req.target.clone());
        self.methods.lock().expect("methods").push(req.method);
        let body = match req.path() {
            "/api/v3/history/since" => self.history.lock().expect("history").clone(),
            "/api/v3/movie" => self.movies.lock().expect("movies").clone(),
            "/api/v3/series" => self.series.lock().expect("series").clone(),
            "/api/v3/calendar" => self.calendar.lock().expect("calendar").clone(),
            "/api/v3/rootfolder" => self.roots.lock().expect("roots").clone(),
            _ => {
                return Ok(Response {
                    status: 404,
                    ..Response::default()
                });
            }
        };
        Ok(Response {
            status: 200,
            body: body.into_bytes(),
            ..Response::default()
        })
    }

    fn authority(&self) -> String {
        "192.0.2.10:7878".into()
    }
}

impl Stand {
    fn new() -> Stand {
        let s = Stand::default();
        *s.history.lock().expect("history") = "[]".into();
        *s.movies.lock().expect("movies") = "[]".into();
        *s.roots.lock().expect("roots") = r#"[{"id":1,"path":"/data/movies"}]"#.into();
        s
    }

    fn history(&self, rows: &[String]) {
        *self.history.lock().expect("history") = format!("[{}]", rows.join(","));
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("seen").clone()
    }

    fn methods(&self) -> Vec<Method> {
        self.methods.lock().expect("methods").clone()
    }
}

fn told_config(scratch: &Scratch, fs: &Fs, stand: &Stand) -> LibraryConfig {
    let mut cfg = config(scratch, fs);
    let s = stand.clone();
    cfg.arr = Arc::new(move |_, _, _| Box::new(s.clone()) as Box<dyn ArrTransport>);
    cfg.arr_timing.catch_up = Some(Duration::from_millis(150));
    cfg
}

fn radarr() -> ArrPrefs {
    ArrPrefs {
        radarr: ArrInstance {
            url: ArrUrl::parse("http://192.0.2.10:7878"),
            api_key: Some(KEY.into()),
            ..ArrInstance::default()
        },
        ..ArrPrefs::default()
    }
}

/// A history row of Radarr's for the film 603 in its folder `folder`.
fn row(id: i64, kind: &str, data: &str, source: &str, folder: &str) -> String {
    format!(
        r#"{{"id":{id},"movieId":7,"sourceTitle":"{source}","date":"2027-01-15T08:00:{id:02}Z","eventType":"{kind}","data":{{{data}}},"movie":{{"path":"/data/movies/{folder}","tmdbId":603}}}}"#
    )
}

/// Waits (10 s at most) until `f` holds of the store.
fn until(scratch: &Scratch, what: &str, mut f: impl FnMut(&mut Library) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(mut lib) = Library::open(&scratch.db())
            && f(&mut lib)
        {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn row_id(lib: &mut Library, path: &str) -> Option<tern_library::store::FileId> {
    lib.file_at(Path::new(path)).ok().flatten()
}

fn nothing_private_said() {
    let said = crate::library::arr::SAID
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    for line in said.iter().filter(|l| l.starts_with("told")) {
        for hidden in [KEY, "data", "movies", "Film", "603", "192.0.2.10:7878/"] {
            assert!(!line.contains(hidden), "{line:?} carries {hidden}");
        }
    }
}

#[test]
fn an_import_is_scanned_with_its_id_and_the_rows_said_changed() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[(
        "/media/network/films/Old Film (2019)/Old Film (2019).mkv",
        5,
    )]);
    let stand = Stand::new();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    let new = "/media/network/films/New Film (2021)/New Film (2021).mkv";
    fs.add(new, 7);
    stand.history(&[row(
        3,
        "downloadFolderImported",
        r#""importedPath":"/data/movies/New Film (2021)/New Film (2021).mkv""#,
        "x",
        "New Film (2021)",
    )]);
    // the round's news gone by
    r.comes(Duration::from_millis(300), |_| false);
    r.host.set_arr(radarr());
    until(&scratch, "the import's row", |lib| {
        lib.films().is_ok_and(|films| {
            films.iter().flat_map(|t| &t.files).any(|i| {
                i.path == Path::new(new)
                    && matches!(&i.what, Recognised::Film(f) if f.ids.tmdb == Some(603))
            })
        })
    });
    assert!(r.comes(Duration::from_secs(5), |n| matches!(
        n,
        LibraryNote::Event(
            LibraryEvent::RowChanged {
                row: Row::RecentlyAdded,
                kind: Kind::Films
            },
            _
        )
    )));
    // the first catch-up only noted where the history is: from now
    let seen = stand.seen();
    let first = seen
        .iter()
        .find(|t| t.starts_with("/api/v3/history/since"))
        .expect("the history read");
    assert!(
        first.starts_with("/api/v3/history/since?date=2027-01-15T08%3A00%3A00Z&"),
        "{first}"
    );
    until(&scratch, "the place in the history", |lib| {
        lib.told_state(TOLD_KEYS[0])
            .ok()
            .flatten()
            .is_some_and(|v| v.ends_with(" 3 2027-01-15T08:00:03Z"))
    });
    nothing_private_said();
}

#[test]
fn an_upgrade_carries_the_state_and_drops_the_old_row() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let old = "/media/network/films/F (2020)/F (2020) 720p.mkv";
    let new = "/media/network/films/F (2020)/F (2020) 2160p.mkv";
    let fs = Fs::with(&[(old, 5)]);
    let stand = Stand::new();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    {
        let mut lib = Library::open(&scratch.db()).expect("the store");
        let id = row_id(&mut lib, old).expect("the old file's row");
        lib.set_watched(id, true, 1_700_000_000).expect("watched");
    }
    fs.lock().files.remove(Path::new(old));
    fs.add(new, 9);
    stand.history(&[
        row(
            4,
            "movieFileDeleted",
            r#""reason":"Upgrade""#,
            "/data/movies/F (2020)/F (2020) 720p.mkv",
            "F (2020)",
        ),
        row(
            5,
            "downloadFolderImported",
            r#""importedPath":"/data/movies/F (2020)/F (2020) 2160p.mkv""#,
            "x",
            "F (2020)",
        ),
    ]);
    r.host.set_arr(radarr());
    until(&scratch, "the state carried", |lib| {
        row_id(lib, new)
            .and_then(|id| lib.state(id).ok())
            .is_some_and(|s| s.watched && s.play_count == 1)
    });
    until(&scratch, "the old row dropped", |lib| {
        row_id(lib, old).is_none()
    });
    nothing_private_said();
}

#[test]
fn a_deletion_drops_a_row_only_where_its_file_is_known_gone() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let a = "/media/network/films/A (2001)/a.mkv";
    let b = "/media/network/films/B (2002)/b.mkv";
    let c = "/media/network/tv2/C (2003)/c.mkv";
    let fs = Fs::with(&[(a, 1), (b, 2), (c, 3)]);
    let stand = Stand::new();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    // a still there; c's share offline; b gone
    fs.lock().files.remove(Path::new(b));
    fs.lock().files.remove(Path::new(c));
    fs.lock()
        .offline
        .insert(PathBuf::from("/media/network/tv2"), 1_000);
    let deleted = |id, path: &str, folder| {
        row(
            id,
            "movieFileDeleted",
            r#""reason":"Manual""#,
            &format!("/data/movies/{path}"),
            folder,
        )
    };
    stand.history(&[
        deleted(6, "A (2001)/a.mkv", "A (2001)"),
        deleted(7, "C (2003)/c.mkv", "C (2003)"),
        deleted(8, "B (2002)/b.mkv", "B (2002)"),
    ]);
    r.host.set_arr(radarr());
    until(&scratch, "b's row dropped", |lib| row_id(lib, b).is_none());
    let mut lib = Library::open(&scratch.db()).expect("the store");
    assert!(row_id(&mut lib, a).is_some(), "still there: kept");
    assert!(
        row_id(&mut lib, c).is_some(),
        "its place unreachable: left to the scans"
    );
    nothing_private_said();
}

#[test]
fn the_titles_gone_from_the_instance_go_where_their_files_are_gone() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let a = "/media/network/films/A (2001)/a.mkv";
    let b = "/media/network/films/B (2002)/b.mkv";
    let c = "/media/network/films/C (2003)/c.mkv";
    let fs = Fs::with(&[(a, 1), (b, 2), (c, 3)]);
    let stand = Stand::new();
    *stand.movies.lock().expect("movies") = r#"[
        {"id":1,"path":"/data/movies/A (2001)","tmdbId":11,"hasFile":true,
         "movieFile":{"path":"/data/movies/A (2001)/a.mkv"}},
        {"id":2,"path":"/data/movies/C (2003)","tmdbId":13,"hasFile":false}
    ]"#
    .into();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    // B taken out of the instance with its files; C's file not in the instance, still there
    fs.lock().files.remove(Path::new(b));
    r.host.set_arr(radarr());
    until(&scratch, "b's row dropped", |lib| row_id(lib, b).is_none());
    let mut lib = Library::open(&scratch.db()).expect("the store");
    assert!(row_id(&mut lib, a).is_some());
    assert!(row_id(&mut lib, c).is_some(), "its file is there");
    assert!(
        stand.seen().iter().any(|t| t == "/api/v3/movie"),
        "the list read"
    );
    nothing_private_said();
}

/// TMDB's search knows the year's obscure namesake alone; the film Radarr has is there by
/// its id.
struct Namesakes;

impl tern_library::tmdb::http::Transport for Namesakes {
    fn get(&mut self, req: &tern_library::tmdb::http::Request) -> Result<Response, NetError> {
        let film = |id: u32, year: u32| {
            format!(
                r#"{{"id":{id},"title":"Low Tide","release_date":"{year}-05-01","popularity":0.4,
                    "poster_path":"/p{id}.jpg"}}"#
            )
        };
        let t = req.target.as_str();
        let body = if req.host == tern_library::tmdb::http::IMAGE_HOST {
            vec![0xFF, 0xD8, 0xFF, 0xE0]
        } else if t.starts_with("/3/search/movie?query=Low%20Tide") {
            format!(r#"{{"results":[{}]}}"#, film(77, 2019)).into_bytes()
        } else if t.starts_with("/3/movie/77?") {
            film(77, 2019).into_bytes()
        } else if t.starts_with("/3/movie/42?") {
            film(42, 2020).into_bytes()
        } else {
            br#"{"results":[]}"#.to_vec()
        };
        Ok(Response {
            status: 200,
            body,
            ..Response::default()
        })
    }
}

/// A film matched by its name to a namesake of the year it gives, long ago, is matched anew
/// by the id Radarr has its folder under, at the next reading of its list; the user's state
/// stays.
#[test]
fn a_film_radarr_has_under_another_id_is_matched_anew() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let film = "/media/network/films/Low Tide (2020)/Low Tide (2019).mkv";
    let fs = Fs::with(&[(film, 5)]);
    let stand = Stand::new();
    *stand.movies.lock().expect("movies") = r#"[
        {"id":1,"path":"/data/movies/Low Tide (2020)","tmdbId":42,"hasFile":true,
         "movieFile":{"path":"/data/movies/Low Tide (2020)/Low Tide (2019).mkv"}}
    ]"#
    .into();
    let mut cfg = told_config(&scratch, &fs, &stand);
    cfg.transport =
        Arc::new(|| Some(Box::new(Namesakes) as Box<dyn tern_library::tmdb::http::Transport>));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(super::tmdb::prefs());
    r.scanned();
    let matched = |lib: &mut Library, tmdb: i64| {
        row_id(lib, film)
            .and_then(|id| lib.item(id).ok().flatten())
            .and_then(|(item, _)| item.title)
            .is_some_and(|t| t.tmdb == tmdb)
    };
    until(&scratch, "the namesake", |lib| matched(lib, 77));
    let mut state = None;
    until(&scratch, "the user's state", |lib| {
        let id = row_id(lib, film).expect("its row");
        lib.save_progress(id, 60_000, Some(7_200_000), 1_700_000_000)
            .is_ok_and(|()| {
                state = lib.state(id).ok();
                true
            })
    });
    r.heard.clear();
    r.host.set_arr(radarr());
    until(&scratch, "Radarr's film", |lib| matched(lib, 42));
    let mut lib = Library::open(&scratch.db()).expect("the store");
    let id = row_id(&mut lib, film).expect("the same row");
    assert_eq!(lib.state(id).ok(), state);
    assert_eq!(lib.hint_of(id), Ok(Some((true, Some(42), None))));
    nothing_private_said();
}

#[test]
fn a_request_goes_before_the_catch_up_and_an_instance_unset_stops_it() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/network/films/A (2001)/a.mkv", 1)]);
    let stand = Stand::new();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    r.host.set_arr(radarr());
    until(&scratch, "a catch-up", |_| {
        stand
            .seen()
            .iter()
            .filter(|t| t.contains("history"))
            .count()
            >= 2
    });
    // a request is answered (the stand-in has no lookup: no match) while the catch-up runs
    let id = r.id();
    r.host
        .ask(LibraryRequest::RequestTitle {
            id,
            kind: Kind::Films,
            tmdb_id: 42,
        })
        .expect("taken");
    let answered = r.wait("the request's answer", |n| match n {
        LibraryNote::Event(LibraryEvent::TitleRequested { id: i, result, .. }, _) if *i == id => {
            Some(result.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert!(answered.is_err());
    // unset: no more calls
    r.host.set_arr(ArrPrefs::default());
    std::thread::sleep(Duration::from_millis(200));
    let before = stand.seen().len();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(stand.seen().len(), before);
}

#[test]
fn the_history_is_read_again_once_the_box_woke() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/network/films/A (2001)/a.mkv", 1)]);
    let stand = Stand::new();
    let mut cfg = told_config(&scratch, &fs, &stand);
    // every hour only: a read before then is the wake's
    cfg.arr_timing.catch_up = Some(Duration::from_secs(3600));
    let wall = Arc::new(std::sync::atomic::AtomicI64::new(1_800_000_000));
    let w = wall.clone();
    cfg.wall = Arc::new(move || w.load(std::sync::atomic::Ordering::SeqCst));
    let mut r = Rig::start(cfg);
    r.scanned();
    r.host.set_arr(radarr());
    // the first time: the place noted, nothing read; the titles read
    until(&scratch, "the place noted", |lib| {
        lib.told_state(TOLD_KEYS[0]).ok().flatten().is_some()
    });
    until(&scratch, "the titles read", |_| {
        stand.seen().iter().any(|t| t == "/api/v3/movie")
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!stand.seen().iter().any(|t| t.contains("history")));
    // the box slept two hours: the wall clock ahead of the monotonic one
    wall.fetch_add(7200, std::sync::atomic::Ordering::SeqCst);
    r.host.set_arr(radarr());
    until(&scratch, "the history read at wake", |_| {
        stand.seen().iter().any(|t| t.contains("history"))
    });
}

#[test]
fn a_list_that_failed_is_asked_again_soon_not_an_hour_later() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/network/films/A (2001)/a.mkv", 1)]);
    let stand = Stand::new();
    // not the API's answer: the list fails
    *stand.movies.lock().expect("movies") = "{".into();
    let mut cfg = told_config(&scratch, &fs, &stand);
    cfg.arr_timing.catch_up = Some(Duration::from_secs(3600));
    let mut r = Rig::start(cfg);
    r.scanned();
    r.host.set_arr(radarr());
    until(&scratch, "the list asked again", |_| {
        stand
            .seen()
            .iter()
            .filter(|t| *t == "/api/v3/movie")
            .count()
            >= 2
    });
}

#[test]
fn each_root_folder_is_compared_on_its_own_share() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let a = "/media/network/films/A (2001)/a.mkv";
    let b = "/media/network/films/B (2002)/b.mkv";
    let k = "/media/network/tv2/kids/K (2011)/k.mkv";
    let l = "/media/network/tv2/kids/L (2012)/l.mkv";
    let fs = Fs::with(&[(a, 1), (b, 2), (k, 3), (l, 4)]);
    let stand = Stand::new();
    *stand.roots.lock().expect("roots") =
        r#"[{"id":1,"path":"/data/movies"},{"id":2,"path":"/srv/kids/"}]"#.into();
    *stand.movies.lock().expect("movies") = r#"[
        {"id":1,"path":"/data/movies/A (2001)","tmdbId":11,"hasFile":true,
         "movieFile":{"path":"/data/movies/A (2001)/a.mkv"}},
        {"id":3,"path":"/srv/kids/K (2011)","tmdbId":21,"hasFile":true,
         "movieFile":{"path":"/srv/kids/K (2011)/k.mkv"}}
    ]"#
    .into();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    fs.lock().files.remove(Path::new(b));
    fs.lock().files.remove(Path::new(l));
    r.host.set_arr(radarr());
    until(&scratch, "b's and l's rows dropped", |lib| {
        row_id(lib, b).is_none() && row_id(lib, l).is_none()
    });
    let mut lib = Library::open(&scratch.db()).expect("the store");
    assert!(row_id(&mut lib, a).is_some() && row_id(&mut lib, k).is_some());
}

#[test]
fn the_ui_hears_of_titles_gone_from_the_instance_and_changed_there() {
    if no_sqlite() {
        return;
    }
    use tern_api::library::Kind;
    use tern_library::arr::Service;
    use tern_library::arr::events::{ArrEvent, TitleRef};
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/network/films/A (2001)/a.mkv", 1)]);
    let stand = Stand::new();
    *stand.movies.lock().expect("movies") = r#"[
        {"id":1,"path":"/data/movies/A (2001)","tmdbId":11,"hasFile":true},
        {"id":2,"path":"/data/movies/B (2002)","tmdbId":12,"hasFile":false},
        {"id":3,"path":"/data/movies/D (2004)","tmdbId":14,"hasFile":true}
    ]"#
    .into();
    let mut cfg = told_config(&scratch, &fs, &stand);
    cfg.arr_timing.titles = Duration::from_millis(150);
    let mut r = Rig::start(cfg);
    r.scanned();
    r.host.set_arr(radarr());
    // the list read twice as it was: no news of it
    until(&scratch, "the list read twice", |_| {
        stand
            .seen()
            .iter()
            .filter(|t| *t == "/api/v3/movie")
            .count()
            >= 2
    });
    // A taken out, B's file came, C added, D as it was
    *stand.movies.lock().expect("movies") = r#"[
        {"id":2,"path":"/data/movies/B (2002)","tmdbId":12,"hasFile":true},
        {"id":3,"path":"/data/movies/D (2004)","tmdbId":14,"hasFile":true},
        {"id":4,"path":"/data/movies/C (2003)","tmdbId":13,"hasFile":false}
    ]"#
    .into();
    let news = |r: &mut Rig| {
        r.wait("news", |n| match n {
            LibraryNote::Event(
                e @ (LibraryEvent::ArrTitleGone { .. } | LibraryEvent::ArrTitleChanged { .. }),
                _,
            ) => Some(e.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    };
    let mut heard: Vec<LibraryEvent> = (0..3).map(|_| news(&mut r)).collect();
    heard.sort_by_key(|e| format!("{e:?}"));
    assert_eq!(
        heard,
        vec![
            LibraryEvent::ArrTitleChanged {
                kind: Kind::Films,
                tmdb_id: 12
            },
            LibraryEvent::ArrTitleChanged {
                kind: Kind::Films,
                tmdb_id: 13
            },
            LibraryEvent::ArrTitleGone {
                kind: Kind::Films,
                tmdb_id: 11
            },
        ]
    );
    // the next readings, the same: nothing more of them
    assert!(!r.comes(Duration::from_millis(400), |n| matches!(
        n,
        LibraryNote::Event(
            LibraryEvent::ArrTitleGone { .. } | LibraryEvent::ArrTitleChanged { .. },
            _
        )
    )));
    // what the listener heard: a title deleted is gone, a file deleted changes it
    let title = |tmdb| TitleRef {
        folder: Some("/data/movies/E (2005)".into()),
        tmdb: Some(tmdb),
        tvdb: None,
    };
    r.host.arr.heard(
        Service::Radarr,
        ArrEvent::TitleDeleted {
            title: title(15),
            files_deleted: false,
        },
    );
    assert_eq!(
        news(&mut r),
        LibraryEvent::ArrTitleGone {
            kind: Kind::Films,
            tmdb_id: 15
        }
    );
    r.host.arr.heard(
        Service::Radarr,
        ArrEvent::FileDeleted {
            title: title(16),
            file: "/data/movies/E (2005)/e.mkv".into(),
            reason: tern_library::arr::events::DeleteReason::Manual,
        },
    );
    assert_eq!(
        news(&mut r),
        LibraryEvent::ArrTitleChanged {
            kind: Kind::Films,
            tmdb_id: 16
        }
    );
    // nothing but GETs went to the instance
    assert!(stand.methods().iter().all(|m| *m == Method::Get));
    nothing_private_said();
}

/// The arrivals `heard` so far.
fn arrivals(heard: &[LibraryNote]) -> Vec<tern_api::library::Arrival> {
    heard
        .iter()
        .filter_map(|n| match n {
            LibraryNote::Event(LibraryEvent::Arrived { arrival }, _) => Some(arrival.clone()),
            _ => None,
        })
        .collect()
}

/// A film Radarr imported is said arrived (once, not matched here: by its file's name and
/// Radarr's id, after the wait), asked for through Tern; a file an ordinary scan finds,
/// and those of the first scan, never are.
#[test]
fn an_import_is_said_arrived_and_an_ordinary_scan_s_file_is_not() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[(
        "/media/network/films/Old Film (2019)/Old Film (2019).mkv",
        5,
    )]);
    let stand = Stand::new();
    let mut cfg = told_config(&scratch, &fs, &stand);
    cfg.arr_timing.arrival_wait = Duration::from_millis(100);
    // asked for through Tern an hour before (the rig's wall clock)
    crate::library::requested::Requested::new(scratch.0.join("arr-requested.conf")).add(
        Kind::Films,
        603,
        1_799_996_400,
    );
    let mut r = Rig::start(cfg);
    r.scanned();
    // an ordinary scan's new file: never an arrival
    fs.add("/media/network/films/Other (2020)/Other (2020).mkv", 6);
    r.host.scan();
    r.scanned();
    let new = "/media/network/films/New Film (2021)/New Film (2021).mkv";
    fs.add(new, 7);
    stand.history(&[row(
        3,
        "downloadFolderImported",
        r#""importedPath":"/data/movies/New Film (2021)/New Film (2021).mkv""#,
        "x",
        "New Film (2021)",
    )]);
    r.comes(Duration::from_millis(300), |_| false);
    r.host.set_arr(radarr());
    assert!(
        r.comes(Duration::from_secs(5), |n| matches!(
            n,
            LibraryNote::Event(LibraryEvent::Arrived { .. }, _)
        )),
        "{:?}",
        r.heard
    );
    r.comes(Duration::from_millis(400), |_| false);
    let said = arrivals(&r.heard);
    assert_eq!(said.len(), 1, "{said:?}");
    let a = &said[0];
    assert_eq!(
        (
            a.kind,
            a.tmdb_id,
            a.title.as_str(),
            a.year,
            a.episode,
            a.count
        ),
        (Kind::Films, 603, "New Film", Some(2021), None, 1)
    );
    assert!(a.requested);
    let mut lib = Library::open(&scratch.db()).expect("the store");
    let id = row_id(&mut lib, new).expect("its row");
    assert_eq!(a.item, crate::api::library::item_id(id));
    nothing_private_said();
}

/// An upgrade (a file replaced) is no arrival.
#[test]
fn an_upgrade_is_not_said_arrived() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let old = "/media/network/films/F (2020)/F (2020) 720p.mkv";
    let new = "/media/network/films/F (2020)/F (2020) 2160p.mkv";
    let fs = Fs::with(&[(old, 5)]);
    let stand = Stand::new();
    let mut cfg = told_config(&scratch, &fs, &stand);
    cfg.arr_timing.arrival_wait = Duration::from_millis(50);
    let mut r = Rig::start(cfg);
    r.scanned();
    fs.lock().files.remove(Path::new(old));
    fs.add(new, 9);
    stand.history(&[
        row(
            4,
            "movieFileDeleted",
            r#""reason":"Upgrade""#,
            "/data/movies/F (2020)/F (2020) 720p.mkv",
            "F (2020)",
        ),
        row(
            5,
            "downloadFolderImported",
            r#""importedPath":"/data/movies/F (2020)/F (2020) 2160p.mkv""#,
            "x",
            "F (2020)",
        ),
    ]);
    r.host.set_arr(radarr());
    until(&scratch, "the old row dropped", |lib| {
        row_id(lib, old).is_none() && row_id(lib, new).is_some()
    });
    r.comes(Duration::from_millis(500), |_| false);
    assert!(arrivals(&r.heard).is_empty(), "{:?}", arrivals(&r.heard));
}

/// While a file plays, an import Radarr told is scanned and said arrived (the notice over
/// the video); a whole scan asked meanwhile waits until the file stops.
#[test]
fn an_import_is_said_arrived_while_a_file_plays_and_a_whole_scan_waits() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[(
        "/media/network/films/Old Film (2019)/Old Film (2019).mkv",
        5,
    )]);
    let stand = Stand::new();
    let mut cfg = told_config(&scratch, &fs, &stand);
    cfg.arr_timing.arrival_wait = Duration::from_millis(100);
    let mut r = Rig::start(cfg);
    r.scanned();
    let before = r.heard.len();
    r.host.playing(true);
    r.host.scan();
    let new = "/media/network/films/New Film (2021)/New Film (2021).mkv";
    fs.add(new, 7);
    stand.history(&[row(
        3,
        "downloadFolderImported",
        r#""importedPath":"/data/movies/New Film (2021)/New Film (2021).mkv""#,
        "x",
        "New Film (2021)",
    )]);
    r.comes(Duration::from_millis(300), |_| false);
    r.host.set_arr(radarr());
    assert!(
        r.comes(Duration::from_secs(5), |n| matches!(
            n,
            LibraryNote::Event(LibraryEvent::Arrived { .. }, _)
        )),
        "{:?}",
        r.heard
    );
    let said = arrivals(&r.heard);
    assert_eq!(
        said.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(),
        ["New Film"]
    );
    // the whole scan asked before still waits for the file to stop
    assert!(
        !r.heard[before..]
            .iter()
            .any(|n| matches!(n, LibraryNote::Event(LibraryEvent::Scanned { .. }, _))),
        "{:?}",
        r.heard
    );
    r.host.playing(false);
    r.scanned();
    let mut lib = Library::open(&scratch.db()).expect("the store");
    let id = row_id(&mut lib, new).expect("its row");
    assert!(
        lib.item(id)
            .expect("read")
            .is_some_and(|(_, missing)| !missing)
    );
}

#[test]
fn sonarr_s_calendar_is_kept_and_continue_said_changed() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/network/films/A (2001)/a.mkv", 1)]);
    let stand = Stand::new();
    *stand.series.lock().expect("series") = r#"[
        {"id":4,"path":"/data/tv/S","tmdbId":701,"tvdbId":5},
        {"id":6,"path":"/data/tv/T","tvdbId":7}]"#
        .into();
    *stand.calendar.lock().expect("calendar") = r#"[
        {"seriesId":4,"seasonNumber":1,"episodeNumber":3,"airDateUtc":"2027-01-04T02:00:00Z"},
        {"seriesId":6,"seasonNumber":1,"episodeNumber":3,"airDateUtc":"2027-01-04T02:00:00Z"},
        {"seriesId":9,"seasonNumber":1,"episodeNumber":3,"airDateUtc":"2027-01-04T02:00:00Z"}]"#
        .into();
    let mut r = Rig::start(told_config(&scratch, &fs, &stand));
    r.scanned();
    r.host.set_arr(ArrPrefs {
        radarr: ArrInstance::default(),
        sonarr: radarr().radarr,
    });
    r.wait("Continue said changed", |n| {
        matches!(
            n,
            LibraryNote::Event(
                LibraryEvent::RowChanged {
                    row: Row::Continue,
                    kind: Kind::Shows
                },
                _
            )
        )
        .then_some(())
    });
    // the show it knows by its TMDB id alone (the other's can't be looked up here): kept
    let mut lib = Library::open(&scratch.db()).expect("open");
    let kept = lib.put_air_times(&[(701, 1, 3, 1_799_028_000)]);
    assert_eq!(kept, Ok(false), "as it was kept already");
    assert!(stand.methods().iter().all(|m| *m == Method::Get));
    let read = |s: &Stand| s.seen().iter().filter(|t| t.contains("calendar")).count();
    assert_eq!(read(&stand), 1, "once for each reading of the titles");
    nothing_private_said();
}
