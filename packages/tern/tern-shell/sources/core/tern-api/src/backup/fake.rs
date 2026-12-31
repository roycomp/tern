// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake core's backups: two, a week apart, the older with a damaged part. Every request
//! is answered at once by the core's rules; a restore changes nothing else of the fake's.

use super::{
    Backup, BackupAt, BackupError, BackupEvent, BackupRequest, Backups, KEEP, Marks, Part,
    PartDone, PartState, Restored,
};

/// When the fake's newer backup was made (2026-12-28 03:00 UTC); the older a week before.
pub const FAKE_BACKUP: BackupAt = BackupAt(1_798_426_800);

#[derive(Clone, Debug)]
pub struct FakeBackups {
    pub backups: Backups,
    /// What [`Part::Watched`] would do, and does.
    pub marks: Marks,
    /// How a part's restoring goes, for those that don't go well.
    pub done: Vec<(Part, PartDone)>,
    /// What every request is refused with, when set.
    pub refuse: Option<BackupError>,
    /// When the next one asked for is made: an hour after the newest each time.
    pub next: BackupAt,
}

impl Default for FakeBackups {
    fn default() -> FakeBackups {
        let ready = |entries| PartState::Ready { entries };
        let older = BackupAt(FAKE_BACKUP.0 - super::EVERY.as_secs());
        let kept = [
            (
                FAKE_BACKUP,
                [ready(22), ready(14), ready(2), ready(1), ready(5)],
            ),
            (
                older,
                [
                    ready(17),
                    PartState::Damaged,
                    ready(2),
                    PartState::Empty,
                    ready(3),
                ],
            ),
        ]
        .map(|(at, states)| Backup {
            at,
            parts: Part::ALL.into_iter().zip(states).collect(),
        });
        FakeBackups {
            backups: Backups {
                kept: kept.to_vec(),
                held: None,
            },
            marks: Marks {
                changed: 9,
                gone: 2,
                since: 3,
            },
            done: Vec::new(),
            refuse: None,
            next: BackupAt(FAKE_BACKUP.0 + 3600),
        }
    }
}

impl FakeBackups {
    /// Whether `part` of the backup `at` can be restored.
    fn ready(&self, at: BackupAt, part: Part) -> bool {
        self.backups.kept.iter().filter(|b| b.at == at).any(|b| {
            b.parts
                .iter()
                .any(|(p, s)| *p == part && matches!(s, PartState::Ready { .. }))
        })
    }

    /// The answer to `r`; `playing`: a file is open.
    pub fn request(&mut self, r: &BackupRequest, playing: bool) -> BackupEvent {
        if let Some(e) = self.refuse {
            return r.refused(e);
        }
        match r {
            BackupRequest::List { id } => BackupEvent::Listed {
                id: *id,
                backups: Ok(self.backups.clone()),
            },
            BackupRequest::Look { id, backup } if self.ready(*backup, Part::Watched) => {
                BackupEvent::Looked {
                    id: *id,
                    marks: Ok(self.marks),
                }
            }
            BackupRequest::Restore { .. } | BackupRequest::Make { .. } if playing => {
                r.refused(BackupError::Busy)
            }
            BackupRequest::Make { id } => {
                let at = self.next;
                self.next = BackupAt(at.0 + 3600);
                let parts = self.backups.kept.first().map_or_else(
                    || {
                        Part::ALL
                            .map(|p| (p, PartState::Ready { entries: 1 }))
                            .to_vec()
                    },
                    |b| b.parts.clone(),
                );
                self.backups.kept.insert(0, Backup { at, parts });
                self.backups.kept.truncate(KEEP);
                self.backups.held = None;
                BackupEvent::Made {
                    id: *id,
                    made: Ok(at),
                }
            }
            BackupRequest::Restore { id, backup, parts }
                if !parts.is_empty() && parts.iter().all(|p| self.ready(*backup, *p)) =>
            {
                let how = |p: Part| {
                    let set = self.done.iter().find(|(q, _)| *q == p);
                    set.map_or(PartDone::Restored, |(_, d)| *d)
                };
                let parts: Vec<(Part, PartDone)> = Part::ALL
                    .into_iter()
                    .filter(|p| parts.contains(p))
                    .map(|p| (p, how(p)))
                    .collect();
                let watched = parts
                    .iter()
                    .any(|(p, d)| *p == Part::Watched && *d != PartDone::Failed);
                BackupEvent::Restored {
                    id: *id,
                    done: Ok(Restored {
                        parts,
                        marks: watched.then_some(self.marks),
                    }),
                }
            }
            BackupRequest::Look { .. } | BackupRequest::Restore { .. } => {
                r.refused(BackupError::NotThere)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{BackupId, KEEP};
    use super::*;

    #[test]
    fn a_restore_does_the_parts_asked_and_refuses_what_isn_t_ready() {
        let mut f = FakeBackups::default();
        assert_eq!(f.backups.kept.len(), KEEP);
        let id = BackupId(7);
        let ask = |backup, parts: &[Part]| BackupRequest::Restore {
            id,
            backup,
            parts: parts.to_vec(),
        };
        f.done = vec![(Part::Settings, PartDone::AtNextStart)];
        let r = ask(FAKE_BACKUP, &[Part::Settings, Part::Watched]);
        assert_eq!(
            f.request(&r, false),
            BackupEvent::Restored {
                id,
                done: Ok(Restored {
                    parts: vec![
                        (Part::Watched, PartDone::Restored),
                        (Part::Settings, PartDone::AtNextStart)
                    ],
                    marks: Some(f.marks),
                }),
            }
        );
        assert_eq!(f.request(&r, true), r.refused(BackupError::Busy));
        let older = f.backups.kept[1].at;
        for r in [
            ask(older, &[Part::Settings]),
            ask(older, &[Part::WireGuard]),
            ask(FAKE_BACKUP, &[]),
            ask(BackupAt(1), &[Part::Watched]),
        ] {
            assert_eq!(f.request(&r, false), r.refused(BackupError::NotThere));
        }
    }

    #[test]
    fn one_asked_for_takes_the_oldests_place() {
        let mut f = FakeBackups::default();
        let make = |n| BackupRequest::Make { id: BackupId(n) };
        assert_eq!(
            f.request(&make(1), true),
            make(1).refused(BackupError::Busy)
        );
        assert_eq!(f.backups.kept[0].at, FAKE_BACKUP);
        let at = BackupAt(FAKE_BACKUP.0 + 3600);
        assert_eq!(
            f.request(&make(2), false),
            BackupEvent::Made {
                id: BackupId(2),
                made: Ok(at)
            }
        );
        let kept: Vec<BackupAt> = f.backups.kept.iter().map(|b| b.at).collect();
        assert_eq!(kept, [at, FAKE_BACKUP]);
    }
}
