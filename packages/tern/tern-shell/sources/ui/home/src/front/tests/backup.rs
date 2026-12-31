// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings' weekly backups (System, Backup) through the front against the API's fake core:
//! when the list and the marks are asked, the rows, a backup's parts chosen and restored with
//! OK twice, what is said of it wherever Home is, refusals, old answers, and the message after
//! a repair of the database. (No clock in the rig: the days say their year.)

use tern_api::backup::{
    BackupAt, BackupError, BackupEvent, BackupId, BackupRequest, Backups, EVERY, Held, Marks, Part,
    PartDone, PartState,
};
use tern_api::fake::FAKE_BACKUP;

use super::wizard::{focus_row, press, settings_on};
use super::*;
use crate::backup::{self as words, PLACE};
use crate::home::{Focus, Item, Overlay};
use crate::requests::BUSY_AGAIN;
use crate::settings::{Control, Pane, Row, RowId, RowKind};

const OLDER: BackupAt = BackupAt(FAKE_BACKUP.0 - EVERY.as_secs());

fn rows(r: &Rig) -> Vec<Row> {
    r.front.home.settings.rows(r.front.home.frost_now())
}

fn row(r: &Rig, id: &RowId) -> Row {
    let found = rows(r).into_iter().find(|x| x.id == *id);
    found.expect("the row")
}

fn focused(r: &Rig) -> Row {
    rows(r).swap_remove(r.front.home.settings.row)
}

fn said(r: &Rig) -> Option<String> {
    r.front.home.toast.as_ref().map(|t| t.text.clone())
}

fn asked(r: &Rig, f: fn(&BackupRequest) -> bool) -> usize {
    let all = r.core.requests().iter();
    all.filter(|q| matches!(q, Request::Backup(b) if f(b)))
        .count()
}

fn lists(r: &Rig) -> usize {
    asked(r, |b| matches!(b, BackupRequest::List { .. }))
}

fn looks(r: &Rig) -> usize {
    asked(r, |b| matches!(b, BackupRequest::Look { .. }))
}

fn restores(r: &Rig) -> usize {
    asked(r, |b| matches!(b, BackupRequest::Restore { .. }))
}

fn news(r: &mut Rig, e: BackupEvent) {
    r.next(Next::Event(CoreEvent::Backup(e)));
}

/// What Home asks of the backups now, not carried to the core.
fn held_back(r: &mut Rig) -> Vec<BackupRequest> {
    let now = r.now();
    r.front.tick(now, &mut *r.plane);
    let mut out = Vec::new();
    for q in r.front.take_requests() {
        if let Request::Backup(b) = q {
            out.push(b);
        }
    }
    out
}

/// The backup `at` opened, its marks' answer in.
fn open(r: &mut Rig, at: BackupAt) {
    settings_on(r, PLACE.0);
    focus_row(r, &RowId::Backup(at));
    press(r, Key::Select);
    r.turn();
}

fn choose(r: &mut Rig, parts: &[Part]) {
    for p in parts {
        focus_row(r, &RowId::BackupPart(*p));
        press(r, Key::Select);
    }
    focus_row(r, &RowId::BackupRestore);
}

#[test]
fn the_backups_are_listed_after_the_wizard_and_asked_as_the_section_shows_and_at_news() {
    let mut r = Rig::new();
    settings_on(&mut r, "Interface");
    assert_eq!(lists(&r), 0, "not from another section");
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(lists(&r), 0, "nor at news while it doesn't show");
    settings_on(&mut r, PLACE.0);
    assert_eq!(lists(&r), 1);
    let all = rows(&r);
    let labels: Vec<&str> = all.iter().take(6).map(|x| x.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Active",
            "Setup",
            "Setup wizard",
            "Backup",
            "Restore from 28 December 2026",
            "Restore from 21 December 2026"
        ]
    );
    let newest = row(&r, &RowId::Backup(FAKE_BACKUP));
    assert_eq!((newest.note.as_str(), newest.dim), (words::NOTE, false));
    for _ in 0..5 {
        r.turn();
    }
    assert_eq!(lists(&r), 1, "once");
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(lists(&r), 2);
    // closed and opened again
    press(&mut r, Key::Back);
    press(&mut r, Key::Back);
    assert_eq!(r.front.home.overlay, None);
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(lists(&r), 2);
    settings_on(&mut r, PLACE.0);
    assert_eq!(lists(&r), 3);
}

#[test]
fn none_yet_none_to_be_had_and_a_new_one_held_back_are_said() {
    let mut r = Rig::new();
    let at = r.front.home.settings.backup.first();
    assert_eq!(at, RowId::NoBackup);
    r.core.backups_mut().backups = Backups::default();
    settings_on(&mut r, PLACE.0);
    let none = row(&r, &RowId::NoBackup);
    assert_eq!((none.label.as_str(), none.dim), ("No backup yet", true));
    assert_eq!(none.note, "The first one is made by itself soon.");
    focus_row(&mut r, &RowId::NoBackup);
    press(&mut r, Key::Select);
    assert_eq!(focused(&r).id, RowId::NoBackup, "OK does nothing");
    // the first made: the focus goes from the row that went onto it
    r.core.backups_mut().backups = tern_api::fake::FakeBackups::default().backups;
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(focused(&r).id, RowId::Backup(FAKE_BACKUP));
    for (held, lines) in [
        (
            Held::StoreDamaged,
            vec!["No new backup was made: the library database is damaged. Check it in Media."],
        ),
        (
            Held::NoMarks,
            vec![
                "No new backup was made: nothing is marked as watched any more, but the last \
                 backup has marks.",
                "You can restore them here.",
            ],
        ),
        (
            Held::Failed,
            vec!["The last backup couldn't be saved. Tern tries again by itself."],
        ),
    ] {
        r.core.backups_mut().backups.held = Some(held);
        news(&mut r, BackupEvent::Changed);
        r.turn();
        let all = rows(&r);
        let warned = all.iter().filter(|x| x.kind == RowKind::Warn);
        assert_eq!(warned.map(|x| x.label.as_str()).collect::<Vec<_>>(), lines);
        assert_eq!(focused(&r).id, RowId::Backup(FAKE_BACKUP));
    }
    r.core.backups_mut().refuse = Some(BackupError::Unavailable);
    news(&mut r, BackupEvent::Changed);
    r.turn();
    let none = focused(&r);
    assert_eq!(
        (none.label.as_str(), none.note.as_str()),
        (
            "The backups can't be shown",
            "The backups can't be read on this box."
        )
    );
}

#[test]
fn a_backup_opens_its_parts_in_the_pane_and_back_or_left_return_to_it() {
    let mut r = Rig::new();
    for back in [Key::Back, Key::Left] {
        let before = looks(&r);
        open(&mut r, OLDER);
        assert_eq!(looks(&r), before + 1);
        let title = r.front.home.settings.backup.title();
        assert_eq!(title.as_deref(), Some("Restore from 21 December 2026"));
        let on = Control::SwitchState {
            on: false,
            warn: false,
        };
        let shown: Vec<(String, String, Control, bool)> = rows(&r)
            .into_iter()
            .skip(1)
            .map(|x| (x.label, x.value, x.control, x.dim))
            .collect();
        let want = [
            ("Watched marks and resume points", "17 titles", on, false),
            (
                "Settings and accounts",
                "Can't be read",
                Control::Text,
                true,
            ),
            ("Media sources", "2 sources", on, false),
            ("WireGuard", "Not in this backup", Control::Text, true),
            ("Artwork choices and dates added", "", on, false),
            ("Restore", "", Control::None, true),
        ]
        .map(|(l, v, c, d)| (l.to_string(), v.to_string(), c, d));
        assert_eq!(shown, want);
        assert_eq!(focused(&r).id, RowId::BackupPart(Part::Watched));
        assert_eq!(
            focused(&r).note,
            "9 titles go back to how they were on 21 December 2026, also those watched since. \
             3 added since keep their marks. 2 are no longer in your library: their marks come \
             back if they do."
        );
        press(&mut r, back);
        assert_eq!(focused(&r).id, RowId::Backup(OLDER));
        assert_eq!(r.front.home.settings.pane, Pane::Rows);
    }
    // what was chosen is forgotten with it
    open(&mut r, FAKE_BACKUP);
    assert!(
        row(&r, &RowId::BackupPart(Part::WireGuard))
            .note
            .contains("switched on if it was on, never off.")
    );
    choose(&mut r, &[Part::Settings]);
    assert!(!focused(&r).dim);
    press(&mut r, Key::Back);
    press(&mut r, Key::Select);
    assert!(row(&r, &RowId::BackupRestore).dim);
}

#[test]
fn the_parts_chosen_are_restored_by_ok_twice_and_what_was_done_is_said() {
    let mut r = Rig::new();
    open(&mut r, OLDER);
    // those that can't be read or aren't in it are never chosen
    choose(&mut r, &[Part::Settings, Part::WireGuard]);
    press(&mut r, Key::Select);
    press(&mut r, Key::Select);
    assert_eq!((focused(&r).dim, restores(&r)), (true, 0));
    press(&mut r, Key::Back);
    open(&mut r, FAKE_BACKUP);
    // on, off and on again
    choose(
        &mut r,
        &[Part::Sources, Part::Watched, Part::Sources, Part::Sources],
    );
    press(&mut r, Key::Select);
    let sure = focused(&r);
    assert_eq!(
        (sure.label.as_str(), sure.control),
        ("Press OK again to restore", Control::Sure)
    );
    // any other key lets it be
    press(&mut r, Key::Down);
    assert_eq!(focused(&r).label, "Restore");
    press(&mut r, Key::Select);
    assert_eq!(restores(&r), 0);
    r.core.backups_mut().done = vec![
        (Part::Sources, PartDone::Failed),
        (Part::Watched, PartDone::AtNextStart),
    ];
    r.front.take_lines();
    r.key(Key::Select);
    let running = focused(&r);
    assert_eq!(
        (running.label.as_str(), running.dim),
        ("Restoring\u{2026}", true)
    );
    // nothing is chosen nor asked again while it runs
    r.key(Key::Select);
    r.key(Key::Up);
    r.key(Key::Select);
    r.key(Key::Down);
    r.turn();
    let restore = r.core.requests().iter().rev().find_map(|q| {
        if let Request::Backup(BackupRequest::Restore { backup, parts, .. }) = q {
            Some((*backup, parts.clone()))
        } else {
            None
        }
    });
    assert_eq!(
        restore,
        Some((FAKE_BACKUP, vec![Part::Watched, Part::Sources]))
    );
    assert_eq!(restores(&r), 1);
    let message = "Restored from 28 December 2026: watched marks and resume points. 9 titles \
                   went back to how they were. 3 added since kept their marks. 2 are no longer \
                   in your library: their marks come back if they do. Media sources couldn't be \
                   restored and are as they were. Restart Tern to use all of it (Power, Reboot).";
    assert_eq!(said(&r).as_deref(), Some(message));
    // the journal has counts only
    let lines = r.front.take_lines();
    assert_eq!(
        lines,
        [
            "home-ui: backup: a restore asked, parts: 2",
            "home-ui: backup: parts restored: 1, not: 1; 9 titles changed, 2 gone, 3 added since"
        ]
    );
    // what failed stays chosen, and what the marks would do is asked again
    let on = |r: &Rig, p| {
        let c = row(r, &RowId::BackupPart(p)).control;
        matches!(c, Control::SwitchState { on: true, .. })
    };
    assert!(on(&r, Part::Sources) && !on(&r, Part::Watched));
    let before = looks(&r);
    r.turn();
    assert_eq!(looks(&r), before + 1);
}

#[test]
fn a_restore_s_end_is_said_wherever_home_is_by_then() {
    let mut r = Rig::new();
    open(&mut r, FAKE_BACKUP);
    choose(&mut r, &[Part::Library]);
    r.key(Key::Select);
    r.key(Key::Select);
    let ask = held_back(&mut r);
    let [ask @ BackupRequest::Restore { .. }] = ask.as_slice() else {
        panic!("{ask:?}");
    };
    // its parts, its section, Settings: all left; back in while it still runs
    for _ in 0..3 {
        r.key(Key::Back);
    }
    assert_eq!(r.front.home.overlay, None);
    open(&mut r, FAKE_BACKUP);
    assert_eq!(row(&r, &RowId::BackupRestore).label, "Restoring\u{2026}");
    for _ in 0..3 {
        press(&mut r, Key::Back);
    }
    let answer = r.core.backups_mut().request(ask, false);
    news(&mut r, answer.clone());
    assert_eq!(
        said(&r).as_deref(),
        Some("Restored from 28 December 2026: artwork choices and dates added.")
    );
    // once
    r.front.home.toast = None;
    news(&mut r, answer);
    assert_eq!(said(&r), None);
}

#[test]
fn a_refused_restore_says_why_and_can_be_asked_again() {
    let mut r = Rig::new();
    open(&mut r, FAKE_BACKUP);
    choose(&mut r, &[Part::Sources]);
    for (e, why) in [
        (BackupError::Busy, "Stop what is playing first."),
        (
            BackupError::Store,
            "The library database can't be used. Check it in Media.",
        ),
        (
            BackupError::Unavailable,
            "The backups can't be read on this box.",
        ),
        (BackupError::Backlog, "Tern is busy, try again in a moment."),
        (BackupError::NotThere, "That isn't in the backups any more."),
    ] {
        r.core.backups_mut().refuse = Some(e);
        r.key(Key::Select);
        r.key(Key::Select);
        let before = lists(&r);
        r.turn();
        r.core.backups_mut().refuse = None;
        assert_eq!(said(&r), Some(format!("{why} Nothing was restored.")));
        let again = focused(&r);
        assert_eq!((again.label.as_str(), again.dim), ("Restore", false));
        r.turn();
        let anew = usize::from(e == BackupError::NotThere);
        assert_eq!(lists(&r), before + anew, "{e:?}");
    }
    // the core's own refusal while a file is open; what was chosen still is
    let film = r.core.library().items()[0].id;
    let session = tern_api::playback::SessionId(77);
    let play = LibraryRequest::Play {
        session,
        item: film,
    };
    r.core.send(Request::Library(play));
    r.core.take_ready();
    r.key(Key::Select);
    r.key(Key::Select);
    r.turn();
    assert_eq!(
        said(&r).as_deref(),
        Some("Stop what is playing first. Nothing was restored.")
    );
    assert!(!focused(&r).dim);
}

#[test]
fn a_busy_core_is_asked_for_the_list_and_the_marks_again() {
    let mut r = Rig::new();
    r.core.backups_mut().refuse = Some(BackupError::Backlog);
    settings_on(&mut r, PLACE.0);
    assert_eq!(lists(&r), 1);
    assert_eq!(row(&r, &RowId::NoBackup).label, words::LOOKING);
    r.core.backups_mut().refuse = None;
    r.display.advance(BUSY_AGAIN / 2);
    r.turn();
    assert_eq!(lists(&r), 1);
    r.display.advance(BUSY_AGAIN / 2);
    r.turn();
    assert_eq!(lists(&r), 2);
    focus_row(&mut r, &RowId::Backup(FAKE_BACKUP));
    r.core.backups_mut().refuse = Some(BackupError::Backlog);
    press(&mut r, Key::Select);
    assert_eq!((looks(&r), focused(&r).note.as_str()), (1, words::COUNTING));
    r.core.backups_mut().refuse = Some(BackupError::Store);
    r.display.advance(BUSY_AGAIN);
    r.turn();
    assert_eq!(looks(&r), 2);
    assert_eq!(
        focused(&r).note,
        "The library database can't be used. Check it in Media. What this would change can't \
         be told."
    );
}

#[test]
fn answers_to_old_questions_are_dropped() {
    let mut r = Rig::new();
    settings_on(&mut r, PLACE.0);
    news(&mut r, BackupEvent::Changed);
    let first = held_back(&mut r);
    news(&mut r, BackupEvent::Changed);
    let second = held_back(&mut r);
    let (first, second) = (first[0].id(), second[0].id());
    assert_ne!(first, second);
    let listed = |id| BackupEvent::Listed {
        id,
        backups: Ok(Backups::default()),
    };
    news(&mut r, listed(first));
    assert_eq!(row(&r, &RowId::Backup(FAKE_BACKUP)).control, Control::Opens);
    news(&mut r, listed(second));
    assert_eq!(row(&r, &RowId::NoBackup).label, words::NONE);
    // the marks of a backup left for another
    r.core.backups_mut().marks = Marks::default();
    settings_on(&mut r, "Interface");
    settings_on(&mut r, PLACE.0);
    focus_row(&mut r, &RowId::Backup(OLDER));
    r.key(Key::Select);
    let older = held_back(&mut r)[0].id();
    r.key(Key::Back);
    focus_row(&mut r, &RowId::Backup(FAKE_BACKUP));
    r.key(Key::Select);
    let looked = |id| BackupEvent::Looked {
        id,
        marks: Ok(Marks {
            changed: 40,
            ..Marks::default()
        }),
    };
    news(&mut r, looked(older));
    assert_eq!(focused(&r).note, words::COUNTING);
    r.turn();
    assert!(focused(&r).note.starts_with("Nothing would change"));
    news(&mut r, looked(BackupId(9_999)));
    assert!(focused(&r).note.starts_with("Nothing would change"));
}

#[test]
fn a_backup_no_longer_kept_closes_its_parts_and_a_part_no_longer_whole_isn_t_chosen() {
    let mut r = Rig::new();
    open(&mut r, FAKE_BACKUP);
    choose(&mut r, &[Part::Library]);
    r.core.backups_mut().backups.kept[0].parts[4].1 = PartState::Damaged;
    news(&mut r, BackupEvent::Changed);
    r.turn();
    let restore = focused(&r);
    assert_eq!((restore.id, restore.dim), (RowId::BackupRestore, true));
    r.core.backups_mut().backups.kept.remove(0);
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(r.front.home.settings.backup.opened(), None);
    assert_eq!(focused(&r).id, RowId::Backup(OLDER));
}

#[test]
fn after_a_repair_that_lost_marks_a_backup_that_has_them_is_named() {
    use tern_api::library::{LibraryEvent, MarksLost, StoreRepair};
    let repaired = |r: &mut Rig, marks_lost: Option<MarksLost>| {
        let repair = marks_lost.map(|marks_lost| StoreRepair {
            refetched: 0,
            marks_lost,
        });
        r.next(Next::Event(CoreEvent::Library(
            LibraryEvent::StoreRepaired { repair },
        )));
        let at_once = said(r);
        r.turn();
        (at_once.expect("said at once"), said(r).expect("said"))
    };
    let mut r = Rig::new();
    for (lost, whole) in [
        (
            MarksLost::All,
            "Library database repaired, but your watched marks and resume points couldn't be \
             saved. You can restore them from a backup in Settings, System.",
        ),
        (
            MarksLost::Some,
            "Library database repaired, but some watched marks and resume points couldn't be \
             saved. You can restore them from a backup in Settings, System.",
        ),
        (
            MarksLost::Files(1),
            "Library database repaired, but the watched mark or resume point of 1 file couldn't \
             be saved. You can restore it from a backup in Settings, System.",
        ),
        (
            MarksLost::Anew,
            "The library database couldn't be read, so Tern started a new one. Your files are \
             being found again. You can restore your watched marks from a backup in Settings, \
             System.",
        ),
    ] {
        let before = lists(&r);
        let (at_once, after) = repaired(&mut r, Some(lost));
        assert!(whole.starts_with(at_once.trim_end_matches('.')));
        assert!(!at_once.contains("backup"));
        assert_eq!(after, whole);
        assert_eq!(lists(&r), before + 1);
    }
    assert_eq!(r.front.home.overlay, None);
    // none lost, or nothing repaired: not asked
    let before = lists(&r);
    for lost in [Some(MarksLost::Files(0)), None] {
        let (at_once, after) = repaired(&mut r, lost);
        assert_eq!(at_once, after);
    }
    assert_eq!(lists(&r), before);
    // no backup has them whole
    let empty = [PartState::Damaged, PartState::Empty];
    for (b, s) in r.core.backups_mut().backups.kept.iter_mut().zip(empty) {
        b.parts[0].1 = s;
    }
    let (at_once, after) = repaired(&mut r, Some(MarksLost::All));
    assert_eq!(at_once, after);
    assert_eq!(lists(&r), before + 1);
    assert_eq!(r.front.home.focus, Focus::Bar(Item::Movies));
    assert_ne!(r.front.home.overlay, Some(Overlay::Settings));
}
