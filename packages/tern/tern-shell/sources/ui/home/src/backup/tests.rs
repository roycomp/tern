// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The backups' words: the days, the counts at none, one and many, what a restore would do
//! and did. What the keys and the core's answers do is tested through the front
//! (`crate::front`).

use super::*;
use crate::clock::Zone;

const DAY: u64 = 86_400;
/// 2026-12-28 03:00 UTC.
const AT: u64 = 1_798_426_800;

fn kept(at: &[u64]) -> Vec<Backup> {
    let one = |at: &u64| Backup {
        at: BackupAt(*at),
        parts: Vec::new(),
    };
    at.iter().map(one).collect()
}

fn marks(changed: u32, since: u32, gone: u32) -> Marks {
    Marks {
        changed,
        gone,
        since,
    }
}

#[test]
fn a_backup_is_named_by_its_day_where_the_box_is() {
    let day = |at: u64, others: &[u64], now: u64, tz: &str| {
        let today = Today::at(now as i64, Arc::new(Zone::of_rule(tz)));
        day_words(BackupAt(at), &kept(others), Some(&today))
    };
    let both = [AT, AT - 7 * DAY];
    assert_eq!(day(AT, &both, AT + DAY, "UTC0"), "28 December");
    assert_eq!(day(AT - 7 * DAY, &both, AT + DAY, "UTC0"), "21 December");
    // west of UTC it was the evening before
    assert_eq!(day(AT, &both, AT + DAY, "EST5"), "27 December");
    // the new year there, not in UTC: another year's backup says its own
    let eve = AT + 3 * DAY + 20 * 3600;
    assert_eq!(day(AT, &both, eve, "UTC0"), "28 December");
    assert_eq!(day(AT, &both, eve, "CET-1"), "28 December 2026");
    // two of one day: the time too, there
    let twice = [AT, AT - 2 * 3600];
    assert_eq!(day(AT, &twice, AT + DAY, "UTC0"), "28 December at 03:00");
    assert_eq!(
        day(twice[1], &twice, AT + DAY, "UTC0"),
        "28 December at 01:00"
    );
    assert_eq!(
        day(AT, &twice, AT + 30 * DAY, "CET-1"),
        "28 December 2026 at 04:00"
    );
    // west of UTC, 22:00 and 20:00 of the day before
    assert_eq!(day(AT, &twice, AT + DAY, "EST5"), "27 December at 22:00");
    // before the box's clock is set: UTC, the year said; any number is a day
    assert_eq!(
        day_words(BackupAt(AT), &kept(&both), None),
        "28 December 2026"
    );
    assert!(!day_words(BackupAt(u64::MAX), &[], None).is_empty());
    // in the list to choose from the time is always said, on the row never
    let today = |now: u64, tz: &str| Today::at(now as i64, Arc::new(Zone::of_rule(tz)));
    for (now, tz, date, time) in [
        (AT + DAY, "UTC0", "28 December", "28 December at 03:00"),
        (AT + DAY, "EST5", "27 December", "27 December at 22:00"),
        (
            AT + 30 * DAY,
            "CET-1",
            "28 December 2026",
            "28 December 2026 at 04:00",
        ),
    ] {
        let today = today(now, tz);
        assert_eq!(date_words(BackupAt(AT), Some(&today)), date);
        assert_eq!(day_time(BackupAt(AT), Some(&today)), time);
    }
    assert_eq!(day_time(BackupAt(AT), None), "28 December 2026 at 03:00");
}

#[test]
fn what_the_marks_restore_would_do_is_said_without_what_is_none() {
    let day = "28 December";
    for (m, said) in [
        (
            marks(9, 3, 2),
            "9 titles go back to how they were on 28 December, also those watched since. 3 \
             added since keep their marks. 2 are no longer in your library: their marks come \
             back if they do.",
        ),
        (
            marks(1, 1, 1),
            "1 title goes back to how it was on 28 December, also if it was watched since. 1 \
             added since keeps its marks. 1 is no longer in your library: its marks come back \
             if it does.",
        ),
        (
            marks(2, 0, 0),
            "2 titles go back to how they were on 28 December, also those watched since.",
        ),
        (
            marks(0, 0, 0),
            "Nothing would change: every title is as it was on 28 December.",
        ),
        (
            marks(0, 3, 2),
            "3 titles added since keep their marks. 2 are no longer in your library: their \
             marks come back if they do.",
        ),
        (
            marks(0, 0, 1),
            "1 title is no longer in your library: its marks come back if it does.",
        ),
    ] {
        assert_eq!(would(&m, day), said);
    }
    assert_eq!(
        [0, 1, 2].map(|n| amount(Part::Watched, n)),
        ["0 titles", "1 title", "2 titles"]
    );
    assert_eq!(
        [1, 2].map(|n| amount(Part::Sources, n)),
        ["1 source", "2 sources"]
    );
    assert_eq!(amount(Part::Settings, 14), "");
}

#[test]
fn what_a_restore_did_is_said_with_what_failed_and_what_waits_for_a_restart() {
    use PartDone::{AtNextStart, Failed, Restored as Done};
    let said = |parts: &[(Part, PartDone)], marks| {
        restored(
            &Restored {
                parts: parts.to_vec(),
                marks,
            },
            "28 December",
        )
    };
    assert_eq!(
        said(&[(Part::Watched, Done)], Some(marks(9, 3, 2))),
        "Restored from 28 December: watched marks and resume points. 9 titles went back to how \
         they were. 3 added since kept their marks. 2 are no longer in your library: their \
         marks come back if they do."
    );
    assert_eq!(
        said(&[(Part::Watched, Done)], Some(marks(1, 1, 0))),
        "Restored from 28 December: watched marks and resume points. 1 title went back to how \
         it was. 1 added since kept its marks."
    );
    assert_eq!(
        said(&[(Part::Watched, Done)], Some(marks(0, 0, 1))),
        "Restored from 28 December: watched marks and resume points. No title's marks had to \
         change. 1 title is no longer in your library: its marks come back if it does."
    );
    assert_eq!(
        said(
            &[(Part::Settings, AtNextStart), (Part::Sources, Failed)],
            None
        ),
        "Restored from 28 December: settings and accounts. Media sources couldn't be restored \
         and are as they were. Restart Tern to use all of it (Power, Reboot)."
    );
    assert_eq!(
        said(&[(Part::WireGuard, Failed)], None),
        "WireGuard couldn't be restored and is as it was."
    );
    assert_eq!(
        said(&[(Part::Sources, Failed), (Part::Library, Failed)], None),
        "These couldn't be restored and are as they were: media sources, artwork choices and \
         dates added."
    );
}

#[test]
fn a_message_shows_as_long_as_it_takes_to_read() {
    assert_eq!(said_for("Short."), SAID_FOR);
    assert_eq!(said_for(&"x".repeat(300)), Duration::from_secs(18));
}
