// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's threads with a scratch store and a file system in memory: the places found,
//! scans at start, on request, daily and after a place was offline, a scan stepping back
//! while a file plays, the rows and lists answered, the user's marks and the records of a
//! file played, and the answers without a store.

use super::*;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use tern_api::library::{
    Kind, LibraryEvent, List, MarksLost, NotYet, PlaceSetting, QueryId, Recording, Row, ScanCounts,
    ShowEpisodes, ShowId, Sort, StoreHealth, StoreRepair, Title, Window,
};
use tern_core::browse::{self, Entry, ListError, ListErrorKind, Listed, Listing, Place, RootKind};
use tern_library::scan::Stat;

/// A file system in memory: files by absolute path, folders that fail to list (for a number
/// of tries, or always), and how often each was listed; a folder whose listing waits at a
/// gate; and the media sources' list (none: [`SOURCES`]).
#[derive(Default)]
pub(crate) struct Disk {
    files: BTreeMap<PathBuf, Stat>,
    offline: BTreeMap<PathBuf, u32>,
    lists: BTreeMap<PathBuf, u32>,
    gate: Option<Gate>,
    sources: Option<Vec<&'static str>>,
}

/// The media sources the tests' list names unless a test says otherwise.
const SOURCES: [&str; 4] = ["films", "tv", "tv2", "gone"];

/// A folder whose listing waits until the test opens the gate (a scan held inside a place).
#[derive(Clone)]
pub(crate) struct Gate {
    dir: PathBuf,
    /// (a listing is at the gate, the gate is open)
    state: Arc<(Mutex<(bool, bool)>, Condvar)>,
}

impl Gate {
    fn new(dir: &str) -> Gate {
        Gate {
            dir: PathBuf::from(dir),
            state: Arc::default(),
        }
    }

    fn hold(&self) {
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().expect("the gate");
        st.0 = true;
        cv.notify_all();
        while !st.1 {
            st = cv.wait(st).expect("the gate");
        }
    }

    /// Waits (10 s at most) for a listing to reach the gate.
    fn reached(&self) {
        let (lock, cv) = &*self.state;
        let st = lock.lock().expect("the gate");
        let (st, _) = cv
            .wait_timeout_while(st, Duration::from_secs(10), |s| !s.0)
            .expect("the gate");
        assert!(st.0, "the scan reached the gate");
    }

    fn open(&self) {
        let (lock, cv) = &*self.state;
        lock.lock().expect("the gate").1 = true;
        cv.notify_all();
    }
}

#[derive(Clone, Default)]
pub(crate) struct Fs(Arc<Mutex<Disk>>);

impl Fs {
    pub(crate) fn with(files: &[(&str, u64)]) -> Fs {
        let fs = Fs::default();
        for (p, size) in files {
            fs.add(p, *size);
        }
        fs
    }

    pub(crate) fn add(&self, path: &str, size: u64) {
        self.lock().files.insert(
            PathBuf::from(path),
            Stat {
                size,
                mtime_ns: 1_000_000_000,
            },
        );
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Disk> {
        self.0.lock().expect("the fake disk")
    }

    fn rename(&self, from: &str, to: &str) {
        let mut disk = self.lock();
        if let Some(st) = disk.files.remove(Path::new(from)) {
            disk.files.insert(PathBuf::from(to), st);
        }
    }

    fn listed(&self, dir: &str) -> u32 {
        self.lock().lists.get(Path::new(dir)).copied().unwrap_or(0)
    }
}

impl Source for Fs {
    fn list(&mut self, dir: &Path) -> Listing {
        let gate = self.lock().gate.clone().filter(|g| g.dir == dir);
        if let Some(g) = gate {
            g.hold();
        }
        let mut disk = self.lock();
        *disk.lists.entry(dir.to_path_buf()).or_default() += 1;
        if let Some(left) = disk.offline.get_mut(dir)
            && *left > 0
        {
            *left -= 1;
            return Err(ListError {
                place: Place::Share,
                kind: ListErrorKind::Unreachable {
                    errno: libc::EHOSTDOWN,
                },
            });
        }
        let mut names: BTreeMap<OsString, bool> = BTreeMap::new();
        for f in disk.files.keys() {
            if let Ok(rest) = f.strip_prefix(dir) {
                let mut parts = rest.components();
                if let Some(first) = parts.next() {
                    names.insert(first.as_os_str().to_owned(), parts.next().is_some());
                }
            }
        }
        let entries = names.into_iter().map(|(n, d)| Entry::new(n, d)).collect();
        Ok(Listed {
            entries: browse::arrange(entries),
            truncated: false,
            partial: false,
        })
    }

    fn stat(&mut self, file: &Path) -> io::Result<Stat> {
        self.lock()
            .files
            .get(file)
            .copied()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

/// A scratch folder for the store, removed on drop: one of its own for each (the line it is
/// made on names it, with a count, as two test files can share a line number).
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(line: u32) -> Scratch {
        static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tern-host-library-{}-{line}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Scratch(dir)
    }

    pub(crate) fn db(&self) -> PathBuf {
        self.0.join("deep").join("library.sqlite")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// SQLite isn't on every host the tests run on: such a test is skipped there.
pub(crate) fn no_sqlite() -> bool {
    if tern_library::sqlite::available() {
        return false;
    }
    eprintln!("SQLite isn't linked on this machine: test skipped");
    true
}

const VIDEOS: &str = "/media/videos";
const SHARES: &str = "/media/network";

fn roots() -> Vec<Root> {
    vec![
        Root {
            kind: RootKind::Videos,
            path: PathBuf::from(VIDEOS),
        },
        Root {
            kind: RootKind::Shares,
            path: PathBuf::from(SHARES),
        },
    ]
}

/// The program's library over `fs`, the store in `scratch`, with the shell's rig's roots.
/// A scratch file written (a test's own, beside what the code under test writes).
pub(crate) fn put(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("a scratch file");
}

/// The store in `scratch` over a connection of the test's own, beside the library's: for what
/// the store itself can't be told to do (a statement that fails).
fn beside(scratch: &Scratch) -> tern_library::sqlite::Connection {
    let c = tern_library::sqlite::Connection::open_writable(&scratch.db()).expect("the store");
    c.set_busy_timeout(5_000).expect("a timeout");
    c
}

pub(crate) fn config_for_shell(scratch: &Scratch, fs: &Fs) -> LibraryConfig {
    let mut cfg = config(scratch, fs);
    cfg.roots = vec![Root {
        kind: RootKind::Videos,
        path: PathBuf::from(VIDEOS),
    }];
    cfg
}

pub(crate) fn config(scratch: &Scratch, fs: &Fs) -> LibraryConfig {
    let fs = fs.clone();
    let named = fs.clone();
    LibraryConfig {
        path: scratch.db(),
        roots: roots(),
        sources: Arc::new(move || {
            let names = named.lock().sources.clone();
            Ok(names
                .unwrap_or_else(|| SOURCES.to_vec())
                .into_iter()
                .map(|n| Path::new(SHARES).join(n))
                .collect())
        }),
        source: Arc::new(move || Box::new(fs.clone()) as Box<dyn Source + Send>),
        wall: Arc::new(|| 1_800_000_000),
        daily: Duration::from_secs(3600),
        retry: vec![Duration::from_millis(40), Duration::from_millis(80)],
        // a share not up is said offline at once, unless a test waits for it
        shares_at_start: Duration::ZERO,
        shares_at_start_retry: Duration::from_millis(20),
        fetch_retry: vec![Duration::from_millis(40), Duration::from_millis(80)],
        match_log_every: Duration::ZERO,
        keep_missing: KEEP_MISSING,
        progress_every: Duration::ZERO,
        pictures: scratch.0.join("pictures"),
        introdb: scratch.0.join("introdb/segments.csv.gz"),
        // no network and no decoder unless a test gives them
        transport: Arc::new(|| None),
        decoder: Arc::new(|| Box::new(tern_library::pictures::NoDecoder)),
        // no FFmpeg here: a test gives its own probe
        probe: Arc::new(|_| Err(tern_media::probe::ProbeFailure::NoProbe)),
        probe_within: Duration::from_secs(2),
        warm_settle: Duration::from_millis(20),
        available: Arc::new(|| Some(1 << 30)),
        search_wait: Duration::from_millis(30),
        search_retry: Duration::from_millis(200),
        // none there: Explore's country is the language's, else the US
        zone: region::ZoneFiles {
            link: scratch.0.join("no-localtime"),
            zoneinfo: scratch.0.join("no-zoneinfo"),
            table: scratch.0.join("no-zoneinfo/zone1970.tab"),
        },
        // the box's: an instance only a test sets up, on 127.0.0.1
        arr: crate::library::arr::box_arr(),
        // no catch-up unless a test asks for it; the rest short
        arr_timing: crate::library::told::ArrTiming {
            catch_up: None,
            titles: Duration::from_secs(3600),
            debounce: Duration::from_millis(20),
            retry: vec![Duration::from_millis(40), Duration::from_millis(80)],
            failed: vec![Duration::from_millis(60)],
            arrival_wait: Duration::from_secs(3600),
            settle: crate::library::arrivals::TEST_SETTLE,
        },
        // on 127.0.0.1, a port of the system's; loopback taken as private
        hook: crate::library::hook::HookConfig {
            listen: vec![std::net::SocketAddr::from(([127, 0, 0, 1], 0))],
            state: scratch.0.join("arr-hooks.conf"),
            hostname: Arc::new(|| "tern-box".into()),
            private: |ip| ip.is_loopback() || tern_library::arr::hook::private(ip),
            per_request: Duration::from_millis(400),
        },
    }
}

/// A row's answer, and the files of its items (for the loop).
type RowAnswer = (
    Result<Vec<tern_api::library::Item>, LibraryError>,
    Vec<(ItemId, PathBuf)>,
);

/// The library's threads, and what they told the loop.
struct Rig {
    host: LibraryHost,
    news: Receiver<LibraryNote>,
    heard: Vec<LibraryNote>,
    ids: u64,
}

impl Rig {
    fn start(cfg: LibraryConfig) -> Rig {
        let (tx, news) = mpsc::channel();
        let tx = Mutex::new(tx);
        let notify: Notify = Arc::new(move |n| {
            if let Ok(t) = tx.lock() {
                let _ = t.send(n);
            }
        });
        Rig {
            host: LibraryHost::start(cfg, notify).expect("the library's threads"),
            news,
            heard: Vec::new(),
            ids: 0,
        }
    }

    /// Waits (10 s at most) for a note `pick` takes; the notes before it are kept.
    fn wait<T>(&mut self, why: &str, pick: impl Fn(&LibraryNote) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let n = self
                .news
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("timed out waiting for {why}: {:?}", self.heard));
            let got = pick(&n);
            self.heard.push(n);
            if let Some(t) = got {
                return t;
            }
        }
    }

    /// Whether a note `pick` takes comes within `within`.
    fn comes(&mut self, within: Duration, pick: impl Fn(&LibraryNote) -> bool) -> bool {
        let end = Instant::now() + within;
        while let Ok(n) = self
            .news
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            let hit = pick(&n);
            self.heard.push(n);
            if hit {
                return true;
            }
        }
        false
    }

    fn scanned(&mut self) -> ScanCounts {
        self.wait("a scan's end", |n| match n {
            LibraryNote::Event(LibraryEvent::Scanned { counts }, _) => Some(*counts),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn id(&mut self) -> QueryId {
        self.ids += 1;
        QueryId(self.ids)
    }

    fn row(&mut self, row: Row, kind: Kind) -> RowAnswer {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Row {
                id,
                row,
                kind,
                limit: 50,
            })
            .expect("asked");
        self.wait("a row", |n| match n {
            LibraryNote::Event(LibraryEvent::Row { id: i, items, .. }, files) if *i == id => {
                Some((items.clone(), files.clone()))
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn all(&mut self, kind: Kind, sort: Sort) -> Result<List, LibraryError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::All { id, kind, sort })
            .expect("asked");
        self.wait("a list", |n| match n {
            LibraryNote::Event(LibraryEvent::All { id: i, list, .. }, _) if *i == id => {
                Some(list.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn resolve(&mut self, item: ItemId) -> Result<(PathBuf, Option<Duration>), LibraryError> {
        self.resolve_item(item)
            .map(|(path, item)| (path, item.state.resume))
    }

    /// The file a `Play` of `item` opens, and the item that plays.
    fn resolve_item(
        &mut self,
        item: ItemId,
    ) -> Result<(PathBuf, tern_api::library::Item), LibraryError> {
        let session = SessionId(7);
        self.host
            .ask(LibraryRequest::Play { session, item })
            .expect("asked");
        self.wait("a look-up", |n| match n {
            LibraryNote::Resolved { item: i, found, .. } if *i == item => Some(found.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn item_told(&mut self, item: ItemId) -> tern_api::library::Item {
        self.wait("an item", |n| match n {
            LibraryNote::Event(LibraryEvent::Item { item: i }, _) if i.id == item => {
                Some(i.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

fn titles(items: &[tern_api::library::Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| match &i.title {
            Title::Film { title, .. } => title.clone(),
            Title::Episode {
                show,
                season,
                episodes,
                ..
            } => format!("{show} {season:?} {episodes:?}"),
            Title::Show {
                name,
                episodes,
                seasons,
            } => format!("{name} ({episodes} in {seasons})"),
            Title::Unknown { name } => name.clone(),
        })
        .collect()
}

fn library() -> Fs {
    Fs::with(&[
        (
            "/media/videos/Ten Lanterns (1999)/Ten Lanterns (1999).mkv",
            4_000_000_000,
        ),
        ("/media/videos/Paper Boat (2009).mkv", 3_000_000_000),
        (
            "/media/network/tv/Harbour Lights/Season 01/Harbour Lights - S01E01.mkv",
            900_000_000,
        ),
        (
            "/media/network/tv/Harbour Lights/Season 01/Harbour Lights - S01E02.mkv",
            900_000_000,
        ),
    ])
}

/// The places: the videos, each drive, and each share the sources' list names (a folder
/// there it doesn't name, a source removed whose mount lingers, isn't one; nor is a source
/// named whose folder isn't there yet).
#[test]
fn the_places_are_the_videos_and_each_share_and_drive() {
    let fs = Fs::with(&[
        ("/media/videos/a.mkv", 1),
        ("/media/network/films/b.mkv", 1),
        ("/media/network/removed/f.mkv", 1),
        ("/media/network/tv/c/d.mkv", 1),
        ("/media/usb/stick/e.mkv", 1),
    ]);
    let mut roots = roots();
    roots.push(Root {
        kind: RootKind::Usb,
        path: PathBuf::from("/media/usb"),
    });
    let mut src: Box<dyn Source + Send> = Box::new(fs.clone());
    let sources = [
        "/media/network/films",
        "/media/network/new",
        "/media/network/tv",
    ]
    .map(PathBuf::from);
    let found = scanner::places(src.as_mut(), &roots, &sources);
    assert_eq!(
        found,
        [
            "/media/videos",
            "/media/network/films",
            "/media/network/tv",
            "/media/usb/stick"
        ]
        .map(PathBuf::from)
    );
    // the shares' folder listed, each share not touched
    assert_eq!(fs.listed(SHARES), 1);
    assert_eq!(fs.listed("/media/network/films"), 0);
}

#[test]
fn a_scan_at_start_fills_the_rows_and_lists_by_kind() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    let counts = r.scanned();
    assert_eq!(
        (counts.places, counts.places_done, counts.offline),
        (2, 2, 0)
    );
    assert_eq!((counts.files, counts.new), (4, 4));
    assert!(scratch.db().is_file(), "the store's folder made");
    // the rows said changed
    assert!(r.comes(Duration::from_secs(5), |n| matches!(
        n,
        LibraryNote::Event(LibraryEvent::ListChanged { kind: Kind::Shows }, _)
    )));
    let (films, files) = r.row(Row::RecentlyAdded, Kind::Films);
    let films = films.expect("a row");
    assert_eq!(films.len(), 2);
    // the files come with the row for the loop, never in the items
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|(_, p)| p.starts_with(VIDEOS)));
    let (shows, _) = r.row(Row::RecentlyAdded, Kind::Shows);
    assert_eq!(
        titles(&shows.expect("a row")).len(),
        1,
        "the two episodes' show once"
    );
    let (resume, _) = r.row(Row::Resume, Kind::Films);
    assert_eq!(resume, Ok(vec![]));
    // no ratings fetched yet (no MDBList key): the year's best and the order by rating wait
    // for them (once some came: below)
    let (top, _) = r.row(Row::TopOfYear, Kind::Films);
    assert_eq!(top, Err(LibraryError::NotYet(NotYet::Ratings)));
    let (cont, _) = r.row(Row::Continue, Kind::Shows);
    assert_eq!(cont, Ok(vec![]), "nothing played yet");
    let by_title = r.all(Kind::Films, Sort::Title).expect("a list");
    assert_eq!(titles(&by_title.items), ["Paper Boat", "Ten Lanterns"]);
    assert!(!by_title.truncated);
    let by_year = r.all(Kind::Films, Sort::Year).expect("a list");
    assert_eq!(by_year.items[0].year, Some(2009), "newest first");
    assert_eq!(
        r.all(Kind::Films, Sort::Rating),
        Err(LibraryError::NotYet(NotYet::Ratings))
    );
    assert!(r.all(Kind::Films, Sort::Runtime).is_ok());
    // the shows grouped: one item each
    let shows = r.all(Kind::Shows, Sort::Title).expect("a list");
    assert_eq!(titles(&shows.items), ["Harbour Lights (2 in 1)"]);
    // the places and what each holds, found by the majority
    let id = r.id();
    r.host.ask(LibraryRequest::Places { id }).expect("asked");
    let places = r.wait("the places", |n| match n {
        LibraryNote::Event(LibraryEvent::Places { places, .. }, _) => Some(places.clone()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let places = places.expect("places");
    let holds: Vec<_> = places.iter().map(|p| (p.root.clone(), p.holds)).collect();
    assert_eq!(
        holds,
        [
            (PathBuf::from("/media/network/tv"), Some(Kind::Shows)),
            (PathBuf::from(VIDEOS), Some(Kind::Films)),
        ]
    );
    // a place said outright, and a scan follows (the loop asks it)
    let tv = places[0].id;
    r.host
        .ask(LibraryRequest::SetPlace {
            place: tv,
            setting: PlaceSetting::Films,
        })
        .expect("asked");
    let told = r.wait("the place", |n| match n {
        LibraryNote::Event(LibraryEvent::Place { place }, _) => Some(place.clone()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(told.setting, PlaceSetting::Films);
}

/// The rig's clock (`config`) is 2027-01-15: the year's best are those out from 2026-01-15.
#[test]
fn the_year_s_best_and_the_order_by_rating_once_ratings_came() {
    if no_sqlite() {
        return;
    }
    use tern_library::store::meta::{TitleKind, TitleRecord};
    use tern_library::store::ratings::{RatingsRecord, ScoreRecord};
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    // matched and rated as a TMDB and an MDBList round leave them (made-up dates and scores),
    // through a connection of the test's own
    {
        let mut lib = tern_library::store::Library::open(&scratch.db()).expect("the store");
        assert_eq!(lib.ratings_kept(TitleKind::Film), Ok(false));
        let now = 1_800_000_000;
        for t in lib.groups_to_match(now, "en-US", 10).expect("groups") {
            let (kind, tmdb, date, score) = match t.name.as_str() {
                "Paper Boat" => (TitleKind::Film, 41, "2026-06-01", 72),
                // the best, but out before the 12 months
                "Ten Lanterns" => (TitleKind::Film, 42, "2026-01-14", 90),
                "Harbour Lights" => (TitleKind::Show, 43, "2026-09-09", 80),
                _ => continue,
            };
            let rec = TitleRecord {
                tmdb,
                imdb: None,
                title: t.name.clone(),
                original_title: None,
                year: Some(2026),
                date: Some(date.into()),
                overview: None,
                runtime: None,
                genres: Vec::new(),
                certification: None,
                poster: None,
                backdrop: None,
                logo: None,
                cast: Vec::new(),
                directors: Vec::new(),
                writers: Vec::new(),
                collection: None,
            };
            let title = lib.put_title(kind, &rec, "en-US", now).expect("title");
            lib.set_matched(t.id, title, now).expect("matched");
            let rated = RatingsRecord {
                imdb: Some(ScoreRecord {
                    value: score,
                    votes: Some(500),
                }),
                ..RatingsRecord::default()
            };
            lib.put_ratings(kind, tmdb, &rated, now).expect("ratings");
        }
    }
    let (top, files) = r.row(Row::TopOfYear, Kind::Films);
    let top = top.expect("a row");
    assert_eq!(titles(&top), ["Paper Boat"]);
    assert_eq!(files.len(), 1, "its file goes with it, for the loop");
    let (shows, _) = r.row(Row::TopOfYear, Kind::Shows);
    assert_eq!(titles(&shows.expect("a row")), ["Harbour Lights (2 in 1)"]);
    // all time (by IMDb's, the setting's default): Ten Lanterns too, the better
    let (all, files) = r.row(Row::TopRated(Window::AllTime), Kind::Films);
    assert_eq!(titles(&all.expect("a row")), ["Ten Lanterns", "Paper Boat"]);
    assert_eq!(files.len(), 2);
    let (shows, _) = r.row(Row::TopRated(Window::Year), Kind::Shows);
    assert_eq!(titles(&shows.expect("a row")), ["Harbour Lights (2 in 1)"]);
    let by_rating = r.all(Kind::Films, Sort::Rating).expect("a list");
    assert_eq!(titles(&by_rating.items), ["Ten Lanterns", "Paper Boat"]);
    let shows = r.all(Kind::Shows, Sort::Rating).expect("a list");
    assert_eq!(titles(&shows.items), ["Harbour Lights (2 in 1)"]);
}

#[test]
fn marks_records_and_plays_of_items() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let (films, files) = r.row(Row::RecentlyAdded, Kind::Films);
    let films = films.expect("a row");
    let lanterns = films
        .iter()
        .find(|i| matches!(&i.title, Title::Film { title, .. } if title == "Ten Lanterns"))
        .expect("the film")
        .id;
    let path = files
        .iter()
        .find(|(i, _)| *i == lanterns)
        .map(|(_, p)| p.clone())
        .expect("its file");
    assert_eq!(r.resolve(lanterns), Ok((path.clone(), None)));
    assert_eq!(r.resolve(ItemId(999)), Err(LibraryError::NoSuchItem));
    assert_eq!(r.resolve(ItemId(0)), Err(LibraryError::NoSuchItem));

    // a record of the file played as the item: its resume point, and the resume row
    r.host.save(Save {
        path: path.clone(),
        item: Some(lanterns),
        recording: Recording::Resume(Duration::from_secs(600)),
        duration: Some(Duration::from_secs(5400)),
        first: true,
    });
    let item = r.item_told(lanterns);
    assert_eq!(item.state.resume, Some(Duration::from_secs(600)));
    assert_eq!(item.state.duration, Some(Duration::from_secs(5400)));
    assert!(r.comes(Duration::from_secs(5), |n| matches!(
        n,
        LibraryNote::Event(
            LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: Kind::Films
            },
            _
        )
    )));
    let (resume, _) = r.row(Row::Resume, Kind::Films);
    assert_eq!(resume.expect("a row")[0].id, lanterns);
    assert_eq!(
        r.resolve(lanterns),
        Ok((path.clone(), Some(Duration::from_secs(600))))
    );

    // a stop in the first minute: no resume point
    r.host.save(Save {
        path: path.clone(),
        item: None,
        recording: Recording::NoResume,
        duration: None,
        first: false,
    });
    assert_eq!(r.item_told(lanterns).state.resume, None);

    // the user's marks
    r.host
        .ask(LibraryRequest::SetWatched {
            item: lanterns,
            watched: true,
        })
        .expect("asked");
    assert!(r.item_told(lanterns).state.watched);
    r.host
        .ask(LibraryRequest::SetWatched {
            item: lanterns,
            watched: false,
        })
        .expect("asked");
    assert!(!r.item_told(lanterns).state.watched);
    r.host.save(Save {
        path: path.clone(),
        item: None,
        recording: Recording::Resume(Duration::from_secs(900)),
        duration: None,
        first: false,
    });
    assert_eq!(
        r.item_told(lanterns).state.resume,
        Some(Duration::from_secs(900))
    );
    r.host
        .ask(LibraryRequest::ClearResume { item: lanterns })
        .expect("asked");
    assert_eq!(r.item_told(lanterns).state.resume, None);
    r.host
        .ask(LibraryRequest::ClearResume { item: ItemId(999) })
        .expect("asked");
    let refused = r.wait("a refusal", |n| match n {
        LibraryNote::Event(LibraryEvent::Refused { refusal, .. }, _) => Some(*refusal),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(refused, LibraryError::NoSuchItem);

    // played to its end: watched
    r.host.save(Save {
        path: path.clone(),
        item: Some(lanterns),
        recording: Recording::Watched,
        duration: Some(Duration::from_secs(5400)),
        first: true,
    });
    let item = r.item_told(lanterns);
    assert!(item.state.watched);
    assert_eq!(item.state.resume, None);
    // watched again, stopped part of the way: a resume point, no longer watched, in the row
    r.host.save(Save {
        path: path.clone(),
        item: Some(lanterns),
        recording: Recording::Resume(Duration::from_secs(1200)),
        duration: Some(Duration::from_secs(5400)),
        first: false,
    });
    let item = r.item_told(lanterns);
    assert_eq!(
        (item.state.watched, item.state.resume),
        (false, Some(Duration::from_secs(1200)))
    );
    assert!(r.comes(Duration::from_secs(5), |n| matches!(
        n,
        LibraryNote::Event(
            LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: Kind::Films
            },
            _
        )
    )));
    assert_eq!(
        r.resolve(lanterns),
        Ok((path.clone(), Some(Duration::from_secs(1200))))
    );

    // a file moved since the last scan and played from the browser: its own row, moved
    let boat = films
        .iter()
        .find(|i| matches!(&i.title, Title::Film { title, .. } if title == "Paper Boat"))
        .expect("the film")
        .id;
    fs.rename(
        "/media/videos/Paper Boat (2009).mkv",
        "/media/videos/Paper Boat (2009)/Paper Boat (2009).mkv",
    );
    r.host.save(Save {
        path: PathBuf::from("/media/videos/Paper Boat (2009)/Paper Boat (2009).mkv"),
        item: None,
        recording: Recording::Resume(Duration::from_secs(700)),
        duration: None,
        first: true,
    });
    let moved = r.item_told(boat);
    assert_eq!(moved.state.resume, Some(Duration::from_secs(700)));
    assert_eq!(
        r.resolve(boat),
        Ok((
            PathBuf::from("/media/videos/Paper Boat (2009)/Paper Boat (2009).mkv"),
            Some(Duration::from_secs(700))
        ))
    );

    // a file played from the browser before a scan found it: added to its place
    fs.add("/media/videos/Orbit Station (2019).mkv", 2_000_000_000);
    r.host.save(Save {
        path: PathBuf::from("/media/videos/Orbit Station (2019).mkv"),
        item: None,
        recording: Recording::Resume(Duration::from_secs(300)),
        duration: None,
        first: true,
    });
    let added = r.wait("the new item", |n| match n {
        LibraryNote::Event(LibraryEvent::Item { item }, _) if item.id != lanterns => {
            Some(item.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(titles(std::slice::from_ref(&added)), ["Orbit Station"]);
    assert_eq!(added.state.resume, Some(Duration::from_secs(300)));
    // one in no place: not kept
    r.host.save(Save {
        path: PathBuf::from("/elsewhere/x.mkv"),
        item: None,
        recording: Recording::Resume(Duration::from_secs(300)),
        duration: None,
        first: true,
    });
    assert!(!r.comes(Duration::from_millis(200), |n| matches!(
        n,
        LibraryNote::Event(LibraryEvent::Item { .. }, _)
    )));
}

#[test]
fn an_offline_place_is_tried_again_each_wait_longer() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    fs.lock()
        .offline
        .insert(PathBuf::from("/media/network/tv"), 2);
    let started = Instant::now();
    let mut r = Rig::start(config(&scratch, &fs));
    let first = r.scanned();
    assert_eq!((first.places, first.offline, first.new), (2, 1, 2));
    // 40 ms, then 80 ms on: the third try lists it
    let second = r.scanned();
    assert_eq!((second.places, second.offline), (1, 1));
    let third = r.scanned();
    assert_eq!((third.places, third.offline, third.new), (1, 0, 2));
    assert!(started.elapsed() >= Duration::from_millis(120));
    assert_eq!(fs.listed("/media/network/tv"), 3);
    // the other place isn't scanned again meanwhile (daily)
    assert_eq!(fs.listed(VIDEOS), 1);
}

/// At the start (a boot: the shares come up about a minute after the program), a share that
/// can't be listed yet is looked at again soon, quietly (no round said), and is neither
/// counted nor said offline; once it lists it is scanned. What the store knew of it stays:
/// nothing is marked missing for it.
#[test]
fn a_share_not_up_at_the_start_is_waited_for_and_nothing_goes_missing() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    const TV: &str = "/media/network/tv";
    // a run with the share up: its two episodes known
    {
        let mut r = Rig::start(config(&scratch, &fs));
        assert_eq!(r.scanned().new, 4);
    }
    // the next start: the share isn't up for its first three looks
    fs.lock().offline.insert(PathBuf::from(TV), 3);
    let mut cfg = config(&scratch, &fs);
    cfg.shares_at_start = Duration::from_secs(30);
    let started = Instant::now();
    let mut r = Rig::start(cfg);
    let first = r.scanned();
    assert_eq!(
        (first.places, first.offline, first.missing),
        (2, 0, 0),
        "not offline, nothing missing"
    );
    assert!(r.host.offline_places().is_empty());
    assert_eq!(
        r.all(Kind::Shows, Sort::Title).expect("shows").items.len(),
        1,
        "its show still there"
    );
    // looked at every 20 ms without a round, scanned once it lists
    let up = r.scanned();
    assert_eq!(
        (up.places, up.offline, up.new, up.missing),
        (1, 0, 0, 0),
        "the share's scan, nothing new or missing"
    );
    assert!(started.elapsed() >= Duration::from_millis(40));
    assert!(fs.listed(TV) >= 4, "three failed looks, then its scan");
    assert!(
        !r.heard[..r.heard.len() - 1].iter().any(|n| matches!(
            n,
            LibraryNote::Event(LibraryEvent::Scanned { counts }, _) if counts.places == 1
                && counts.offline > 0
        )),
        "no round said it offline"
    );
    assert!(r.host.offline_places().is_empty());
    assert_eq!(fs.listed(VIDEOS), 2, "the other place not scanned again");
}

/// Past the start's wait a share that still can't be listed is offline, as at any time.
#[test]
fn past_the_start_s_wait_a_share_not_up_is_offline() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    fs.lock()
        .offline
        .insert(PathBuf::from("/media/network/tv"), 1000);
    let mut cfg = config(&scratch, &fs);
    cfg.shares_at_start = Duration::from_millis(150);
    let started = Instant::now();
    let mut r = Rig::start(cfg);
    let first = r.scanned();
    assert_eq!((first.places, first.offline), (2, 0));
    let later = r.scanned();
    assert_eq!((later.places, later.offline), (1, 1));
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert_eq!(
        r.host.offline_places(),
        [PathBuf::from("/media/network/tv")]
    );
}

/// At the start a media source whose folder isn't there yet (its automount not set up yet)
/// is looked for again soon, and scanned once it is there, without a `Scan`.
#[test]
fn a_source_s_folder_that_comes_at_the_start_is_scanned() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Paper Boat (2009).mkv", 3_000_000_000)]);
    let mut cfg = config(&scratch, &fs);
    cfg.shares_at_start = Duration::from_secs(30);
    let mut r = Rig::start(cfg);
    let first = r.scanned();
    assert_eq!((first.places, first.new), (1, 1));
    fs.add(
        "/media/network/tv/Harbour Lights/Season 01/Harbour Lights - S01E01.mkv",
        900_000_000,
    );
    let came = r.scanned();
    assert_eq!((came.places, came.new, came.offline), (1, 1, 0));
}

#[test]
fn a_scan_waits_while_a_file_plays_and_is_asked_again_daily() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut cfg = config(&scratch, &fs);
    cfg.daily = Duration::from_millis(300);
    let mut r = Rig::start(cfg);
    r.scanned();
    // a file plays: a scan asked waits for it
    r.host.playing(true);
    r.host.scan();
    assert!(!r.comes(Duration::from_millis(400), |n| matches!(
        n,
        LibraryNote::Event(LibraryEvent::Scanned { .. }, _)
    )));
    r.host.playing(false);
    let counts = r.scanned();
    assert_eq!(counts.places, 2, "every place, at a Scan");
    // and, a day on, again without being asked
    let at = Instant::now();
    // (each place a day after its own last scan)
    let again = r.scanned();
    assert!(again.places >= 1);
    assert!(at.elapsed() >= Duration::from_millis(100));
}

#[test]
fn without_a_store_every_request_is_answered_no_library() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    std::fs::create_dir_all(&scratch.0).expect("scratch");
    // the store's folder is a file: it can't be made
    std::fs::write(scratch.0.join("deep"), "").expect("a file");
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    let (row, _) = r.row(Row::Resume, Kind::Films);
    assert_eq!(row, Err(LibraryError::NoLibrary));
    assert_eq!(r.resolve(ItemId(1)), Err(LibraryError::NoLibrary));
    // and no scan
    assert!(!r.comes(Duration::from_millis(200), |n| matches!(
        n,
        LibraryNote::Event(LibraryEvent::Scanning { .. }, _)
    )));
    assert_eq!(fs.listed(VIDEOS), 0);
}

impl Rig {
    /// The notes `pick` takes among those that came until the worker answered a row.
    fn until_a_row(&mut self, pick: impl Fn(&LibraryEvent) -> bool) -> Vec<LibraryEvent> {
        let _ = self.row(Row::Resume, Kind::Films);
        self.heard
            .iter()
            .filter_map(|n| match n {
                LibraryNote::Event(e, _) if pick(e) => Some(e.clone()),
                _ => None,
            })
            .collect()
    }
}

/// The store checked while it is open; its repair asked, done by the next start before any
/// thread opens it, and said by that start only.
#[test]
fn the_store_is_checked_and_repaired_by_the_next_start() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let sound = LibraryEvent::StoreChecked {
        health: StoreHealth::Sound,
    };
    let repaired = |e: &LibraryEvent| matches!(e, LibraryEvent::StoreRepaired { .. });
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let films = r.all(Kind::Films, Sort::Title);
    r.host.ask(LibraryRequest::CheckStore).expect("asked");
    assert!(r.told(&sound));
    // the marker can't be written: refused, nothing under way
    let marker = scratch.db().with_file_name("library.sqlite.repair");
    std::fs::create_dir(&marker).expect("a folder in its place");
    assert!(matches!(
        r.refused(LibraryRequest::RepairStore),
        LibraryError::Store { .. }
    ));
    std::fs::remove_dir(&marker).expect("removed");
    r.host.ask(LibraryRequest::RepairStore).expect("asked");
    assert!(r.told(&LibraryEvent::StoreRepairing));
    assert_eq!(r.until_a_row(repaired), []);
    drop(r);
    assert!(marker.exists());

    let mut r = Rig::start(config(&scratch, &fs));
    let told = LibraryEvent::StoreRepaired {
        repair: Some(StoreRepair::default()),
    };
    assert_eq!(r.until_a_row(repaired), [told]);
    assert_eq!(r.all(Kind::Films, Sort::Title), films);
    assert!(!marker.exists());
    drop(r);
    let mut r = Rig::start(config(&scratch, &fs));
    assert_eq!(r.until_a_row(repaired), [], "said once");
}

/// A store that can't be opened: damaged, so checked and repaired all the same (a new one,
/// everything lost); a newer program's isn't, and has no repair.
#[test]
fn a_store_that_doesn_t_open_is_said_damaged_and_starts_anew() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    std::fs::create_dir_all(scratch.0.join("deep")).expect("scratch");
    put(&scratch.db(), &[0x5a; 8192]);
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.ask(LibraryRequest::CheckStore).expect("asked");
    assert!(r.told(&LibraryEvent::StoreChecked {
        health: StoreHealth::Damaged { marks: false },
    }));
    r.host.ask(LibraryRequest::RepairStore).expect("asked");
    assert!(r.told(&LibraryEvent::StoreRepairing));
    drop(r);
    let mut r = Rig::start(config(&scratch, &fs));
    assert!(r.told(&LibraryEvent::StoreRepaired {
        repair: Some(StoreRepair {
            refetched: 0,
            marks_lost: MarksLost::Anew,
        }),
    }));
    // the scan fills it again (its own thread: it may have ended before the repair was told)
    let ended = |n: &LibraryNote| matches!(n, LibraryNote::Event(LibraryEvent::Scanned { .. }, _));
    if !r.heard.iter().any(ended) {
        r.scanned();
    }
    let films = r.all(Kind::Films, Sort::Title).expect("a list");
    assert!(!films.items.is_empty());
    beside(&scratch)
        .execute_batch("PRAGMA user_version = 99")
        .expect("a newer one");
    drop(r);
    let mut r = Rig::start(config(&scratch, &fs));
    for request in [LibraryRequest::CheckStore, LibraryRequest::RepairStore] {
        assert_eq!(r.refused(request), LibraryError::NoLibrary);
    }
    // asked all the same (by hand): it can't be done, and the file is left
    tern_library::store::repair::ask(&scratch.db()).expect("asked");
    drop(r);
    let mut r = Rig::start(config(&scratch, &fs));
    assert!(r.told(&LibraryEvent::StoreRepaired { repair: None }));
}

#[test]
fn the_files_missing_for_30_days_go_after_a_round() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let clock = Arc::new(Mutex::new(1_800_000_000_i64));
    let mut cfg = config(&scratch, &fs);
    let c = clock.clone();
    cfg.wall = Arc::new(move || *c.lock().expect("clock"));
    let mut r = Rig::start(cfg);
    r.scanned();
    const BOAT: &str = "/media/videos/Paper Boat (2009).mkv";
    let gone = || {
        fs.lock().files.remove(Path::new(BOAT));
    };
    let rescan = |r: &mut Rig| {
        r.host.scan();
        r.scanned()
    };
    gone();
    assert_eq!(rescan(&mut r).missing, 1);
    assert_eq!(
        r.all(Kind::Films, Sort::Title).expect("a list").items.len(),
        1
    );
    // back within 30 days: the same file (not new)
    *clock.lock().expect("clock") += 29 * 24 * 3600;
    fs.add(BOAT, 3_000_000_000);
    assert_eq!(rescan(&mut r).new, 0);
    // missing for longer: dropped after the round, and new when it comes back
    gone();
    rescan(&mut r);
    *clock.lock().expect("clock") += 31 * 24 * 3600;
    rescan(&mut r);
    fs.add(BOAT, 3_000_000_000);
    assert_eq!(rescan(&mut r).new, 1);
}

/// A share that holds a `stat` in the kernel (a dead server): the fake's `stat` waits while
/// `held`, saying it began.
struct Stuck {
    fs: Fs,
    held: Arc<std::sync::atomic::AtomicBool>,
    entered: Arc<std::sync::atomic::AtomicBool>,
}

impl Source for Stuck {
    fn list(&mut self, dir: &Path) -> Listing {
        self.fs.list(dir)
    }

    fn stat(&mut self, file: &Path) -> io::Result<Stat> {
        use std::sync::atomic::Ordering;
        if self.held.load(Ordering::SeqCst) {
            self.entered.store(true, Ordering::SeqCst);
        }
        while self.held.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.fs.stat(file)
    }
}

/// The program's end doesn't wait long for a worker a share holds: it is left (and ends once
/// the share lets go).
#[test]
fn the_end_leaves_a_worker_a_share_holds() {
    use std::sync::atomic::{AtomicBool, Ordering};
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let held = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicBool::new(false));
    let mut cfg = config(&scratch, &fs);
    let (f, h, e) = (fs.clone(), held.clone(), entered.clone());
    cfg.source = Arc::new(move || {
        Box::new(Stuck {
            fs: f.clone(),
            held: h.clone(),
            entered: e.clone(),
        }) as Box<dyn Source + Send>
    });
    let mut r = Rig::start(cfg);
    r.scanned();
    // a file played from the browser that no scan found: the worker's `stat` hangs
    fs.add("/media/videos/Orbit Station (2019).mkv", 2_000_000_000);
    held.store(true, Ordering::SeqCst);
    r.host.save(Save {
        path: PathBuf::from("/media/videos/Orbit Station (2019).mkv"),
        item: None,
        recording: Recording::Resume(Duration::from_secs(300)),
        duration: None,
        first: true,
    });
    let end = Instant::now() + Duration::from_secs(10);
    while !entered.load(Ordering::SeqCst) {
        assert!(Instant::now() < end, "the worker never asked");
        std::thread::sleep(Duration::from_millis(5));
    }
    let Rig { host, .. } = r;
    let t = Instant::now();
    drop(host);
    assert!(
        t.elapsed() < WORKER_PATIENCE + Duration::from_secs(2),
        "{:?}",
        t.elapsed()
    );
    // the share lets go: the thread left ends on its own
    held.store(false, Ordering::SeqCst);
}

impl Rig {
    /// The refusal of `request`, if the worker refuses it.
    fn refused(&mut self, request: LibraryRequest) -> LibraryError {
        self.host.ask(request.clone()).expect("asked");
        self.wait("a refusal", |n| match n {
            LibraryNote::Event(
                LibraryEvent::Refused {
                    request: q,
                    refusal,
                },
                _,
            ) if *q == request => Some(*refusal),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    /// Whether `e` was told (among the notes heard or within 5 s).
    fn told(&mut self, e: &LibraryEvent) -> bool {
        let hit = |n: &LibraryNote| matches!(n, LibraryNote::Event(x, _) if x == e);
        self.heard.iter().any(hit) || self.comes(Duration::from_secs(5), hit)
    }
}

/// An item taken out of the library: its file's rows dropped (the file itself never
/// touched), the rows and list of its kind said changed; a show's every episode at once; an
/// item not there refused; a later scan finds the files again, as new.
#[test]
fn an_item_removed_leaves_the_library_not_the_disk() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let films = r.all(Kind::Films, Sort::Title).expect("films").items;
    let boat = films
        .iter()
        .find(|i| matches!(&i.title, Title::Film { title, .. } if title == "Paper Boat"))
        .expect("the film")
        .id;
    r.heard.clear();
    r.host
        .ask(LibraryRequest::Remove { item: boat })
        .expect("asked");
    for row in Row::ALL {
        let e = LibraryEvent::RowChanged {
            row,
            kind: Kind::Films,
        };
        assert!(r.told(&e), "{row:?}");
    }
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Films }));
    let films = r.all(Kind::Films, Sort::Title).expect("films").items;
    assert_eq!(titles(&films), ["Ten Lanterns"]);
    assert_eq!(r.resolve(boat), Err(LibraryError::NoSuchItem));
    // gone already, or never there
    for item in [boat, ItemId(9999)] {
        assert_eq!(
            r.refused(LibraryRequest::Remove { item }),
            LibraryError::NoSuchItem
        );
    }
    // a show: all its episodes
    let show = r.all(Kind::Shows, Sort::Title).expect("shows").items[0].clone();
    let sid = show.show.expect("a show");
    r.heard.clear();
    r.host
        .ask(LibraryRequest::Remove { item: show.id })
        .expect("asked");
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Shows }));
    assert!(
        r.all(Kind::Shows, Sort::Title)
            .expect("shows")
            .items
            .is_empty()
    );
    assert_eq!(r.show(sid), Err(LibraryError::NoSuchItem));
    // the files are where they were: the next scan adds them again
    assert_eq!(fs.lock().files.len(), 4);
    r.heard.clear();
    r.host.scan();
    assert_eq!(r.scanned().new, 3);
    let films = r.all(Kind::Films, Sort::Title).expect("films").items;
    assert_eq!(titles(&films), ["Paper Boat", "Ten Lanterns"]);
}

/// A media source removed: its place's titles go at once (the other places' stay), every
/// kind's rows and lists said changed; its files are never touched; its place no longer
/// counted offline. Another place's root that only starts with the same letters stays.
#[test]
fn a_source_removed_takes_its_place_s_titles_out_at_once() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    fs.add("/media/network/tv2/Paper Boat (2009).mkv", 1_000);
    fs.lock()
        .offline
        .insert(PathBuf::from("/media/network/gone"), 1000);
    fs.add("/media/network/gone/Old (1990).mkv", 1_000);
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    assert_eq!(
        r.host.offline_places(),
        [PathBuf::from("/media/network/gone")]
    );
    assert_eq!(
        r.all(Kind::Shows, Sort::Title).expect("shows").items.len(),
        1
    );
    r.heard.clear();
    r.host
        .forget_place(PathBuf::from("/media/network/tv"), false)
        .expect("asked");
    for kind in [Kind::Films, Kind::Shows] {
        assert!(r.told(&LibraryEvent::ListChanged { kind }), "{kind:?}");
        assert!(r.told(&LibraryEvent::RowChanged {
            row: Row::RecentlyAdded,
            kind
        }));
    }
    assert!(
        r.all(Kind::Shows, Sort::Title)
            .expect("shows")
            .items
            .is_empty()
    );
    let films = r.all(Kind::Films, Sort::Title).expect("films").items;
    assert_eq!(titles(&films), ["Paper Boat", "Paper Boat", "Ten Lanterns"]);
    // nothing on the disk touched
    assert_eq!(fs.lock().files.len(), 6);
    r.host
        .forget_place(PathBuf::from("/media/network/gone"), false)
        .expect("asked");
    assert!(r.host.offline_places().is_empty());
}

/// A media source removed while its place is scanned: the scan stops at its next folder and
/// writes nothing of it; the round goes on with the other places; the place, gone from the
/// list, isn't scanned again (its mount still there); added again, it is.
#[test]
fn a_source_removed_while_its_place_is_scanned_is_not_scanned_back_in() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = library();
    let gate = Gate::new("/media/network/tv/Harbour Lights");
    fs.lock().gate = Some(gate.clone());
    let mut r = Rig::start(config(&scratch, &fs));
    gate.reached();
    fs.lock().sources = Some(vec!["films"]);
    r.host
        .forget_place(PathBuf::from("/media/network/tv"), false)
        .expect("asked");
    gate.open();
    let counts = r.scanned();
    assert_eq!((counts.places, counts.places_done), (2, 2));
    assert_eq!(counts.new, 2, "the videos' files only");
    let shows = |r: &mut Rig| r.all(Kind::Shows, Sort::Title).expect("shows").items.len();
    assert_eq!(shows(&mut r), 0);
    assert_eq!(
        titles(&r.all(Kind::Films, Sort::Title).expect("films").items),
        ["Paper Boat", "Ten Lanterns"]
    );
    // asked again: the share's folder is still there, but not in the list
    let listed = fs.listed("/media/network/tv");
    r.host.scan();
    assert_eq!(r.scanned().places, 1);
    assert_eq!(fs.listed("/media/network/tv"), listed);
    assert_eq!(shows(&mut r), 0);
    // added again: scanned in again
    fs.lock().sources = None;
    r.host.scan();
    assert_eq!(r.scanned().places, 2);
    assert_eq!(shows(&mut r), 1);
}

/// A show with specials (season 0) and two seasons, for the season requests.
fn seasons() -> Fs {
    let ep = |s: u32, e: u32| {
        format!(
            "/media/network/tv/Harbour Lights/Season {s:02}/Harbour Lights - S{s:02}E{e:02}.mkv"
        )
    };
    let fs = Fs::default();
    for (s, e) in [(0, 1), (1, 1), (1, 2), (2, 1)] {
        fs.add(&ep(s, e), 900_000_000);
    }
    fs
}

/// A season's number, and whether each of its episodes is watched.
type Watched = (Option<u16>, Vec<bool>);

impl Rig {
    /// The show's own item with its seasons.
    fn show(&mut self, show: ShowId) -> Result<Box<ShowEpisodes>, LibraryError> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::Episodes { id, show })
            .expect("asked");
        self.wait("the show's episodes", |n| match n {
            LibraryNote::Event(
                LibraryEvent::Episodes {
                    id: i, episodes, ..
                },
                _,
            ) if *i == id => Some(episodes.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    /// The show's seasons, by number, with whether each episode is watched.
    fn seasons_of(&mut self, show: ShowId) -> Result<Vec<Watched>, LibraryError> {
        Ok(self
            .show(show)?
            .seasons
            .into_iter()
            .map(|s| {
                let watched = s.episodes.iter().map(|e| e.state.watched).collect();
                (s.number, watched)
            })
            .collect())
    }
}

/// A season marked watched, or not, and taken out of the library, each in one go: every
/// episode of it and no other (specials, season 0, as any), the events of a show's marks and
/// removal with the show's episodes said changed; a season with no episode, or of no show,
/// refused; the files never touched, found again by the next scan.
#[test]
fn a_season_is_marked_and_removed_in_one_go() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = seasons();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    let show = r.all(Kind::Shows, Sort::Title).expect("shows").items[0].clone();
    let sid = show.show.expect("a show");
    assert_eq!(
        r.seasons_of(sid),
        Ok(vec![
            (Some(0), vec![false]),
            (Some(1), vec![false, false]),
            (Some(2), vec![false])
        ])
    );
    // a resume point in season 1 goes with the mark
    let id = r.id();
    r.host
        .ask(LibraryRequest::Episodes { id, show: sid })
        .expect("asked");
    let files = r.wait("the show's files", |n| match n {
        LibraryNote::Event(LibraryEvent::Episodes { id: i, .. }, files) if *i == id => {
            Some(files.clone())
        }
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    let (first, path) = files
        .into_iter()
        .find(|(_, p)| p.to_string_lossy().ends_with("S01E01.mkv"))
        .expect("an episode of season 1");
    r.host.save(Save {
        path,
        item: None,
        recording: Recording::Resume(Duration::from_secs(600)),
        duration: None,
        first: false,
    });
    assert!(r.item_told(first).state.resume.is_some());

    r.heard.clear();
    r.host
        .ask(LibraryRequest::SetSeasonWatched {
            show: sid,
            season: Some(1),
            watched: true,
        })
        .expect("asked");
    assert!(r.told(&LibraryEvent::EpisodesChanged { show: sid }));
    let marked: Vec<_> = r
        .heard
        .iter()
        .filter_map(|n| match n {
            LibraryNote::Event(LibraryEvent::Item { item }, _) => Some(item.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
        .collect();
    assert_eq!(marked.len(), 2);
    assert!(
        marked
            .iter()
            .all(|i| i.state.watched && i.state.resume.is_none())
    );
    assert!(r.told(&LibraryEvent::RowChanged {
        row: Row::Resume,
        kind: Kind::Shows
    }));
    assert!(r.heard.iter().any(|n| matches!(
        n,
        LibraryNote::Event(LibraryEvent::ItemChanged { item }, _) if item.id == show.id
    )));
    // the specials, as a season of their own
    r.host
        .ask(LibraryRequest::SetSeasonWatched {
            show: sid,
            season: Some(0),
            watched: true,
        })
        .expect("asked");
    r.wait("the specials marked", |n| match n {
        LibraryNote::Event(LibraryEvent::EpisodesChanged { .. }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(
        r.seasons_of(sid),
        Ok(vec![
            (Some(0), vec![true]),
            (Some(1), vec![true, true]),
            (Some(2), vec![false])
        ])
    );
    r.host
        .ask(LibraryRequest::SetSeasonWatched {
            show: sid,
            season: Some(1),
            watched: false,
        })
        .expect("asked");
    r.wait("season 1 unmarked", |n| match n {
        LibraryNote::Event(LibraryEvent::EpisodesChanged { .. }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(
        r.seasons_of(sid),
        Ok(vec![
            (Some(0), vec![true]),
            (Some(1), vec![false, false]),
            (Some(2), vec![false])
        ])
    );

    // no such season, nor show; no episodes known by date only
    for (show, season) in [(sid, Some(7)), (sid, None), (ShowId(9999), Some(1))] {
        assert_eq!(
            r.refused(LibraryRequest::SetSeasonWatched {
                show,
                season,
                watched: true
            }),
            LibraryError::NoSuchItem
        );
        assert_eq!(
            r.refused(LibraryRequest::RemoveSeason { show, season }),
            LibraryError::NoSuchItem
        );
    }

    // the specials taken out: the rows and the list of shows, and the show's episodes
    r.heard.clear();
    r.host
        .ask(LibraryRequest::RemoveSeason {
            show: sid,
            season: Some(0),
        })
        .expect("asked");
    assert!(r.told(&LibraryEvent::EpisodesChanged { show: sid }));
    for row in Row::ALL {
        let e = LibraryEvent::RowChanged {
            row,
            kind: Kind::Shows,
        };
        assert!(r.told(&e), "{row:?}");
    }
    assert!(r.told(&LibraryEvent::ListChanged { kind: Kind::Shows }));
    assert_eq!(
        r.seasons_of(sid),
        Ok(vec![(Some(1), vec![false, false]), (Some(2), vec![false])])
    );
    assert_eq!(
        r.refused(LibraryRequest::RemoveSeason {
            show: sid,
            season: Some(0)
        }),
        LibraryError::NoSuchItem
    );
    // season 1 too: the show keeps season 2
    r.host
        .ask(LibraryRequest::RemoveSeason {
            show: sid,
            season: Some(1),
        })
        .expect("asked");
    r.wait("season 1 removed", |n| match n {
        LibraryNote::Event(LibraryEvent::EpisodesChanged { .. }, _) => Some(()),
        LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => None,
    });
    assert_eq!(r.seasons_of(sid), Ok(vec![(Some(2), vec![false])]));
    let shows = r.all(Kind::Shows, Sort::Title).expect("shows").items;
    assert!(matches!(&shows[0].title, Title::Show { episodes: 1, .. }));

    // the files are where they were: the next scan adds them again, as new
    assert_eq!(fs.lock().files.len(), 4);
    r.heard.clear();
    r.host.scan();
    assert_eq!(r.scanned().new, 3);
    assert_eq!(
        r.seasons_of(sid),
        Ok(vec![
            (Some(0), vec![false]),
            (Some(1), vec![false, false]),
            (Some(2), vec![false])
        ])
    );
}

/// A season's request is one transaction: a step failing midway leaves every episode as it
/// was (none marked, none removed).
#[test]
fn a_season_is_all_or_nothing() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = seasons();
    let sid = {
        let mut r = Rig::start(config(&scratch, &fs));
        r.scanned();
        r.all(Kind::Shows, Sort::Title).expect("shows").items[0]
            .show
            .expect("a show")
    };
    let mut lib = open(&scratch.db()).expect("the store");
    let group = crate::api::library::group_of(sid).expect("a group");
    let files = lib.files_of_season(group, Some(1)).expect("season 1");
    assert_eq!(files.len(), 2);
    let fail = || {
        tern_library::store::Error::Sqlite(tern_library::sqlite::Error {
            code: 1,
            message: "a step that fails".to_string(),
        })
    };
    // the first episode marked, the second fails: the first isn't marked either
    let done = worker::all_or_none(&mut lib, &files, |lib, f| {
        if f == files[1] {
            return Err(fail());
        }
        lib.set_watched(f, true, 1_800_000_000)
    });
    assert!(done.is_err());
    for f in &files {
        assert!(!lib.state(*f).expect("its state").watched);
    }
    // the first forgotten, the second fails: both still there
    let done = worker::all_or_none(&mut lib, &files, |lib, f| {
        if f == files[1] {
            return Err(fail());
        }
        lib.forget_file(f)
    });
    assert!(done.is_err());
    assert_eq!(
        lib.files_of_season(group, Some(1)).expect("season 1"),
        files
    );
    // and without a failure, all of them
    worker::all_or_none(&mut lib, &files, |lib, f| {
        lib.set_watched(f, true, 1_800_000_000)
    })
    .expect("marked");
    for f in &files {
        assert!(lib.state(*f).expect("its state").watched);
    }
    assert_eq!(
        lib.files_of_season(group, Some(0)).expect("specials").len(),
        1
    );
    assert_eq!(lib.files_of_season(group, None).expect("by date"), []);
}

mod arr;
mod films;
mod hook;
pub(crate) mod marks;
mod search;
mod shows;
mod tmdb;
mod told;

/// A file's information: the item's file probed (the stand-in's facts, as the probe gives
/// them), its size the store's; a show (no one file) is no such item; a file missing now is
/// missing; the second ask the cache's.
#[test]
fn a_file_s_information_comes_from_the_probe() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let film = "/media/videos/Paper Boat (2009)/Paper Boat (2009).mkv";
    let gone = "/media/videos/Ten Lanterns (2012)/Ten Lanterns (2012).mkv";
    let fs = Fs::with(&[
        (film, 4_000),
        (gone, 5_000),
        (
            "/media/videos/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
            9,
        ),
    ]);
    let mut cfg = config(&scratch, &fs);
    let probed = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let p = probed.clone();
    cfg.probe = Arc::new(move |path: &Path| {
        p.lock().expect("probed").push(path.to_path_buf());
        Ok(tern_media::probe::FileFacts {
            media: tern_media::backend::MediaInfo {
                format: "matroska,webm".into(),
                duration_us: 60_000_000,
                ..Default::default()
            },
            ..Default::default()
        })
    });
    let mut r = Rig::start(cfg);
    r.scanned();
    let films = r.all(Kind::Films, Sort::Title).expect("a list").items;
    let item_of = |title: &str| {
        films
            .iter()
            .find(|i| matches!(&i.title, Title::Film { title: t, .. } if t == title))
            .map(|i| i.id)
            .expect("its item")
    };
    let (boat, lanterns) = (item_of("Paper Boat"), item_of("Ten Lanterns"));
    let info = |r: &mut Rig, item: ItemId| {
        let id = r.id();
        r.host
            .ask(LibraryRequest::FileInfo { id, item })
            .expect("asked");
        r.wait("a file's information", |n| match n {
            LibraryNote::Event(LibraryEvent::FileInfo { id: i, info, .. }, _) if *i == id => {
                Some(info.clone())
            }
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    };
    let got = info(&mut r, boat).expect("its information");
    assert_eq!(
        (got.name.as_str(), got.container.as_str(), got.size),
        ("Paper Boat (2009).mkv", "matroska,webm", 4_000)
    );
    assert_eq!(got.duration, Some(Duration::from_secs(60)));
    assert!(info(&mut r, boat).is_ok());
    assert_eq!(
        probed.lock().expect("probed").as_slice(),
        [PathBuf::from(film)],
        "once: the second ask the cache's"
    );
    let shows = r.all(Kind::Shows, Sort::Title).expect("a list").items;
    assert_eq!(info(&mut r, shows[0].id), Err(LibraryError::NoSuchItem));
    assert_eq!(
        info(&mut r, ItemId(u64::MAX)),
        Err(LibraryError::NoSuchItem)
    );
    fs.lock().files.remove(Path::new(gone));
    r.host.scan();
    r.scanned();
    assert_eq!(info(&mut r, lanterns), Err(LibraryError::Missing));
}

/// The library's threads as the program starts them run at their tiers, the thread that
/// starts them (the main loop's in the program) as before.
#[test]
fn the_library_s_threads_run_at_their_tiers() {
    use crate::{nice, threads::probe};
    let scratch = Scratch::new(line!());
    let before = nice::of_this_thread().expect("this thread's");
    let host = LibraryHost::start(config(&scratch, &Fs::default()), Arc::new(|_| {}));
    let host = host.expect("started");
    let ids = probe::ids();
    let mut names: Vec<_> = ids.iter().map(|(n, _)| *n).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "library",
            "library-arr",
            "library-ffprobe",
            "library-pictures",
            "library-probe",
            "library-scan",
            "library-search",
            "library-tmdb",
            "library-told",
            "library-warm",
        ]
    );
    for (name, id) in ids {
        // the told thread and the scanner end at once without a store (no SQLite here)
        let Some(runs_at) = probe::nice_of(id) else {
            continue;
        };
        let tier = nice::tier(name).expect("a tier");
        assert_eq!(runs_at, tier.max(before), "{name}");
    }
    assert_eq!(nice::of_this_thread().expect("this thread's"), before);
    drop(host);
}
