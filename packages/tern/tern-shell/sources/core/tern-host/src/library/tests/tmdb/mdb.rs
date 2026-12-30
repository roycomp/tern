// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's step 3 on its threads, against a fake TMDB and MDBList (hand-written
//! answers, made-up titles, an invented key): the matched titles' ratings after a round's
//! TMDB work and told as a notice, a key MDBList refuses, Explore's lists always answered
//! (no key, loading, then the list with the library's film linked), "Top rated" from TMDB's
//! `discover` of what is available, sorted by MDBList's scores, a film's details, and the
//! settings `explore.top_rated_by`, `explore.region` and `explore.english_only`.

use super::*;
use tern_api::library::{Explore, ExploreError, ExploreList, RatingSource as By, Window};

/// A made-up show as TMDB has it (a list's entry, or its details): one has ended.
fn show(id: u64, name: &str) -> String {
    let (status, last) = if id == 920_003 {
        ("Ended", "2023-06-01")
    } else {
        ("Returning Series", "2026-12-01")
    };
    format!(
        r#"{{"id":{id},"name":"{name}","first_air_date":"2026-11-20","overview":"Made up.",
            "poster_path":"/s{id}.jpg","episode_run_time":[48],"genres":[{{"name":"Drama"}}],
            "number_of_seasons":2,"status":"{status}","last_air_date":"{last}",
            "created_by":[{{"id":3,"name":"Ola Brin"}}],
            "credits":{{"cast":[{{"id":4,"name":"Ena Moss","character":"Keeper","order":0}}]}}}}"#
    )
}
use tern_core::prefs::RatingSource;

const MDB_KEY: &str = "invented-mdblist-key";

/// TMDB as `FakeTmdb` has it, its `discover` answers and one more film; MDBList's ratings.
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
        ("show", "920001") => r#"[{"source":"imdb","value":8.6,"votes":1200}]"#,
        ("show", "920003") => r#"[{"source":"imdb","value":7.1,"votes":900}]"#,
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
        // what is available: the films on a service (`watch_region`) and those released on
        // disc (`region`) alike; none has a popularity or a vote, so each list keeps the
        // first source's order
        let popular = t.contains("sort_by=popularity.desc");
        if t.starts_with("/3/discover/movie?") {
            if let Ok(mut a) = self.tmdb.0.lock() {
                a.push(format!("{}{t}", req.host));
            }
            return Ok(if popular {
                list(&[(910_001, "Glass Harbour"), (11, "Ten Lanterns")])
            } else {
                list(&[(11, "Ten Lanterns"), (910_001, "Glass Harbour")])
            });
        }
        let shows = |list: &[(u64, &str)]| {
            let r: Vec<String> = list.iter().map(|(id, n)| show(*id, n)).collect();
            ok(&format!(r#"{{"page":1,"results":[{}]}}"#, r.join(",")))
        };
        if t.starts_with("/3/discover/tv?") {
            if let Ok(mut a) = self.tmdb.0.lock() {
                a.push(format!("{}{t}", req.host));
            }
            return Ok(if popular {
                shows(&[
                    (920_001, "Tidewater Station"),
                    (21, "Harbour Lights"),
                    (920_003, "The Long Ledger"),
                ])
            } else {
                shows(&[(920_003, "The Long Ledger"), (920_001, "Tidewater Station")])
            });
        }
        if t.starts_with("/3/tv/920003?") {
            if let Ok(mut a) = self.tmdb.0.lock() {
                a.push(format!("{}{t}", req.host));
            }
            return Ok(ok(&show(920_003, "The Long Ledger")));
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

/// A rig whose TMDB thread talks to `Services`, its settings `p`; MDBList's requests.
fn rig(
    scratch: &Scratch,
    fs: &Fs,
    refuse: bool,
    p: LibraryPrefs,
) -> (Rig, Arc<Mutex<Vec<String>>>) {
    let (r, mdb, _) = rig_asked(scratch, fs, refuse, p);
    (r, mdb)
}

/// TMDB's and MDBList's requests (host and target; target and body).
type Asked = Arc<Mutex<Vec<String>>>;

/// As [`rig`], TMDB's requests too.
fn rig_asked(scratch: &Scratch, fs: &Fs, refuse: bool, p: LibraryPrefs) -> (Rig, Asked, Asked) {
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
    (r, mdb, asked)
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
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn explore_changed(&mut self, list: ExploreList) -> Option<ExploreError> {
        self.wait("an Explore list's change", |n| match n {
            LibraryNote::Event(LibraryEvent::ExploreChanged { list: l, error }, _)
                if *l == list =>
            {
                Some(*error)
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn film_details(
        &mut self,
        tmdb_id: u64,
    ) -> Result<Box<tern_api::library::Details>, ExploreError> {
        self.title_details(Kind::Films, tmdb_id)
    }

    fn title_details(
        &mut self,
        kind: Kind,
        tmdb_id: u64,
    ) -> Result<Box<tern_api::library::Details>, ExploreError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::ExploreDetails { id, kind, tmdb_id })
            .expect("asked");
        self.wait("a title's details", |n| match n {
            LibraryNote::Event(
                LibraryEvent::ExploreDetails {
                    id: i,
                    kind: k,
                    details,
                    ..
                },
                _,
            ) if *i == id => {
                assert_eq!(*k, kind);
                Some(details.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    /// The list, asked again after its change when it was loading.
    fn explore_loaded(&mut self, list: ExploreList) -> (Explore, Vec<(ItemId, PathBuf)>) {
        let (first, _) = self.explore(list);
        if first.is_err() {
            assert_eq!(self.explore_changed(list), None, "{first:?}");
        }
        let (got, files) = self.explore(list);
        (got.expect("the list"), files)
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
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    r.seen("the shows' ratings", |n| match n {
        LibraryNote::Event(LibraryEvent::RatingsChanged { kind: Kind::Shows }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    r.seen("the rows asked again", |n| match n {
        LibraryNote::Event(
            LibraryEvent::RowChanged {
                row: Row::RecentlyAdded,
                kind: Kind::Films,
            },
            _,
        ) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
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
/// `Play`); "Top rated" from TMDB's films of the window available, by IMDb; a film's details
/// asked once, then from memory; the score's change said for each window; Explore's
/// country's and English switch's for every list, each fetched again for them.
#[test]
fn explore_lists_come_with_the_library_s_film() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let (mut r, mdb, tmdb) = rig_asked(&scratch, &fs, false, keyed());
    // the library's film matched (the link is made when the list is read)
    r.seen("Ten Lanterns matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.matched == MatchState::Matched && item.kind() == ItemKind::Film =>
        {
            Some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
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
    // what is available in the language's country, English only, on a service or on disc
    let discover: Vec<String> = asked_tmdb(&tmdb)
        .into_iter()
        .filter(|t| t.starts_with("/3/discover/movie?"))
        .collect();
    assert_eq!(discover.len(), 2, "{discover:?}");
    assert!(discover[0].contains("&watch_region=US&"), "{}", discover[0]);
    assert!(discover[1].contains("&region=US&with_release_type=5%7C4&"));
    assert!(
        discover
            .iter()
            .all(|t| t.contains("&with_original_language=en&"))
    );
    // Top rated this week: TMDB's films of the week available, sorted on the box by IMDb's
    // score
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
        asked.iter().all(|a| !a.starts_with("/catalog/")),
        "{asked:?}"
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
    // the setting's change: every window of each kind said changed, no new round needed
    let changed = r.host.set_prefs(LibraryPrefs {
        top_rated_by: RatingSource::RtCritics,
        ..keyed()
    });
    assert_eq!(changed.len(), 16, "the lists and the library's rows");
    for kind in [Kind::Films, Kind::Shows] {
        for w in Window::ALL {
            assert!(changed.contains(&LibraryEvent::RowChanged {
                row: Row::TopRated(w),
                kind
            }));
            assert!(changed.contains(&LibraryEvent::ExploreChanged {
                list: ExploreList::top_rated(kind, w),
                error: None
            }));
        }
    }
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
    assert_eq!(r.explore_changed(week), None);
    // another country: every list said changed; the one kept is of the old country, so
    // it is fetched again, in the new one
    let jp = LibraryPrefs {
        top_rated_by: RatingSource::RtCritics,
        explore_region: "JP".into(),
        ..keyed()
    };
    let changed = r.host.set_prefs(jp.clone());
    assert_eq!(changed.len(), ExploreList::ALL.len());
    let (again, _) = r.explore(ExploreList::Popular);
    assert!(matches!(again, Err(ExploreError::Loading)), "{again:?}");
    assert_eq!(r.explore_changed(ExploreList::Popular), None);
    assert!(r.explore(ExploreList::Popular).0.is_ok());
    let last = asked_tmdb(&tmdb)
        .into_iter()
        .rfind(|t| t.starts_with("/3/discover/movie?"))
        .expect("asked");
    assert!(last.contains("&region=JP&"), "{last}");
    // every language
    let every = LibraryPrefs {
        english_only: false,
        ..jp
    };
    assert_eq!(r.host.set_prefs(every).len(), ExploreList::ALL.len());
    let (again, _) = r.explore(ExploreList::Popular);
    assert!(matches!(again, Err(ExploreError::Loading)), "{again:?}");
    assert_eq!(r.explore_changed(ExploreList::Popular), None);
    let last = asked_tmdb(&tmdb)
        .into_iter()
        .rfind(|t| t.starts_with("/3/discover/movie?"))
        .expect("asked");
    assert!(!last.contains("with_original_language"), "{last}");
}

/// TMDB's targets asked so far.
fn asked_tmdb(tmdb: &Asked) -> Vec<String> {
    tmdb.lock()
        .expect("asked")
        .iter()
        .filter_map(|a| a.strip_prefix(tern_library::tmdb::http::API_HOST))
        .map(str::to_string)
        .collect()
}

/// Shows as films: Popular shows with the library's show linked to its show's item (the
/// one `All` of shows gives, which opens its episodes) and no file for the loop; "Top rated"
/// shows from TMDB's `discover/tv` of what is available, by IMDb; a show's details with
/// its seasons and years, once then from memory, a film's of the same id apart.
#[test]
fn explore_s_shows_come_with_the_library_s_show() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let (mut r, mdb) = rig(&scratch, &fs, false, keyed());
    r.seen("Harbour Lights matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.matched == MatchState::Matched && item.kind() == ItemKind::Episode =>
        {
            Some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let (popular, files) = r.explore_loaded(ExploreList::PopularShows);
    assert_eq!(popular.by, None);
    assert!(popular.items.iter().all(|i| i.kind == Kind::Shows));
    let titles: Vec<(&str, u16)> = popular
        .items
        .iter()
        .map(|i| (i.title.as_str(), i.rank))
        .collect();
    assert_eq!(
        titles,
        [
            ("Tidewater Station", 1),
            ("Harbour Lights", 2),
            ("The Long Ledger", 3)
        ]
    );
    let harbour = popular.items[1].in_library.expect("in the library");
    let shows = r.all(Kind::Shows, Sort::Title).expect("shows");
    let own = shows
        .items
        .iter()
        .find(|i| i.kind() == ItemKind::Show)
        .expect("the show");
    assert_eq!(harbour, own.id, "the show's item, as the TV tab has it");
    assert!(files.is_empty(), "{files:?}");
    let d = r.details(harbour).expect("its item");
    assert_eq!(d.kind(), ItemKind::Show);
    assert_eq!(popular.items[0].ratings.imdb.map(|s| s.value), Some(86));
    assert_eq!(popular.items[1].ratings.imdb.map(|s| s.value), Some(82));
    // Top rated this month: TMDB's shows of the month available
    let month = ExploreList::TopRatedShows(Window::Month);
    let (top, _) = r.explore_loaded(month);
    assert_eq!(top.by, Some(By::Imdb));
    let order: Vec<u64> = top.items.iter().map(|i| i.tmdb_id).collect();
    assert_eq!(order, [920_001, 920_003]);
    let asked = mdb.lock().expect("asked").clone();
    assert!(
        asked.iter().all(|a| !a.starts_with("/catalog/")),
        "{asked:?}"
    );
    assert!(asked.iter().any(|a| a.starts_with("/tmdb/show?")));
    // a show's details: seasons and years, from memory the second time
    let d = r
        .title_details(Kind::Shows, 920_003)
        .expect("the show's details");
    assert_eq!(
        (d.year, d.last_year, d.seasons),
        (Some(2026), Some(2023), Some(2))
    );
    assert_eq!(d.creators, ["Ola Brin"]);
    assert_eq!(d.cast.first().map(|c| c.name.as_str()), Some("Ena Moss"));
    assert_eq!(d.runtime, Some(Duration::from_secs(48 * 60)));
    assert_eq!(d.ratings.imdb.map(|s| s.value), Some(71));
    assert_eq!(r.title_details(Kind::Shows, 920_003).expect("again"), d);
    // the same id as a film: not the show's
    assert_ne!(r.film_details(920_003).ok(), Some(d));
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
