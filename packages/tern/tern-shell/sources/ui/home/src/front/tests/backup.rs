// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings' backups (System, Backup) through the front against the API's fake core: when the
//! list and the marks are asked, the rows, a backup made now, the list to choose one from as it
//! opens, changes and closes, a backup's parts chosen and restored with OK twice, what is said
//! of it wherever Home is, refusals, old answers, and the message after a repair of the
//! database. (No clock in the rig: the days say their year.)

use tern_api::backup::{
    Backup, BackupAt, BackupError, BackupEvent, BackupId, BackupRequest, Backups, EVERY, Held,
    Marks, Part, PartDone, PartState,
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

fn makes(r: &Rig) -> usize {
    asked(r, |b| matches!(b, BackupRequest::Make { .. }))
}

/// The list to choose from as it shows: its items, the one with the focus.
fn list(r: &Rig) -> Option<(Vec<String>, String)> {
    let l = r.front.home.settings.popup_list()?;
    let items: Vec<String> = l.items.iter().map(|i| i.label.clone()).collect();
    let on = items[l.focus].clone();
    Some((items, on))
}

/// The same with the focus on `on`, by days in words.
fn shows(items: &[&str], on: &str) -> Option<(Vec<String>, String)> {
    let items = items.iter().map(|i| i.to_string()).collect();
    Some((items, on.to_string()))
}

/// The backups kept from now on, whole ones, and the core's word that they changed.
fn keep(r: &mut Rig, at: &[BackupAt]) {
    let parts = r.core.backups_mut().backups.kept.first().map_or_else(
        || {
            Part::ALL
                .map(|p| (p, PartState::Ready { entries: 1 }))
                .to_vec()
        },
        |b| b.parts.clone(),
    );
    r.core.backups_mut().backups.kept = at
        .iter()
        .map(|at| Backup {
            at: *at,
            parts: parts.clone(),
        })
        .collect();
    news(r, BackupEvent::Changed);
    r.turn();
}

/// The list open on the newest, then down to the backup `at` and OK.
fn pick(r: &mut Rig, at: BackupAt) {
    focus_row(r, &RowId::Backups);
    press(r, Key::Select);
    let kept = &r.core.backups_mut().backups.kept;
    let down = kept.iter().position(|b| b.at == at).expect("kept");
    for _ in 0..down {
        press(r, Key::Down);
    }
    press(r, Key::Select);
}

/// The backup `at` opened from the section, its marks' answer in.
fn open(r: &mut Rig, at: BackupAt) {
    settings_on(r, PLACE.0);
    pick(r, at);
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
            "Back up now",
            "Restore a backup"
        ]
    );
    let now = row(&r, &RowId::BackUpNow);
    assert_eq!(
        (now.value.as_str(), now.dim),
        ("Last: 28 December 2026", false)
    );
    let one = row(&r, &RowId::Backups);
    assert_eq!(
        (one.value.as_str(), one.note.as_str(), one.control, one.dim),
        ("2 kept", words::PICK_NOTE, Control::Opens, false)
    );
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
    // the list on its way, then none in it: the row's own words, and OK opens nothing
    r.core.backups_mut().backups = Backups::default();
    let looking = r.front.home.settings.backup.rows().swap_remove(1);
    assert_eq!(
        (looking.id, looking.value.as_str(), looking.dim),
        (RowId::Backups, words::LOOKING, true)
    );
    settings_on(&mut r, PLACE.0);
    let none = row(&r, &RowId::Backups);
    assert_eq!(
        (none.label.as_str(), none.value.as_str(), none.dim),
        ("Restore a backup", "No backup yet", true)
    );
    assert_eq!(none.note, "The first one is made by itself soon.");
    let now = row(&r, &RowId::BackUpNow);
    assert_eq!((now.value.as_str(), now.dim), ("", false));
    assert_eq!(
        now.note,
        "Tern also makes one by itself once a week and keeps two."
    );
    focus_row(&mut r, &RowId::Backups);
    press(&mut r, Key::Select);
    assert_eq!((focused(&r).id, list(&r)), (RowId::Backups, None));
    // the first made
    r.core.backups_mut().backups = tern_api::fake::FakeBackups::default().backups;
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(focused(&r).value, "2 kept");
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
        assert_eq!(focused(&r).id, RowId::Backups);
        // under the two rows
        let first = all.iter().position(|x| x.kind == RowKind::Warn);
        assert_eq!(first, Some(r.front.home.settings.row + 1));
    }
    r.core.backups_mut().refuse = Some(BackupError::Unavailable);
    news(&mut r, BackupEvent::Changed);
    r.turn();
    let none = focused(&r);
    assert_eq!(
        (none.value.as_str(), none.note.as_str(), none.dim),
        (
            "The backups can't be shown",
            "The backups can't be read on this box.",
            true
        )
    );
    press(&mut r, Key::Select);
    assert_eq!((focused(&r).id, list(&r)), (RowId::Backups, None));
}

#[test]
fn back_up_now_asks_once_at_the_first_ok_and_says_backing_up_until_it_is_answered() {
    let mut r = Rig::new();
    settings_on(&mut r, PLACE.0);
    focus_row(&mut r, &RowId::BackUpNow);
    let before = focused(&r);
    assert_eq!(
        before.note,
        "Tern also makes one by itself once a week and keeps two. This replaces the one from \
         21 December 2026."
    );
    r.front.take_lines();
    r.key(Key::Select);
    let ask = held_back(&mut r);
    let [ask @ BackupRequest::Make { .. }] = ask.as_slice() else {
        panic!("{ask:?}");
    };
    // again and again, and back in Settings: not a second one
    for back in [false, true] {
        if back {
            press(&mut r, Key::Back);
            press(&mut r, Key::Back);
            settings_on(&mut r, PLACE.0);
            focus_row(&mut r, &RowId::BackUpNow);
        }
        let now = focused(&r);
        assert_eq!((now.id, now.dim), (RowId::BackUpNow, true));
        assert_eq!(
            (now.label.as_str(), now.note.as_str()),
            ("Backing up\u{2026}", words::MEANWHILE)
        );
        press(&mut r, Key::Select);
        press(&mut r, Key::Select);
        assert_eq!(makes(&r), 0, "only the one held back here");
    }
    let answer = r.core.backups_mut().request(ask, false);
    news(&mut r, answer.clone());
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!(said(&r).as_deref(), Some("Backup saved."));
    let lines = r.front.take_lines();
    let has = |line: &str| lines.iter().any(|l| l == line);
    assert!(has("home-ui: backup: one asked for now") && has("home-ui: backup: one made"));
    let now = focused(&r);
    assert_eq!((now.id, now.dim), (RowId::BackUpNow, false));
    assert_eq!(now.label, "Back up now");
    // the older of the two is gone for it; the next would take the weekly one's place
    assert!(
        now.note
            .ends_with(" This replaces the one from 28 December 2026 at 03:00.")
    );
    // an old answer says nothing, and it can be asked again
    r.front.home.toast = None;
    news(&mut r, answer);
    assert_eq!(said(&r), None);
    press(&mut r, Key::Select);
    assert_eq!((makes(&r), said(&r).as_deref()), (1, Some("Backup saved.")));
}

#[test]
fn how_the_backup_asked_for_went_is_said_with_settings_closed_too() {
    let mut r = Rig::new();
    settings_on(&mut r, PLACE.0);
    focus_row(&mut r, &RowId::BackUpNow);
    r.key(Key::Select);
    let ask = held_back(&mut r).swap_remove(0);
    press(&mut r, Key::Back);
    press(&mut r, Key::Back);
    assert_eq!((r.front.home.overlay, said(&r)), (None, None));
    let answer = r.core.backups_mut().request(&ask, false);
    news(&mut r, answer);
    assert_eq!(said(&r).as_deref(), Some("Backup saved."));
    assert_eq!(r.front.home.overlay, None);
}

#[test]
fn why_no_backup_was_made_is_said_and_it_can_be_asked_again() {
    let mut r = Rig::new();
    settings_on(&mut r, PLACE.0);
    focus_row(&mut r, &RowId::BackUpNow);
    for (e, why) in [
        (
            BackupError::Busy,
            "Tern is playing or busy, try again when it is done. No backup was made.",
        ),
        (
            BackupError::Scanning,
            "The library is being updated, try again when it is done. No backup was made.",
        ),
        (
            BackupError::NoClock,
            "The time isn't known yet, try again in a moment. No backup was made.",
        ),
        (
            BackupError::Backlog,
            "Tern is busy, try again in a moment. No backup was made.",
        ),
        (
            BackupError::Store,
            "The library database can't be used. Check it in Media. No backup was made.",
        ),
        (
            BackupError::Unavailable,
            "The backups can't be read on this box. No backup was made.",
        ),
        (
            BackupError::Held(Held::StoreDamaged),
            "No new backup was made: the library database is damaged. Check it in Media.",
        ),
        (
            BackupError::Held(Held::NoMarks),
            "No new backup was made: nothing is marked as watched any more, but the last backup \
             has marks. You can restore them in Settings, System.",
        ),
        (
            BackupError::Held(Held::Failed),
            "The backup couldn't be saved. You can try again.",
        ),
    ] {
        r.core.backups_mut().refuse = Some(e);
        let before = makes(&r);
        press(&mut r, Key::Select);
        r.core.backups_mut().refuse = None;
        assert_eq!(said(&r).as_deref(), Some(why));
        assert_eq!(makes(&r), before + 1);
        let again = focused(&r);
        assert_eq!((again.label.as_str(), again.dim), ("Back up now", false));
    }
}

#[test]
fn a_backup_and_a_restore_at_once_say_which_the_core_is_busy_with() {
    let mut r = Rig::new();
    open(&mut r, FAKE_BACKUP);
    choose(&mut r, &[Part::Sources]);
    r.key(Key::Select);
    r.key(Key::Select);
    let restore = held_back(&mut r).swap_remove(0);
    press(&mut r, Key::Back);
    focus_row(&mut r, &RowId::BackUpNow);
    r.key(Key::Select);
    let make = held_back(&mut r).swap_remove(0);
    news(&mut r, make.refused(BackupError::Busy));
    assert_eq!(
        said(&r).as_deref(),
        Some("A backup is being restored, try again when it is done. No backup was made.")
    );
    r.key(Key::Select);
    assert_eq!(held_back(&mut r).len(), 1);
    news(&mut r, restore.refused(BackupError::Busy));
    assert_eq!(
        said(&r).as_deref(),
        Some("A backup is being made, try again when it is done. Nothing was restored.")
    );
}

#[test]
fn restore_a_backup_opens_the_list_on_the_newest_and_back_leaves_it() {
    let mut r = Rig::new();
    let (newer, older) = ("28 December 2026 at 03:00", "21 December 2026 at 03:00");
    settings_on(&mut r, PLACE.0);
    focus_row(&mut r, &RowId::Backups);
    for back in [Key::Back, Key::Left] {
        press(&mut r, Key::Select);
        let l = r.front.home.settings.popup_list().expect("the list");
        assert_eq!(
            (l.title.as_str(), l.switches, l.dim),
            ("Restore a backup", false, false)
        );
        assert!(l.items.iter().all(|i| !i.on));
        assert_eq!(list(&r), shows(&[newer, older], newer));
        // no further than its ends
        for (key, on) in [
            (Key::Up, newer),
            (Key::Down, older),
            (Key::Down, older),
            (Key::Right, older),
        ] {
            press(&mut r, key);
            assert_eq!(list(&r), shows(&[newer, older], on), "{key:?}");
        }
        press(&mut r, back);
        assert_eq!((list(&r), focused(&r).id), (None, RowId::Backups));
        assert_eq!(r.front.home.settings.pane, Pane::Rows);
        assert_eq!(r.front.home.settings.backup.opened(), None);
    }
    // two of a day are told apart; one alone is a list too
    keep(&mut r, &[BackupAt(FAKE_BACKUP.0 + 3600), FAKE_BACKUP]);
    press(&mut r, Key::Select);
    let later = "28 December 2026 at 04:00";
    assert_eq!(list(&r), shows(&[later, newer], later));
    press(&mut r, Key::Back);
    keep(&mut r, &[FAKE_BACKUP]);
    let one = focused(&r);
    assert_eq!((one.id, one.value.as_str()), (RowId::Backups, "1 kept"));
    let now = row(&r, &RowId::BackUpNow).note;
    assert!(now.ends_with("keeps two."), "nothing is replaced: {now}");
    press(&mut r, Key::Select);
    assert_eq!(list(&r), shows(&[newer], newer));
    press(&mut r, Key::Select);
    assert_eq!(r.front.home.settings.backup.opened(), Some(FAKE_BACKUP));
    // more than are kept, copied onto the box: what is over goes
    let more = [0, 1, 2].map(|i| BackupAt(FAKE_BACKUP.0 - i * EVERY.as_secs()));
    keep(&mut r, &more);
    press(&mut r, Key::Back);
    let now = row(&r, &RowId::BackUpNow).note;
    assert!(now.ends_with(" This replaces the two oldest."), "{now}");
    assert_eq!(focused(&r).value, "3 kept");
}

#[test]
fn a_list_that_changes_while_it_is_open_keeps_its_focus_on_its_backup() {
    let mut r = Rig::new();
    let at = |n: u64| BackupAt(FAKE_BACKUP.0 + n * 3600);
    let label = |n: u64| format!("28 December 2026 at {:02}:00", 3 + n);
    let opened = |r: &Rig| r.front.home.settings.backup.opened();
    settings_on(&mut r, PLACE.0);
    // from the list `before` with the focus on its `down`th: what changes, and where it is then
    for (before, down, after, then) in [
        // one made: the same backup, further down
        (vec![1, 0], 0, vec![2, 1], Some(1)),
        // the one with the focus went for it: the one next to it
        (vec![1, 0], 1, vec![2, 1], Some(1)),
        // gone without a new one: the older one next to it, else the newer
        (vec![2, 1, 0], 1, vec![2, 0], Some(0)),
        (vec![1, 0], 1, vec![1], Some(1)),
        (vec![1, 0], 0, vec![0], Some(0)),
        // another went
        (vec![2, 1, 0], 2, vec![1, 0], Some(0)),
        // all: the list closes
        (vec![1, 0], 1, vec![], None),
    ] {
        let of = |ns: &[u64]| ns.iter().map(|n| at(*n)).collect::<Vec<_>>();
        keep(&mut r, &of(&before));
        focus_row(&mut r, &RowId::Backups);
        press(&mut r, Key::Select);
        for _ in 0..down {
            press(&mut r, Key::Down);
        }
        let lens = r.front.home.settings.popup_id();
        keep(&mut r, &of(&after));
        assert_eq!(focused(&r).id, RowId::Backups);
        let labels: Vec<String> = after.iter().map(|n| label(*n)).collect();
        assert_eq!(list(&r), then.map(|n| (labels, label(n))));
        assert_ne!(r.front.home.settings.popup_id(), lens, "the lens snaps");
        press(&mut r, Key::Select);
        // what is opened is what showed under the focus
        assert_eq!(opened(&r), then.map(at));
        if then.is_some() {
            let title = r.front.home.settings.backup.title().expect("open");
            assert!(title.starts_with("Restore from 28 December 2026"));
            press(&mut r, Key::Back);
        }
        assert_eq!((opened(&r), focused(&r).id), (None, RowId::Backups));
    }
    // it can't be read any more: closed too
    keep(&mut r, &[at(1), at(0)]);
    press(&mut r, Key::Select);
    assert!(list(&r).is_some());
    r.core.backups_mut().refuse = Some(BackupError::Unavailable);
    news(&mut r, BackupEvent::Changed);
    r.turn();
    assert_eq!((list(&r), focused(&r).id), (None, RowId::Backups));
    assert_eq!(focused(&r).value, words::UNREAD);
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
        assert_eq!((focused(&r).id, list(&r)), (RowId::Backups, None));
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
    pick(&mut r, FAKE_BACKUP);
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
        (
            BackupError::Busy,
            "Tern is playing or busy, try again when it is done.",
        ),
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
        Some("Tern is playing or busy, try again when it is done. Nothing was restored.")
    );
    assert!(!focused(&r).dim);
}

#[test]
fn a_busy_core_is_asked_for_the_list_and_the_marks_again() {
    let mut r = Rig::new();
    r.core.backups_mut().refuse = Some(BackupError::Backlog);
    settings_on(&mut r, PLACE.0);
    assert_eq!(lists(&r), 1);
    assert_eq!(row(&r, &RowId::Backups).value, words::LOOKING);
    r.core.backups_mut().refuse = None;
    r.display.advance(BUSY_AGAIN / 2);
    r.turn();
    assert_eq!(lists(&r), 1);
    r.display.advance(BUSY_AGAIN / 2);
    r.turn();
    assert_eq!(lists(&r), 2);
    r.core.backups_mut().refuse = Some(BackupError::Backlog);
    pick(&mut r, FAKE_BACKUP);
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
    assert_eq!(row(&r, &RowId::Backups).control, Control::Opens);
    news(&mut r, listed(second));
    assert_eq!(row(&r, &RowId::Backups).value, words::NONE);
    // the marks of a backup left for another
    r.core.backups_mut().marks = Marks::default();
    settings_on(&mut r, "Interface");
    settings_on(&mut r, PLACE.0);
    focus_row(&mut r, &RowId::Backups);
    for k in [Key::Select, Key::Down, Key::Select] {
        r.key(k);
    }
    let older = held_back(&mut r)[0].id();
    for k in [Key::Back, Key::Select, Key::Select] {
        r.key(k);
    }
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
    assert_eq!(focused(&r).id, RowId::Backups);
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
