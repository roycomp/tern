// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's step 2 on its threads: the shows grouped, their episodes, an item's
//! details, a show played and marked; matching against a fake TMDB (hand-written answers,
//! made-up titles) after a scan, and pictures fetched, cached and decoded for a UI.

use super::*;
use tern_api::library::{
    Image, ItemKind, MatchActivity, MatchCounts, MatchState, NotYet, PictureId, Season, ShowId,
    Title,
};
use tern_library::pictures::{Decoder, Format, Rgba};
use tern_library::tmdb::http::{NetError, Request, Response, Transport};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 9, 9, 9, 9];

/// TMDB, as far as these files need it.
pub(super) struct FakeTmdb(pub(super) Arc<Mutex<Vec<String>>>);

pub(super) fn ok(body: &str) -> Response {
    Response {
        status: 200,
        content_type: None,
        body: body.as_bytes().to_vec(),
        ..Response::default()
    }
}

impl Transport for FakeTmdb {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        let t = req.target.clone();
        if let Ok(mut asked) = self.0.lock() {
            asked.push(format!("{}{t}", req.host));
        }
        if req.host == tern_library::tmdb::http::IMAGE_HOST {
            return Ok(Response {
                body: JPEG.to_vec(),
                ..ok("")
            });
        }
        let empty = r#"{"results":[]}"#;
        Ok(if t.starts_with("/3/search/movie?query=Ten%20Lanterns") {
            ok(
                r#"{"results":[{"id":11,"title":"Ten Lanterns","release_date":"1999-05-01","popularity":3}]}"#,
            )
        } else if t.starts_with("/3/movie/11?") {
            ok(
                r#"{"id":11,"title":"Ten Lanterns","release_date":"1999-05-01","runtime":97,
                 "overview":"Lights on a lake.","genres":[{"name":"Drama"}],
                 "credits":{"cast":[{"id":1,"name":"Ada Marlow","character":"Keeper","order":0}],
                            "crew":[{"id":2,"name":"Dara Quill","job":"Director"}]},
                 "images":{"posters":[{"file_path":"/tl.jpg","iso_639_1":"en"}]},
                 "backdrop_path":"/tlb.jpg"}"#,
            )
        } else if t.starts_with("/3/movie/11/images?") {
            ok(
                r#"{"id":11,"posters":[{"file_path":"/tl.jpg","iso_639_1":"en"},
                 {"file_path":"/tl2.jpg","iso_639_1":null}],
                 "backdrops":[{"file_path":"/tlb2.jpg","iso_639_1":null}]}"#,
            )
        } else if t.starts_with("/3/search/tv?query=Harbour%20Lights") {
            ok(r#"{"results":[{"id":21,"name":"Harbour Lights","first_air_date":"2019-01-15"}]}"#)
        } else if t.starts_with("/3/tv/21/season/1?") {
            ok(r#"{"season_number":1,"name":"Season 1","episodes":[
                 {"episode_number":1,"name":"Fog","still_path":"/fog.jpg"},
                 {"episode_number":2,"name":"Tide"}]}"#)
        } else if t.starts_with("/3/tv/21?") {
            ok(
                r#"{"id":21,"name":"Harbour Lights","first_air_date":"2019-01-15","poster_path":"/hl.jpg"}"#,
            )
        } else if t.starts_with("/3/search/") {
            ok(empty)
        } else {
            Response {
                status: 404,
                ..ok("{}")
            }
        })
    }
}

/// Two pixels, whatever it is given: red at half alpha, opaque green.
pub(super) struct FakeDecoder;

impl Decoder for FakeDecoder {
    fn decode(&mut self, bytes: &[u8], f: Format, _: u32, _: u32) -> Result<Rgba, String> {
        assert_eq!((bytes, f), (JPEG, Format::Jpeg));
        Ok(Rgba {
            width: 2,
            height: 1,
            pixels: vec![255, 0, 0, 128, 0, 255, 0, 255],
        })
    }
}

pub(super) fn prefs() -> LibraryPrefs {
    LibraryPrefs {
        tmdb_key: Some(KEY.into()),
        mdblist_key: None,
        language: "en-US".into(),
        adult: false,
        backdrop: tern_core::prefs::BackdropSize::default(),
        picture_cache_bytes: 1 << 30,
        top_rated_by: tern_core::prefs::RatingSource::default(),
        explore_region: String::new(),
        english_only: true,
        up_next: true,
        skip_intro: true,
    }
}

impl Rig {
    /// A note `pick` takes, among those heard already or still to come.
    fn seen<T>(&mut self, why: &str, pick: impl Fn(&LibraryNote) -> Option<T>) -> T {
        if let Some(t) = self.heard.iter().find_map(&pick) {
            return t;
        }
        self.wait(why, pick)
    }

    fn episodes(&mut self, show: ShowId) -> Result<Vec<Season>, LibraryError> {
        Ok(self.show(show)?.seasons)
    }

    fn details(&mut self, item: ItemId) -> Result<tern_api::library::Item, LibraryError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Details { id, item })
            .expect("asked");
        self.wait("an item's details", |n| match n {
            LibraryNote::Event(LibraryEvent::Details { id: i, details, .. }, _) if *i == id => {
                Some(details.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn picture(&mut self, picture: PictureId) -> Result<Image, LibraryError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Picture {
                id,
                picture,
                max_width: 342,
                max_height: 513,
            })
            .expect("asked");
        self.wait("a picture", |n| match n {
            LibraryNote::Event(LibraryEvent::Picture { id: i, image, .. }, _) if *i == id => {
                Some(image.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

#[test]
fn shows_grouped_their_episodes_details_and_the_next_episode() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let shows = r.all(Kind::Shows, Sort::Title).expect("a list");
    let show = shows.items[0].clone();
    assert_eq!(show.kind(), ItemKind::Show);
    let sid = show.show.expect("its show");
    let seasons = r.episodes(sid).expect("its episodes");
    assert_eq!(seasons.len(), 1);
    assert_eq!(seasons[0].number, Some(1));
    let eps: Vec<ItemId> = seasons[0].episodes.iter().map(|e| e.id).collect();
    assert_eq!(eps.len(), 2);
    assert!(seasons[0].episodes.iter().all(|e| e.show == Some(sid)));
    assert!(
        seasons[0]
            .episodes
            .iter()
            .all(|e| e.matched == MatchState::Pending),
        "no key: waiting"
    );
    assert_eq!(r.episodes(ShowId(999)), Err(LibraryError::NoSuchItem));
    // details: an episode's, the show's
    assert_eq!(r.details(eps[0]).map(|i| i.id), Ok(eps[0]));
    assert_eq!(r.details(show.id).map(|i| i.title), Ok(show.title.clone()));
    assert_eq!(r.details(ItemId(9999)), Err(LibraryError::NoSuchItem));
    // a show plays its first episode not watched, and says which
    let (first, episode) = r.resolve_item(show.id).expect("found");
    assert!(first.ends_with("Harbour Lights - S01E01.mkv"), "{first:?}");
    assert_eq!(episode.id, eps[0]);
    assert_eq!(episode.show, Some(sid));
    assert!(
        matches!(&episode.title, Title::Episode { season: Some(1), episodes, .. } if episodes == &[1]),
        "{:?}",
        episode.title
    );
    r.host
        .ask(LibraryRequest::SetWatched {
            item: eps[0],
            watched: true,
        })
        .expect("asked");
    r.item_told(eps[0]);
    let (next, _) = r.resolve(show.id).expect("found");
    assert!(next.to_string_lossy().ends_with("S01E02.mkv"), "{next:?}");
    // marked as a whole: every episode
    r.host
        .ask(LibraryRequest::SetWatched {
            item: show.id,
            watched: true,
        })
        .expect("asked");
    r.item_told(eps[1]);
    let seasons = r.episodes(sid).expect("its episodes");
    assert!(seasons[0].episodes.iter().all(|e| e.state.watched));
    // all watched: the first again
    let (again, _) = r.resolve(show.id).expect("found");
    assert!(again.to_string_lossy().ends_with("S01E01.mkv"));
}

#[test]
fn a_key_matches_what_a_scan_found_and_pictures_come_decoded() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut cfg = config(&scratch, &fs);
    let a = asked.clone();
    cfg.transport = Arc::new(move || Some(Box::new(FakeTmdb(a.clone())) as Box<dyn Transport>));
    cfg.decoder = Arc::new(|| Box::new(FakeDecoder));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(prefs());
    r.scanned();
    // the film matched: its item changed, with its details and poster
    let film = r.seen("Ten Lanterns matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.matched == MatchState::Matched && item.kind() == ItemKind::Film =>
        {
            Some(item.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let d = film.details.as_ref().expect("details");
    assert_eq!(
        (d.title.as_str(), d.runtime),
        ("Ten Lanterns", Some(Duration::from_secs(97 * 60)))
    );
    assert_eq!(d.directors, ["Dara Quill"]);
    assert_eq!(d.cast[0].name, "Ada Marlow");
    let poster = film
        .artwork
        .as_ref()
        .and_then(|a| a.poster)
        .expect("a poster");
    // Paper Boat: no clear answer
    r.seen("Paper Boat unmatched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _) => {
            (item.matched == MatchState::Unmatched).then_some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    // the show and its episodes' own
    let show = r.seen("the show matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.kind() == ItemKind::Show && item.matched == MatchState::Matched =>
        {
            Some(item.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    // its season fetched (after the show's own details)
    r.seen("the season", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.details.as_ref().is_some_and(|d| d.title == "Fog") =>
        {
            Some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let answer = r.show(show.show.expect("its show")).expect("episodes");
    // the show's item as the list has it, with TMDB's details
    let listed = r.all(Kind::Shows, Sort::Title).expect("a list").items;
    assert_eq!(answer.item, listed[0]);
    assert!(answer.item.details.is_some() && answer.item.artwork.is_some());
    let seasons = answer.seasons;
    assert_eq!(seasons[0].name.as_deref(), Some("Season 1"));
    let fog = &seasons[0].episodes[0];
    assert_eq!(fog.details.as_ref().map(|d| d.title.as_str()), Some("Fog"));
    assert_eq!(
        fog.show_details.as_ref().map(|d| d.title.as_str()),
        Some("Harbour Lights")
    );
    let still = fog.artwork.as_ref().and_then(|a| a.still).expect("a still");
    // the poster, once fetched, decoded and premultiplied
    let ready = |n: &LibraryNote| matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == poster);
    let came = r.heard.iter().any(ready) || r.comes(Duration::from_secs(10), ready);
    assert!(came, "{:?}", r.heard);
    let image = r.picture(poster).expect("decoded");
    assert_eq!((image.width, image.height), (2, 1));
    assert_eq!(*image.rgba, vec![128, 0, 0, 128, 0, 255, 0, 255]);
    // a still is fetched only when asked: not yet, then ready
    assert_eq!(r.picture(still), Err(LibraryError::NotYet(NotYet::Picture)));
    let came = r.comes(Duration::from_secs(10), |n| {
        matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == still)
    });
    assert!(came);
    assert!(r.picture(still).is_ok());
    assert_eq!(r.picture(PictureId(9999)), Err(LibraryError::NoPicture));
    // what left the box: names and years, never a path or a file's name
    let asked = asked.lock().expect("asked").clone();
    assert!(!asked.is_empty());
    for a in &asked {
        for leak in ["media", "network", ".mkv", "Season%2001", "S01E0", "%2F"] {
            assert!(!a.contains(leak), "{a} carries {leak}");
        }
    }
    assert!(scratch.0.join("pictures").is_dir(), "the cache on the box");
}

/// A picture is answered before anything is written about it: with the store's writes held
/// up (as a stalled card holds them), posters still come, and one not there yet is said so;
/// what was left to write is written once it can be, a use at most once a day.
#[test]
fn a_picture_is_answered_before_anything_is_written() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut cfg = config(&scratch, &fs);
    cfg.transport = Arc::new(|| Some(Box::new(FakeTmdb(Arc::default())) as Box<dyn Transport>));
    cfg.decoder = Arc::new(|| Box::new(FakeDecoder));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(prefs());
    r.scanned();
    let done = |n: &LibraryNote| {
        matches!(n, LibraryNote::Event(LibraryEvent::Matching { progress }, _)
            if progress.activity == MatchActivity::Done && progress.films.matched == 1)
    };
    r.seen("matching done", |n| done(n).then_some(()));
    let film = r.all(Kind::Films, Sort::Title).expect("a list").items;
    let art = film
        .iter()
        .find_map(|i| i.artwork.clone())
        .expect("artwork");
    let (poster, backdrop) = (art.poster.expect("one"), art.backdrop.expect("one"));
    let store = beside(&scratch);
    let used = |id: PictureId| -> i64 {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        let id = tern_library::store::meta::PictureId(i64::try_from(id.0).expect("an id"));
        lib.picture(id).expect("read").expect("there").used
    };
    let day = 24 * 3600;
    let wall = 1_800_000_000;
    // the poster last used within the day, the backdrop long ago and its file gone
    store
        .execute_batch(&format!(
            "UPDATE pictures SET last_used = {}; \
             UPDATE pictures SET last_used = 5 WHERE id = {};",
            wall - day,
            poster.0
        ))
        .expect("written");
    let gone = tern_library::store::Library::open(&scratch.db())
        .expect("the store")
        .picture(tern_library::store::meta::PictureId(backdrop.0 as i64))
        .expect("read")
        .and_then(|p| p.file)
        .expect("its file");
    let pictures = std::fs::canonicalize(scratch.0.join("pictures")).expect("there");
    tern_library::pictures::Cache::new(pictures)
        .remove(&gone)
        .expect("removed");
    store.execute_batch("BEGIN IMMEDIATE").expect("held");
    let began = Instant::now();
    for _ in 0..3 {
        assert!(r.picture(poster).is_ok());
    }
    assert_eq!(
        r.picture(backdrop),
        Err(LibraryError::NotYet(NotYet::Picture))
    );
    let took = began.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(used(poster), 5);
    r.heard.clear();
    store.execute_batch("COMMIT").expect("let go");
    r.seen("the backdrop again", |n| {
        matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == backdrop)
            .then_some(())
    });
    assert!(r.picture(backdrop).is_ok());
    let end = Instant::now() + Duration::from_secs(10);
    while used(poster) != wall {
        assert!(Instant::now() < end, "its use written");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// TMDB, until it goes down: then every request times out.
struct DownTmdb {
    up: FakeTmdb,
    down: Arc<std::sync::atomic::AtomicBool>,
    asked: Arc<Mutex<usize>>,
    /// The episodes' stills alone can't be had (the rest of TMDB answers).
    no_stills: bool,
}

impl Transport for DownTmdb {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        if let Ok(mut n) = self.asked.lock() {
            *n += 1;
        }
        if self.down.load(std::sync::atomic::Ordering::SeqCst)
            || (self.no_stills && req.target.contains("/w300/"))
        {
            return Err(NetError::Timeout);
        }
        self.up.get(req)
    }
}

/// Requests made so far, once none has come for a while.
fn settled(asked: &Mutex<usize>) -> usize {
    let mut last = usize::MAX;
    loop {
        let now = *asked.lock().expect("asked");
        if now == last {
            return now;
        }
        last = now;
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Whether the requests go past `n` within `within`.
fn asked_past(asked: &Mutex<usize>, n: usize, within: Duration) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if *asked.lock().expect("asked") > n {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// After a round failed (here on the episodes' stills), a picture asked for doesn't start a
/// round before the failure's wait is over: only new settings do.
#[test]
fn a_picture_asked_while_tmdb_is_down_waits_for_the_retry() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = Arc::new(Mutex::new(0usize));
    let mut cfg = config(&scratch, &fs);
    cfg.fetch_retry = vec![Duration::from_secs(60)];
    let (d, a) = (down.clone(), asked.clone());
    cfg.transport = Arc::new(move || {
        Some(Box::new(DownTmdb {
            up: FakeTmdb(Arc::new(Mutex::new(Vec::new()))),
            down: d.clone(),
            asked: a.clone(),
            no_stills: true,
        }) as Box<dyn Transport>)
    });
    cfg.decoder = Arc::new(|| Box::new(FakeDecoder));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(prefs());
    r.scanned();
    let show = r.seen("the show matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.kind() == ItemKind::Show && item.matched == MatchState::Matched =>
        {
            Some(item.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    r.seen("the season", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.details.as_ref().is_some_and(|d| d.title == "Fog") =>
        {
            Some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let seasons = r.episodes(show.show.expect("its show")).expect("episodes");
    let still = seasons[0].episodes[0]
        .artwork
        .as_ref()
        .and_then(|a| a.still)
        .expect("a still");
    // the stills come in the background, and here they can't be had: the round has failed
    // and waits; then everything is down
    let failed = settled(&asked);
    down.store(true, std::sync::atomic::Ordering::SeqCst);
    // asked again meanwhile: nothing until the retry is due
    for _ in 0..3 {
        assert_eq!(r.picture(still), Err(LibraryError::NotYet(NotYet::Picture)));
    }
    assert!(
        !asked_past(&asked, failed, Duration::from_millis(700)),
        "a picture asked doesn't cut the wait short"
    );
    // new settings do
    r.host.set_prefs(LibraryPrefs {
        language: "fr-FR".into(),
        ..prefs()
    });
    assert!(
        asked_past(&asked, failed, Duration::from_secs(5)),
        "new settings"
    );
}

/// TMDB unreachable at start (the network isn't up yet): kicks wait for the retry, but a
/// share mounted (listed by a scan) starts a round at once; the whole library is matched
/// without a UI asking, and where matching stands is told in counts.
#[test]
fn a_share_mounted_starts_matching_at_once_after_tmdb_was_down() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let down = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let asked = Arc::new(Mutex::new(0usize));
    let mut cfg = config(&scratch, &fs);
    cfg.fetch_retry = vec![Duration::from_secs(60)];
    let (d, a) = (down.clone(), asked.clone());
    cfg.transport = Arc::new(move || {
        Some(Box::new(DownTmdb {
            up: FakeTmdb(Arc::new(Mutex::new(Vec::new()))),
            down: d.clone(),
            asked: a.clone(),
            no_stills: false,
        }) as Box<dyn Transport>)
    });
    let mut r = Rig::start(cfg);
    r.host.set_prefs(prefs());
    r.scanned();
    let offline = r.seen("matching offline", |n| match n {
        LibraryNote::Event(LibraryEvent::Matching { progress }, _) => match progress.activity {
            MatchActivity::Offline { retry_in } => Some(retry_in),
            _ => None,
        },
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(offline, Duration::from_secs(60));
    let failed = settled(&asked);
    assert!(failed > 0);
    // the network comes up: nothing asked until the retry, nor for a kick...
    down.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(!asked_past(&asked, failed, Duration::from_millis(700)));
    // ...but a share listed starts a round at once, through the whole library
    r.heard.clear();
    r.host.scan();
    assert!(
        asked_past(&asked, failed, Duration::from_secs(5)),
        "a round"
    );
    let done = r.seen("matching done", |n| match n {
        LibraryNote::Event(LibraryEvent::Matching { progress }, _)
            if progress.activity == MatchActivity::Done =>
        {
            Some(*progress)
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(
        (done.films, done.shows),
        (
            MatchCounts {
                total: 2,
                matched: 1,
                unmatched: 1,
                to_do: 0
            },
            MatchCounts {
                total: 1,
                matched: 1,
                unmatched: 0,
                to_do: 0
            }
        )
    );
    // the matched titles' pictures fetched without a UI asking
    assert!(done.pictures >= 2, "{done:?}");
    assert_eq!(done.pictures_to_fetch, 0);
}

/// A picture is never decoded larger than a 4K screen, whatever is asked (0: its own size).
#[test]
fn pictures_are_decoded_within_4k() {
    use crate::library::pictures::decode_bounds;
    assert_eq!(decode_bounds(342, 513), (342, 513));
    assert_eq!(decode_bounds(0, 0), (3840, 2160));
    assert_eq!(decode_bounds(u16::MAX, 100), (3840, 100));
    assert_eq!(decode_bounds(1280, 0), (1280, 2160));
}

/// Never a picture, whatever it is given.
struct BrokenDecoder;

impl Decoder for BrokenDecoder {
    fn decode(&mut self, _: &[u8], _: Format, _: u32, _: u32) -> Result<Rgba, String> {
        Err("invalid data".into())
    }
}

/// A cached file that looks like a picture but doesn't decode is dropped and fetched again
/// when asked (not answered "no picture" for ever).
#[test]
fn a_cached_picture_that_doesn_t_decode_is_fetched_again() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut cfg = config(&scratch, &fs);
    cfg.transport = Arc::new(|| {
        Some(Box::new(FakeTmdb(Arc::new(Mutex::new(Vec::new())))) as Box<dyn Transport>)
    });
    cfg.decoder = Arc::new(|| Box::new(BrokenDecoder));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(prefs());
    r.scanned();
    let poster = r.seen("a poster ready", |n| match n {
        LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) => Some(*picture),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(r.picture(poster), Err(LibraryError::NoPicture));
    assert_eq!(
        r.picture(poster),
        Err(LibraryError::NotYet(NotYet::Picture))
    );
    let came = r.comes(Duration::from_secs(10), |n| {
        matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == poster)
    });
    assert!(came, "fetched again");
}

impl Rig {
    /// The answer to "Choose artwork" for `item`.
    fn artwork(&mut self, item: ItemId) -> Result<tern_api::library::ArtworkChoices, LibraryError> {
        self.host
            .ask(LibraryRequest::Artwork { item })
            .expect("asked");
        self.wait("artwork", |n| match n {
            LibraryNote::Event(LibraryEvent::Artwork { item: i, choices }, _) if *i == item => {
                Some(choices.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

/// A key and a scan: the film matched, the other left unmatched.
fn matched_rig(scratch: &Scratch, fs: &Fs, asked: &Arc<Mutex<Vec<String>>>) -> (Rig, ItemId) {
    let mut cfg = config(scratch, fs);
    let a = asked.clone();
    cfg.transport = Arc::new(move || Some(Box::new(FakeTmdb(a.clone())) as Box<dyn Transport>));
    cfg.decoder = Arc::new(|| Box::new(FakeDecoder));
    let mut r = Rig::start(cfg);
    r.host.set_prefs(prefs());
    r.scanned();
    let film = r.seen("Ten Lanterns matched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _)
            if item.matched == MatchState::Matched && item.kind() == ItemKind::Film =>
        {
            Some(item.id)
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    r.seen("Paper Boat unmatched", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _) => {
            (item.matched == MatchState::Unmatched).then_some(())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    (r, film)
}

/// "Choose artwork" through the host: a matched item's pictures listed by the TMDB thread;
/// an item not matched, or not there, refused by the worker; a choice set and the item
/// said changed; a choice of the wrong kind, a preview, or an unknown picture refused.
#[test]
fn artwork_is_listed_and_chosen_through_the_host() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (mut r, film) = matched_rig(&scratch, &fs, &asked);
    let choices = r.artwork(film).expect("listed");
    assert_eq!((choices.posters.len(), choices.backdrops.len()), (2, 1));
    let (poster, backdrop) = (choices.posters[1], choices.backdrops[0]);
    assert_eq!(
        poster.picture, poster.preview,
        "a poster is its own preview"
    );
    assert_ne!(backdrop.picture, backdrop.preview);
    // the unmatched film; an item that isn't there
    let boat = r
        .all(Kind::Films, Sort::Title)
        .expect("films")
        .items
        .iter()
        .find(|i| i.matched == MatchState::Unmatched)
        .expect("Paper Boat")
        .id;
    assert_eq!(r.artwork(boat), Err(LibraryError::NotYet(NotYet::Details)));
    assert_eq!(r.artwork(ItemId(9999)), Err(LibraryError::NoSuchItem));
    // chosen: the item changed, with them
    r.heard.clear();
    r.host
        .ask(LibraryRequest::SetArtwork {
            item: film,
            poster: Some(poster.picture),
            backdrop: Some(backdrop.picture),
        })
        .expect("asked");
    let art = r.seen("the choice", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _) if item.id == film => {
            item.artwork.clone()
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(
        (art.poster, art.backdrop),
        (Some(poster.picture), Some(backdrop.picture))
    );
    // refused: a backdrop as the poster, a preview as the backdrop, a picture not known,
    // an item not matched
    for (item, poster, backdrop, why) in [
        (film, Some(backdrop.picture), None, LibraryError::NoPicture),
        (film, None, Some(backdrop.preview), LibraryError::NoPicture),
        (film, Some(PictureId(9999)), None, LibraryError::NoPicture),
        (
            boat,
            Some(poster.picture),
            None,
            LibraryError::NotYet(NotYet::Details),
        ),
    ] {
        let request = LibraryRequest::SetArtwork {
            item,
            poster,
            backdrop,
        };
        assert_eq!(r.refused(request), why);
    }
    // what left the box for it: the title's id, never a name or a path
    let asked = asked.lock().expect("asked").clone();
    let lists: Vec<&String> = asked.iter().filter(|a| a.contains("/images?")).collect();
    assert_eq!(lists.len(), 1, "{lists:?}");
    assert!(lists[0].contains("/3/movie/11/images?"));
}

/// A new backdrop size (Settings, applied at once): the round starts again, and the titles'
/// backdrops are fetched again at that size in the background.
#[test]
fn a_new_backdrop_size_fetches_the_backdrops_again() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (mut r, _) = matched_rig(&scratch, &fs, &asked);
    let fetched = |target: &str| {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if asked
                .lock()
                .expect("asked")
                .iter()
                .any(|a| a.ends_with(target))
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    };
    // 1080p unless set otherwise
    assert!(fetched("/t/p/w1920/tlb.jpg"));
    r.host.set_prefs(LibraryPrefs {
        backdrop: tern_core::prefs::BackdropSize::P720,
        ..prefs()
    });
    assert!(fetched("/t/p/w1280/tlb.jpg"), "fetched again at 720p");
    let backdrop = r
        .all(Kind::Films, Sort::Title)
        .expect("films")
        .items
        .iter()
        .find_map(|i| i.artwork.as_ref().and_then(|a| a.backdrop))
        .expect("a backdrop");
    let ready = |n: &LibraryNote| matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == backdrop);
    r.heard.clear();
    let came = r.comes(Duration::from_secs(10), ready);
    assert!(came || r.picture(backdrop).is_ok(), "the new one ready");
}

mod mdb;

/// The cache's files under `dir`, by their names (`ab/ab…`).
fn cached(dir: &std::path::Path) -> Vec<String> {
    let mut names = Vec::new();
    for sub in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(sub.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            names.push(format!(
                "{}/{}",
                sub.file_name().to_string_lossy(),
                f.file_name().to_string_lossy()
            ));
        }
    }
    names.sort();
    names
}

/// Resetting the artwork through the host: the user's poster forgotten and its file
/// removed, nothing outside the cache's own files touched, the answer and every row, list
/// and Explore list said changed; the film fetched again with TMDB's default poster, a new
/// picture's id, the old ids gone.
#[test]
fn resetting_the_artwork_empties_the_cache_and_fetches_the_defaults_again() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (mut r, film) = matched_rig(&scratch, &fs, &asked);
    let choices = r.artwork(film).expect("listed");
    let chosen = choices.posters[1].picture;
    r.host
        .ask(LibraryRequest::SetArtwork {
            item: film,
            poster: Some(chosen),
            backdrop: None,
        })
        .expect("asked");
    r.seen("the choice", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _) if item.id == film => item
            .artwork
            .as_ref()
            .and_then(|a| (a.poster == Some(chosen)).then_some(())),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    // the chosen poster fetched into the cache
    let _ = r.picture(chosen);
    let ready = |n: &LibraryNote| matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == chosen);
    let came = r.heard.iter().any(ready) || r.comes(Duration::from_secs(10), ready);
    assert!(
        came || r.picture(chosen).is_ok(),
        "the chosen poster cached"
    );
    let dir = scratch.0.join("pictures");
    let chosen_file = tern_library::pictures::file_name("w342", "/tl2.jpg");
    assert!(cached(&dir).contains(&chosen_file), "{:?}", cached(&dir));
    // what isn't the cache's own: beside it, and in it under another name
    let beside = scratch.0.join("beside.jpg");
    put(&beside, JPEG);
    let other = dir.join("notes.txt");
    put(&other, b"x");
    let details_before = asked
        .lock()
        .expect("asked")
        .iter()
        .filter(|a| a.contains("/3/movie/11?"))
        .count();

    r.heard.clear();
    r.host.ask(LibraryRequest::ResetArtwork).expect("asked");
    let (titles, pictures) = r.seen("the reset", |n| match n {
        LibraryNote::Event(LibraryEvent::ArtworkReset { titles, pictures }, _) => {
            Some((*titles, *pictures))
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert!(titles >= 1 && pictures >= 1, "{titles} {pictures}");
    for list in tern_api::library::ExploreList::ALL {
        r.seen("Explore changed", |n| match n {
            LibraryNote::Event(LibraryEvent::ExploreChanged { list: l, .. }, _) if *l == list => {
                Some(())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        });
    }
    r.seen("films changed", |n| match n {
        LibraryNote::Event(LibraryEvent::ListChanged { kind: Kind::Films }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert!(
        !cached(&dir).contains(&chosen_file),
        "the choice's file gone"
    );
    assert!(beside.exists() && other.exists(), "nothing else touched");
    assert_eq!(r.picture(chosen), Err(LibraryError::NoPicture));
    // fetched again: TMDB's default poster, under a new id
    let art = r.seen("the film again", |n| match n {
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _) if item.id == film => {
            item.artwork.clone().filter(|a| a.poster.is_some())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let poster = art.poster.expect("a poster");
    assert!(poster.0 > chosen.0, "ids never used again");
    let details_after = asked
        .lock()
        .expect("asked")
        .iter()
        .filter(|a| a.contains("/3/movie/11?"))
        .count();
    assert!(details_after > details_before, "the details fetched again");
    let ready = |n: &LibraryNote| matches!(n, LibraryNote::Event(LibraryEvent::PictureReady { picture }, _) if *picture == poster);
    let came = r.heard.iter().any(ready) || r.comes(Duration::from_secs(10), ready);
    assert!(
        came || r.picture(poster).is_ok(),
        "the default poster fetched"
    );
    assert!(
        cached(&dir).contains(&tern_library::pictures::file_name("w342", "/tl.jpg")),
        "{:?}",
        cached(&dir)
    );
}
