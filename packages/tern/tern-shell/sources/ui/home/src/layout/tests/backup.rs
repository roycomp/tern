// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The backups' rows and words in Settings' pane: nothing cut, the parts shown in place, and a
//! message as long as a restore's whole on its lines.

use tern_api::backup::{Marks, Part, PartDone, Restored};
use tern_api::fake::FakeBackups;

use super::*;
use crate::backup::{self, PLACE};
use crate::home::Action;
use crate::settings::{Pane, RowId};
use crate::store;

/// The largest numbers a box could have.
const MANY: Marks = Marks {
    changed: 98_765,
    gone: 98_765,
    since: 98_765,
};

/// What Home asks of the backups answered by the fake's, until it asks no more.
fn answered(h: &mut Home, fake: &FakeBackups) {
    let mut fake = fake.clone();
    for _ in 0..3 {
        for a in h.tick(NOW).1 {
            if let Action::Backup(q) = a {
                h.on_backup(&fake.request(&q, false), NOW);
            }
        }
    }
}

fn on_backups(fake: &FakeBackups) -> Home {
    let mut h = home(10);
    h.overlay = Some(crate::home::Overlay::Settings);
    h.settings.open();
    let names = h.settings.section_names();
    h.settings.section = names.iter().position(|n| *n == PLACE.0).expect("System");
    h.settings.pane = Pane::Rows;
    answered(&mut h, fake);
    h
}

#[test]
fn a_backup_s_rows_notes_and_messages_are_whole_in_the_pane() {
    let f = fonts();
    let room = settings_pane::LIST_W - 40.0;
    let whole = |h: &Home| {
        for r in h.settings.rows(h.frost_now()) {
            let ours = matches!(
                r.id,
                RowId::BackUpNow | RowId::Backups | RowId::BackupPart(_) | RowId::BackupRestore
            );
            if r.kind == crate::settings::RowKind::Warn {
                let w = f.measure(Face::Small, &r.label);
                assert!(w <= settings_pane::LINE_W, "{} is cut", r.label);
            } else if ours {
                let label = f.measure(Face::Label, &r.label);
                let value = f.measure(Face::Label, &r.value);
                assert!(label + value <= room - 160.0, "{} is cut", r.label);
                let lines = f.wrap(Face::Small, &r.note, room, 2);
                assert!(
                    f.measure(Face::Body, &r.note) <= room || lines.join(" ") == r.note,
                    "{} is cut",
                    r.note
                );
            }
        }
    };
    use tern_api::backup::{BackupError, Backups, Held};
    let mut fake = FakeBackups {
        marks: MANY,
        ..FakeBackups::default()
    };
    // two of a day, another year's as far as the box knows (no clock): the longest days
    fake.backups.kept[1].at.0 = fake.backups.kept[0].at.0 - 3600;
    for held in [Held::StoreDamaged, Held::NoMarks, Held::Failed] {
        fake.backups.held = Some(held);
        whole(&on_backups(&fake));
        let none = FakeBackups {
            backups: Backups {
                kept: Vec::new(),
                held: Some(held),
            },
            ..fake.clone()
        };
        whole(&on_backups(&none));
    }
    for i in 0..2 {
        let mut h = on_backups(&fake);
        h.settings.backup.open(fake.backups.kept[i].at);
        whole(&h);
        answered(&mut h, &fake);
        whole(&h);
        let list = h.settings.backup.list(0).expect("kept");
        for i in &list.items {
            let w = f.measure(Face::Body, &i.label);
            assert!(w <= settings_pane::POP_WORDS, "{} is cut", i.label);
        }
        let title = h.settings.backup.title().expect("open");
        assert!(f.measure(Face::Title, &title) <= room, "{title} is cut");
    }
    for refuse in [
        BackupError::Busy,
        BackupError::NotThere,
        BackupError::Store,
        BackupError::Unavailable,
    ] {
        let mut h = on_backups(&fake);
        h.settings.backup.open(fake.backups.kept[0].at);
        let refusing = FakeBackups {
            refuse: Some(refuse),
            ..fake.clone()
        };
        answered(&mut h, &refusing);
        whole(&h);
        whole(&on_backups(&refusing));
    }
    // the messages: whole on the lines there are
    let fits = |said: &str| {
        let lines = f.wrap(Face::Body, said, TOAST_WORDS, TOAST_LINES);
        assert_eq!(lines.join(" "), said);
        lines.len()
    };
    use PartDone::{AtNextStart, Failed, Restored as Done};
    for how in [
        [Done, AtNextStart, Done, Done, Done],
        [Done, AtNextStart, Done, Failed, Done],
        [Done, AtNextStart, Failed, Failed, Failed],
        [Failed; 5],
    ] {
        let done = Restored {
            parts: Part::ALL.into_iter().zip(how).collect(),
            marks: (how[0] != Failed).then_some(MANY),
        };
        fits(&backup::restored(&done, "28 December 2026 at 03:00"));
    }
    // why none was made: two lines at most
    for e in [
        BackupError::Busy,
        BackupError::Scanning,
        BackupError::NoClock,
        BackupError::Store,
        BackupError::Unavailable,
        BackupError::Backlog,
        BackupError::Held(Held::StoreDamaged),
        BackupError::Held(Held::NoMarks),
        BackupError::Held(Held::Failed),
    ] {
        assert!(fits(&backup::unmade(e)) <= 2, "{e:?}");
    }
    use tern_api::library::{MarksLost, StoreRepair};
    for marks_lost in [MarksLost::Files(98_765), MarksLost::All, MarksLost::Anew] {
        let said = store::restorable(Some(StoreRepair {
            refetched: 0,
            marks_lost,
        }));
        assert_eq!(fits(&said.expect("lost")), 2);
    }
}

#[test]
fn the_parts_show_in_place_and_a_long_message_grows_up_from_its_place() {
    let f = fonts();
    let fake = FakeBackups::default();
    let mut h = on_backups(&fake);
    let at = fake.backups.kept[0].at;
    let rows = h.settings.rows(h.frost_now());
    h.settings.row = rows
        .iter()
        .position(|r| r.id == RowId::Backups)
        .expect("the row");
    h.key(Key::Select, false, NOW);
    let mut v = settled(&h);
    // the list over the rows; one made meanwhile: the lens is on the same backup at once
    let mut more = fake.clone();
    let newest = tern_api::backup::Backup {
        at: tern_api::backup::BackupAt(at.0 + 60),
        ..more.backups.kept[0].clone()
    };
    more.backups.kept.insert(0, newest);
    h.on_backup(&tern_api::backup::BackupEvent::Changed, NOW);
    answered(&mut h, &more);
    v.sync(&h, NOW);
    assert_eq!(h.settings.popup_list().map(|l| l.focus), Some(1));
    assert_eq!((v.set.popup.value, v.set.pop_lens.value), (1.0, 1.0));
    h.key(Key::Select, false, NOW);
    assert_eq!(h.settings.backup.opened(), Some(at));
    v.sync(&h, NOW);
    let first = settings_pane::tops(&h.settings.rows(h.frost_now())).0[h.settings.row];
    assert_eq!(v.set.row_lens.value, first, "the lens is there at once");
    // the message: one line where it was, more of them above it
    let glass = |h: &Home| {
        let s = scene(h, &settled(h), &f, NOW, Transfer::Sdr);
        let last = s.layers.last().expect("the message");
        let g = last.shapes.iter().find(|s| s.kind == Kind::Glass);
        g.copied().expect("its glass")
    };
    h.toast = Some(crate::home::Toast {
        text: "Nothing was restored.".to_string(),
        until: NOW * 2,
    });
    let one = glass(&h);
    h.toast = Some(crate::home::Toast {
        text: "Nothing was restored from it. ".repeat(12),
        until: NOW * 2,
    });
    let more = glass(&h);
    assert_eq!((one.h, one.y + one.h), (64.0, more.y + more.h));
    assert!(more.h > one.h && more.w <= TOAST_WORDS + 72.0);
}
