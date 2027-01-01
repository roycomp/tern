// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The backups through the loop (docs/decisions/0023-weekly-backup.md), with every keeper of a
//! part: each restored by itself leaves the others byte for byte as they were. Every host,
//! password and key here is invented.

use super::*;
use crate::backup::tests::{LIST, PASSWORDS, config as backups, folder, mark, no_secret, seen};
use crate::library::tests::{Fs, Scratch, config_for_shell, no_sqlite, put};
use crate::sources::tests::Files;
use crate::wireguard::WireGuardGate;
use crate::wireguard::tests::{CONFIG, FakeWireGuard};
use std::sync::atomic::AtomicI64;
use tern_api::backup::{
    BackupAt, BackupError, BackupEvent, BackupId, BackupRequest, Part, PartDone, PartState,
    Restored,
};
use tern_api::library::{LibraryError, LibraryEvent, LibraryRequest};
use tern_library::recognise::PlaceKind;
use tern_library::store::{Library, State};

/// As the library's clock in `config_for_shell`.
const NOW: i64 = 1_800_000_000;
const FILMS: [&str; 2] = [
    "/media/videos/Films/Ten Lanterns (1999).mkv",
    "/media/videos/Films/Low Water (2011).mkv",
];
const ROOT: &str = "/storage/network";

/// The box: the loop with all of a backup's keepers. The clock isn't set until a test sets it,
/// so that a backup is made when the test says.
struct TheBox {
    r: Rig,
    clock: Arc<AtomicI64>,
    vpn: Arc<FakeWireGuard>,
    files: Files,
    scratch: Scratch,
    ids: u64,
}

impl TheBox {
    fn new(line: u32) -> Option<TheBox> {
        TheBox::with(line, Options::default())
    }

    fn with(line: u32, options: Options) -> Option<TheBox> {
        if no_sqlite() {
            return None;
        }
        let scratch = Scratch::new(line);
        let fs = Fs::with(&FILMS.map(|f| (f, 4_000_000_000)));
        let dir = folder(&scratch);
        put(&dir.join("tern-wireguard.conf"), CONFIG.as_bytes());
        let (files, sources) = Files::new(line + 200_000, LIST, ROOT);
        put(&files.config(ROOT).secrets, PASSWORDS.as_bytes());
        let vpn = Arc::new(FakeWireGuard::default());
        vpn.lock().status.config = tern_api::setup::WireGuardConfig::Ok;
        vpn.lock().status.enabled = true;
        vpn.lock().given = CONFIG.into();
        let mut store = tern_core::store::Store::new();
        store.set("library.opensubtitles_key", "planted-key");
        store.set("ui.glass_frost", "30");
        // (as after a start)
        let version = tern_core::prefs::VERSION.to_string();
        store.set(tern_core::prefs::VERSION_KEY, &version);
        store.set("setup.done", "on");
        let clock = Arc::new(AtomicI64::new(0));
        let mut r = Rig::new(Options {
            library: Some(config_for_shell(&scratch, &fs)),
            backups: Some(backups(&dir, files.config(ROOT), &clock)),
            sources: Some(sources),
            wireguard: Some(WireGuardGate::new(Box::new(vpn.clone()))),
            store,
            ..options
        });
        r.ready();
        r.until("the first scan", |r| {
            r.core_events()
                .iter()
                .any(|e| matches!(e, CoreEvent::Library(LibraryEvent::Scanned { .. })))
        });
        mark(&scratch.db(), FILMS[0], &seen(0, true));
        Some(TheBox {
            r,
            clock,
            vpn,
            files,
            scratch,
            ids: 0,
        })
    }

    fn told(&self) -> Vec<BackupEvent> {
        let events = self.r.core_events().into_iter();
        events
            .filter_map(|e| match e {
                CoreEvent::Backup(b) => Some(b),
                _ => None,
            })
            .collect()
    }

    /// The clock set to `at`, and the backup made that is due by it.
    fn made(&mut self, at: i64) {
        let changes = |r: &Rig| {
            let events = r.core_events().into_iter();
            events
                .filter(|e| matches!(e, CoreEvent::Backup(BackupEvent::Changed)))
                .count()
        };
        let had = changes(&self.r);
        self.clock.store(at, Ordering::SeqCst);
        self.r.until("a backup", |r| changes(r) > had);
    }

    /// `request` asked, and its answer.
    fn ask(&mut self, request: impl FnOnce(BackupId) -> BackupRequest) -> BackupEvent {
        self.ids += 1;
        let id = BackupId(self.ids);
        self.r.ask(request(id));
        let mine = move |e: &CoreEvent| match e {
            CoreEvent::Backup(b) => match b {
                BackupEvent::Listed { id: i, .. }
                | BackupEvent::Looked { id: i, .. }
                | BackupEvent::Restored { id: i, .. }
                | BackupEvent::Made { id: i, .. } => (*i == id).then(|| b.clone()),
                BackupEvent::Changed => None,
            },
            _ => None,
        };
        self.r.until("its answer", |r| {
            r.core_events().iter().any(|e| mine(e).is_some())
        });
        let events = self.r.core_events();
        events.iter().find_map(mine).expect("an answer")
    }

    fn restore(&mut self, at: i64, parts: &[Part]) -> Result<Restored, BackupError> {
        let parts = parts.to_vec();
        match self.ask(|id| BackupRequest::Restore {
            id,
            backup: BackupAt(at as u64),
            parts,
        }) {
            BackupEvent::Restored { done, .. } => done,
            other => panic!("{other:?}"),
        }
    }

    /// Each part as the box has it now, in [`Part::ALL`]'s order.
    fn parts(&self) -> [String; 5] {
        let mut lib = Library::open(&self.scratch.db()).expect("open");
        let marks: Vec<State> = FILMS
            .iter()
            .map(|f| {
                let id = lib.file_at(Path::new(f)).expect("asked").expect("there");
                lib.state(id).expect("read")
            })
            .collect();
        let kind = lib.places().expect("places")[0].kind;
        let own = self.files.config(ROOT);
        let text = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let vpn = self.vpn.lock();
        [
            format!("{marks:?}"),
            self.r.shell.settings.prefs().store().to_text(),
            format!("{}|{}", text(&own.conf), text(&own.secrets)),
            format!("{:?} {}", vpn.given, vpn.status.enabled),
            format!("{kind:?}"),
        ]
    }

    /// Something of every part changed since the backup.
    fn change(&mut self) {
        let db = self.scratch.db();
        mark(&db, FILMS[0], &State::default());
        mark(&db, FILMS[1], &seen(900_000, false));
        let mut lib = Library::open(&db).expect("open");
        let place = lib.places().expect("places")[0].id;
        lib.set_place_kind(place, PlaceKind::Films).expect("said");
        self.r.ask(SettingsRequest::Set {
            id: SettingsId(900),
            key: "ui.glass_frost".into(),
            value: Value::Number(70),
        });
        let own = self.files.config(ROOT);
        put(&own.conf, b"[tv]\nurl = nfs://nas.example/tv\n");
        put(&own.secrets, b"");
        self.vpn.lock().given = b"another".to_vec();
        let conf = db.with_file_name("tern-wireguard.conf");
        put(&conf, b"[Interface]\nanother\n");
    }
}

#[test]
fn each_part_restored_alone_leaves_the_others_as_they_were() {
    let Some(mut b) = TheBox::new(line!()) else {
        return;
    };
    b.made(NOW);
    let then = b.parts();
    match b.ask(|id| BackupRequest::List { id }) {
        BackupEvent::Listed { backups, .. } => {
            let kept = backups.expect("a list").kept;
            assert_eq!(kept.len(), 1);
            let whole = |p: &(Part, PartState)| matches!(p.1, PartState::Ready { .. });
            assert!(kept[0].parts.iter().all(whole), "{kept:?}");
        }
        other => panic!("{other:?}"),
    }
    for (i, part) in Part::ALL.into_iter().enumerate() {
        b.change();
        let now = b.parts();
        assert!((0..5).all(|p| now[p] != then[p]), "all of it changed");
        let done = b.restore(NOW, &[part]).expect("restored");
        assert_eq!(done.parts.len(), 1);
        assert!(
            done.parts[0].0 == part && done.parts[0].1 != PartDone::Failed,
            "{done:?}"
        );
        assert_eq!(done.marks.is_some(), part == Part::Watched);
        let after = b.parts();
        for p in 0..5 {
            let wanted = if p == i { &then[p] } else { &now[p] };
            assert!(after[p] == *wanted, "{part:?} restored: {:?}", Part::ALL[p]);
        }
    }
    // and all of them at once, asked for in any order
    b.change();
    let mut parts = Part::ALL.to_vec();
    parts.reverse();
    let done = b.restore(NOW, &parts).expect("restored");
    assert_eq!(
        done.parts.iter().map(|p| p.0).collect::<Vec<_>>(),
        Part::ALL
    );
    assert!(b.parts() == then);
    // the store on the card is the one held, and a UI is told of what changed
    let saved = b.r.saved.lock().expect("saved").last().cloned();
    b.r.until("the settings saved", |r| {
        r.saved.lock().expect("saved").last() == Some(&then[1])
    });
    assert!(saved.is_some());
    assert!(b.r.core_events().iter().any(|e| {
        matches!(
            e,
            CoreEvent::Sources(tern_api::sources::SourcesEvent::Changed)
        )
    }));
    no_secret(&format!("{:?}", b.told()));
}

#[test]
fn a_restore_waits_for_no_film_and_no_backup_is_made_beside_one() {
    let Some(mut b) = TheBox::new(line!()) else {
        return;
    };
    let session = b.r.play(0);
    b.clock.store(NOW, Ordering::SeqCst);
    let end = Instant::now() + Duration::from_millis(300);
    while Instant::now() < end {
        b.r.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(b.told(), []);
    assert_eq!(b.restore(NOW, &[Part::Settings]), Err(BackupError::Busy));
    // the rest is answered all the same
    assert!(matches!(
        b.ask(|id| BackupRequest::List { id }),
        BackupEvent::Listed { backups: Ok(l), .. } if l.kept.is_empty()
    ));
    b.r.ask(PlaybackRequest::Stop { session });
    b.made(NOW);
    // two at once: the second is refused, and so is the database's repair
    let one = |id| BackupRequest::Restore {
        id: BackupId(id),
        backup: BackupAt(NOW as u64),
        parts: vec![Part::Watched],
    };
    let core = b.r.ui.core();
    core.ask(one(500).into());
    core.ask(one(501).into());
    core.ask(LibraryRequest::RepairStore.into());
    b.r.until("both answers", |r| {
        let answers = r.core_events().into_iter().filter(
            |e| matches!(e, CoreEvent::Backup(BackupEvent::Restored { id, .. }) if id.0 >= 500),
        );
        answers.count() == 2
    });
    let told = b.told();
    assert!(told.contains(&one(501).refused(BackupError::Busy)));
    assert!(!told.contains(&one(500).refused(BackupError::Busy)));
    assert!(b.r.core_events().iter().any(|e| matches!(
        e,
        CoreEvent::Library(LibraryEvent::Refused {
            request: LibraryRequest::RepairStore,
            refusal: LibraryError::Busy,
        })
    )));
    assert!(b.restore(NOW, &[Part::Watched]).is_ok(), "over: free again");
}

impl TheBox {
    /// The answers to the requests to make one whose ids are `ids`, in the order they came.
    fn makes(&self, ids: std::ops::Range<u64>) -> Vec<(u64, Result<BackupAt, BackupError>)> {
        let told = self.told().into_iter();
        told.filter_map(|e| match e {
            BackupEvent::Made { id, made } if ids.contains(&id.0) => Some((id.0, made)),
            _ => None,
        })
        .collect()
    }
}

fn make(id: u64) -> Request {
    BackupRequest::Make { id: BackupId(id) }.into()
}

#[test]
fn two_asked_for_at_once_give_one_backup_and_the_sleep_waits_for_it() {
    let (asked, slept) = (Arc::new(AtomicU32::new(0)), Duration::ZERO);
    let system = asked.clone();
    let sleep = crate::sleep::SleepConfig {
        suspend: Box::new(move || {
            system.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
        slept: Box::new(move || slept),
        count: Box::new(|| Some(0)),
        failures: Box::new(crate::sleep::Failures::default),
        ssh: Box::new(|| false),
        shares: Box::new(Vec::new),
        network: Box::new(|| true),
    };
    let with = Options {
        cec: Some(0x1000),
        sleep: Some(sleep),
        ..Options::default()
    };
    let Some(mut b) = TheBox::with(line!(), with) else {
        return;
    };
    b.made(NOW);
    b.clock.store(NOW + 60, Ordering::SeqCst);
    // while a film is open, though it is paused
    let session = b.r.play(0);
    b.r.ask(PlaybackRequest::Pause { session });
    b.r.until("the pause", |r| r.state() == PlayerState::Paused);
    assert_eq!(
        b.ask(|id| BackupRequest::Make { id }),
        BackupEvent::Made {
            id: BackupId(b.ids),
            made: Err(BackupError::Busy)
        }
    );
    b.r.ask(PlaybackRequest::Stop { session });
    b.r.until("its end", |r| r.shell.sessions.current_open().is_none());

    let kernel = b.r.cec.clone().expect("an adapter");
    kernel.lock().expect("the adapter").bus(&[0x0f, 0x36]);
    b.r.turn();
    b.r.wait(crate::sleep::AFTER - Duration::from_millis(1));
    // the thread needs the settings of the loop, so it isn't done within the pass
    let core = b.r.ui.core();
    core.ask(make(500));
    core.ask(make(501));
    core.ask(LibraryRequest::RepairStore.into());
    b.r.wait(Duration::from_millis(1));
    assert!(b.r.shell.backup_job.is_some());
    assert_eq!(asked.load(Ordering::SeqCst), 0, "it is waited for");
    b.r.until("both answers", |r| {
        let events = r.core_events().into_iter();
        let made = |e: &CoreEvent| {
            matches!(e, CoreEvent::Backup(BackupEvent::Made { id, .. }) if id.0 >= 500)
        };
        events.filter(made).count() == 2
    });
    assert_eq!(
        b.makes(500..502),
        [
            (501, Err(BackupError::Busy)),
            (500, Ok(BackupAt(NOW as u64 + 60)))
        ]
    );
    assert!(b.r.core_events().iter().any(|e| matches!(
        e,
        CoreEvent::Library(LibraryEvent::Refused {
            request: LibraryRequest::RepairStore,
            refusal: LibraryError::Busy,
        })
    )));
    match b.ask(|id| BackupRequest::List { id }) {
        BackupEvent::Listed { backups: Ok(l), .. } => {
            let at: Vec<u64> = l.kept.iter().map(|k| k.at.0).collect();
            assert_eq!(at, [NOW as u64 + 60, NOW as u64], "the older one stays");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    // then it sleeps, once the look for the weekly one is over
    b.r.wait(crate::sleep::LOOK_AGAIN);
    b.r.until("the sleep", |_| asked.load(Ordering::SeqCst) == 1);
    no_secret(&format!("{:?}", b.told()));
}

#[test]
fn one_asked_for_as_the_program_ends_is_answered_once() {
    let Some(mut b) = TheBox::new(line!()) else {
        return;
    };
    b.made(NOW);
    b.clock.store(NOW + 60, Ordering::SeqCst);
    b.r.ask(BackupRequest::Make { id: BackupId(500) });
    b.r.shell.shutdown();
    // the UI read it before its stop
    let seen = b.r.ui.lock().seen.clone();
    let made = |e: &Next| matches!(e, Next::Event(CoreEvent::Backup(BackupEvent::Made { .. })));
    let answers: Vec<Next> = seen.into_iter().filter(made).collect();
    let refused = BackupRequest::Make { id: BackupId(500) }.refused(BackupError::Busy);
    assert_eq!(answers, [Next::Event(refused.into())]);
}

#[test]
fn without_backups_their_requests_are_unavailable() {
    let mut r = Rig::new(Options::default());
    r.ready();
    let list = BackupRequest::List { id: BackupId(1) };
    let wanted = CoreEvent::Backup(list.refused(BackupError::Unavailable));
    r.ask(list);
    r.until("the refusal", |r| r.core_events().contains(&wanted));
    let one = BackupRequest::Make { id: BackupId(2) };
    let wanted = CoreEvent::Backup(one.refused(BackupError::Unavailable));
    r.ask(one);
    r.until("the refusal", |r| r.core_events().contains(&wanted));
    assert!(r.shell.backup_job.is_none());
}
