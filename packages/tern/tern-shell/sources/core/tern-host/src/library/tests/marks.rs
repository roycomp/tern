// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! An episode's marks on the library's threads: IntroDB's data (invented rows) fetched when
//! it should be and only then, and what the worker looks up in it.

use super::tmdb::{FakeTmdb, ok, prefs};
use super::*;
use crate::library::marks::Facts;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use tern_api::library::{Item, MatchActivity};
use tern_core::marks::{Part, Segment, Which};
use tern_core::prefs::LibraryPrefs;
use tern_library::tmdb::http::{INTRODB_HOST, NetError, Request, Response, Transport};

/// A `segments.csv.gz`: the show tt0000002's first episode has a title sequence from 95 s
/// to 150 s and credits from 30,000 s to 36,000 s (the shell's fake file lasts 36,036 s);
/// another show has a row.
const PACKED: &str = "1f8b08000000000002ff8d4ebb0ec2300cdcf916b772d35251be8389254a9b1479485c6187ef\
     27292c08066ccb8fd39d7514fd6cc903898dfca000129c7082b091b0afe72d86a420eaee6aa34048be8e85d34a3e\
     a4a550f21c498438d98573e1e6cd3b0dde3a3da8e21e0656e84a52d23bc3742c1074b523605b4e18c0a0191b9c1a\
     335c3a732e65f0faa5e75cf5fd0b44e8c7f7f2d793fec304c2a9fa80aeddcdfc963e010bb49fde1f010000";
const SHA256: &str = "08bdd64d60104c87811963bb3d2f0444592e9e47cd5ca9cc83b0c6de317c6de5";

fn packed() -> Vec<u8> {
    let digits: Vec<u8> = PACKED.bytes().filter(u8::is_ascii_hexdigit).collect();
    digits
        .chunks(2)
        .filter_map(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 16).ok())
        .collect()
}

/// The data kept in `scratch` (as [`config`] names it), as if it had been fetched.
pub(crate) fn keep(scratch: &Scratch) {
    let path = scratch.0.join("introdb/segments.csv.gz");
    tern_core::store::save_bytes(&path, &packed()).expect("kept");
}

/// The rows of tt0000002.
fn rows() -> Vec<Segment> {
    let row = |part, start, end| Segment {
        season: 1,
        episode: 1,
        part,
        start: Duration::from_secs(start),
        end: Duration::from_secs(end),
    };
    vec![
        row(Part::Intro, 95, 150),
        row(Part::Credits, 30_000, 36_000),
    ]
}

/// TMDB, which knows the show's IMDb id, and IntroDB, down when told.
struct Both {
    tmdb: FakeTmdb,
    asked: Arc<Mutex<Vec<String>>>,
    down: Arc<AtomicBool>,
}

impl Transport for Both {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        if req.host == INTRODB_HOST {
            assert!(req.bearer.is_none() && req.api_key.is_none(), "no key");
            self.asked.lock().expect("asked").push(req.target.clone());
            if self.down.load(Ordering::SeqCst) {
                return Err(NetError::Timeout);
            }
            if req.target.ends_with("manifest.json") {
                return Ok(ok(&format!(
                    r#"{{"files":[{{"name":"segments.csv.gz","bytes":{},"sha256":"{SHA256}"}}]}}"#,
                    packed().len()
                )));
            }
            return Ok(Response {
                body: packed(),
                ..ok("")
            });
        }
        if req.target.starts_with("/3/tv/21?") {
            return Ok(ok(
                r#"{"id":21,"name":"Harbour Lights","first_air_date":"2019-01-15",
                 "external_ids":{"imdb_id":"tt0000002"}}"#,
            ));
        }
        self.tmdb.get(req)
    }
}

/// A box with a show matched on TMDB, its clock, and what IntroDB was asked.
struct TheBox {
    r: Rig,
    asked: Arc<Mutex<Vec<String>>>,
    down: Arc<AtomicBool>,
    wall: Arc<AtomicI64>,
}

const START: i64 = 1_800_000_000;
const DAY: i64 = 24 * 3600;

fn switched(up_next: bool, skip_intro: bool) -> LibraryPrefs {
    LibraryPrefs {
        up_next,
        skip_intro,
        ..prefs()
    }
}

impl TheBox {
    fn start(scratch: &Scratch, with: LibraryPrefs) -> TheBox {
        let mut cfg = config(scratch, &library());
        let (asked, down): (Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) = Default::default();
        let wall = Arc::new(AtomicI64::new(START));
        let (a, d, w) = (asked.clone(), down.clone(), wall.clone());
        cfg.wall = Arc::new(move || w.load(Ordering::SeqCst));
        cfg.transport = Arc::new(move || {
            Some(Box::new(Both {
                tmdb: FakeTmdb(Arc::default()),
                asked: a.clone(),
                down: d.clone(),
            }) as Box<dyn Transport>)
        });
        let mut r = Rig::start(cfg);
        r.host.set_prefs(with);
        r.scanned();
        let mut b = TheBox {
            r,
            asked,
            down,
            wall,
        };
        b.round();
        b
    }

    /// Waits for a round that leaves nothing to match.
    fn round(&mut self) {
        self.r.wait("a round's end", |n| match n {
            LibraryNote::Event(LibraryEvent::Matching { progress }, _) => {
                (progress.activity == MatchActivity::Done).then_some(())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        });
    }

    fn requests(&self) -> usize {
        self.asked.lock().expect("asked").len()
    }

    /// Waits (10 s at most) until `n` requests were made of IntroDB in all, then a moment
    /// for one too many.
    fn asked_in_all(&mut self, n: usize) {
        let end = Instant::now() + Duration::from_secs(10);
        while self.requests() < n && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(self.requests(), n, "{:?}", self.asked);
    }

    fn follow(&mut self, open: u64, item: ItemId) -> Facts {
        self.r.host.follow(open, item).expect("asked");
        self.r.wait("the facts", |n| match n {
            LibraryNote::Follows { open: o, facts } if *o == open => Some(facts.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    /// The show's episodes, in order.
    fn episodes(&mut self) -> Vec<Item> {
        let shows = self.r.all(Kind::Shows, Sort::Title).expect("a list");
        let show = shows.items[0].show.expect("its show");
        let seasons = self.r.show(show).expect("episodes").seasons;
        seasons.into_iter().flat_map(|s| s.episodes).collect()
    }
}

/// Fetched once a switch is on, kept, and not again for a week; then what the worker finds.
#[test]
fn the_data_is_fetched_once_a_week_while_a_switch_is_on() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut b = TheBox::start(&scratch, switched(false, false));
    b.asked_in_all(0);
    // without the data: the following episode alone
    let episodes = b.episodes();
    let which = |n: u16| Which {
        season: Some(1),
        episodes: vec![n],
    };
    let facts = b.follow(1, episodes[0].id);
    assert_eq!((facts.which.clone(), facts.show.len()), (which(1), 0));
    let (path, next) = facts.next.expect("the second");
    assert!(path.ends_with("Harbour Lights - S01E02.mkv"), "{path:?}");
    assert_eq!(next.id, episodes[1].id);

    // one switch on: fetched, the manifest first
    b.r.host.set_prefs(switched(false, true));
    b.asked_in_all(2);
    assert_eq!(
        *b.asked.lock().expect("asked"),
        ["/latest/manifest.json", "/latest/segments.csv.gz"]
    );
    let kept = std::fs::read(scratch.0.join("introdb/segments.csv.gz")).expect("kept");
    assert_eq!(kept, packed());
    let facts = b.follow(2, episodes[0].id);
    assert_eq!((facts.which, facts.show), (which(1), rows()));
    let facts = b.follow(3, episodes[1].id);
    assert_eq!((facts.which, facts.show), (which(2), rows()));
    assert_eq!(facts.next, None, "the last");
    // nothing for a film, nor for what isn't there
    let film = b.r.all(Kind::Films, Sort::Title).expect("films").items[0].id;
    assert_eq!(b.follow(4, film), Facts::default());
    assert_eq!(b.follow(5, ItemId(9999)), Facts::default());

    // switched off and on within the week: not again; after it: again
    for (day, requests) in [(6, 2), (7, 4)] {
        b.wall.store(START + day * DAY, Ordering::SeqCst);
        b.r.host.set_prefs(switched(false, false));
        b.r.host.set_prefs(switched(true, false));
        b.asked_in_all(requests);
    }
}

/// While a file plays, nothing is asked; once it stops, it is.
#[test]
fn the_data_waits_for_the_file_playing() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut b = TheBox::start(&scratch, switched(false, false));
    b.asked_in_all(0);
    b.r.host.playing(true);
    b.r.host.set_prefs(switched(true, true));
    b.asked_in_all(0);
    b.r.host.playing(false);
    b.asked_in_all(2);
}

/// A failure is tried again after a day, not before.
#[test]
fn a_failure_is_tried_again_after_a_day() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut b = TheBox::start(&scratch, switched(false, false));
    b.down.store(true, Ordering::SeqCst);
    b.r.host.set_prefs(switched(true, true));
    b.asked_in_all(1);
    b.down.store(false, Ordering::SeqCst);
    for (after, requests) in [(DAY - 1, 1), (DAY, 3)] {
        b.wall.store(START + after, Ordering::SeqCst);
        b.r.host.set_prefs(switched(false, false));
        b.r.host.set_prefs(switched(true, true));
        b.asked_in_all(requests);
    }
    assert!(scratch.0.join("introdb/segments.csv.gz").is_file());
}
