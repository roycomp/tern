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
    /// How long each request takes, in the test's milliseconds.
    takes: u64,
}

fn ok(body: &[u8]) -> Response {
    Response {
        status: 200,
        retry_after: None,
        content_type: None,
        body: body.to_vec(),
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
        if !self.queued.is_empty() {
            return self.queued.remove(0);
        }
        let t = req.target.as_str();
        if let Some((_, s)) = self.special.iter().find(|(p, _)| t.starts_with(p)) {
            return Ok(status(*s));
        }
        if req.host == IMAGE_HOST {
            return Ok(ok(JPEG));
        }
        let empty = br#"{"page":1,"results":[]}"#;
        Ok(
            if t.starts_with("/3/search/movie?query=The%20Paper%20Boat") {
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
            } else if t.starts_with("/3/find/tt0000042?") {
                ok(br#"{"movie_results":[{"id":42,"title":"Old Song","release_date":"1960-01-01"}]}"#)
            } else if t.starts_with("/3/movie/42?") || t.starts_with("/3/movie/77?") {
                let id = if t.starts_with("/3/movie/42") { 42 } else { 77 };
                ok(format!(r#"{{"id":{id},"title":"By Its Id"}}"#).as_bytes())
            } else {
                status(404)
            },
        )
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
}

struct World {
    _db: Scratch,
    lib: Library,
    cache: Cache,
    clock: Clock,
    asked: Arc<Mutex<Vec<(String, String, u64)>>>,
    net: FakeTmdb,
    pace: Pace,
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
            takes: 0,
        },
        cache,
        clock,
        asked,
        pace: Pace::default(),
    }
}

impl World {
    fn round(&mut self, ctl: &mut FakeControl, key: bool, cache_bytes: u64) -> Outcome {
        Fetcher {
            lib: &mut self.lib,
            net: &mut self.net,
            cache: &self.cache,
            ctx: key.then(|| ctx("en-US")),
            cache_bytes,
            pace: &mut self.pace,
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

/// A matched title's poster comes right after it (the shelves fill as matching goes), the
/// backdrops and logos after every group; a UI's own ask before either.
#[test]
fn a_poster_follows_each_match_and_the_rest_comes_after() {
    if no_sqlite() {
        return;
    }
    let mut w = world("posters", NAMES);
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
    let last_group = at("/3/tv/701/season/1?");
    let backdrop = at("/t/p/original/");
    assert!(backdrop > last_group, "{targets:?}");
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
            pictures_to_fetch: 0,
        }
    );
    let mut ctl = FakeControl::new(w.clock.clone());
    assert_eq!(w.round(&mut ctl, true, 1 << 30), Outcome::Done);
    let after = w.lib.match_tally(ctl.wall(), "en-US").expect("tally");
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
            .set_artwork(id, Some(backdrops[0].0), None, (api::POSTER, api::BACKDROP)),
        Ok(false)
    );
    assert_eq!(
        w.lib
            .set_artwork(id, Some(posters[2].0), None, (api::POSTER, api::BACKDROP)),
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
