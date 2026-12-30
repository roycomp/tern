// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Search on the library's threads, with a scratch store, a fake TMDB (hand-written
//! answers, made-up titles) and the queries typed quickly: the library's titles at once,
//! TMDB's merged in once the typing stops (one request), a title of TMDB's the library has
//! given as the library's, why TMDB's half can't be had, and the query's text in no line of
//! the journal.

use super::tmdb::{FakeTmdb, ok, prefs};
use super::*;
use tern_api::library::{
    ItemKind, MatchActivity, SearchEntry, SearchQuery, SearchResults, TmdbSearch, TmdbUnavailable,
};
use tern_library::tmdb::http::{NetError, Request, Response, Transport};

/// How the fake TMDB answers a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Answer,
    Refuse,
    Fail,
    Down,
    /// `400`: the query refused.
    BadQuery,
}

/// What every transport made shares: the search's mode, and the searches asked (their
/// targets, as sent).
#[derive(Clone)]
struct Tmdb {
    mode: Arc<Mutex<Mode>>,
    searched: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Tmdb {
    fn new() -> Tmdb {
        Tmdb {
            mode: Arc::new(Mutex::new(Mode::Answer)),
            searched: Arc::new(Mutex::new(Vec::new())),
            asked: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn set(&self, m: Mode) {
        *self.mode.lock().expect("mode") = m;
    }

    fn searched(&self) -> Vec<String> {
        self.searched.lock().expect("searched").clone()
    }
}

/// TMDB's search over the fake TMDB of the matching tests: three films and the library's
/// show whatever is asked (one film and the show are the library's), and a person.
struct SearchTmdb {
    tmdb: Tmdb,
    rest: FakeTmdb,
}

const MULTI: &str = r#"{"page":1,"results":[
 {"media_type":"movie","id":11,"title":"Ten Lanterns","release_date":"1999-05-01","poster_path":"/tl.jpg"},
 {"media_type":"person","id":90,"name":"Ada Marlow"},
 {"media_type":"movie","id":77,"title":"Lantern Moth","original_title":"Papillon de Nuit","release_date":"2024-02-02","poster_path":"/lm.jpg","backdrop_path":"/lmb.jpg","overview":"Moths, at night.","vote_average":6.84,"vote_count":15},
 {"media_type":"tv","id":21,"name":"Harbour Lights","first_air_date":"2019-01-15"},
 {"media_type":"movie","id":78,"title":"Lantern Keepers","release_date":"2010-01-01"}
]}"#;

impl Transport for SearchTmdb {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        if !req.target.starts_with("/3/search/multi?") {
            return self.rest.get(req);
        }
        self.tmdb
            .searched
            .lock()
            .expect("searched")
            .push(req.target.clone());
        match *self.tmdb.mode.lock().expect("mode") {
            Mode::Answer => Ok(ok(MULTI)),
            Mode::Refuse => Ok(Response {
                status: 401,
                ..ok("{}")
            }),
            Mode::Fail => Ok(Response {
                status: 503,
                ..ok("{}")
            }),
            Mode::Down => Err(NetError::Connect("no route".into())),
            Mode::BadQuery => Ok(Response {
                status: 400,
                ..ok("{}")
            }),
        }
    }
}

impl Rig {
    /// A search asked; its id.
    fn search(&mut self, text: &str) -> QueryId {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Search {
                id,
                query: SearchQuery::from(text),
            })
            .expect("asked");
        id
    }

    /// The answer to search `id` whose TMDB half isn't `Pending`, among those heard or
    /// still to come.
    fn searched(&mut self, id: QueryId) -> SearchResults {
        let pick = |n: &LibraryNote| match n {
            LibraryNote::Event(LibraryEvent::Search { id: i, results }, _) if *i == id => {
                match results {
                    Ok(r) if r.tmdb == TmdbSearch::Pending => None,
                    Ok(r) => Some(r.clone()),
                    Err(e) => panic!("search {id:?} failed: {e:?}"),
                }
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        };
        if let Some(r) = self.heard.iter().find_map(pick) {
            return r;
        }
        self.wait("a search's answer", pick)
    }

    /// Every answer heard to search `id`, in order.
    fn answers(&self, id: QueryId) -> Vec<SearchResults> {
        self.heard
            .iter()
            .filter_map(|n| match n {
                LibraryNote::Event(
                    LibraryEvent::Search {
                        id: i,
                        results: Ok(r),
                    },
                    _,
                ) if *i == id => Some(r.clone()),
                LibraryNote::Event(..)
                | LibraryNote::Resolved { .. }
                | LibraryNote::Follows { .. } => None,
            })
            .collect()
    }

    /// Matching has been through the library.
    fn matched_all(&mut self) {
        self.wait("matching done", |n| match n {
            LibraryNote::Event(LibraryEvent::Matching { progress }, _)
                if progress.activity == MatchActivity::Done =>
            {
                Some(())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        });
    }
}

/// The library scanned and matched, its TMDB `tmdb`'s, searches asked `wait` after the last.
fn rig(scratch: &Scratch, tmdb: &Tmdb, wait: Duration, key: bool) -> Rig {
    let mut cfg = config(scratch, &library());
    let t = tmdb.clone();
    cfg.transport = Arc::new(move || {
        Some(Box::new(SearchTmdb {
            tmdb: t.clone(),
            rest: FakeTmdb(t.asked.clone()),
        }) as Box<dyn Transport>)
    });
    cfg.search_wait = wait;
    let mut r = Rig::start(cfg);
    if key {
        r.host.set_prefs(prefs());
    }
    r.scanned();
    if key {
        r.matched_all();
    }
    r
}

fn names(r: &SearchResults) -> Vec<String> {
    r.entries
        .iter()
        .map(|e| match e {
            SearchEntry::Local(i) => match &i.title {
                Title::Film { title, .. } => format!("local film {title}"),
                Title::Show { name, .. } => format!("local show {name}"),
                other => format!("local {other:?}"),
            },
            SearchEntry::Remote(t) => format!("tmdb {:?} {}", t.kind, t.title),
        })
        .collect()
}

#[test]
fn the_library_at_once_tmdb_once_typing_stops_never_a_title_twice() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let tmdb = Tmdb::new();
    let mut r = rig(&scratch, &tmdb, Duration::from_millis(200), true);
    // typed a letter at a time
    let ids: Vec<QueryId> = ["t", "te", "ten", "ten l"]
        .iter()
        .map(|t| r.search(t))
        .collect();
    let done = r.searched(ids[3]);
    assert_eq!(done.tmdb, TmdbSearch::Done);
    // the library's own, then the show TMDB found that the library has, then TMDB's own
    // (Ten Lanterns, the library's, once)
    assert_eq!(
        names(&done),
        [
            "local film Ten Lanterns",
            "local show Harbour Lights",
            "tmdb Films Lantern Moth",
            "tmdb Films Lantern Keepers"
        ]
    );
    let SearchEntry::Local(show) = &done.entries[1] else {
        panic!("the show");
    };
    assert_eq!(show.kind(), ItemKind::Show);
    assert!(show.show.is_some());
    let SearchEntry::Remote(moth) = &done.entries[2] else {
        panic!("TMDB's");
    };
    assert_eq!((moth.tmdb_id, moth.year), (77, Some(2024)));
    assert_eq!(moth.original_title.as_deref(), Some("Papillon de Nuit"));
    assert_eq!(moth.overview.as_deref(), Some("Moths, at night."));
    assert_eq!(
        moth.tmdb_vote.map(|s| (s.value, s.votes)),
        Some((68, Some(15)))
    );
    assert!(moth.poster.is_some() && moth.backdrop.is_some());
    // one request, for what was typed last
    let searched = tmdb.searched();
    assert_eq!(searched.len(), 1, "{searched:?}");
    assert!(
        searched[0].starts_with("/3/search/multi?query=ten%20l&"),
        "{searched:?}"
    );
    // the first ones: the library's at once if the thread took them before the next came
    // (a query superseded before it was taken isn't answered), TMDB's never told
    for a in r.answers(ids[0]) {
        assert_eq!(a.tmdb, TmdbSearch::TooShort);
        assert_eq!(names(&a), ["local film Ten Lanterns"]);
    }
    for id in &ids[1..3] {
        assert!(
            r.answers(*id).iter().all(|a| a.tmdb == TmdbSearch::Pending),
            "superseded: {:?}",
            r.answers(*id)
        );
    }
    // the film's file came with the answer: a `Play` opens at once
    let film = match &done.entries[0] {
        SearchEntry::Local(i) => i.id,
        SearchEntry::Remote(_) => panic!("the film"),
    };
    let files_told = r.heard.iter().any(|n| {
        matches!(n, LibraryNote::Event(LibraryEvent::Search { .. }, files)
            if files.iter().any(|(id, _)| *id == film))
    });
    assert!(files_told);
    // a poster of TMDB's comes as any picture: being fetched, then there
    let picture = moth.poster.expect("a poster");
    let id = r.id();
    r.host
        .ask(LibraryRequest::Picture {
            id,
            picture,
            max_width: 342,
            max_height: 513,
        })
        .expect("asked");
    let answer = r.wait("the poster", |n| match n {
        LibraryNote::Event(LibraryEvent::Picture { id: i, image, .. }, _) if *i == id => {
            Some(image.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert!(
        matches!(
            answer,
            Err(LibraryError::NotYet(tern_api::library::NotYet::Picture))
                | Err(LibraryError::NoPicture)
        ),
        "{answer:?}"
    );
    // asked again: answered whole at once, from what was kept
    let again = r.search("TEN L");
    let first = r.wait("the kept answer", |n| match n {
        LibraryNote::Event(
            LibraryEvent::Search {
                id,
                results: Ok(res),
            },
            _,
        ) if *id == again => Some(res.clone()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(first.tmdb, TmdbSearch::Done);
    assert_eq!(names(&first), names(&done));
    assert_eq!(tmdb.searched().len(), 1);
    // nothing typed: nothing found
    let empty = r.search("  ");
    assert_eq!(
        r.searched(empty),
        SearchResults {
            entries: Vec::new(),
            tmdb: TmdbSearch::TooShort
        }
    );
}

#[test]
fn tmdb_unavailable_says_why_and_the_library_still_answers() {
    if no_sqlite() {
        return;
    }
    // no key: nothing asked
    let scratch = Scratch::new(line!());
    let tmdb = Tmdb::new();
    let mut r = rig(&scratch, &tmdb, Duration::from_millis(20), false);
    let id = r.search("paper");
    let a = r.searched(id);
    assert_eq!(a.tmdb, TmdbSearch::Unavailable(TmdbUnavailable::NoKey));
    assert_eq!(names(&a), ["local film Paper Boat"]);
    // the key refused: said, and not asked again until the settings change
    r.host.set_prefs(prefs());
    r.matched_all();
    tmdb.set(Mode::Refuse);
    let id = r.search("paper b");
    assert_eq!(
        r.searched(id).tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::KeyRefused)
    );
    assert_eq!(r.answers(id)[0].tmdb, TmdbSearch::Pending);
    let id = r.search("paper bo");
    assert_eq!(
        r.searched(id).tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::KeyRefused)
    );
    assert_eq!(tmdb.searched().len(), 1);
    // another language: asked again; TMDB failing: unreachable, said at once for a while
    tmdb.set(Mode::Fail);
    let mut p = prefs();
    p.language = "fr-FR".into();
    r.host.set_prefs(p);
    let id = r.search("paper boa");
    assert_eq!(
        r.searched(id).tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::Unreachable)
    );
    let id = r.search("paper boat");
    let a = r.answers(id);
    let a = if a.is_empty() {
        vec![r.searched(id)]
    } else {
        a
    };
    assert_eq!(a.len(), 1, "no wait for TMDB: {a:?}");
    assert_eq!(
        a[0].tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::Unreachable)
    );
    assert_eq!(names(&a[0]), ["local film Paper Boat"]);
    assert_eq!(tmdb.searched().len(), 2);
    // after the retry's wait (200 ms in tests), with the network down: unreachable again
    std::thread::sleep(Duration::from_millis(250));
    tmdb.set(Mode::Down);
    let id = r.search("harbour");
    assert_eq!(
        r.searched(id).tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::Unreachable)
    );
    assert_eq!(tmdb.searched().len(), 3);
}

/// A query TMDB refuses (`400`) is answered with the library's titles and none of TMDB's,
/// and the next query is asked at once: TMDB isn't said unreachable.
#[test]
fn a_query_tmdb_refuses_is_answered_without_its_titles() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let tmdb = Tmdb::new();
    let mut r = rig(&scratch, &tmdb, Duration::from_millis(20), true);
    tmdb.set(Mode::BadQuery);
    let id = r.search("paper");
    let a = r.searched(id);
    assert_eq!(a.tmdb, TmdbSearch::Done);
    assert_eq!(names(&a), ["local film Paper Boat"]);
    tmdb.set(Mode::Answer);
    let id = r.search("lantern");
    let a = r.searched(id);
    assert_eq!(a.tmdb, TmdbSearch::Done);
    assert!(
        names(&a).iter().any(|n| n.starts_with("tmdb ")),
        "{:?}",
        names(&a)
    );
    assert_eq!(tmdb.searched().len(), 2);
}

/// What is sent to TMDB is the query's first [`SEARCH_MAX_CHARS`] characters at most.
#[test]
fn a_long_query_is_sent_cut() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let tmdb = Tmdb::new();
    let mut r = rig(&scratch, &tmdb, Duration::from_millis(20), true);
    let long = "ab ".repeat(tern_api::library::SEARCH_MAX_CHARS);
    let id = r.search(&long);
    r.searched(id);
    let searched = tmdb.searched();
    assert_eq!(searched.len(), 1);
    // each character sent once: as itself or as `%20`
    let sent = searched[0]
        .split_once("query=")
        .and_then(|(_, q)| q.split('&').next())
        .expect("the query");
    let chars = sent.matches("%20").count() + sent.replace("%20", "").len();
    assert!(chars <= tern_api::library::SEARCH_MAX_CHARS, "{chars}");
    assert!(chars > 200, "{chars}");
}

#[test]
fn without_https_tmdb_is_unreachable() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut r = Rig::start(config(&scratch, &library()));
    r.host.set_prefs(prefs());
    r.scanned();
    let id = r.search("harb");
    let a = r.searched(id);
    assert_eq!(
        a.tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::Unreachable)
    );
    assert_eq!(names(&a), ["local show Harbour Lights"]);
}

/// What the user typed reaches TMDB (the search) and no line of the journal, nor a request's
/// `Debug`, nor a log of the request.
#[test]
fn the_query_s_text_is_in_no_log() {
    if no_sqlite() {
        return;
    }
    const TYPED: &str = "Zephyrine Quay";
    let scratch = Scratch::new(line!());
    let tmdb = Tmdb::new();
    let mut r = rig(&scratch, &tmdb, Duration::from_millis(20), true);
    for mode in [Mode::Fail, Mode::Answer] {
        tmdb.set(mode);
        std::thread::sleep(Duration::from_millis(250));
        let id = r.search(TYPED);
        r.searched(id);
    }
    let searched = tmdb.searched();
    assert!(
        searched.iter().all(|t| t.contains("Zephyrine%20Quay")),
        "sent to TMDB"
    );
    let req = Request {
        host: tern_library::tmdb::http::API_HOST,
        target: searched[0].clone(),
        bearer: None,
        api_key: None,
        accept: "application/json",
        body: None,
    };
    for logged in [req.redacted(), format!("{req:?}")] {
        assert!(!logged.contains("Zephyrine"), "{logged}");
    }
    let r = LibraryRequest::Search {
        id: QueryId(1),
        query: SearchQuery::from(TYPED),
    };
    assert_eq!(
        format!("{r:?}"),
        "Search { id: QueryId(1), query: SearchQuery(14 chars) }"
    );
    let said = super::super::search::SAID
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    assert!(
        said.iter().any(|l| l.contains("14 characters")),
        "the failure said: {said:?}"
    );
    for l in said {
        let l = l.to_lowercase();
        assert!(!l.contains("zephyrine") && !l.contains("quay"), "{l}");
    }
}
