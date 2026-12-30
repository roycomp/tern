// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions and collections on the library's threads
//! (docs/decisions/0018-versions-and-collections.md), with a scratch store matched through
//! a connection of the test's own (made-up titles and ids): each film once in the rows and
//! the list with its versions, the version played last standing for it, a collection with
//! two films on the box in their place and one with one not shown, the films in progress
//! as films, a collection's films and the one its `Play` opens, and what is refused of it.

use super::*;
use crate::api::library as conv;
use tern_api::library::{Details, Item, ItemId, SearchEntry, SearchQuery, TmdbSearch};
use tern_library::store::meta::{CollectionRecord, TitleKind, TitleRecord};

const NOW: i64 = 1_800_000_000;

fn films() -> Fs {
    Fs::with(&[
        ("/media/videos/Lantern Bay (2012).mkv", 3_000_000_000),
        (
            "/media/videos/Lantern Bay (2012) - Extended.mkv",
            4_000_000_000,
        ),
        ("/media/videos/Loft (2008).mkv", 2_000_000_000),
        ("/media/videos/Loft Returns (2011).mkv", 2_000_000_000),
        ("/media/videos/Harbour Dawn (2015).mkv", 2_000_000_000),
        ("/media/videos/Paper Boat (2009).mkv", 2_000_000_000),
    ])
}

/// Every film matched as a TMDB round leaves it: "Lantern Bay"'s two files one film, two
/// films of "The Loft Trilogy" (900) and one of "The Harbour Saga" (901).
fn match_all(scratch: &Scratch) {
    let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
    let collection = |tmdb, name: &str| {
        Some(CollectionRecord {
            tmdb,
            name: name.into(),
            poster: None,
            backdrop: None,
        })
    };
    for t in lib.groups_to_match(NOW, "en-US", 20).expect("groups") {
        let (tmdb, date, collection) = match t.name.as_str() {
            "Lantern Bay" => (51, "2012-05-01", None),
            "Loft" => (52, "2008-03-01", collection(900, "The Loft Trilogy")),
            "Loft Returns" => (53, "2011-03-01", collection(900, "The Loft Trilogy")),
            "Harbour Dawn" => (54, "2015-08-01", collection(901, "The Harbour Saga")),
            "Paper Boat" => (55, "2009-01-01", None),
            other => panic!("not one of the films: {other}"),
        };
        let rec = TitleRecord {
            tmdb,
            imdb: None,
            title: t.name.clone(),
            original_title: None,
            year: date.get(..4).and_then(|y| y.parse().ok()),
            date: Some(date.into()),
            overview: None,
            runtime: Some(100),
            genres: vec!["Drama".into()],
            certification: None,
            poster: None,
            backdrop: None,
            logo: None,
            cast: Vec::new(),
            directors: Vec::new(),
            writers: Vec::new(),
            collection,
        };
        let title = lib
            .put_title(TitleKind::Film, &rec, "en-US", NOW)
            .expect("title");
        lib.set_matched(t.id, title, NOW).expect("matched");
    }
}

fn details(i: &Item) -> &Details {
    i.details.as_deref().expect("details")
}

impl Rig {
    fn details_of(&mut self, item: ItemId) -> Result<Item, LibraryError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Details { id, item })
            .expect("asked");
        self.wait("details", |n| match n {
            LibraryNote::Event(LibraryEvent::Details { id: i, details, .. }, _) if *i == id => {
                Some(details.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

#[test]
fn a_film_s_versions_and_its_collection_in_the_rows_lists_and_details() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut r = Rig::start(config(&scratch, &films()));
    r.scanned();
    match_all(&scratch);
    let file_at = |path: &str| {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        lib.file_at(Path::new(path))
            .ok()
            .flatten()
            .expect("the file")
    };
    let plain = file_at("/media/videos/Lantern Bay (2012).mkv");
    let extended = file_at("/media/videos/Lantern Bay (2012) - Extended.mkv");
    let loft = conv::collection_item_id(900);

    // the list by title: each film once, the collection at its own name, the lone film of
    // its collection as itself
    let list = r.all(Kind::Films, Sort::Title).expect("a list");
    assert_eq!(
        titles(&list.items),
        [
            "Harbour Dawn",
            "Lantern Bay",
            "Paper Boat",
            "The Loft Trilogy"
        ]
    );
    let bay = &list.items[1];
    assert_eq!(
        bay.id,
        conv::item_id(plain),
        "never played: the first in order"
    );
    let labels: Vec<&str> = bay.versions().iter().map(|v| v.label.as_str()).collect();
    assert_eq!(labels, ["Lantern Bay (2012)", "Extended"]);
    assert_eq!(bay.versions()[1].edition.as_deref(), Some("Extended"));
    let entry = &list.items[3];
    assert_eq!(entry.id, loft);
    let c = entry.collection().expect("a collection's entry");
    assert_eq!((c.tmdb_id, c.films, c.members.len()), (900, 2, 0));
    assert_eq!(details(entry).genres, ["Drama"]);
    assert!(list.items[0].collection().is_none());
    assert_eq!(details(&list.items[0]).in_collection, None);

    // the extended version played: it stands for the film, the plain one keeps its own state
    {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        lib.save_progress(extended, 600_000, Some(7_800_000), NOW)
            .expect("saved");
    }
    let (recent, files) = r.row(Row::RecentlyAdded, Kind::Films);
    let recent = recent.expect("a row");
    assert_eq!(titles(&recent).len(), 4, "{:?}", titles(&recent));
    let bay = recent
        .iter()
        .find(|i| titles(std::slice::from_ref(i)) == ["Lantern Bay"])
        .expect("the film");
    assert_eq!(bay.id, conv::item_id(extended));
    assert_eq!(bay.state.resume, Some(Duration::from_secs(600)));
    assert_eq!(bay.versions()[0].state.resume, None);
    assert_eq!(bay.versions()[1].runtime, Some(Duration::from_secs(7_800)));
    assert!(
        files.iter().all(|(i, _)| *i != loft),
        "an entry has no file"
    );
    // the plain one played through the worker: it stands for the film now, every row of
    // films said changed
    r.host.save(Save {
        path: PathBuf::from("/media/videos/Lantern Bay (2012).mkv"),
        item: Some(conv::item_id(plain)),
        recording: Recording::Resume(Duration::from_secs(60)),
        duration: Some(Duration::from_secs(6000)),
        first: true,
    });
    let told = r.item_told(conv::item_id(plain));
    assert_eq!(told.versions().len(), 2);
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Films }));
    let (recent, _) = r.row(Row::RecentlyAdded, Kind::Films);
    assert!(
        recent
            .expect("a row")
            .iter()
            .any(|i| i.id == conv::item_id(plain))
    );
    // played again: the extended one
    {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        lib.save_progress(extended, 600_000, Some(7_800_000), NOW + 10)
            .expect("saved");
    }
    // the films in progress: the film, not a collection
    let (resume, _) = r.row(Row::Resume, Kind::Films);
    assert_eq!(titles(&resume.expect("a row")), ["Lantern Bay"]);
    let (cont, _) = r.row(Row::Continue, Kind::Films);
    assert_eq!(cont.expect("a row")[0].id, conv::item_id(extended));

    // the collection's films in release order, each naming its entry
    let entry = r.details_of(loft).expect("the collection");
    let members = &entry.collection().expect("a collection").members;
    assert_eq!(titles(members), ["Loft", "Loft Returns"]);
    assert!(
        members
            .iter()
            .all(|m| details(m).in_collection == Some(loft))
    );
    // a version's details: the film with its versions
    let v = r.details_of(conv::item_id(plain)).expect("the version");
    assert_eq!(v.versions().len(), 2);
    // the entry plays its first film not watched; its marks are its films'
    let (path, playing) = r.resolve_item(loft).expect("a film");
    assert_eq!(path, Path::new("/media/videos/Loft (2008).mkv"));
    assert_eq!(titles(&[playing]), ["Loft"]);
    assert_eq!(
        r.refused(LibraryRequest::SetWatched {
            item: loft,
            watched: true
        }),
        LibraryError::NoSuchItem
    );
    assert_eq!(
        r.refused(LibraryRequest::Remove { item: loft }),
        LibraryError::NoSuchItem
    );
    // a collection not shown has no entry
    assert_eq!(
        r.details_of(conv::collection_item_id(901)),
        Err(LibraryError::NoSuchItem)
    );

    // a search finds the collection in its films' place, once
    let id = r.id();
    r.host
        .ask(LibraryRequest::Search {
            id,
            query: SearchQuery::from("loft"),
        })
        .expect("asked");
    let found = r.wait("a search", |n| match n {
        LibraryNote::Event(
            LibraryEvent::Search {
                id: i,
                results: Ok(found),
            },
            _,
        ) if *i == id && found.tmdb != TmdbSearch::Pending => Some(found.clone()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let local: Vec<ItemId> = found
        .entries
        .iter()
        .filter_map(|e| match e {
            SearchEntry::Local(i) => Some(i.id),
            SearchEntry::Remote(_) => None,
        })
        .collect();
    assert_eq!(local, [loft]);
}

/// A stand-in probe: the files it was asked for, each answered by `answer`.
fn stand_in(
    answer: fn(&Path) -> Result<tern_media::probe::FileFacts, tern_media::probe::ProbeFailure>,
) -> (super::probe::ProbeFn, Arc<Mutex<Vec<PathBuf>>>) {
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let a = asked.clone();
    let probe: super::probe::ProbeFn = Arc::new(move |p: &Path| {
        a.lock().expect("asked").push(p.to_path_buf());
        answer(p)
    });
    (probe, asked)
}

/// A file's facts with its length only.
fn lasting(seconds: i64) -> tern_media::probe::FileFacts {
    tern_media::probe::FileFacts {
        media: tern_media::backend::MediaInfo {
            duration_us: seconds * 1_000_000,
            ..Default::default()
        },
        ..Default::default()
    }
}

const PLAIN: &str = "/media/videos/Lantern Bay (2012).mkv";
const EXTENDED: &str = "/media/videos/Lantern Bay (2012) - Extended.mkv";

/// The plain version lasts 100 minutes, the extended one 125.
fn lengths(p: &Path) -> Result<tern_media::probe::FileFacts, tern_media::probe::ProbeFailure> {
    Ok(lasting(if p == Path::new(EXTENDED) {
        125 * 60
    } else {
        100 * 60
    }))
}

/// The films of [`films`] scanned and matched, the store open for the test.
fn scanned_and_matched(scratch: &Scratch) -> tern_library::store::Library {
    let mut r = Rig::start(config(scratch, &films()));
    r.scanned();
    drop(r);
    match_all(scratch);
    tern_library::store::Library::open(&scratch.db()).expect("the store")
}

/// The lengths kept for Lantern Bay's versions, in their order.
fn kept_lengths(lib: &mut tern_library::store::Library) -> Vec<Option<i64>> {
    let plain = lib
        .file_at(Path::new(PLAIN))
        .ok()
        .flatten()
        .expect("the file");
    let item = lib.item(plain).expect("item").expect("there").0;
    lib.with_versions(vec![item]).expect("versions")[0]
        .versions
        .iter()
        .map(|v| v.runtime_ms)
        .collect()
}

/// The versions' lengths, read by the probe one file at a time: only the versions of a film
/// with two (Lantern Bay's; not a film alone), none while told to step back, the rest once
/// it may go on, each file once.
#[test]
fn the_versions_lengths_are_read_once_each_stepping_back_when_told() {
    use super::fetcher::{FetchShared, StepBack};
    use super::runtimes::{Runtimes, Step};
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut lib = scanned_and_matched(&scratch);
    let shared = Arc::new(FetchShared::default());
    let back = StepBack::new(shared.clone(), 0, None);
    // a file starts as the second version is read, its probe still under way
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let (a, sh) = (asked.clone(), shared.clone());
    let held = Duration::from_millis(600);
    let probe: super::probe::ProbeFn = Arc::new(move |p: &Path| {
        a.lock().expect("asked").push(p.to_path_buf());
        if p == Path::new(PLAIN) {
            sh.playing(true);
            std::thread::sleep(held);
        }
        lengths(p)
    });
    let notify: Notify = Arc::new(|_| {});
    let prober = super::probe::Prober::start(probe, notify, Duration::from_secs(2)).expect("up");
    let mut rt = Runtimes::new(prober.asker(), Duration::from_secs(2));
    let calls = || asked.lock().expect("asked").len();

    // a file plays (or a round waits): nothing read
    shared.playing(true);
    let step = rt.step(&mut lib, &back);
    assert_eq!(
        step,
        Step {
            kept: 0,
            failed: 0,
            stepped_back: true
        }
    );
    assert_eq!(calls(), 0);
    // one read (the file the store had first), then a file starts: the probe under way isn't
    // waited for
    shared.playing(false);
    let t0 = Instant::now();
    let step = rt.step(&mut lib, &back);
    let took = t0.elapsed();
    eprintln!("versions' lengths: stepped back in {took:?}, a probe of {held:?} under way");
    assert_eq!((step.kept, step.stepped_back), (1, true));
    assert!(took < held, "{took:?}");
    assert_eq!(kept_lengths(&mut lib), [None, Some(7_500_000)]);
    // the rest once it stops: the probe's answer, kept meanwhile
    std::thread::sleep(held);
    shared.playing(false);
    let step = rt.step(&mut lib, &back);
    assert_eq!((step.kept, step.stepped_back), (1, false));
    assert_eq!(kept_lengths(&mut lib), [Some(6_000_000), Some(7_500_000)]);
    // each once, Lantern Bay's only
    assert_eq!(
        *asked.lock().expect("asked"),
        [PathBuf::from(EXTENDED), PathBuf::from(PLAIN)]
    );
    assert_eq!(rt.step(&mut lib, &back), Step::default());
    assert_eq!(calls(), 2);
}

/// A file that isn't media is kept as read with no length; one that can't be read is left
/// for this run; a probe that times out ends the step (not a step back: the next round);
/// a build without the probe asks nothing more.
#[test]
fn the_versions_lengths_survive_what_the_probe_can_t_read() {
    use super::fetcher::{FetchShared, StepBack};
    use super::runtimes::{Runtimes, Step};
    use tern_media::probe::ProbeFailure;
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut lib = scanned_and_matched(&scratch);
    let notify: Notify = Arc::new(|_| {});
    let back = StepBack::new(Arc::new(FetchShared::default()), 0, None);

    let (probe, asked) = stand_in(|p| {
        if p == Path::new(PLAIN) {
            Err(ProbeFailure::NotMedia)
        } else {
            Err(ProbeFailure::Unreadable)
        }
    });
    let prober =
        super::probe::Prober::start(probe, notify.clone(), Duration::from_secs(2)).expect("up");
    let mut rt = Runtimes::new(prober.asker(), Duration::from_secs(2));
    assert_eq!(
        rt.step(&mut lib, &back),
        Step {
            kept: 1,
            failed: 1,
            stepped_back: false
        }
    );
    assert_eq!(kept_lengths(&mut lib), [None, None]);
    // neither asked again in this run: the plain one is read, the other failed
    assert_eq!(rt.step(&mut lib, &back), Step::default());
    assert_eq!(asked.lock().expect("asked").len(), 2);
    drop(prober);

    // a probe that doesn't answer in time: the step ends at it
    let (probe, asked) = stand_in(|p| {
        if p == Path::new(EXTENDED) {
            std::thread::sleep(Duration::from_millis(600));
        }
        lengths(p)
    });
    let prober =
        super::probe::Prober::start(probe, notify.clone(), Duration::from_millis(200)).expect("up");
    let mut rt = Runtimes::new(prober.asker(), Duration::from_millis(200));
    assert_eq!(
        rt.step(&mut lib, &back),
        Step {
            kept: 0,
            failed: 1,
            stepped_back: false
        }
    );
    assert_eq!(*asked.lock().expect("asked"), [PathBuf::from(EXTENDED)]);
    drop(prober);

    // no probe in this build
    let (probe, asked) = stand_in(|_| Err(ProbeFailure::NoProbe));
    let prober = super::probe::Prober::start(probe, notify, Duration::from_secs(2)).expect("up");
    let mut rt = Runtimes::new(prober.asker(), Duration::from_secs(2));
    assert_eq!(rt.step(&mut lib, &back), Step::default());
    assert_eq!(rt.step(&mut lib, &back), Step::default());
    assert_eq!(asked.lock().expect("asked").len(), 1);
}

/// Through the TMDB thread: after a round, the versions' lengths are read, never while a
/// file plays, and come with the film's versions (its details, its rows).
#[test]
fn a_round_reads_the_versions_lengths_once_no_file_plays() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = films();
    let (probe, asked) = stand_in(lengths);
    let mut cfg = config(&scratch, &fs);
    let tmdb: Arc<Mutex<Vec<String>>> = Arc::default();
    let t = tmdb.clone();
    cfg.transport = Arc::new(move || {
        Some(Box::new(super::tmdb::FakeTmdb(t.clone()))
            as Box<dyn tern_library::tmdb::http::Transport>)
    });
    cfg.probe = probe;
    let mut r = Rig::start(cfg);
    r.scanned();
    match_all(&scratch);
    let plain = {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        // nothing for the round to ask TMDB (the backdrops at the settings' size, the
        // collection's details there): it ends at once, though a file plays
        let size = tern_library::tmdb::api::backdrop(tern_core::prefs::BackdropSize::default());
        lib.use_backdrop_size(size, NOW).expect("the size");
        lib.collection_failed(900, "en-US", NOW).expect("kept");
        lib.file_at(Path::new(PLAIN))
            .ok()
            .flatten()
            .expect("the file")
    };
    // a file plays as the key comes: the round runs, then nothing is read
    r.host.playing(true);
    r.host.set_prefs(super::tmdb::prefs());
    r.wait("the round's end", |n| match n {
        LibraryNote::Event(LibraryEvent::Matching { .. }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert!(!r.comes(Duration::from_millis(300), |_| false));
    assert!(asked.lock().expect("asked").is_empty());
    // it stops: both read without another round, the films said changed
    r.host.playing(false);
    let end = std::time::Instant::now() + Duration::from_secs(30);
    let versions = loop {
        let item = r.details_of(conv::item_id(plain)).expect("details");
        let v: Vec<Option<Duration>> = item.versions().iter().map(|v| v.runtime).collect();
        if v.iter().all(Option::is_some) || std::time::Instant::now() > end {
            break v;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(
        versions,
        [
            Some(Duration::from_secs(100 * 60)),
            Some(Duration::from_secs(125 * 60))
        ]
    );
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Films }));
    assert_eq!(asked.lock().expect("asked").len(), 2);
    assert!(
        tmdb.lock().expect("asked").is_empty(),
        "the round asked TMDB nothing"
    );
}

/// Subtitles are looked for online by what the library matched a file to, by its name before.
#[test]
fn a_film_s_title_for_a_search_of_subtitles() {
    use tern_library::subtitles::api::Title;
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = films();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let film = Path::new("/media/videos/Paper Boat (2009).mkv");
    let db = scratch.db();
    assert_eq!(
        crate::subtitles::title_of(Some(&db), film),
        Title::FilmNamed {
            title: "Paper Boat".into(),
            year: Some(2009)
        }
    );
    match_all(&scratch);
    assert_eq!(
        crate::subtitles::title_of(Some(&db), film),
        Title::Film { tmdb: 55 }
    );
}
