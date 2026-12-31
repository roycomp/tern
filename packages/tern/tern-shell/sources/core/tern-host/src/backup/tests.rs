// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The backups' thread, turned by hand over scratch files: when one is made and when not, which
//! stay, and what a restore does. Through the loop with all of its keepers:
//! `shell/tests/backup.rs`. Every host, password and key here is invented.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU32};

use tern_api::backup::BackupId;
use tern_library::store::State;

use super::*;
use crate::library::tests::{Fs, Scratch, no_sqlite, put};
use crate::sources::SourcesKeeper;
use crate::sources::tests::Files;
use crate::wireguard::tests::{CONFIG, FakeWireGuard};

/// Every line this module said, of all the tests.
pub(crate) static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// In the settings, the sources and WireGuard's config of every test: nothing told or logged may
/// have one.
pub(crate) const PLANTED: [&str; 4] = ["planted-key", "Planted-Pass", "AAAAAAAA", "10.99.0.2"];
pub(crate) const LIST: &str = "[films]\nurl = smb://nas.example/films\nusername = guest\n";
pub(crate) const PASSWORDS: &str = "[films]\npassword = Planted-Pass 42\n";

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;
const ROOT: &str = "/media/videos";
const FILES: [(&str, u64); 4] = [
    ("/media/videos/Films/Ten Lanterns (1999).mkv", 10),
    ("/media/videos/Films/Low Water (2011).mkv", 11),
    ("/media/videos/TV/Harbour/Harbour S01E01.mkv", 12),
    ("/media/videos/holiday clip.mp4", 13),
];

/// What a fake loop holds.
struct Loop {
    settings: Mutex<Store>,
    sources: Mutex<SourcesKeeper>,
    told: Mutex<Vec<BackupEvent>>,
    /// Ends the program at the settings' restore instead of answering it.
    ends: AtomicBool,
    /// The looks asked for that are over.
    looked: AtomicU32,
}

struct Rig {
    keeper: Keeper,
    looped: Arc<Loop>,
    clock: Arc<AtomicI64>,
    vpn: Arc<FakeWireGuard>,
    files: Files,
    scratch: Scratch,
    dir: PathBuf,
}

pub(crate) fn seen(position_ms: i64, watched: bool) -> State {
    State {
        position_ms,
        duration_ms: (position_ms > 0).then_some(5_000_000),
        watched,
        last_played: Some(NOW - 5 * DAY),
        play_count: i64::from(watched),
    }
}

/// The folder of the store in `scratch`, made.
pub(crate) fn folder(scratch: &Scratch) -> PathBuf {
    let db = scratch.db();
    let dir = db.parent().expect("a folder");
    std::fs::create_dir_all(dir).expect("made");
    dir.to_path_buf()
}

/// The marks of the file at `path` in the store at `db`, whatever they were.
pub(crate) fn mark(db: &Path, path: &str, state: &State) {
    let mut lib = Library::open(db).expect("open");
    let file = lib.file_at(Path::new(path)).expect("asked").expect("there");
    let or_null = |v: Option<i64>| v.map_or("NULL".to_string(), |n| n.to_string());
    let c = tern_library::sqlite::Connection::open_writable(db).expect("the store");
    c.set_busy_timeout(5_000).expect("a timeout");
    c.execute_batch(&format!(
        "INSERT OR REPLACE INTO user_state \
         (file, position_ms, duration_ms, watched, last_played, play_count) \
         VALUES ({}, {}, {}, {}, {}, {})",
        file.0,
        state.position_ms,
        or_null(state.duration_ms),
        i64::from(state.watched),
        or_null(state.last_played),
        state.play_count
    ))
    .expect("marked");
}

/// How the backups are set up under `dir`, with the clock `clock`.
pub(crate) fn config(dir: &Path, sources: SourcesConfig, clock: &Arc<AtomicI64>) -> BackupsConfig {
    let clock = clock.clone();
    BackupsConfig {
        dir: dir.join("backups"),
        sources: Some(sources),
        wireguard_conf: dir.join("tern-wireguard.conf"),
        clock_synced: dir.join("synchronized"),
        wall: Arc::new(move || clock.load(Ordering::SeqCst)),
        first_look: Duration::from_millis(20),
        look_every: Duration::from_millis(20),
        try_again: Duration::from_millis(20),
        clock_within: CLOCK_WITHIN,
    }
}

impl Rig {
    /// `line`: of the test, for scratch files of its own.
    fn new(line: u32) -> Option<Rig> {
        if no_sqlite() {
            return None;
        }
        let scratch = Scratch::new(line);
        let (db, dir) = (scratch.db(), folder(&scratch));
        let mut lib = Library::open(&db).expect("open");
        let ctl = AtomicBool::new(false);
        let at = NOW - 6 * DAY;
        tern_library::scan::scan(&mut lib, &mut Fs::with(&FILES), Path::new(ROOT), at, &ctl)
            .expect("a scan");
        drop(lib);
        let (files, sources) = Files::new(line + 100_000, LIST, "/storage/network");
        let own = files.config("/storage/network");
        put(&own.secrets, PASSWORDS.as_bytes());
        put(&dir.join("tern-wireguard.conf"), CONFIG.as_bytes());
        let vpn = Arc::new(FakeWireGuard::default());
        vpn.lock().status.config = WireGuardConfig::Ok;
        vpn.lock().status.enabled = true;
        let mut settings = Store::new();
        settings.set("tmdb.key", "planted-key");
        settings.set("audio.dts", "on");
        let looped = Arc::new(Loop {
            settings: Mutex::new(settings),
            sources: Mutex::new(sources),
            told: Mutex::default(),
            ends: AtomicBool::new(false),
            looked: AtomicU32::new(0),
        });
        let clock = Arc::new(AtomicI64::new(NOW));
        let stop = Arc::new(AtomicBool::new(false));
        let (told, ended) = (looped.clone(), stop.clone());
        let post: Post = Arc::new(move |note| match note {
            BackupNote::Event(e) => told.told.lock().expect("told").push(e),
            BackupNote::Looked => {
                told.looked.fetch_add(1, Ordering::SeqCst);
            }
            BackupNote::Call { call, reply } => {
                let answer = match call {
                    Call::Settings => Reply::Settings(told.settings.lock().expect("set").clone()),
                    Call::RestoreSettings(_) if told.ends.load(Ordering::SeqCst) => {
                        ended.store(true, Ordering::SeqCst);
                        return;
                    }
                    Call::RestoreSettings(s) => {
                        *told.settings.lock().expect("set") = s;
                        Reply::Done(PartDone::AtNextStart)
                    }
                    Call::RestoreSources(s) => {
                        let done = told.sources.lock().expect("sources").restore(&s);
                        Reply::Done(done.map_or(PartDone::Failed, |_| PartDone::Restored))
                    }
                };
                reply.try_send(answer).expect("room for it");
            }
        });
        let now = Instant::now();
        let keeper = Keeper {
            cfg: config(&dir, own, &clock),
            library: Some(Hold::alone(&db, Arc::new(|_| {}))),
            store_open: false,
            wireguard: Some(WireGuardGate::new(Box::new(vpn.clone()))),
            post,
            stop,
            began: now,
            next: now,
            held: None,
            reads: None,
            made: None,
        };
        let mut rig = Rig {
            keeper,
            looped,
            clock,
            vpn,
            files,
            scratch,
            dir: dir.join("backups"),
        };
        rig.mark(0, seen(0, true));
        rig.mark(2, seen(1_234_000, false));
        Some(rig)
    }

    fn lib(&self) -> Library {
        Library::open(&self.scratch.db()).expect("open")
    }

    fn mark(&mut self, file: usize, state: State) {
        mark(&self.scratch.db(), FILES[file].0, &state);
    }

    fn states(&self) -> Vec<State> {
        let mut lib = self.lib();
        FILES
            .iter()
            .map(|(path, _)| {
                let id = lib.file_at(Path::new(path)).expect("asked");
                lib.state(id.expect("there")).expect("read")
            })
            .collect()
    }

    fn at(&self, now: i64) {
        self.clock.store(now, Ordering::SeqCst);
    }

    /// Looks whether one is due; how many more there are named so.
    fn look(&mut self) -> Vec<i64> {
        self.keeper.look();
        self.kept()
    }

    /// The backups there, by when they were made, the oldest first.
    fn kept(&self) -> Vec<i64> {
        let mut at: Vec<i64> = std::fs::read_dir(&self.dir)
            .map(|d| {
                d.filter_map(|e| named(&e.expect("read").file_name().to_string_lossy()))
                    .map(|at| i64::try_from(at).expect("a time"))
                    .collect()
            })
            .unwrap_or_default();
        at.sort_unstable();
        at
    }

    fn told(&self) -> Vec<BackupEvent> {
        std::mem::take(&mut self.looped.told.lock().expect("told"))
    }

    fn list(&mut self) -> Listed {
        self.told();
        self.keeper
            .answer(&BackupRequest::List { id: BackupId(9) }, Instant::now());
        match self.told().pop() {
            Some(BackupEvent::Listed {
                id: BackupId(9),
                backups,
            }) => backups.expect("a list"),
            other => panic!("{other:?}"),
        }
    }

    /// The backups as a UI has them, the newest first.
    fn order(&mut self) -> Vec<i64> {
        let kept = self.list().kept;
        kept.iter().map(|b| b.at.0 as i64).collect()
    }

    fn restore(&mut self, at: i64, parts: &[Part]) -> Result<Restored, BackupError> {
        self.told();
        let request = BackupRequest::Restore {
            id: BackupId(3),
            backup: BackupAt(at as u64),
            parts: parts.to_vec(),
        };
        self.keeper.answer(&request, Instant::now());
        match self.told().pop() {
            Some(BackupEvent::Restored {
                id: BackupId(3),
                done,
            }) => done,
            other => panic!("{other:?}"),
        }
    }

    fn looks(&mut self, at: i64) -> Result<Marks, BackupError> {
        self.told();
        let request = BackupRequest::Look {
            id: BackupId(4),
            backup: BackupAt(at as u64),
        };
        self.keeper.answer(&request, Instant::now());
        match self.told().pop() {
            Some(BackupEvent::Looked {
                id: BackupId(4),
                marks,
            }) => marks,
            other => panic!("{other:?}"),
        }
    }

    /// One asked for at `asked`: its answer, and whether a UI was told that the list changed.
    fn make_at(&mut self, asked: Instant) -> (Result<BackupAt, BackupError>, bool) {
        self.told();
        let request = BackupRequest::Make { id: BackupId(5) };
        self.keeper.answer(&request, asked);
        let mut told = self.told();
        match told.pop() {
            Some(BackupEvent::Made {
                id: BackupId(5),
                made,
            }) => {
                assert!(told.len() < 2 && told.iter().all(|e| *e == BackupEvent::Changed));
                (made, !told.is_empty())
            }
            other => panic!("{other:?}"),
        }
    }

    fn make(&mut self) -> (Result<BackupAt, BackupError>, bool) {
        self.make_at(Instant::now())
    }

    fn file(&self, at: i64) -> PathBuf {
        self.dir.join(file_name(at as u64))
    }
}

/// Nothing said by any test so far, and nothing of `told`, has a secret.
pub(crate) fn no_secret(told: &str) {
    let said = SAID.lock().unwrap_or_else(|p| p.into_inner()).join("\n");
    for secret in PLANTED {
        assert!(!said.contains(secret) && !told.contains(secret), "a secret");
    }
}

#[test]
fn one_a_week_and_the_last_two_stay() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    assert_eq!(r.list(), Listed::default());
    assert_eq!(r.look(), [NOW]);
    assert_eq!(r.told(), [BackupEvent::Changed]);
    let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o7777;
    assert_eq!((mode(&r.dir), mode(&r.file(NOW))), (0o700, 0o600));
    let listed = r.list();
    assert_eq!(listed.held, None);
    assert_eq!(
        listed.kept,
        [Backup {
            at: BackupAt(NOW as u64),
            parts: vec![
                (Part::Watched, PartState::Ready { entries: 2 }),
                (Part::Settings, PartState::Ready { entries: 2 }),
                (Part::Sources, PartState::Ready { entries: 1 }),
                (Part::WireGuard, PartState::Ready { entries: 1 }),
                (Part::Library, PartState::Ready { entries: 0 }),
            ],
        }]
    );
    // not due: a day later, and a minute short of a week
    for later in [DAY, WEEK - 60] {
        r.at(NOW + later);
        assert_eq!(r.look(), [NOW]);
    }
    assert_eq!(r.told(), []);
    // but one the card lost since is none
    let whole = std::fs::read(r.file(NOW)).expect("read");
    put(&r.file(NOW), &[0; 5000]);
    r.keeper.reads = None;
    assert_eq!(r.look(), [NOW, NOW + WEEK - 60]);
    std::fs::remove_file(r.file(NOW + WEEK - 60)).expect("removed");
    put(&r.file(NOW), &whole);
    r.told();
    // what isn't ours stays, what a power cut left of ours goes
    put(&r.dir.join("tern-backup-5.txt.tmp"), b"tern-ba");
    put(&r.dir.join("notes.txt"), b"mine");
    r.at(NOW + WEEK);
    assert_eq!(r.look(), [NOW, NOW + WEEK]);
    assert!(!r.dir.join("tern-backup-5.txt.tmp").exists());
    r.at(NOW + 2 * WEEK + 5);
    assert_eq!(r.look(), [NOW + WEEK, NOW + 2 * WEEK + 5]);
    assert_eq!(r.order(), [NOW + 2 * WEEK + 5, NOW + WEEK]);
    assert!(r.dir.join("notes.txt").exists());
    no_secret(&format!("{listed:?}"));
}

#[test]
fn one_asked_for_is_made_however_old_the_newest_is() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    let ok = |at: i64| (Ok(BackupAt(at as u64)), true);
    r.look();
    // a minute old: both stay
    r.at(NOW + 60);
    assert_eq!(r.make(), ok(NOW + 60));
    assert_eq!(r.kept(), [NOW, NOW + 60]);
    // within the same second it has a name of its own, and the oldest goes
    assert_eq!(r.make(), ok(NOW + 61));
    assert_eq!(r.kept(), [NOW + 60, NOW + 61]);
    assert_eq!(r.order(), [NOW + 61, NOW + 60]);
    let states: Vec<PartState> = r.list().kept[0].parts.iter().map(|p| p.1).collect();
    assert!(!states.contains(&PartState::Damaged) && !states.contains(&PartState::Empty));
    // the weekly one is due a week after the newest, whichever was made how
    r.at(NOW + 61 + WEEK - 1);
    assert_eq!(r.look(), [NOW + 60, NOW + 61]);
    r.at(NOW + 61 + WEEK);
    assert_eq!(r.look(), [NOW + 61, NOW + 61 + WEEK]);
    // and the first one of a box may be one asked for
    for at in r.kept() {
        std::fs::remove_file(r.file(at)).expect("removed");
    }
    assert_eq!(r.make(), ok(NOW + 61 + WEEK));
    assert_eq!(r.look(), [NOW + 61 + WEEK]);
    let said = SAID.lock().unwrap_or_else(|p| p.into_inner()).join("\n");
    assert!(said.contains("backup: asked for, made in "));
    no_secret("");
}

#[test]
fn one_asked_for_and_refused_leaves_the_others_as_they_were() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    r.at(NOW + 60);
    assert!(r.make().0.is_ok());
    let kept = |r: &Rig| {
        let mut files: Vec<(PathBuf, Vec<u8>)> = std::fs::read_dir(&r.dir)
            .expect("the folder")
            .map(|e| e.expect("read").path())
            .map(|p| (p.clone(), std::fs::read(p).expect("read")))
            .collect();
        files.sort();
        files
    };
    let was = kept(&r);
    r.at(NOW + 3 * DAY);
    let hold = |r: &Rig, playing, scanning| {
        let hold = r.keeper.library.as_ref().expect("a library");
        hold.set_busy(playing, scanning);
    };
    for (playing, scanning, why) in [
        (true, false, BackupError::Busy),
        (true, true, BackupError::Busy),
        (false, true, BackupError::Scanning),
    ] {
        hold(&r, playing, scanning);
        assert_eq!(r.make(), (Err(why), false));
    }
    hold(&r, false, false);
    // asked for as the last one was being made
    let before = Instant::now();
    r.keeper.made = Some(before + Duration::from_nanos(1));
    assert_eq!(r.make_at(before), (Err(BackupError::Busy), false));
    // the clock is behind the newest backup
    r.at(NOW - DAY);
    assert_eq!(r.make(), (Err(BackupError::NoClock), false));
    r.at(NOW + 3 * DAY);
    assert_eq!(r.list().held, None);
    // it can't be written: said as the weekly one's is, told once
    let in_the_way = PathBuf::from(format!("{}.tmp", r.file(NOW + 3 * DAY).display()));
    std::fs::create_dir_all(in_the_way.join("deep")).expect("made");
    let failed = Err(BackupError::Held(Held::Failed));
    assert_eq!(r.make(), (failed, true));
    assert_eq!(r.make(), (failed, false));
    assert_eq!(r.list().held, Some(Held::Failed));
    std::fs::remove_dir_all(&in_the_way).expect("removed");
    // the marks lost
    let marked = r.states();
    for i in 0..FILES.len() {
        r.mark(i, State::default());
    }
    let lost = Err(BackupError::Held(Held::NoMarks));
    assert_eq!(r.make(), (lost, true));
    assert_eq!(r.list().held, Some(Held::NoMarks));
    // none is due, so none is held back at the next look
    r.look();
    assert_eq!(r.list().held, None);
    // a scan asked for, not begun yet
    let library = r.keeper.library.as_ref().expect("a library");
    library.restored(true);
    assert_eq!(r.make(), (Err(BackupError::Scanning), false));
    assert!(kept(&r) == was, "nothing written or removed");
    // the database damaged, though that scan never runs
    let sound = std::fs::read(r.scratch.db()).expect("read");
    put(&r.scratch.db(), &[41; 9000]);
    let damaged = Err(BackupError::Held(Held::StoreDamaged));
    assert_eq!(r.make(), (damaged, true));
    put(&r.scratch.db(), &sound);
    // the program ends
    r.keeper.library = Some(Hold::alone(&r.scratch.db(), Arc::new(|_| {})));
    for (i, state) in marked.into_iter().enumerate() {
        r.mark(i, state);
    }
    r.keeper.stop.store(true, Ordering::SeqCst);
    assert_eq!(r.make(), (Err(BackupError::Busy), false));
    r.keeper.stop.store(false, Ordering::SeqCst);
    assert!(kept(&r) == was, "nothing written or removed");
    // no library in this run
    let library = r.keeper.library.take();
    assert_eq!(r.make(), (Err(BackupError::Store), false));
    r.keeper.library = library;
    // and with nothing in its way any more: what was held back is over
    assert_eq!(r.make(), (Ok(BackupAt((NOW + 3 * DAY) as u64)), true));
    assert_eq!(r.list().held, None);
}

#[test]
fn none_while_a_file_plays_or_a_scan_runs() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    for (playing, scanning) in [(true, false), (false, true), (true, true)] {
        let hold = r.keeper.library.as_ref().expect("a library");
        hold.set_busy(playing, scanning);
        assert_eq!(r.keeper.look(), r.keeper.cfg.look_every);
        assert_eq!(r.kept(), [0; 0]);
    }
    r.keeper
        .library
        .as_ref()
        .expect("a library")
        .set_busy(false, false);
    assert_eq!(r.look(), [NOW]);
}

#[test]
fn one_that_can_t_be_written_leaves_the_others_and_is_tried_again() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    r.at(NOW + WEEK);
    r.look();
    r.told();
    r.keeper.cfg.try_again = Duration::from_secs(3600);
    // a folder where the new one is to be written
    let now = NOW + 2 * WEEK;
    r.at(now);
    let in_the_way = PathBuf::from(format!("{}.tmp", r.file(now).display()));
    std::fs::create_dir_all(in_the_way.join("deep")).expect("made");
    assert_eq!(r.keeper.look(), Duration::from_secs(3600));
    assert_eq!(r.kept(), [NOW, NOW + WEEK]);
    assert_eq!(r.told(), [BackupEvent::Changed]);
    // told once, and said in the list
    r.keeper.look();
    assert_eq!(r.told(), []);
    assert_eq!(r.list().held, Some(Held::Failed));
    std::fs::remove_dir_all(&in_the_way).expect("removed");
    assert_eq!(r.look(), [NOW + WEEK, now]);
    assert_eq!(r.list().held, None);
}

#[test]
fn a_library_that_lost_its_marks_doesn_t_take_a_backup_s_place() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    // one never marked has a backup all the same
    let was = r.states();
    r.look();
    for i in 0..FILES.len() {
        r.mark(i, State::default());
    }
    r.at(NOW + WEEK);
    assert_eq!(r.look(), [NOW]);
    assert_eq!(r.list().held, Some(Held::NoMarks));
    let done = r.restore(NOW, &[Part::Watched]).expect("restored");
    assert_eq!(done.parts, [(Part::Watched, PartDone::Restored)]);
    assert_eq!(
        done.marks.map(|m| (m.changed, m.gone, m.since)),
        Some((2, 0, 0))
    );
    assert!(r.states() == was);
    // and the one due is made at once
    assert!(r.keeper.next <= Instant::now());
    assert_eq!(r.look(), [NOW, NOW + WEEK]);
    assert_eq!(r.list().held, None);
}

#[test]
fn a_library_never_marked_is_backed_up_without() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    for i in 0..FILES.len() {
        r.mark(i, State::default());
    }
    assert_eq!(r.look(), [NOW]);
    assert_eq!(r.list().kept[0].parts[0], (Part::Watched, PartState::Empty));
    assert_eq!(r.restore(NOW, &[Part::Watched]), Err(BackupError::NotThere));
    assert_eq!(r.looks(NOW), Err(BackupError::NotThere));
}

#[test]
fn a_damaged_store_is_not_backed_up() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    let mut bytes = std::fs::read(r.scratch.db()).expect("read");
    let from = bytes.len() / 3;
    for (i, b) in bytes[from..].iter_mut().enumerate() {
        *b = (i * 167 + 41) as u8;
    }
    put(&r.scratch.db(), &bytes);
    r.at(NOW + WEEK);
    assert_eq!(r.look(), [NOW]);
    let listed = r.list();
    assert_eq!(listed.held, Some(Held::StoreDamaged));
    // it can still be read, and what isn't in the store restored
    let done = r
        .restore(NOW, &[Part::Watched, Part::WireGuard])
        .expect("done");
    assert_eq!(
        done.parts,
        [
            (Part::Watched, PartDone::Failed),
            (Part::WireGuard, PartDone::Restored)
        ]
    );
    assert_eq!(done.marks, None);
    assert_eq!(r.looks(NOW), Err(BackupError::Store));
}

#[test]
fn a_clock_that_isn_t_set_makes_none_but_not_for_ever() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    // before this program was
    r.at(NOT_BEFORE - 1);
    r.keeper.cfg.clock_within = Duration::ZERO;
    assert_eq!(r.look(), [0; 0]);
    r.keeper.cfg.clock_within = CLOCK_WITHIN;
    // before what the library did last (the plays, five days ago; the scan, six)
    r.at(NOW - 5 * DAY - 3600);
    assert_eq!(r.look(), [0; 0]);
    r.at(NOW - 5 * DAY);
    assert_eq!(r.look(), [NOW - 5 * DAY]);
    // a month back: held until the network is known to have set it, or an hour has gone by
    let back = NOW - 35 * DAY;
    r.at(back);
    assert_eq!(r.look(), [NOW - 5 * DAY]);
    put(&r.keeper.cfg.clock_synced, b"");
    assert_eq!(r.look(), [back, NOW - 5 * DAY]);
    // the one from the time to come is the older of the two, and no other is due
    assert_eq!(r.order(), [back, NOW - 5 * DAY]);
    r.at(back + DAY);
    assert_eq!(r.look(), [back, NOW - 5 * DAY]);
    // the next week's takes its place
    r.at(back + WEEK);
    assert_eq!(r.look(), [back, back + WEEK]);
}

#[test]
fn a_clock_put_right_again_moves_nothing() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    r.keeper.cfg.clock_within = Duration::ZERO;
    let back = NOW - 60 * DAY;
    r.at(back);
    assert_eq!(r.look(), [back, NOW]);
    r.at(NOW + DAY);
    assert_eq!(r.look(), [back, NOW]);
    assert_eq!(r.order(), [NOW, back]);
    r.at(NOW + WEEK);
    assert_eq!(r.look(), [NOW, NOW + WEEK]);
}

#[test]
fn those_copied_in_are_listed_until_the_next_is_made() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    let bytes = std::fs::read(r.file(NOW)).expect("read");
    let old = [NOW - 40 * DAY, NOW - 20 * DAY, NOW - 10 * DAY];
    for at in old {
        put(&r.file(at), &bytes);
    }
    // one with nothing left of it, and one of a newer Tern's
    put(&r.file(NOW - DAY), b"\0\0\0\0\0\0\0\0\0\0\0\0");
    let newer = b"tern-backup 2 9 5 more";
    let sum = tern_library::introdb::gunzip::crc32(0, newer);
    let newer = format!("{} {sum:08x}\n", String::from_utf8_lossy(newer));
    put(&r.file(NOW - 2 * DAY), newer.as_bytes());
    let order = [NOW, NOW - DAY, NOW - 2 * DAY, old[2], old[1], old[0]];
    assert_eq!(r.order(), order);
    for (at, whole) in [(NOW - DAY, false), (NOW - 2 * DAY, false), (old[0], true)] {
        let done = r.restore(at, &[Part::Settings]);
        assert_eq!(done.is_ok(), whole);
        assert!(whole || done == Err(BackupError::NotThere));
    }
    // the newer one is a backup like any; what doesn't read at all is none
    r.at(NOW + WEEK);
    assert_eq!(r.look(), [NOW, NOW + WEEK]);
    r.at(NOW + WEEK + DAY);
    put(&r.file(NOW + WEEK + 60), b"");
    r.at(NOW + 2 * WEEK + DAY);
    assert_eq!(r.look(), [NOW + WEEK, NOW + 2 * WEEK + DAY]);
}

#[test]
fn only_what_is_whole_and_there_is_restored() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    let mut bytes = std::fs::read(r.file(NOW)).expect("read");
    let text = String::from_utf8_lossy(&bytes);
    let at = text.find("audio.dts").expect("a setting");
    bytes[at] ^= 4;
    put(&r.file(NOW), &bytes);
    let states: Vec<PartState> = r.list().kept[0].parts.iter().map(|p| p.1).collect();
    assert_eq!(states[1], PartState::Damaged);
    assert!(states.iter().filter(|s| **s == PartState::Damaged).count() == 1);
    r.mark(0, State::default());
    let was = r.states();
    for (at, parts) in [
        (NOW, vec![Part::Watched, Part::Settings]),
        (NOW, vec![]),
        (NOW - 1, vec![Part::Watched]),
    ] {
        assert_eq!(r.restore(at, &parts), Err(BackupError::NotThere));
        assert!(r.states() == was, "nothing is touched");
    }
    assert!(r.restore(NOW, &[Part::Watched]).is_ok());
}

#[test]
fn a_restore_cut_short_leaves_each_part_whole() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    let was = r.states();
    r.look();
    r.mark(0, State::default());
    r.mark(1, seen(0, true));
    r.looped
        .settings
        .lock()
        .expect("set")
        .set("audio.dts", "off");
    let own = r.files.config("/storage/network");
    put(&own.secrets, b"");
    put(&own.conf, b"");
    r.looped.ends.store(true, Ordering::SeqCst);
    let done = r.restore(NOW, &Part::ALL).expect("said");
    assert_eq!(done.parts[0], (Part::Watched, PartDone::Restored));
    assert!(done.parts[1..].iter().all(|p| p.1 == PartDone::Failed));
    assert!(r.states() == was);
    let settings = r.looped.settings.lock().expect("set").clone();
    assert_eq!(settings.get("audio.dts"), Some("off"));
    assert_eq!(std::fs::read(&own.conf).expect("read"), b"");
    assert_eq!(std::fs::read(&own.secrets).expect("read"), b"");
    assert!(!r.vpn.lock().calls.iter().any(|c| c.starts_with("import")));
}

#[test]
fn what_look_says_is_what_the_restore_does() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    let was = r.states();
    r.mark(0, seen(900_000, false));
    r.mark(1, seen(0, true));
    r.mark(2, State::default());
    let now = r.states();
    let looked = r.looks(NOW).expect("looked");
    assert!(r.states() == now, "looking changes nothing");
    assert_eq!((looked.changed, looked.gone, looked.since), (3, 0, 0));
    let done = r.restore(NOW, &[Part::Watched]).expect("restored");
    assert_eq!(done.marks, Some(looked));
    assert!(r.states() == was);
    assert_eq!(r.looks(NOW).map(|m| m.changed), Ok(0));
}

#[test]
fn wireguard_s_config_comes_back_and_is_never_switched_off() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    r.look();
    r.vpn.lock().status.enabled = false;
    r.at(NOW + WEEK);
    r.look();
    let conf = r.keeper.cfg.wireguard_conf.clone();
    let restore = |r: &mut Rig, at, now_on: Option<bool>, same: bool| {
        put(
            &conf,
            if same {
                CONFIG.as_bytes()
            } else {
                b"[Interface]\n"
            },
        );
        {
            let mut s = r.vpn.lock();
            s.calls.clear();
            s.status.enabled = now_on == Some(true);
            s.status.config = now_on.map_or(WireGuardConfig::None, |_| WireGuardConfig::Ok);
        }
        let done = r.restore(at, &[Part::WireGuard]).expect("restored");
        assert_eq!(done.parts, [(Part::WireGuard, PartDone::Restored)]);
        let s = r.vpn.lock();
        let did: Vec<String> = (s.calls.iter())
            .filter(|c| *c != "status")
            .map(|c| c.split(" (").next().unwrap_or("").to_string())
            .collect();
        (did.join(", "), s.status.enabled)
    };
    let (on, off) = (NOW, NOW + WEEK);
    assert_eq!(restore(&mut r, on, None, false), ("import".into(), true));
    assert_eq!(r.vpn.lock().given, CONFIG.as_bytes());
    assert_eq!(restore(&mut r, on, Some(true), true), (String::new(), true));
    assert_eq!(
        restore(&mut r, on, Some(false), true),
        ("switch true".into(), true)
    );
    // it was off: a config the helper takes is on, and goes off again unless it was on now
    assert_eq!(
        restore(&mut r, off, Some(false), false),
        ("import, switch false".into(), false)
    );
    assert_eq!(
        restore(&mut r, off, Some(true), false),
        ("import".into(), true)
    );
    assert_eq!(
        restore(&mut r, off, Some(true), true),
        (String::new(), true)
    );
    // a helper that fails is said, by what it is and nothing of the config
    r.vpn.lock().fail = Some(tern_api::setup::WireGuardError::Failed);
    let done = r.restore(on, &[Part::WireGuard]).expect("said");
    assert_eq!(done.parts, [(Part::WireGuard, PartDone::Failed)]);
    no_secret(&format!("{done:?}"));
}

#[test]
fn the_library_s_part_puts_back_the_choices_and_the_titles_asked_for() {
    use tern_api::library::Kind;
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    let kind = |r: &Rig| r.lib().places().expect("places")[0].kind;
    let say = |r: &Rig, kind| {
        let mut lib = r.lib();
        let place = lib.places().expect("places")[0].id;
        lib.set_place_kind(place, kind).expect("said");
    };
    let hold = |r: &Rig| r.keeper.library.as_ref().expect("a library").asked.clone();
    say(&r, tern_library::recognise::PlaceKind::Films);
    hold(&r).add(Kind::Films, 11, NOW);
    r.look();
    let ready = r.list().kept[0].parts[4];
    assert_eq!(ready, (Part::Library, PartState::Ready { entries: 2 }));
    let was = r.states();
    say(&r, tern_library::recognise::PlaceKind::Shows);
    // as on another box: the titles asked for are its own
    let told = Arc::new(Mutex::new(0));
    let count = told.clone();
    std::fs::remove_file(r.scratch.db().with_file_name("arr-requested.conf")).expect("removed");
    r.keeper.library = Some(Hold::alone(
        &r.scratch.db(),
        Arc::new(move |_| *count.lock().expect("a count") += 1),
    ));
    hold(&r).add(Kind::Shows, 12, NOW);
    let done = r.restore(NOW, &[Part::Library]).expect("restored");
    assert_eq!(done.parts, [(Part::Library, PartDone::Restored)]);
    assert_eq!(kind(&r), tern_library::recognise::PlaceKind::Films);
    let asked = hold(&r);
    assert!(asked.contains(Kind::Films, 11, NOW) && asked.contains(Kind::Shows, 12, NOW));
    // recognised again as what the folder holds, and the rows said to have changed
    assert!(r.keeper.library.as_ref().is_some_and(Hold::scan_asked));
    assert!(*told.lock().expect("a count") > 0);
    assert!(r.states() == was);
}

#[test]
fn a_box_with_nothing_of_a_part_says_so() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    let own = r.files.config("/storage/network");
    std::fs::remove_file(&own.conf).expect("removed");
    std::fs::remove_file(&own.secrets).expect("removed");
    std::fs::remove_file(&r.keeper.cfg.wireguard_conf).expect("removed");
    *r.looped.settings.lock().expect("set") = Store::new();
    r.look();
    let states: Vec<PartState> = r.list().kept[0].parts.iter().map(|p| p.1).collect();
    assert_eq!(states[1..4], [PartState::Empty; 3]);
}

/// Before the box sleeps: one that is due is there once the look is said to be over, and the
/// next look makes no second one.
#[test]
fn a_look_asked_for_makes_the_one_that_is_due_at_once() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    let looped = r.looped.clone();
    let b = Backups::start(
        BackupsConfig {
            first_look: Duration::from_secs(3600),
            ..r.keeper.cfg
        },
        r.keeper.library.take(),
        None,
        r.keeper.post.clone(),
    )
    .expect("a thread");
    let made = || std::fs::read_dir(&r.dir).map_or(0, Iterator::count);
    assert_eq!(made(), 0);
    for looks in 1..=2 {
        assert!(b.look_now());
        let end = Instant::now() + Duration::from_secs(10);
        while looped.looked.load(Ordering::SeqCst) < looks {
            assert!(Instant::now() < end, "an answer");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(made(), 1);
    }
}

/// The box about to sleep as one asked for is made: the look is answered after it, and makes
/// no second one.
#[test]
fn a_look_behind_one_asked_for_is_answered_too() {
    let Some(mut r) = Rig::new(line!()) else {
        return;
    };
    let looped = r.looped.clone();
    let b = Backups::start(
        BackupsConfig {
            first_look: Duration::from_secs(3600),
            ..r.keeper.cfg
        },
        r.keeper.library.take(),
        None,
        r.keeper.post.clone(),
    )
    .expect("a thread");
    b.ask(BackupRequest::Make { id: BackupId(1) })
        .expect("asked");
    assert!(b.look_now());
    let end = Instant::now() + Duration::from_secs(10);
    while looped.looked.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < end, "an answer");
        std::thread::sleep(Duration::from_millis(2));
    }
    let told = std::mem::take(&mut *looped.told.lock().expect("told"));
    let made = BackupEvent::Made {
        id: BackupId(1),
        made: Ok(BackupAt(NOW as u64)),
    };
    assert_eq!(told, [BackupEvent::Changed, made]);
    assert_eq!(std::fs::read_dir(&r.dir).map_or(0, Iterator::count), 1);
}

#[test]
fn a_ui_s_requests_are_answered_by_the_thread_and_its_end_is_waited_for() {
    let Some(r) = Rig::new(line!()) else {
        return;
    };
    let looped = r.looped.clone();
    let (told, post) = (looped.clone(), r.keeper.post.clone());
    let mut keeper = Some(r.keeper);
    let mut b = Backups::start(
        BackupsConfig {
            first_look: Duration::from_secs(3600),
            ..keeper.take().expect("one").cfg
        },
        None,
        None,
        post,
    )
    .expect("a thread");
    b.ask(BackupRequest::List { id: BackupId(1) })
        .expect("asked");
    let end = Instant::now() + Duration::from_secs(10);
    while told.told.lock().expect("told").is_empty() {
        assert!(Instant::now() < end, "an answer");
        std::thread::sleep(Duration::from_millis(2));
    }
    b.jobs = None;
    assert_eq!(
        b.ask(BackupRequest::List { id: BackupId(2) }),
        Err(BackupEvent::Listed {
            id: BackupId(2),
            backups: Err(BackupError::Unavailable)
        })
    );
    drop(b);
}
