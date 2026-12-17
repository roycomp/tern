// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's step 3 on its threads, against a fake TMDB and MDBList (hand-written
//! answers, made-up titles, an invented key): the matched titles' ratings after a round's
//! TMDB work and told as a notice, a key MDBList refuses, Explore's lists always answered
//! (no key, loading, then the list with the library's film linked), "Top rated" from TMDB
//! when MDBList's catalogue refuses, a film's details, and the setting `explore.top_rated_by`.

use super::*;
use tern_api::library::{Explore, ExploreError, ExploreList, RatingSource as By, Window};
use tern_core::prefs::RatingSource;

const MDB_KEY: &str = "invented-mdblist-key";

/// TMDB as `FakeTmdb` has it, its lists and one more film; MDBList's ratings and catalogue.
struct Services {
    tmdb: FakeTmdb,
    /// MDBList's requests (target and body), the key left out.
    mdb: Arc<Mutex<Vec<String>>>,
    /// MDBList answers 401 to everything.
    refuse: bool,
}

fn status(s: u16) -> Response {
    Response {
        status: s,
        ..ok("{}")
    }
}

fn mdb_ratings(kind: &str, id: &str) -> String {
    let r = match (kind, id) {
        ("movie", "11") => {
            r#"[{"source":"imdb","value":7.4,"votes":48210},{"source":"tomatoes","value":93,"votes":61},
                {"source":"popcorn","value":88,"votes":2500}]"#
        }
        ("movie", "910001") => r#"[{"source":"imdb","value":8.1,"votes":900}]"#,
        ("show", "21") => r#"[{"source":"imdb","value":8.2,"votes":5000}]"#,
        _ => "[]",
    };
    format!(r#"{{"ids":{{"tmdb":{id}}},"ratings":{r}}}"#)
}

fn film(id: u64, title: &str) -> String {
    format!(
        r#"{{"id":{id},"title":"{title}","release_date":"2026-12-01","overview":"Made up.",
            "poster_path":"/p{id}.jpg","runtime":101,"genres":[{{"name":"Drama"}}]}}"#
    )
}

impl Transport for Services {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        let t = req.target.clone();
        if req.host == tern_library::tmdb::http::MDBLIST_HOST {
            let body = req
                .body
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            if let Ok(mut m) = self.mdb.lock() {
                m.push(format!("{} {body}", t.replace(MDB_KEY, "KEY")));
            }
            if self.refuse {
                return Ok(status(401));
            }
            if t.starts_with("/catalog/movie?") {
                return Ok(Response {
                    body: br#"{"error":"query limit"}"#.to_vec(),
                    ..status(403)
                });
            }
            for kind in ["movie", "show"] {
                if t.starts_with(&format!("/tmdb/{kind}?")) {
                    let ids = body
                        .trim_start_matches("{\"ids\":[")
                        .trim_end_matches("]}")
                        .split(',')
                        .map(|i| mdb_ratings(kind, i))
                        .collect::<Vec<_>>();
                    return Ok(ok(&format!("[{}]", ids.join(","))));
                }
            }
            return Ok(status(404));
        }
        let list = |films: &[(u64, &str)]| {
            let r: Vec<String> = films.iter().map(|(id, t)| film(*id, t)).collect();
            ok(&format!(r#"{{"page":1,"results":[{}]}}"#, r.join(",")))
        };
        let page2 = t.contains("page=2");
        if t.starts_with("/3/movie/popular?") {
            if let Ok(mut a) = self.tmdb.0.lock() {
                a.push(format!("{}{t}", req.host));
            }
            return Ok(if page2 {
                list(&[])
            } else {
                list(&[(910_001, "Glass Harbour"), (11, "Ten Lanterns")])
            });
        }
        if t.starts_with("/3/discover/movie?") {
            if let Ok(mut a) = self.tmdb.0.lock() {
                a.push(format!("{}{t}", req.host));
            }
            return Ok(if page2 {
                list(&[])
            } else {
                list(&[(11, "Ten Lanterns"), (910_001, "Glass Harbour")])
            });
        }
        if t.starts_with("/3/movie/910001?") {
            if let Ok(mut a) = self.tmdb.0.lock() {
                a.push(format!("{}{t}", req.host));
            }
            return Ok(ok(&film(910_001, "Glass Harbour")));
        }
        self.tmdb.get(req)
    }
}

fn keyed() -> LibraryPrefs {
    LibraryPrefs {
        mdblist_key: Some(MDB_KEY.into()),
        ..prefs()
    }
}

/// A rig whose TMDB thread talks to `Services`, its settings `p`.
fn rig(
    scratch: &Scratch,
    fs: &Fs,
    refuse: bool,
    p: LibraryPrefs,
) -> (Rig, Arc<Mutex<Vec<String>>>) {
    let mut cfg = config(scratch, fs);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mdb = Arc::new(Mutex::new(Vec::new()));
    let (a, m) = (asked.clone(), mdb.clone());
    cfg.transport = Arc::new(move || {
        Some(Box::new(Services {
            tmdb: FakeTmdb(a.clone()),
            mdb: m.clone(),
            refuse,
        }) as Box<dyn Transport>)
    });
    cfg.decoder = Arc::new(|| Box::new(FakeDecoder));
    let mut r = Rig::start(cfg);
    let _ = r.host.set_prefs(p);
    r.scanned();
    (r, mdb)
}

impl Rig {
    fn explore(
        &mut self,
        list: ExploreList,
    ) -> (Result<Explore, ExploreError>, Vec<(ItemId, PathBuf)>) {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Explore { id, list })
            .expect("asked");
        self.wait("an Explore list", |n| match n {
            LibraryNote::Event(LibraryEvent::Explore { id: i, explore, .. }, files) if *i == id => {
                Some((explore.clone(), files.clone()))
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
        })
    }

    fn explore_changed(&mut self, list: ExploreList) -> Option<ExploreError> {
        self.wait("an Explore list's change", |n| match n {
            LibraryNote::Event(LibraryEvent::ExploreChanged { list: l, error }, _)
                if *l == list =>
            {
                Some(*error)
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
        })
    }

    fn film_details(
        &mut self,
        tmdb_id: u64,
    ) -> Result<Box<tern_api::library::Details>, ExploreError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::ExploreDetails { id, tmdb_id })
            .expect("asked");
        self.wait("a film's details", |n| match n {
            LibraryNote::Event(LibraryEvent::ExploreDetails { id: i, details, .. }, _)
                if *i == id =>
            {
                Some(details.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
        })
    }
}

/// The matched titles' ratings after TMDB's work, told once a batch with the rows; read with
/// the items (a film's own, an episode's its show's).
#[test]
fn ratings_come_after_matching_and_are_told_by_kind() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let (mut r, mdb) = rig(&scratch, &fs, false, keyed());
    r.seen("the films' ratings", |n| match n {
        LibraryNote::Event(LibraryEvent::RatingsChanged { kind: Kind::Films }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
    });
    r.seen("the shows' ratings", |n| match n {
        LibraryNote::Event(LibraryEvent::RatingsChanged { kind: Kind::Shows }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
    });
    r.seen("the rows asked again", |n| match n {
        LibraryNote::Event(
            LibraryEvent::RowChanged {
                row: Row::RecentlyAdded,
                kind: Kind::Films,
            },
            _,
        ) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
    });
    let films = r.all(Kind::Films, Sort::Title).expect("films");
    let lanterns = films
        .items
        .iter()
        .find(|i| i.matched == MatchState::Matched)
        .expect("Ten Lanterns");
    let got = lanterns.ratings().copied().expect("its details");
    assert_eq!(
        (
            got.imdb.map(|s| (s.value, s.votes)),
            got.rt_critics.map(|s| s.value)
        ),
        (Some((74, Some(48_210))), Some(93))
    );
    assert_eq!(got.rt_audience.map(|s| s.value), Some(88));
    let shows = r.all(Kind::Shows, Sort::Title).expect("shows");
    let show = shows.items[0].clone();
    let eps = r.episodes(show.show.expect("its show")).expect("episodes");
    let ep = eps[0].episodes[0].ratings().copied().expect("its show's");
    assert_eq!(ep.imdb.map(|s| s.value), Some(82));
    // only ids left the box for MDBList, its key never in a log line here
    let asked = mdb.lock().expect("asked").clone();
    assert!(
        asked.contains(&r#"/tmdb/movie?apikey=KEY {"ids":[11]}"#.to_string()),
        "{asked:?}"
    );
    assert!(asked.contains(&r#"/tmdb/show?apikey=KEY {"ids":[21]}"#.to_string()));
}

/// Explore without a TMDB key: said so at once.
#[test]
fn explore_without_a_key_is_answered_no_key() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut cfg = config(&scratch, &fs);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    cfg.transport = Arc::new(move || Some(Box::new(FakeTmdb(a.clone())) as Box<dyn Transport>));
    let mut r = Rig::start(cfg);
    let _ = r.host.set_prefs(LibraryPrefs::default());
    r.scanned();
    assert_eq!(r.explore(ExploreList::Popular).0, Err(ExploreError::NoKey));
    assert_eq!(r.film_details(910_001), Err(ExploreError::NoKey));
}

/// Popular: loading, then the list, its film in the library linked (its file with it for a
/// `Play`); "Top rated" from TMDB's films of the window when the catalogue refuses, by IMDb;
/// a film's details asked once, then from memory; the setting's change said for each window.
#[test]
fn explore_lists_come_with_the_library_s_film_and_fall_back_to_tmdb() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let (mut r, mdb) = rig(&scratch, &fs, false, keyed());
    // the library's film matched (the link is made when the list is read)
    r.seen("Ten Lanterns matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.matched == MatchState::Matched && item.kind() == ItemKind::Film =>
        {
            Some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } => None,
    });
    // the first ask: loading; then the list's change; then the list
    let (first, _) = r.explore(ExploreList::Popular);
    assert!(
        matches!(first, Err(ExploreError::Loading) | Ok(_)),
        "{first:?}"
    );
    if first.is_err() {
        assert_eq!(r.explore_changed(ExploreList::Popular), None);
    }
    let (popular, files) = r.explore(ExploreList::Popular);
    let popular = popular.expect("the list");
    assert_eq!(popular.by, None);
    let titles: Vec<(&str, u16)> = popular
        .items
        .iter()
        .map(|i| (i.title.as_str(), i.rank))
        .collect();
    assert_eq!(titles, [("Glass Harbour", 1), ("Ten Lanterns", 2)]);
    let lanterns = popular.items[1].in_library.expect("in the library");
    assert!(popular.items[0].in_library.is_none());
    assert!(files.iter().any(|(id, _)| *id == lanterns), "{files:?}");
    assert_eq!(
        popular.items[0].ratings.imdb.map(|s| s.value),
        Some(81),
        "from MDBList's batch"
    );
    // the library item it links to is the library's
    assert!(r.details(lanterns).is_ok());
    // Top rated this week: the catalogue refused (403), TMDB's films of the week instead,
    // sorted on the box by IMDb's score
    let week = ExploreList::TopRated(Window::Week);
    let (first, _) = r.explore(week);
    if first.is_err() {
        assert_eq!(r.explore_changed(week), None);
    }
    let (top, _) = r.explore(week);
    let top = top.expect("the list");
    assert_eq!(top.by, Some(By::Imdb));
    let order: Vec<u64> = top.items.iter().map(|i| i.tmdb_id).collect();
    assert_eq!(order, [910_001, 11]);
    let asked = mdb.lock().expect("asked").clone();
    assert!(
        asked
            .iter()
            .any(|a| a.starts_with("/catalog/movie?released_from="))
    );
    // a film not in the library: its details once from TMDB, then from memory
    let d = r.film_details(910_001).expect("details");
    assert_eq!(d.runtime, Some(Duration::from_secs(101 * 60)));
    assert_eq!(d.ratings.imdb.map(|s| s.value), Some(81));
    let again = r.film_details(910_001).expect("details");
    assert_eq!(again, d);
    assert_eq!(
        r.film_details(0),
        Err(ExploreError::Library(LibraryError::NoSuchItem))
    );
    // the setting's change: every window said changed, no new round needed
    let changed = r.host.set_prefs(LibraryPrefs {
        top_rated_by: RatingSource::RtCritics,
        ..keyed()
    });
    assert_eq!(changed.len(), 4);
    assert!(changed.iter().all(|e| matches!(
        e,
        LibraryEvent::ExploreChanged {
            list: ExploreList::TopRated(_),
            error: None
        }
    )));
    assert!(
        r.host
            .set_prefs(LibraryPrefs {
                top_rated_by: RatingSource::RtCritics,
                ..keyed()
            })
            .is_empty()
    );
    // another score is another list: fetched for it
    let (by_critics, _) = r.explore(week);
    assert!(
        matches!(by_critics, Err(ExploreError::Loading)),
        "{by_critics:?}"
    );
}

/// A key MDBList refuses: no ratings, the rest goes on; "Top rated" in TMDB's order.
#[test]
fn a_refused_mdblist_key_leaves_tmdb_s_order() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let (mut r, mdb) = rig(&scratch, &fs, true, keyed());
    let year = ExploreList::TopRated(Window::Year);
    let (first, _) = r.explore(year);
    if first.is_err() {
        assert_eq!(r.explore_changed(year), None);
    }
    let top = r.explore(year).0.expect("the list");
    assert_eq!(top.by, None, "no scores: TMDB's order");
    let order: Vec<u64> = top.items.iter().map(|i| i.tmdb_id).collect();
    assert_eq!(order, [11, 910_001]);
    assert!(top.items.iter().all(|i| i.ratings.is_empty()));
    // one refusal, then nothing more asked of MDBList
    let n = mdb.lock().expect("asked").len();
    assert_eq!(n, 1, "{:?}", mdb.lock().expect("asked"));
    let films = r.all(Kind::Films, Sort::Title).expect("films");
    assert!(
        films
            .items
            .iter()
            .all(|i| i.ratings().is_none_or(|r| r.is_empty()))
    );
}
