// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Rounds against a fake TMDB (hand-written answers, made-up titles) and a clock of the
//! test's own: what is asked, what is kept, the pace, `429`s, failures, a playing file.

use super::*;
use crate::recognise::{PlaceKind, recognise};
use crate::store::{Kind, Order, PlaceId};
use crate::testutil::{Scratch, no_sqlite};
use crate::tmdb::api::tests::{MOVIE, SEARCH, SEASON, TV, V3_KEY, ctx};
use crate::tmdb::http::{HOSTS, IMAGE_HOST};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tern_core::prefs::BackdropSize;

const NOW: i64 = 1_900_000_000;
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4, 5, 6];

/// The test's clock, in milliseconds, shared by the control and the transport.
#[derive(Clone, Default)]
struct Clock(Arc<AtomicU64>);

impl Clock {
    fn ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct FakeTmdb {
    clock: Clock,
    /// (host, target, when) of every request.
    asked: Arc<Mutex<Vec<(String, String, u64)>>>,
    /// Answers given once, first, whatever is asked.
    queued: Vec<Result<Response, NetError>>,
    /// Override the answer for targets starting so.
    special: Vec<(&'static str, u16)>,
    /// No answer for targets starting so: this error instead.
    broken: Vec<(&'static str, NetError)>,
    /// How long each request takes, in the test's milliseconds.
    takes: u64,
    /// MDBList's answers given first, in order (then `mdb::answer`'s).
    mdb_queue: Vec<Result<Response, NetError>>,
    /// The bodies of MDBList's requests (none: a GET).
    bodies: Vec<Option<String>>,
}

fn ok(body: &[u8]) -> Response {
    Response {
        status: 200,
        content_type: None,
        body: body.to_vec(),
        ..Response::default()
    }
}

fn status(s: u16) -> Response {
    Response {
        status: s,
        ..ok(b"{}")
    }
}

impl Transport for FakeTmdb {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        self.asked.lock().expect("lock").push((
            req.host.to_string(),
            req.target.clone(),
            self.clock.ms(),
        ));
        self.clock.0.fetch_add(self.takes, Ordering::SeqCst);
        if req.host == crate::tmdb::http::MDBLIST_HOST {
            self.bodies.push(
                req.body
                    .as_ref()
                    .map(|b| String::from_utf8_lossy(b).into_owned()),
            );
            if !self.mdb_queue.is_empty() {
                return self.mdb_queue.remove(0);
            }
            return Ok(mdb::answer(req));
        }
        if !self.queued.is_empty() {
            return self.queued.remove(0);
        }
        let t = req.target.as_str();
        if let Some((_, e)) = self.broken.iter().find(|(p, _)| t.starts_with(p)) {
            return Err(e.clone());
        }
        if let Some((_, s)) = self.special.iter().find(|(p, _)| t.starts_with(p)) {
            return Ok(status(*s));
        }
        if req.host == IMAGE_HOST {
            return Ok(ok(JPEG));
        }
        let empty = br#"{"page":1,"results":[]}"#;
        Ok(if let Some(body) = ready::answer(t) {
            ok(body.as_bytes())
        } else if t.starts_with("/3/search/movie?query=The%20Paper%20Boat") {
            ok(SEARCH.as_bytes())
        } else if t.starts_with("/3/search/movie") {
            ok(empty)
        } else if t.starts_with("/3/movie/501/images?") {
            ok(br#"{"id":501,"posters":[
                    {"file_path":"/pa.jpg","iso_639_1":"en","vote_average":5.0},
                    {"file_path":"/pb.jpg","iso_639_1":null,"vote_average":9.0},
                    {"file_path":"/pa.jpg","iso_639_1":"en","vote_average":1.0},
                    {"file_path":"/pc.jpg","iso_639_1":"en","vote_average":7.0}],
                    "backdrops":[{"file_path":"/ba.jpg","iso_639_1":null}]}"#)
        } else if t.starts_with("/3/movie/501?") {
            ok(MOVIE.as_bytes())
        } else if t.starts_with("/3/search/tv?query=Harbour%20Lights") {
            ok(br#"{"results":[{"id":701,"name":"Harbour Lights","first_air_date":"2019-01-15","popularity":4}]}"#)
        } else if t.starts_with("/3/tv/701/season/1?") {
            ok(SEASON.as_bytes())
        } else if t.starts_with("/3/tv/701?") {
            ok(TV.as_bytes())
        } else if let Some(body) = loft_answer(t) {
            ok(body.as_bytes())
        } else if let Some(body) = mdb::tmdb_answer(t) {
            ok(body.as_bytes())
        } else if t.starts_with("/3/find/tt0000042?") {
            ok(br#"{"movie_results":[{"id":42,"title":"Old Song","release_date":"1960-01-01"}]}"#)
        } else if t.starts_with("/3/movie/42?") || t.starts_with("/3/movie/77?") {
            let id = if t.starts_with("/3/movie/42") { 42 } else { 77 };
            ok(format!(r#"{{"id":{id},"title":"By Its Id"}}"#).as_bytes())
        } else {
            status(404)
        })
    }
}

struct FakeControl {
    clock: Clock,
    news: Vec<News>,
    sleeps: Vec<Duration>,
    /// Polls while a file "plays".
    playing: std::cell::Cell<u32>,
    base: Instant,
    /// Artwork the "user" asks for, and each answer.
    wanted: Vec<(TitleKind, i64)>,
    artwork: Vec<Option<Listed>>,
    /// Explore's wishes the "user" makes, and each answer.
    explore: Vec<ExploreWish>,
    explored: Vec<ExploreDone>,
    /// The pictures the "UI" may still ask for (a chooser's listing).
    in_use: Vec<PictureId>,
}

impl FakeControl {
    fn new(clock: Clock) -> FakeControl {
        FakeControl {
            clock,
            news: Vec::new(),
            sleeps: Vec::new(),
            playing: std::cell::Cell::new(0),
            base: Instant::now(),
            wanted: Vec::new(),
            artwork: Vec::new(),
            explore: Vec::new(),
            explored: Vec::new(),
            in_use: Vec::new(),
        }
    }
}

impl Control for FakeControl {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.clock.ms())
    }
    fn wall(&self) -> i64 {
        NOW + (self.clock.ms() / 1000) as i64
    }
    fn sleep(&mut self, d: Duration) -> bool {
        self.sleeps.push(d);
        self.clock
            .0
            .fetch_add(d.as_millis() as u64, Ordering::SeqCst);
        true
    }
    fn playing(&self) -> bool {
        let left = self.playing.get();
        if left > 0 {
            self.playing.set(left - 1);
        }
        left > 0
    }
    fn interrupted(&self) -> bool {
        false
    }
    fn tell(&mut self, _: &mut Library, news: News) {
        self.news.push(news);
    }
    fn artwork_wanted(&mut self) -> Option<(TitleKind, i64)> {
        self.wanted.pop()
    }
    fn artwork(&mut self, found: Option<Listed>) {
        self.artwork.push(found);
    }
    fn explore_wanted(&mut self) -> Option<ExploreWish> {
        self.explore.pop()
    }
    fn explore_done(&mut self, done: ExploreDone) {
        self.explored.push(done);
    }
    fn pictures_in_use(&mut self) -> Vec<PictureId> {
        self.in_use.clone()
    }
}

struct World {
    _db: Scratch,
    lib: Library,
    cache: Cache,
    clock: Clock,
    asked: Arc<Mutex<Vec<(String, String, u64)>>>,
    net: FakeTmdb,
    pace: Pace,
    /// MDBList's state (no key unless a test gives one).
    mdb: Mdb,
    /// The size backdrops are fetched at (TMDB's own file unless a test says otherwise).
    backdrop: BackdropSize,
    /// Explore's country and English switch (`US` and on unless a test says otherwise).
    region: String,
    english_only: bool,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.cache.dir);
    }
}

const NAMES: &[&str] = &[
    "The Paper Boat (2011)/The Paper Boat (2011) 1080p.mkv",
    "Quiet Meadow (2004).mkv",
    "Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
    "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
];

fn world(tag: &str, names: &[&str]) -> World {
    let db = Scratch::new(tag);
    let mut lib = Library::open(&db.0).expect("open");
    let place = lib.place(Path::new("/storage/videos")).expect("place");
    for (i, n) in names.iter().enumerate() {
        let id = lib
            .add_file(place, n.as_bytes(), 1000, 0, i as i64)
            .expect("add");
        lib.put_recognised(id, &recognise(n, PlaceKind::Auto))
            .expect("recognised");
    }
    let _ = PlaceId(0);
    let tmp = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
    let cache = Cache::new(tmp.join(format!("tern-fetch-{tag}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&cache.dir);
    let clock = Clock::default();
    let asked = Arc::new(Mutex::new(Vec::new()));
    World {
        _db: db,
        lib,
        net: FakeTmdb {
            clock: clock.clone(),
            asked: asked.clone(),
            queued: Vec::new(),
            special: Vec::new(),
            broken: Vec::new(),
            takes: 0,
            mdb_queue: Vec::new(),
            bodies: Vec::new(),
        },
        cache,
        clock,
        asked,
        pace: Pace::default(),
        mdb: Mdb::default(),
        backdrop: BackdropSize::Original,
        region: "US".into(),
        english_only: true,
    }
}

impl World {
    fn round(&mut self, ctl: &mut FakeControl, key: bool, cache_bytes: u64) -> Outcome {
        Fetcher {
            lib: &mut self.lib,
            net: &mut self.net,
            cache: &self.cache,
            ctx: key.then(|| Context {
                backdrop: self.backdrop,
                region: self.region.clone(),
                english_only: self.english_only,
                ..ctx("en-US")
            }),
            cache_bytes,
            pace: &mut self.pace,
            mdb: &mut self.mdb,
        }
        .round(ctl)
    }
    fn asked(&self) -> Vec<(String, String, u64)> {
        self.asked.lock().expect("lock").clone()
    }
}

#[test]
fn a_round_matches_fetches_and_caches() {
    if no_sqlite() {
        return;
    }
    let mut w = world("round", NAMES);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let asked = w.asked();
    let targets: Vec<&str> = asked.iter().map(|(_, t, _)| t.as_str()).collect();
    // what left the box: names, years, ids, never a path or a file's name
    for (host, target, _) in &asked {
        assert!(HOSTS.contains(&host.as_str()), "{host}");
        for leak in [
            "storage",
            "videos",
            ".mkv",
            "1080p",
            "Season%201",
            "S01E0",
            "%2F",
        ] {
            assert!(!target.contains(leak), "{target} carries {leak}");
        }
    }
    assert_eq!(
        targets[0],
        format!(
            "/3/search/movie?query=The%20Paper%20Boat&include_adult=false&language=en-US&page=1&\
             primary_release_year=2011&api_key={V3_KEY}"
        )
    );
    assert!(targets.iter().any(|t| t.starts_with("/3/movie/501?")));
    assert!(targets.iter().any(|t| t.starts_with("/3/tv/701/season/1?")));
    // Quiet Meadow: the year's search, then the title's alone; then left unmatched
    let quiet: Vec<_> = targets
        .iter()
        .filter(|t| t.starts_with("/3/search/movie?query=Quiet%20Meadow"))
        .collect();
    assert_eq!(quiet.len(), 2);
    assert!(quiet[0].contains("primary_release_year=2004") && !quiet[1].contains("2004"));
    assert!(ctl.news.iter().any(|n| matches!(
        n,
        News::Unmatched {
            kind: TitleKind::Film,
            ..
        }
    )));
    assert!(ctl.news.iter().any(|n| matches!(
        n,
        News::Matched {
            kind: TitleKind::Show,
            ..
        }
    )));
    // kept: the film's details, its pictures in the cache
    let films = w.lib.list(Kind::Films, Order::Title, 10).expect("films");
    let paper = films
        .iter()
        .find_map(|i| i.title.as_ref().filter(|t| t.tmdb == 501))
        .expect("matched");
    assert_eq!(paper.certification.as_deref(), Some("PG-13"));
    let poster = paper.poster.expect("a poster");
    let row = w.lib.picture(poster).expect("row").expect("there");
    let file = row.file.expect("fetched");
    assert_eq!(w.cache.read(&file).ok().as_deref(), Some(JPEG));
    assert!(ctl.news.contains(&News::Picture(poster)));
    // the episodes' stills come in the same round, nothing waiting for a UI to ask
    assert!(targets.contains(&"/t/p/w300/e1.jpg"));
    let eps = w.lib.list(Kind::Shows, Order::Title, 10).expect("episodes");
    let still = eps
        .iter()
        .find_map(|i| i.episode.as_ref().and_then(|e| e.still))
        .expect("E01's still");
    let row = w.lib.picture(still).expect("row").expect("there");
    assert!(row.file.is_some());
    // and a second round asks nothing, a still asked for or not
    let before = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    w.lib.want_picture(still).expect("want");
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    assert_eq!(w.asked().len(), before);
}

#[test]
fn ids_in_names_go_first() {
    if no_sqlite() {
        return;
    }
    let mut w = world(
        "ids",
        &["Old Song [imdbid-tt0000042].mkv", "Something {tmdb-77}.mkv"],
    );
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let targets: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    assert!(
        targets.iter().all(|t| !t.starts_with("/3/search")),
        "{targets:?}"
    );
    assert!(
        targets
            .iter()
            .any(|t| t.starts_with("/3/find/tt0000042?external_source=imdb_id"))
    );
    assert!(targets.iter().any(|t| t.starts_with("/3/movie/42?")));
    assert!(targets.iter().any(|t| t.starts_with("/3/movie/77?")));
}

/// A show's episodes known by its name and others by an instance's ids are one show once both
/// are matched, whichever came first; those that come later, known either way, join it.
#[test]
fn a_show_known_by_name_and_by_id_is_one() {
    if no_sqlite() {
        return;
    }
    let named = |e: u8| format!("Harbour Lights/Season 1/Harbour Lights S01E0{e}.mkv");
    let by_id = |e: u8| format!("Harbour Lights/Season 1/Harbour Lights S01E0{e} {{tmdb-701}}.mkv");
    for (tag, names) in [
        ("one-name", [named(1), by_id(2)]),
        ("one-id", [by_id(1), named(2)]),
    ] {
        let mut w = world(tag, &[&names[0], &names[1]]);
        let before = w.lib.show_list(Order::Title, 10).expect("shows");
        assert_eq!(before.len(), 2, "{tag}: not known to be one yet");
        let mut ctl = FakeControl::new(w.clock.clone());
        assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
        let shows = w.lib.show_list(Order::Title, 10).expect("shows");
        assert_eq!(shows.len(), 1, "{tag}: {shows:?}");
        assert_eq!((shows[0].episodes, shows[0].seasons), (2, 1), "{tag}");
        let one = shows[0].group;
        let joined = |n: &&News| matches!(n, News::Joined { .. });
        assert_eq!(
            ctl.news.iter().filter(joined).collect::<Vec<_>>(),
            [&News::Joined { into: one }],
            "{tag}"
        );
        // two more, one known each way
        let place = w.lib.place(Path::new("/storage/videos")).expect("place");
        for (i, n) in [named(3), by_id(4)].iter().enumerate() {
            let id = w
                .lib
                .add_file(place, n.as_bytes(), 1000, 0, 10 + i as i64)
                .expect("add");
            w.lib
                .put_recognised(id, &recognise(n, PlaceKind::Auto))
                .expect("recognised");
        }
        let shows = w.lib.show_list(Order::Title, 10).expect("shows");
        assert_eq!(shows.len(), 1, "{tag}: {shows:?}");
        assert_eq!((shows[0].group, shows[0].episodes), (one, 4), "{tag}");
    }
}

#[test]
fn the_pace_429s_and_failures() {
    if no_sqlite() {
        return;
    }
    let mut w = world("pace", NAMES);
    // at most 4 a second
    let mut ctl = FakeControl::new(w.clock.clone());
    w.net.queued.push(Ok(Response {
        retry_after: Some(Duration::from_secs(3)),
        ..status(429)
    }));
    w.net.queued.push(Ok(status(429)));
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let asked = w.asked();
    for pair in asked.windows(2) {
        assert!(pair[1].2 - pair[0].2 >= 250, "{pair:?}");
    }
    // a 429 waits as told, then BACKOFF_429 doubled, and asks the same again
    assert_eq!(asked[0].1, asked[1].1);
    assert_eq!(asked[1].1, asked[2].1);
    assert!(ctl.sleeps.contains(&Duration::from_secs(3)));
    assert!(ctl.sleeps.contains(&(BACKOFF_429 * 2)));

    // no key: nothing asked
    let mut w = world("pace-nokey", NAMES);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, false, 1 << 30), Outcome::NoKey);
    assert!(w.asked().is_empty());
    // a refused key ends the round
    w.net.queued.push(Ok(status(401)));
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::BadKey);
    // TMDB failing, or the network: offline, nothing marked unmatched
    w.net.queued.push(Ok(status(503)));
    assert!(matches!(w.round(&mut ctl, true, 1 << 30), Outcome::Offline(e) if !e.contains(V3_KEY)));
    w.net.queued.push(Err(NetError::Timeout));
    assert!(matches!(
        w.round(&mut ctl, true, 1 << 30),
        Outcome::Offline(_)
    ));
    assert!(ctl.news.is_empty(), "{:?}", ctl.news);
    // always 429: given up after TRIES_429
    for _ in 0..TRIES_429 {
        w.net.queued.push(Ok(status(429)));
    }
    let before = w.asked().len();
    assert!(matches!(
        w.round(&mut ctl, true, 1 << 30),
        Outcome::Offline(_)
    ));
    assert_eq!(w.asked().len() - before, TRIES_429 as usize);
}

#[test]
fn a_playing_file_holds_the_round_back() {
    if no_sqlite() {
        return;
    }
    let mut w = world("playing", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    ctl.playing.set(3);
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let first = w.asked()[0].2;
    assert!(first >= 3 * PLAYING_POLL.as_millis() as u64, "{first}");
    assert_eq!(&ctl.sleeps[..3], &[PLAYING_POLL; 3]);
}

#[test]
fn not_found_and_bad_pictures_and_the_cache_s_cap() {
    if no_sqlite() {
        return;
    }
    let mut w = world("pictures", &NAMES[..1]);
    w.net.special.push(("/t/p/original/", 404));
    let mut ctl = FakeControl::new(w.clock.clone());
    // a cap below the two pictures: the first fetched is dropped once the second comes
    assert_eq!(w.round(&mut ctl, true, JPEG.len() as u64), Outcome::Done);
    let fetched: Vec<PictureId> = ctl
        .news
        .iter()
        .filter_map(|n| match n {
            News::Picture(p) => Some(*p),
            _ => None,
        })
        .collect();
    assert_eq!(fetched.len(), 2, "{:?}", ctl.news);
    assert!(
        ctl.news.iter().any(|n| matches!(n, News::PictureFailed(_))),
        "the backdrop"
    );
    let files: Vec<Option<String>> = fetched
        .iter()
        .map(|p| w.lib.picture(*p).expect("row").expect("there").file)
        .collect();
    assert_eq!(files.iter().filter(|f| f.is_some()).count(), 1);
    let kept = files.iter().flatten().next().expect("one kept");
    assert!(w.cache.read(kept).is_ok());
    // the first one's file is gone from the cache's folder too
    let first = crate::pictures::file_name("w342", "/posteren2.jpg");
    assert_ne!(kept, &first);
    assert!(!PathBuf::from(&w.cache.dir).join(&first).exists());
    assert_eq!(w.lib.pictures_bytes(), Ok(JPEG.len() as u64));
}

/// A refresh keeps its match unless TMDB says the title is gone (404): another status, or
/// an answer it can't read, leaves the title and its details, and is tried a day later.
#[test]
fn a_failed_refresh_keeps_the_match_unless_not_found() {
    if no_sqlite() {
        return;
    }
    let mut w = world("refresh", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let matched = |w: &mut World| {
        w.lib
            .list(Kind::Films, Order::Title, 10)
            .expect("films")
            .iter()
            .any(|i| i.title.as_ref().is_some_and(|t| t.tmdb == 501))
    };
    assert!(matched(&mut w));
    let details = |w: &World| {
        w.asked()
            .iter()
            .filter(|(_, t, _)| t.starts_with("/3/movie/501?"))
            .count()
    };
    assert_eq!(details(&w), 1);
    // 150 days on: TMDB answers 403, then an answer it can't read
    let later = |w: &World, secs: u64| {
        w.clock.0.fetch_add(secs * 1000, Ordering::SeqCst);
    };
    later(&w, store::meta::REFRESH_AFTER.as_secs() + 1);
    for answer in [status(403), ok(b"{\"id\":501}")] {
        w.net.queued.clear();
        w.net.special = vec![("/3/movie/501?", answer.status)];
        if answer.status == 200 {
            w.net.special.clear();
            w.net.queued.push(Ok(answer));
        }
        ctl.news.clear();
        assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
        assert!(matched(&mut w), "the match stays");
        assert!(
            !ctl.news.iter().any(|n| matches!(n, News::Unmatched { .. })),
            "{:?}",
            ctl.news
        );
        // not asked again at once
        let before = details(&w);
        assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
        assert_eq!(details(&w), before);
        // a day later: asked again
        later(&w, store::meta::RETRY_REFRESH.as_secs() + 1);
    }
    // 404: the title is gone, the group unmatched
    w.net.queued.clear();
    w.net.special = vec![("/3/movie/501?", 404)];
    ctl.news.clear();
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    assert!(!matched(&mut w));
    assert!(ctl.news.iter().any(|n| matches!(n, News::Unmatched { .. })));
}

/// The gap counts from a request's start: one that takes longer than [`MIN_GAP`] is
/// followed at once (4 a second at most, whatever a request takes); a quick one waits out
/// the rest of the gap.
#[test]
fn the_pace_counts_from_each_request_s_start() {
    if no_sqlite() {
        return;
    }
    for (takes, gap) in [(400, 400), (100, 250), (250, 250)] {
        let mut w = world(&format!("gap-{takes}"), NAMES);
        w.net.takes = takes;
        let mut ctl = FakeControl::new(w.clock.clone());
        assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
        let asked = w.asked();
        assert!(asked.len() > 5);
        for pair in asked.windows(2) {
            assert_eq!(pair[1].2 - pair[0].2, gap, "{takes}: {pair:?}");
        }
        // counted: every request answered, none failed
        assert_eq!(w.pace.requests, asked.len() as u64);
        assert_eq!((w.pace.answered, w.pace.failures), (w.pace.requests, 0));
    }
}

/// `names`, and films TMDB doesn't know after them: more than [`FEW_NEW`] never tried until
/// the last of `names` is, as at a library's first scan.
fn first_scan(names: &[&str]) -> Vec<String> {
    let rest = (0..=FEW_NEW).map(|i| format!("Filler Reel {} (2001).mkv", 20 + i));
    names.iter().map(|n| n.to_string()).chain(rest).collect()
}

/// At a first scan, a matched title's poster comes right after it (the shelves fill as
/// matching goes), the backdrops and logos after every group; a UI's own ask before either.
#[test]
fn a_poster_follows_each_match_and_the_rest_comes_after() {
    if no_sqlite() {
        return;
    }
    let names = first_scan(NAMES);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut w = world("posters", &names);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let asked = w.asked();
    let targets: Vec<&str> = asked.iter().map(|(_, t, _)| t.as_str()).collect();
    let at = |p: &str| {
        targets
            .iter()
            .position(|t| t.starts_with(p))
            .unwrap_or_else(|| panic!("{p} in {targets:?}"))
    };
    let film = at("/3/movie/501?");
    assert_eq!(asked[film + 1].0, IMAGE_HOST, "{targets:?}");
    assert!(targets[film + 1].contains("/posteren"), "{targets:?}");
    // then the next group's search, before any backdrop or logo
    assert!(targets[film + 2].starts_with("/3/search/movie?query=Quiet%20Meadow"));
    let last_group = targets
        .iter()
        .rposition(|t| t.starts_with("/3/"))
        .expect("TMDB asked");
    let backdrop = at("/t/p/original/");
    assert!(backdrop > last_group, "{targets:?}");
}

/// A few titles new on the box: each has its whole set, poster, backdrop and logo, before
/// the next group is looked at, and is said matched before any of them comes; a picture that
/// fails holds nothing up; an Explore poster had and dropped before the film came is fetched.
#[test]
fn a_new_title_gets_its_whole_set_at_once() {
    if no_sqlite() {
        return;
    }
    let mut w = world("whole-set", NAMES);
    let logo = "/t/p/w500/";
    w.net.special.push((logo, 404));
    // the film's poster as an Explore list left it: had, then dropped for room
    let poster = w
        .lib
        .picture_rows(&[store::meta::PictureRef {
            path: "/posteren2.jpg".into(),
            size: "w342",
        }])
        .expect("row")[0];
    w.lib
        .picture_fetched(poster, "aa/aa00000000000001", 10, NOW - 7200)
        .expect("fetched");
    w.lib.picture_dropped(poster).expect("dropped");
    let mut ctl = FakeControl::new(w.clock.clone());
    ctl.in_use = vec![poster];
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let asked = w.asked();
    let targets: Vec<&str> = asked.iter().map(|(_, t, _)| t.as_str()).collect();
    let film = targets
        .iter()
        .position(|t| t.starts_with("/3/movie/501?"))
        .expect("the film's details");
    assert!(
        targets[film + 1].starts_with("/t/p/w342/posteren2.jpg"),
        "{targets:?}"
    );
    assert!(
        targets[film + 2].starts_with("/t/p/original/"),
        "{targets:?}"
    );
    assert!(targets[film + 3].starts_with(logo), "{targets:?}");
    assert!(
        targets[film + 4].starts_with("/3/search/movie?query=Quiet%20Meadow"),
        "asked once, then the next group: {targets:?}"
    );
    let first = |f: &dyn Fn(&News) -> bool| ctl.news.iter().position(f).expect("told");
    let matched = first(&|n| matches!(n, News::Matched { kind, .. } if *kind == TitleKind::Film));
    assert!(matched < first(&|n| *n == News::Picture(poster)));
}

/// An id TMDB has no title under any more (one an instance still gives): matched by its name,
/// not left without a title.
#[test]
fn an_id_gone_from_tmdb_falls_back_to_the_name() {
    if no_sqlite() {
        return;
    }
    let mut w = world(
        "id-gone",
        &[
            "The Paper Boat (2011) {tmdb-990}.mkv",
            "Quiet Meadow (2004) {tmdb-991}.mkv",
        ],
    );
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let mut matched: Vec<Option<i64>> = w
        .lib
        .list(Kind::Films, Order::Title, 10)
        .expect("films")
        .into_iter()
        .map(|i| i.title.map(|t| t.tmdb))
        .collect();
    matched.sort();
    assert_eq!(matched, [None, Some(501)]);
}

/// A file dated the year before its film's release, beside an obscure short of that very
/// year: the year's search finds the short alone, so what the title's finds a year off is
/// looked at too; a well-known answer is taken at once, and so is a little known one with
/// nothing far ahead beside it.
#[test]
fn a_little_known_answer_is_looked_at_beside_the_years_around() {
    if no_sqlite() {
        return;
    }
    let found = |films: &[(i64, u16, f64)]| {
        let films: Vec<String> = films
            .iter()
            .map(|(id, year, popularity)| {
                format!(
                    r#"{{"id":{id},"title":"Low Tide","release_date":"{year}-05-01","popularity":{popularity}}}"#
                )
            })
            .collect();
        Ok(ok(
            format!(r#"{{"results":[{}]}}"#, films.join(",")).as_bytes()
        ))
    };
    let short = (77, 2019, 0.4);
    for (n, year, both, id) in [
        (0, (77, 2019, 0.4), Some((42, 2020, 9.0)), 42),
        (1, (77, 2019, 0.4), Some((42, 2020, 3.0)), 77),
        (2, (77, 2019, 30.0), None, 77),
    ] {
        let mut w = world(
            &format!("beside-{n}"),
            &["Low Tide (2020)/Low Tide (2019).mkv"],
        );
        w.net.queued.push(found(&[year]));
        if let Some(film) = both {
            w.net.queued.push(found(&[film, short]));
        }
        let mut ctl = FakeControl::new(w.clock.clone());
        assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
        let g = w.lib.films().expect("films")[0].files[0]
            .group
            .expect("grouped")
            .0;
        let title = w.lib.title_ref_of_group(g).expect("read").map(|t| t.2);
        assert_eq!(title, Some(id), "case {n}");
        let searches: Vec<bool> = w
            .asked()
            .iter()
            .filter(|(_, t, _)| t.starts_with("/3/search/movie"))
            .map(|(_, t, _)| t.contains("primary_release_year=2019"))
            .collect();
        let expected: &[bool] = if both.is_some() {
            &[true, false]
        } else {
            &[true]
        };
        assert_eq!(searches, expected, "case {n}");
    }
}

/// Where matching stands, in counts: before a round every group is to do; after it, the
/// film matched, the other unmatched, the show matched, the pictures cached.
#[test]
fn the_tally_counts_groups_and_pictures() {
    if no_sqlite() {
        return;
    }
    let mut w = world("tally", NAMES);
    let before = w.lib.match_tally(NOW, "en-US").expect("tally");
    let all = |total, to_do| store::meta::KindTally {
        total,
        matched: 0,
        unmatched: 0,
        to_do,
    };
    assert_eq!(
        before,
        store::meta::MatchTally {
            films: all(2, 2),
            shows: all(1, 1),
            pictures: 0,
            picture_bytes: 0,
            pictures_to_fetch: 0,
        }
    );
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let after = w.lib.match_tally(ctl.wall(), "en-US").expect("tally");
    assert!(after.picture_bytes > 0);
    assert_eq!(w.lib.pictures_bytes(), Ok(after.picture_bytes));
    assert_eq!(
        (after.films, after.shows),
        (
            store::meta::KindTally {
                total: 2,
                matched: 1,
                unmatched: 1,
                to_do: 0
            },
            store::meta::KindTally {
                total: 1,
                matched: 1,
                unmatched: 0,
                to_do: 0
            }
        )
    );
    let fetched = w.asked().iter().filter(|(h, _, _)| h == IMAGE_HOST).count();
    assert_eq!(
        (after.pictures as usize, after.pictures_to_fetch),
        (fetched, 0)
    );
    // in another language every matched title is due again
    let fr = w.lib.match_tally(ctl.wall(), "fr-FR").expect("tally");
    assert_eq!((fr.films.to_do, fr.shows.to_do), (1, 1));
}

/// "Choose artwork": a title's pictures are listed only when asked, first thing in the
/// round; their rows are made and nothing of them fetched; the choice outlasts a refresh.
#[test]
fn artwork_is_listed_when_asked_and_the_choice_is_kept() {
    if no_sqlite() {
        return;
    }
    let mut w = world("fetch-artwork", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    assert!(!w.asked().iter().any(|(_, t, _)| t.contains("/images?")));
    let before = w.asked().len();
    ctl.wanted = vec![(TitleKind::Film, 501), (TitleKind::Film, 9)];
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let asked = w.asked();
    assert_eq!(
        asked.len(),
        before + 2,
        "the two lists, no picture: {asked:?}"
    );
    assert!(asked[before].1.starts_with("/3/movie/9/images?"));
    assert!(asked[before + 1].1.starts_with("/3/movie/501/images?"));
    // TMDB doesn't know the one; the other: best first, each path once
    assert_eq!(ctl.artwork[0], None);
    let (posters, backdrops) = ctl.artwork[1].clone().expect("listed");
    let paths: Vec<String> = posters
        .iter()
        .map(|p| w.lib.picture(p.0).expect("read").expect("a row").path)
        .collect();
    assert_eq!(paths, ["/pc.jpg", "/pa.jpg", "/pb.jpg"]);
    assert_eq!(backdrops.len(), 1);
    // chosen: the title's, also after it is fetched again; a backdrop is no poster
    let group = w.lib.groups_of_picture(posters[0].0).expect("groups");
    assert!(group.is_empty(), "not the title's yet");
    let file = w.lib.list(Kind::Films, Order::Title, 1).expect("list")[0].file;
    let title = |lib: &mut Library| {
        lib.item(file)
            .expect("read")
            .expect("there")
            .0
            .title
            .expect("matched")
    };
    let id = title(&mut w.lib).id;
    assert_eq!(
        w.lib
            .set_artwork(id, Some(backdrops[0].0), None, (api::POSTER, api::ORIGINAL)),
        Ok(false)
    );
    assert_eq!(
        w.lib
            .set_artwork(id, Some(posters[2].0), None, (api::POSTER, api::ORIGINAL)),
        Ok(true)
    );
    let first_backdrop = title(&mut w.lib).backdrop;
    let record = api::read_movie(MOVIE.as_bytes(), &ctx("en-US")).expect("read");
    w.lib
        .put_title(TitleKind::Film, &record, "en-US", NOW + 5)
        .expect("again");
    let t = title(&mut w.lib);
    assert_eq!((t.poster, t.backdrop), (Some(posters[2].0), first_backdrop));
    // a backdrop's preview is another picture, of the same file, smaller
    let rows: Vec<_> = [backdrops[0].0, backdrops[0].1]
        .map(|p| w.lib.picture(p).expect("read").expect("a row"))
        .into_iter()
        .map(|r| (r.path, r.size))
        .collect();
    assert_eq!(
        rows,
        [
            ("/ba.jpg".to_string(), "original".to_string()),
            ("/ba.jpg".to_string(), "w780".to_string())
        ]
    );
    // the chosen poster is the title's now: fetched in the next round
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    assert!(w.asked().iter().any(|(_, t, _)| t.ends_with("/pb.jpg")));
}

/// The matched film's title as the store has it now.
fn the_film(w: &mut World) -> store::meta::TitleMeta {
    let file = w.lib.list(Kind::Films, Order::Title, 1).expect("list")[0].file;
    w.lib
        .item(file)
        .expect("read")
        .expect("there")
        .0
        .title
        .expect("matched")
}

fn row(w: &mut World, p: PictureId) -> store::meta::PictureRow {
    w.lib.picture(p).expect("read").expect("a row")
}

/// A picture whose answer is larger than any picture kept, or isn't HTTP, is that
/// picture's failure (tried again, at most `PICTURE_TRIES` times, then left), not the
/// network's: the round goes on with the others. The network failing on a picture still
/// ends the round.
#[test]
fn a_picture_too_large_or_broken_is_its_own_failure() {
    if no_sqlite() {
        return;
    }
    let mut w = world("too-large", &NAMES[..1]);
    w.net.broken = vec![
        ("/t/p/w342/", NetError::TooLarge),
        ("/t/p/w500/", NetError::BadResponse("no status line")),
    ];
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let t = the_film(&mut w);
    let (poster, logo, backdrop) = (
        t.poster.expect("a poster"),
        t.logo.expect("a logo"),
        t.backdrop.expect("a backdrop"),
    );
    for p in [poster, logo] {
        assert!(ctl.news.contains(&News::PictureFailed(p)), "{:?}", ctl.news);
        let r = row(&mut w, p);
        assert_eq!((r.failures, r.file), (store::meta::PICTURE_TRIES, None));
    }
    // the backdrop behind them came all the same
    assert!(row(&mut w, backdrop).file.is_some());
    // not tried again in the next rounds
    let posters = |w: &World| {
        w.asked()
            .iter()
            .filter(|(_, t, _)| t.starts_with("/t/p/w342/"))
            .count()
    };
    for _ in 0..3 {
        assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    }
    assert_eq!(posters(&w), store::meta::PICTURE_TRIES as usize);
    // the network down while a picture is asked: the round's end, the picture not blamed
    let mut w = world("picture-offline", &NAMES[..1]);
    w.net.broken = vec![("/t/p/", NetError::Timeout)];
    let mut ctl = FakeControl::new(w.clock.clone());
    assert!(matches!(
        w.round(&mut ctl, true, u64::MAX),
        Outcome::Offline(_)
    ));
    let poster = the_film(&mut w).poster.expect("a poster");
    assert_eq!(row(&mut w, poster).failures, 0);
}

/// The two backdrop sizes TMDB doesn't document: where the image server refuses one
/// (`400`), the backdrop is fetched at its original size, in the same round, never a
/// failure; the title points at the same picture.
#[test]
fn a_backdrop_size_the_image_server_refuses_falls_back_to_the_original() {
    if no_sqlite() {
        return;
    }
    let mut w = world("fallback", &NAMES[..1]);
    w.backdrop = BackdropSize::P1080;
    w.net.special = vec![("/t/p/w1920/", 400), ("/t/p/w3840_and_h2160_bestv2/", 400)];
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let backdrop = the_film(&mut w).backdrop.expect("a backdrop");
    let targets: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    let at = |p: &str| targets.iter().position(|t| t == p);
    let refused = at("/t/p/w1920/backdropnone.jpg").expect("asked at 1080p");
    let original = at("/t/p/original/backdropnone.jpg").expect("then the original");
    assert!(refused < original, "{targets:?}");
    let r = row(&mut w, backdrop);
    assert_eq!((r.size.as_str(), r.failures), ("original", 0));
    assert!(r.file.is_some());
    assert!(!ctl.news.contains(&News::PictureFailed(backdrop)));
    assert!(ctl.news.contains(&News::Picture(backdrop)));
    assert_eq!(w.pace.fallbacks, 1);
    // 4K refused too: moved to it, then its original again; the 1080p file is gone
    w.backdrop = BackdropSize::Uhd;
    let before = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let targets: Vec<String> = w.asked()[before..].iter().map(|a| a.1.clone()).collect();
    assert_eq!(
        targets,
        [
            "/t/p/w3840_and_h2160_bestv2/backdropnone.jpg",
            "/t/p/original/backdropnone.jpg"
        ]
    );
    assert_eq!(w.pace.fallbacks, 2);
    assert_eq!(the_film(&mut w).backdrop, Some(backdrop));
    // a 400 at a documented size is the picture's failure, as any other answer; the file
    // it had (of the size before) is still shown
    let shown = row(&mut w, backdrop).file.expect("fetched");
    w.backdrop = BackdropSize::P720;
    w.net.special = vec![("/t/p/w1280/", 400)];
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let r = row(&mut w, backdrop);
    assert_eq!(
        (r.size.as_str(), r.failures, r.file),
        ("w1280", store::meta::PICTURE_TRIES, Some(shown.clone()))
    );
    assert!(PathBuf::from(&w.cache.dir).join(&shown).exists());
    assert_eq!(w.pace.fallbacks, 2);
}

/// A new backdrop size moves every title's backdrop to it, fetched again in the same round
/// and the old size's file removed; once (not again while the size stays), and only with a
/// key. A backdrop the user picked stays picked, at the new size; where a row of the new
/// size is there already, the title points at it and its items are said changed.
#[test]
fn a_new_backdrop_size_moves_every_backdrop_and_keeps_a_pick() {
    if no_sqlite() {
        return;
    }
    let mut w = world("backdrop-size", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    assert_eq!(w.lib.backdrop_size(), Ok("original".to_string()));
    // the user picks a backdrop from those listed (at the size in use)
    ctl.wanted = vec![(TitleKind::Film, 501)];
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let (_, backdrops) = ctl.artwork[0].clone().expect("listed");
    let picked = backdrops[0].0;
    let id = the_film(&mut w).id;
    assert_eq!(
        w.lib
            .set_artwork(id, None, Some(picked), (api::POSTER, api::ORIGINAL)),
        Ok(true)
    );
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let old_file = row(&mut w, picked).file.expect("fetched");
    // a row of the new size is there already (listed in a chooser still open, say: kept
    // while nothing else names it)
    let there = w
        .lib
        .picture_rows(&[store::meta::PictureRef {
            path: "/ba.jpg".into(),
            size: api::BACKDROP_1080,
        }])
        .expect("a row")[0];
    ctl.in_use = vec![there];
    // no key: nothing moves (it couldn't be fetched again)
    w.backdrop = BackdropSize::P1080;
    assert_eq!(w.round(&mut ctl, false, u64::MAX), Outcome::NoKey);
    assert_eq!(the_film(&mut w).backdrop, Some(picked));
    // with one: moved, fetched again, the old file gone, the items said changed
    ctl.news.clear();
    let before = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    assert_eq!(the_film(&mut w).backdrop, Some(there));
    assert_eq!(w.lib.backdrop_size(), Ok("w1920".to_string()));
    assert!(
        ctl.news.iter().any(|n| matches!(
            n,
            News::Changed {
                kind: TitleKind::Film,
                ..
            }
        )),
        "{:?}",
        ctl.news
    );
    let targets: Vec<String> = w.asked()[before..].iter().map(|a| a.1.clone()).collect();
    assert_eq!(targets, ["/t/p/w1920/ba.jpg"]);
    assert!(row(&mut w, there).file.is_some());
    // the old row, named by nothing now, goes with its file
    assert_eq!(w.lib.picture(picked), Ok(None));
    assert!(!PathBuf::from(&w.cache.dir).join(&old_file).exists());
    // still the user's pick when the title is fetched again
    let record = api::read_movie(
        MOVIE.as_bytes(),
        &Context {
            backdrop: BackdropSize::P1080,
            ..ctx("en-US")
        },
    )
    .expect("read");
    w.lib
        .put_title(TitleKind::Film, &record, "en-US", NOW + 9)
        .expect("again");
    assert_eq!(the_film(&mut w).backdrop, Some(there));
    // a backdrop chosen now is one of the size in use
    assert_eq!(
        w.lib
            .set_artwork(id, None, Some(picked), (api::POSTER, api::BACKDROP_1080)),
        Ok(false)
    );
    assert_eq!(
        w.lib
            .set_artwork(id, None, Some(there), (api::POSTER, api::BACKDROP_1080)),
        Ok(true)
    );
    // the same size again: nothing moves, nothing is asked
    ctl.news.clear();
    let before = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    assert_eq!(w.asked().len(), before);
    assert!(ctl.news.is_empty(), "{:?}", ctl.news);
}

/// A title not picked moves in place: the same picture, at the new size, fetched again.
#[test]
fn a_backdrop_not_picked_moves_in_place() {
    if no_sqlite() {
        return;
    }
    let mut w = world("backdrop-in-place", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let backdrop = the_film(&mut w).backdrop.expect("a backdrop");
    let old_file = row(&mut w, backdrop).file.expect("fetched");
    w.backdrop = BackdropSize::P720;
    ctl.news.clear();
    let before = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let targets: Vec<String> = w.asked()[before..].iter().map(|a| a.1.clone()).collect();
    assert_eq!(targets, ["/t/p/w1280/backdropnone.jpg"]);
    assert_eq!(the_film(&mut w).backdrop, Some(backdrop));
    let r = row(&mut w, backdrop);
    assert_eq!(r.size, "w1280");
    assert_ne!(r.file.as_deref(), Some(old_file.as_str()));
    assert!(!PathBuf::from(&w.cache.dir).join(&old_file).exists());
    assert!(ctl.news.contains(&News::Picture(backdrop)));
    assert!(!ctl.news.iter().any(|n| matches!(n, News::Changed { .. })));
}

/// A backdrop moved to a new size keeps its file, shown, until the new one is fetched: a
/// round that can't fetch it (the network gone) leaves it; the next replaces it and removes
/// the old.
#[test]
fn a_moved_backdrop_keeps_its_file_until_the_new_one_comes() {
    if no_sqlite() {
        return;
    }
    let mut w = world("backdrop-kept", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let backdrop = the_film(&mut w).backdrop.expect("a backdrop");
    let old_file = row(&mut w, backdrop).file.expect("fetched");
    w.backdrop = BackdropSize::P720;
    w.net.broken = vec![("/t/p/w1280/", NetError::Timeout)];
    assert!(matches!(
        w.round(&mut ctl, true, u64::MAX),
        Outcome::Offline(_)
    ));
    let r = row(&mut w, backdrop);
    assert_eq!(
        (r.size.as_str(), r.file.as_deref()),
        ("w1280", Some(old_file.as_str()))
    );
    assert!(PathBuf::from(&w.cache.dir).join(&old_file).exists());
    w.net.broken.clear();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let r = row(&mut w, backdrop);
    let new_file = r.file.expect("fetched");
    assert_ne!(new_file, old_file);
    assert!(PathBuf::from(&w.cache.dir).join(&new_file).exists());
    assert!(!PathBuf::from(&w.cache.dir).join(&old_file).exists());
}

/// The rows of pictures nothing names go at a round's start (an artwork listing's, once
/// the UI no longer holds it), and with the files the cache drops.
#[test]
fn a_round_drops_the_pictures_nothing_names() {
    if no_sqlite() {
        return;
    }
    let mut w = world("unused-pictures", &NAMES[..1]);
    let mut ctl = FakeControl::new(w.clock.clone());
    ctl.wanted = vec![(TitleKind::Film, 501)];
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    let (posters, backdrops) = ctl.artwork[0].clone().expect("listed");
    let listed: Vec<PictureId> = posters
        .iter()
        .chain(&backdrops)
        .flat_map(|(p, s)| [*p, *s])
        .collect();
    let unnamed: Vec<PictureId> = listed
        .iter()
        .copied()
        .filter(|p| Some(*p) != the_film(&mut w).poster && Some(*p) != the_film(&mut w).backdrop)
        .collect();
    assert!(!unnamed.is_empty());
    // held by the UI: kept
    ctl.in_use = listed.clone();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    for p in &listed {
        assert!(w.lib.picture(*p).expect("read").is_some());
    }
    // let go: gone at the next round; the title's own stay
    ctl.in_use.clear();
    assert_eq!(w.round(&mut ctl, true, u64::MAX), Outcome::Done);
    for p in &unnamed {
        assert_eq!(w.lib.picture(*p), Ok(None));
    }
    let film = the_film(&mut w);
    for p in [film.poster, film.backdrop].into_iter().flatten() {
        assert!(w.lib.picture(p).expect("read").is_some());
    }
}

mod mdb;
mod ready;

/// TMDB's answers for the films of two collections (ADR-0018): "Loft One" (611) and "Loft
/// Two" (612) of collection 9001, "Lone Harbour" (621) alone of 9002 on the box.
fn loft_answer(t: &str) -> Option<String> {
    let film = |id: u32, title: &str, date: &str, c: u32, name: &str| {
        format!(
            r#"{{"id":{id},"title":"{title}","release_date":"{date}","belongs_to_collection":
            {{"id":{c},"name":"{name}","poster_path":"/c{c}.jpg","backdrop_path":null}}}}"#
        )
    };
    let (_, rest) = t.split_once("/3/")?;
    Some(match rest.split('?').next()? {
        "movie/611" => film(611, "Loft One", "2001-05-01", 9001, "Loft Collection"),
        "movie/612" => film(612, "Loft Two", "2004-06-01", 9001, "Loft Collection"),
        "movie/621" => film(
            621,
            "Lone Harbour",
            "2010-01-01",
            9002,
            "Harbour Collection",
        ),
        "collection/9001" => r#"{"id":9001,"name":"The Loft Films","overview":"Three films.",
            "poster_path":"/own.jpg","parts":[{"id":611},{"id":612},{"id":613}]}"#
            .to_string(),
        "collection/9001/images" => r#"{"posters":[],"backdrops":[
            {"file_path":"/loftb.jpg","iso_639_1":null}]}"#
            .to_string(),
        _ => return None,
    })
}

/// A collection shown on the box (two of its films there) has its details and pictures
/// fetched once, in two requests, and is told; one with one film there is never asked; a
/// round after asks nothing again.
#[test]
fn a_shown_collection_is_fetched_once() {
    if no_sqlite() {
        return;
    }
    let mut w = world(
        "collection",
        &[
            "Loft One {tmdb-611}.mkv",
            "Loft Two {tmdb-612}.mkv",
            "Lone Harbour {tmdb-621}.mkv",
        ],
    );
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let targets: Vec<String> = w.asked().into_iter().map(|(_, t, _)| t).collect();
    let of = |p: &str| targets.iter().filter(|t| t.starts_with(p)).count();
    assert_eq!(of("/3/collection/9001?language=en-US"), 1, "{targets:?}");
    assert_eq!(of("/3/collection/9001/images?"), 1);
    assert_eq!(of("/3/collection/9002"), 0);
    assert!(ctl.news.contains(&News::Collection { tmdb: 9001 }));
    // the collection's pictures come in the same round: its own poster, its backdrop
    // without text
    assert_eq!(of("/t/p/w342/own.jpg"), 1);
    assert_eq!(of("/t/p/original/loftb.jpg"), 1);
    assert_eq!(of("/t/p/w342/c9002.jpg"), 0, "a collection not shown");
    let (c, films) = w.lib.collection_films(9001).expect("read").expect("shown");
    assert_eq!(
        (c.name.as_str(), c.overview.as_deref(), c.parts, films.len()),
        ("The Loft Films", Some("Three films."), Some(3), 2)
    );
    let before = w.asked().len();
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    assert_eq!(w.asked().len(), before);
}
