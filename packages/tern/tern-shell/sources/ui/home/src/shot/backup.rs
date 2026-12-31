// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of Settings' backups (System, Backup; `crate::backup`): the two kept, none yet, a new
//! one held back, a backup's parts, one with parts that can't be chosen, and what is said
//! after a restore.

use std::time::Duration;

use tern_api::backup::{
    Backup, BackupAt, BackupEvent, BackupRequest, Backups, Held, Marks, Part, PartDone, PartState,
    Restored,
};
use tern_api::input::Key;

use crate::backup::PLACE;
use crate::clock::Today;
use crate::home::{Action, Home};
use crate::settings::RowId;

/// 2026-12-28 03:00 UTC, and a week before; it is the 31st.
const NEWER: BackupAt = BackupAt(1_798_426_800);
const WEEK: u64 = 7 * 86_400;
const OLDER: BackupAt = BackupAt(NEWER.0 - WEEK);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupShot {
    /// The two kept, the focus on the newer.
    List,
    /// The same, a new one held back: nothing is marked any more.
    Held,
    /// None yet.
    None,
    /// The newer's parts, the sources chosen, the focus on the watched marks.
    Parts,
    /// The same, OK pressed once on Restore.
    Sure,
    /// The older's parts, the settings damaged and WireGuard not in it.
    Damaged,
    /// The newer restored whole, WireGuard not: the message on it.
    Restored,
}

impl BackupShot {
    pub fn parse(s: &str) -> Option<BackupShot> {
        Some(match s.strip_prefix("backup-")? {
            "list" => BackupShot::List,
            "held" => BackupShot::Held,
            "none" => BackupShot::None,
            "parts" => BackupShot::Parts,
            "sure" => BackupShot::Sure,
            "damaged" => BackupShot::Damaged,
            "restored" => BackupShot::Restored,
            _ => return None,
        })
    }

    /// Settings brought there, the core's answers as it would give them.
    pub fn show(self, home: &mut Home, now: Duration) {
        let today = i64::try_from(NEWER.0 + 3 * 86_400).unwrap_or(0);
        home.set_today(Some(Today::at(today, std::sync::Arc::default())));
        super::on_section(home, PLACE.0, now);
        self.answer(home, now);
        let (at, focus) = match self {
            BackupShot::None => return super::on_setting(home, &RowId::NoBackup),
            BackupShot::List | BackupShot::Held => {
                return super::on_setting(home, &RowId::Backup(NEWER));
            }
            BackupShot::Damaged => (OLDER, RowId::BackupPart(Part::Settings)),
            BackupShot::Parts => (NEWER, RowId::BackupPart(Part::Watched)),
            BackupShot::Sure | BackupShot::Restored => (NEWER, RowId::BackupRestore),
        };
        super::on_setting(home, &RowId::Backup(at));
        home.key(Key::Select, false, now);
        self.answer(home, now);
        let chosen: &[Part] = match self {
            BackupShot::Restored => &Part::ALL,
            BackupShot::Sure => &[Part::Watched, Part::Sources],
            BackupShot::Parts
            | BackupShot::Damaged
            | BackupShot::None
            | BackupShot::List
            | BackupShot::Held => &[Part::Sources],
        };
        for p in chosen {
            super::on_setting(home, &RowId::BackupPart(*p));
            home.key(Key::Select, false, now);
        }
        super::on_setting(home, &focus);
        if matches!(self, BackupShot::Sure | BackupShot::Restored) {
            home.key(Key::Select, false, now);
        }
        if self == BackupShot::Restored {
            for a in home.key(Key::Select, false, now) {
                self.reply(home, &a, now);
            }
            self.answer(home, now);
        }
    }

    /// What Home asks as the time moves on, answered.
    fn answer(self, home: &mut Home, now: Duration) {
        for a in home.tick(now).1 {
            self.reply(home, &a, now);
        }
    }

    fn reply(self, home: &mut Home, asked: &Action, now: Duration) {
        let Action::Backup(asked) = asked else {
            return;
        };
        let marks = Marks {
            changed: 9,
            gone: 2,
            since: 3,
        };
        let e = match asked {
            BackupRequest::List { id } => BackupEvent::Listed {
                id: *id,
                backups: Ok(self.backups()),
            },
            BackupRequest::Look { id, .. } => BackupEvent::Looked {
                id: *id,
                marks: Ok(marks),
            },
            BackupRequest::Restore { id, parts, .. } => BackupEvent::Restored {
                id: *id,
                done: Ok(Restored {
                    parts: parts
                        .iter()
                        .map(|p| {
                            let done = match p {
                                Part::Settings => PartDone::AtNextStart,
                                Part::WireGuard => PartDone::Failed,
                                Part::Watched | Part::Sources | Part::Library => PartDone::Restored,
                            };
                            (*p, done)
                        })
                        .collect(),
                    marks: Some(marks),
                }),
            },
        };
        home.on_backup(&e, now);
    }

    fn backups(self) -> Backups {
        if self == BackupShot::None {
            return Backups::default();
        }
        let ready = |entries| PartState::Ready { entries };
        let (gone, none) = (PartState::Damaged, PartState::Empty);
        let backup = |at, states: [PartState; 5]| Backup {
            at,
            parts: Part::ALL.into_iter().zip(states).collect(),
        };
        Backups {
            kept: vec![
                backup(NEWER, [ready(22), ready(14), ready(2), ready(1), ready(5)]),
                backup(OLDER, [ready(17), gone, ready(2), none, ready(3)]),
            ],
            held: (self == BackupShot::Held).then_some(Held::NoMarks),
        }
    }
}
