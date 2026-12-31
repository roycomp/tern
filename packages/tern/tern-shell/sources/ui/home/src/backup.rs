// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The weekly backups as Settings shows them (System, Backup; docs/ui/design.md, "Settings";
//! `tern_api::backup`), as decisions, rows and words, no drawing.
//!
//! In the section a row per backup kept, by its day ([`day_words`]), and why no new one is
//! made when the core holds it back. OK on a backup puts its parts in the rows' place: a
//! switch each, off at first (one the backup hasn't, or that can't be read, is inactive),
//! then "Restore", which asks for OK again. Left or Back return to the section's rows on that
//! backup.
//!
//! The list is asked as the section comes into view and again when the core says it changed;
//! what restoring the watched marks would do, as a backup is opened and after a restore; both
//! again [`BUSY_AGAIN`] after a busy core ([`BackupView::due`]). An answer to anything but the
//! last question is dropped. A restore under way is kept when Settings closes, so how it went
//! is said wherever Home is by then ([`restored`]).
//!
//! After a repair of the library's database that lost marks the list is asked too: with the
//! marks in a backup kept, the message on it says where to restore them
//! (`crate::store::restorable`).

use std::sync::Arc;
use std::time::Duration;

use tern_api::backup::{
    Backup, BackupAt, BackupError, BackupEvent, BackupId, BackupRequest, Backups, Held, Marks,
    Part, PartDone, PartState, Restored,
};

use crate::clock::{Today, hh_mm};
use crate::library::words;
use crate::requests::BUSY_AGAIN;
use crate::settings::{Control, Row, RowId, RowKind};

/// Where the rows are in Settings: the section and the category.
pub const PLACE: (&str, &str) = ("System", "Backup");
/// The line under a backup's row.
pub const NOTE: &str = "Tern saves a backup once a week and keeps the last two. It holds what \
                        can't be downloaded again.";
/// None kept yet; the list on its way; not to be had.
pub const NONE: &str = "No backup yet";
pub const NONE_NOTE: &str = "The first one is made by itself soon.";
pub const LOOKING: &str = "Looking for backups\u{2026}";
pub const UNREAD: &str = "The backups can't be shown";
/// The heading over a backup's parts.
pub const CHOOSE: &str = "Choose what to restore";
/// The last row's labels, and the lines under it.
pub const RESTORE: &str = "Restore";
pub const SURE: &str = "Press OK again to restore";
pub const RESTORING: &str = "Restoring\u{2026}";
pub const NOTHING_CHOSEN: &str = "Switch on at least one part first.";
pub const RESTORE_NOTE: &str = "Only what is switched on is restored. The rest stays as it is.";
pub const RESTORING_NOTE: &str = "This can take a moment. You can leave Settings meanwhile.";
/// A part that can't be chosen: its value and the line under it.
pub const EMPTY: &str = "Not in this backup";
pub const EMPTY_NOTE: &str = "There was nothing of it when this backup was made.";
pub const DAMAGED: &str = "Can't be read";
pub const DAMAGED_NOTE: &str = "This part of the backup is damaged. The others can still be \
                                restored.";
/// The watched marks' line until the core has said what restoring them does.
pub const COUNTING: &str = "Looking at what this would change\u{2026}";

/// A message shows this long at least, and this much for each of its characters.
const SAID_FOR: Duration = Duration::from_secs(8);
const SAID_EACH: Duration = Duration::from_millis(60);

/// How long `text` shows as a message: no one waits for it, and it can be long.
pub fn said_for(text: &str) -> Duration {
    let n = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
    SAID_EACH.saturating_mul(n).max(SAID_FOR)
}

/// A question to the core: when it is to be asked, the last one asked while it waits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Question {
    due: Option<Duration>,
    waits: Option<BackupId>,
}

impl Question {
    /// To be asked now; an answer still on its way is dropped.
    fn want(&mut self) {
        *self = Question {
            due: Some(Duration::ZERO),
            waits: None,
        };
    }

    fn is_due(&self, now: Duration) -> bool {
        self.due.is_some_and(|at| now >= at)
    }

    fn asked(&mut self, id: BackupId) {
        *self = Question {
            due: None,
            waits: Some(id),
        };
    }

    /// Whether `id` answers it (it waits no more); one refused by a busy core is asked again.
    fn answers(&mut self, id: BackupId, error: Option<BackupError>, now: Duration) -> bool {
        if self.waits != Some(id) {
            return false;
        }
        self.waits = None;
        if error == Some(BackupError::Backlog) {
            self.due = Some(now + BUSY_AGAIN);
        }
        true
    }
}

/// A backup opened: its parts in the rows' place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Open {
    at: BackupAt,
    /// The parts switched on.
    chosen: Vec<Part>,
    look: Question,
    /// What restoring the watched marks does, as last answered.
    marks: Option<Result<Marks, BackupError>>,
}

/// A restore the core is at: its id, the day of its backup in words.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Restoring {
    id: BackupId,
    at: BackupAt,
    day: String,
}

/// The backups, as their rows show them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupView {
    last_id: u64,
    /// The day where the box is (none before its clock is set).
    today: Option<Today>,
    /// The section shows.
    shown: bool,
    list: Question,
    found: Option<Result<Backups, BackupError>>,
    open: Option<Open>,
    /// Restore pressed once: OK again restores.
    sure: bool,
    restoring: Option<Restoring>,
    /// What to say of a repair of the database if a backup has the marks it lost.
    repaired: Option<String>,
}

impl BackupView {
    fn mint(&mut self) -> BackupId {
        self.last_id += 1;
        BackupId(self.last_id)
    }

    /// The backups kept, the newest first.
    fn kept(&self) -> &[Backup] {
        match &self.found {
            Some(Ok(b)) => &b.kept,
            Some(Err(_)) | None => &[],
        }
    }

    /// The time moved on, the section showing or not: what to ask of the core now.
    pub fn due(&mut self, shows: bool, now: Duration) -> Vec<BackupRequest> {
        if shows && !self.shown {
            self.list.want();
        }
        self.shown = shows;
        let mut out = Vec::new();
        if self.list.is_due(now) && (shows || self.repaired.is_some()) {
            let id = self.mint();
            self.list.asked(id);
            out.push(BackupRequest::List { id });
        }
        let look = self.open.as_ref().filter(|o| o.look.is_due(now));
        if let Some(backup) = look.map(|o| o.at) {
            let id = self.mint();
            if let Some(o) = self.open.as_mut() {
                o.look.asked(id);
            }
            out.push(BackupRequest::Look { id, backup });
        }
        out
    }

    /// The day where the box is now: whether it changed.
    pub fn set_today(&mut self, today: Option<&Today>) -> bool {
        let changed = self.today.as_ref() != today;
        if changed {
            self.today = today.cloned();
        }
        changed
    }

    /// The database was repaired and marks were lost: `said` is said once a backup is known
    /// to have them.
    pub fn after_repair(&mut self, said: Option<String>) {
        if said.is_some() {
            self.repaired = said;
            self.list.want();
        }
    }

    /// The core's news of the backups, at `now`: a message to say.
    pub fn answered(&mut self, e: &BackupEvent, now: Duration) -> Option<String> {
        match e {
            BackupEvent::Changed => {
                // the next time the section shows it is asked anyway
                if self.shown || self.repaired.is_some() {
                    self.list.want();
                }
                None
            }
            BackupEvent::Listed { id, backups } => {
                let error = backups.as_ref().err().copied();
                if !self.list.answers(*id, error, now) || error == Some(BackupError::Backlog) {
                    return None;
                }
                self.found = Some(backups.clone());
                self.fit_open();
                let has_marks = self.kept().iter().any(|b| {
                    matches!(
                        state(b, Part::Watched),
                        PartState::Ready { entries } if entries > 0
                    )
                });
                self.repaired.take().filter(|_| has_marks)
            }
            BackupEvent::Looked { id, marks } => {
                let error = marks.as_ref().err().copied();
                if let Some(o) = self.open.as_mut()
                    && o.look.answers(*id, error, now)
                    && error != Some(BackupError::Backlog)
                {
                    o.marks = Some(*marks);
                }
                None
            }
            BackupEvent::Restored { id, done } => {
                let r = self.restoring.take_if(|r| r.id == *id)?;
                match done {
                    Ok(done) => {
                        if let Some(o) = self.open.as_mut().filter(|o| o.at == r.at) {
                            // what couldn't be restored stays chosen, to be tried again
                            o.chosen
                                .retain(|p| done.parts.contains(&(*p, PartDone::Failed)));
                        }
                        // the library isn't as it was: what the marks would do now
                        self.look();
                        Some(restored(done, &r.day))
                    }
                    Err(e) => {
                        if *e == BackupError::NotThere {
                            self.list.want();
                        }
                        Some(format!("{} Nothing was restored.", refusal(*e)))
                    }
                }
            }
        }
    }

    /// The backup opened as the list has it now: closed when it isn't kept any more, a part
    /// that can't be restored any more not chosen.
    fn fit_open(&mut self) {
        let Some(at) = self.open.as_ref().map(|o| o.at) else {
            return;
        };
        let backup = self.kept().iter().find(|b| b.at == at).cloned();
        match (backup, self.open.as_mut()) {
            (Some(b), Some(o)) => o.chosen.retain(|p| ready(state(&b, *p))),
            (None, _) | (_, None) => self.close(),
        }
    }

    /// What restoring the opened backup's marks would do, asked (again) if it has them.
    fn look(&mut self) {
        let Some(at) = self.open.as_ref().map(|o| o.at) else {
            return;
        };
        let backup = self.kept().iter().find(|b| b.at == at);
        let has = backup.is_some_and(|b| ready(state(b, Part::Watched)));
        if let Some(o) = self.open.as_mut().filter(|_| has) {
            o.marks = None;
            o.look.want();
        }
    }

    /// OK on a backup: its parts, none chosen.
    pub fn open(&mut self, at: BackupAt) {
        if !self.kept().iter().any(|b| b.at == at) {
            return;
        }
        self.open = Some(Open {
            at,
            chosen: Vec::new(),
            look: Question::default(),
            marks: None,
        });
        self.sure = false;
        self.look();
    }

    /// The backup whose parts show.
    pub fn opened(&self) -> Option<BackupAt> {
        self.open.as_ref().map(|o| o.at)
    }

    /// The parts closed, what was chosen forgotten; a restore under way goes on.
    pub fn close(&mut self) {
        self.open = None;
        self.sure = false;
    }

    /// Restore asked about once let be; whether it was.
    pub fn let_be(&mut self) -> bool {
        std::mem::take(&mut self.sure)
    }

    /// OK on a part: chosen, or not any more (nothing for one that can't be, nor while a
    /// restore runs).
    pub fn toggle(&mut self, part: Part) {
        if self.restoring.is_some() {
            return;
        }
        let Some(o) = self.open.as_ref() else {
            return;
        };
        let backup = self.kept().iter().find(|b| b.at == o.at);
        if !backup.is_some_and(|b| ready(state(b, part))) {
            return;
        }
        if let Some(o) = self.open.as_mut() {
            if o.chosen.contains(&part) {
                o.chosen.retain(|p| *p != part);
            } else {
                o.chosen.push(part);
            }
        }
    }

    /// OK on Restore (`sure`: it had just asked for OK again): what to ask of the core.
    pub fn restore(&mut self, sure: bool) -> Option<BackupRequest> {
        let o = self.open.as_ref()?;
        if self.restoring.is_some() || o.chosen.is_empty() {
            return None;
        }
        if !sure {
            self.sure = true;
            return None;
        }
        let backup = o.at;
        let parts = Part::ALL
            .into_iter()
            .filter(|p| o.chosen.contains(p))
            .collect();
        let day = self.day(backup);
        let id = self.mint();
        self.restoring = Some(Restoring {
            id,
            at: backup,
            day,
        });
        Some(BackupRequest::Restore { id, backup, parts })
    }

    /// A backup's day in words, beside the others kept.
    fn day(&self, at: BackupAt) -> String {
        day_words(at, self.kept(), self.today.as_ref())
    }

    /// The pane's title while a backup's parts show.
    pub fn title(&self) -> Option<String> {
        self.opened().map(|at| self.label(at))
    }

    fn label(&self, at: BackupAt) -> String {
        format!("Restore from {}", self.day(at))
    }

    /// The row the focus goes to when its own went: the newest backup's.
    pub fn first(&self) -> RowId {
        self.kept()
            .first()
            .map_or(RowId::NoBackup, |b| RowId::Backup(b.at))
    }

    /// The category's rows: a backup each, and why no new one was made.
    pub fn rows(&self) -> Vec<Row> {
        let (held, mut out) = match &self.found {
            None => (None, vec![none(LOOKING, NOTE.to_string())]),
            Some(Err(e)) => (None, vec![none(UNREAD, refusal(*e).to_string())]),
            Some(Ok(b)) if b.kept.is_empty() => {
                let note = b
                    .held
                    .map_or(NONE_NOTE.to_string(), |h| held_lines(h).join(" "));
                (b.held, vec![none(NONE, note)])
            }
            Some(Ok(b)) => {
                let row = |b: &Backup| Row {
                    control: Control::Opens,
                    ..row(RowId::Backup(b.at), self.label(b.at), NOTE.to_string())
                };
                (b.held, b.kept.iter().map(row).collect())
            }
        };
        for (i, line) in held.map(held_lines).unwrap_or_default().iter().enumerate() {
            out.push(Row {
                id: RowId::Heading(format!("backup-held-{i}")),
                ..Row::heading(RowKind::Warn, line, String::new())
            });
        }
        out
    }

    /// The opened backup's rows: its parts, then Restore.
    pub fn part_rows(&self) -> Option<Vec<Row>> {
        let o = self.open.as_ref()?;
        let b = self.kept().iter().find(|b| b.at == o.at)?;
        let running = self.restoring.is_some();
        let mut out = vec![Row::heading(RowKind::Category, CHOOSE, String::new())];
        for part in Part::ALL {
            let id = RowId::BackupPart(part);
            let label = label(part).to_string();
            out.push(match state(b, part) {
                PartState::Ready { entries } => {
                    let on = o.chosen.contains(&part);
                    Row {
                        value: amount(part, entries),
                        control: Control::SwitchState { on, warn: false },
                        dim: running,
                        ..row(id, label, self.part_note(o, part))
                    }
                }
                PartState::Empty => Row {
                    value: EMPTY.to_string(),
                    control: Control::Text,
                    dim: true,
                    ..row(id, label, EMPTY_NOTE.to_string())
                },
                PartState::Damaged => Row {
                    value: DAMAGED.to_string(),
                    control: Control::Text,
                    dim: true,
                    ..row(id, label, DAMAGED_NOTE.to_string())
                },
            });
        }
        let (label, note) = if running {
            (RESTORING, RESTORING_NOTE)
        } else if o.chosen.is_empty() {
            (RESTORE, NOTHING_CHOSEN)
        } else if self.sure {
            (SURE, RESTORE_NOTE)
        } else {
            (RESTORE, RESTORE_NOTE)
        };
        out.push(Row {
            control: if label == SURE {
                Control::Sure
            } else {
                Control::None
            },
            dim: running || o.chosen.is_empty(),
            ..row(RowId::BackupRestore, label.to_string(), note.to_string())
        });
        Some(out)
    }

    /// The line under a part that can be chosen: what restoring it does.
    fn part_note(&self, o: &Open, part: Part) -> String {
        let day = self.day(o.at);
        match part {
            Part::Watched => match &o.marks {
                None => COUNTING.to_string(),
                Some(Ok(m)) => would(m, &day),
                Some(Err(e)) => format!("{} What this would change can't be told.", refusal(*e)),
            },
            Part::Settings => format!(
                "Every setting goes back to how it was on {day}, with the keys and accounts. \
                 SSH's password is in no backup."
            ),
            Part::Sources => format!(
                "The media sources and their passwords from {day} take the place of today's."
            ),
            Part::WireGuard => "Its config takes the place of today's. It is switched on if it \
                                was on, never off."
                .to_string(),
            Part::Library => "The artwork you picked, when each file was added, what your folders \
                              hold and the titles you asked for."
                .to_string(),
        }
    }
}

/// A row that can take the focus, with nothing at its right.
fn row(id: RowId, label: String, note: String) -> Row {
    Row {
        id,
        kind: RowKind::Setting,
        label,
        value: String::new(),
        detail: String::new(),
        control: Control::None,
        dim: false,
        indent: false,
        note,
    }
}

/// The category's one inactive row, where no backup can be chosen.
fn none(label: &str, note: String) -> Row {
    Row {
        dim: true,
        ..row(RowId::NoBackup, label.to_string(), note)
    }
}

/// How `part` of `b` reads (one the core didn't tell of isn't in it).
fn state(b: &Backup, part: Part) -> PartState {
    b.parts
        .iter()
        .find(|(p, _)| *p == part)
        .map_or(PartState::Empty, |(_, s)| *s)
}

fn ready(s: PartState) -> bool {
    matches!(s, PartState::Ready { .. })
}

/// A part's name on its row.
fn label(part: Part) -> &'static str {
    match part {
        Part::Watched => "Watched marks and resume points",
        Part::Settings => "Settings and accounts",
        Part::Sources => "Media sources",
        Part::WireGuard => "WireGuard",
        Part::Library => "Artwork choices and dates added",
    }
}

/// The same within a sentence.
fn named(part: Part) -> &'static str {
    match part {
        Part::Watched => "watched marks and resume points",
        Part::Settings => "settings and accounts",
        Part::Sources => "media sources",
        Part::WireGuard => "WireGuard",
        Part::Library => "artwork choices and dates added",
    }
}

/// `1 title`, `22 titles`.
fn count(n: u32, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// How much of a part there is, where that says something.
fn amount(part: Part, entries: u32) -> String {
    match part {
        Part::Watched => count(entries, "title"),
        Part::Sources => count(entries, "source"),
        Part::Settings | Part::WireGuard | Part::Library => String::new(),
    }
}

/// A backup's day where the box is: `28 December`, its year when it isn't this one's (or
/// this one isn't known), its time when another kept is of the same day: `28 December at
/// 03:00`. Before the box's clock is set, by UTC.
pub fn day_words(at: BackupAt, kept: &[Backup], today: Option<&Today>) -> String {
    let i = i64::try_from(at.0).unwrap_or(i64::MAX);
    let utc = Today::at(i, Arc::default());
    let clock = today.unwrap_or(&utc);
    let day = clock.day_of(at.0);
    let date = day.date();
    let mut said = if today.is_some_and(|t| t.day.date().year == date.year) {
        words::day_month(date)
    } else {
        words::date(date)
    };
    if kept
        .iter()
        .any(|b| b.at != at && clock.day_of(b.at.0) == day)
    {
        said.push_str(" at ");
        said.push_str(&hh_mm(clock.second_of(at.0)));
    }
    said
}

/// Why no new backup was made, a line each.
fn held_lines(h: Held) -> Vec<&'static str> {
    match h {
        Held::StoreDamaged => {
            vec!["No new backup was made: the library database is damaged. Check it in Media."]
        }
        Held::NoMarks => vec![
            "No new backup was made: nothing is marked as watched any more, but the last backup \
             has marks.",
            "You can restore them here.",
        ],
        Held::Failed => vec!["The last backup couldn't be saved. Tern tries again by itself."],
    }
}

/// Why the core didn't do what was asked, as a sentence.
fn refusal(e: BackupError) -> &'static str {
    match e {
        BackupError::Busy => "Stop what is playing first.",
        BackupError::NotThere => "That isn't in the backups any more.",
        BackupError::Store => "The library database can't be used. Check it in Media.",
        BackupError::Unavailable => "The backups can't be read on this box.",
        BackupError::Backlog => "Tern is busy, try again in a moment.",
    }
}

/// The titles added since and those gone, a sentence each, those there are none of left out
/// (`counted`: a sentence on titles stands before them); `kept`: it is done.
fn others(m: &Marks, mut counted: bool, kept: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut titles = |n: u32| {
        if std::mem::replace(&mut counted, true) {
            n.to_string()
        } else {
            count(n, "title")
        }
    };
    if m.since > 0 {
        let who = titles(m.since);
        out.push(match (m.since, kept) {
            (1, false) => format!("{who} added since keeps its marks."),
            (1, true) => format!("{who} added since kept its marks."),
            (_, false) => format!("{who} added since keep their marks."),
            (_, true) => format!("{who} added since kept their marks."),
        });
    }
    if m.gone > 0 {
        let who = titles(m.gone);
        out.push(if m.gone == 1 {
            format!("{who} is no longer in your library: its marks come back if it does.")
        } else {
            format!("{who} are no longer in your library: their marks come back if they do.")
        });
    }
    out
}

/// What restoring the watched marks of the backup of `day` would do.
fn would(m: &Marks, day: &str) -> String {
    let mut out = match m.changed {
        0 if m.since == 0 && m.gone == 0 => {
            return format!("Nothing would change: every title is as it was on {day}.");
        }
        0 => Vec::new(),
        1 => vec![format!(
            "1 title goes back to how it was on {day}, also if it was watched since."
        )],
        n => vec![format!(
            "{n} titles go back to how they were on {day}, also those watched since."
        )],
    };
    out.extend(others(m, m.changed > 0, false));
    out.join(" ")
}

/// How a restore from the backup of `day` went, for the message.
pub fn restored(done: &Restored, day: &str) -> String {
    let of = |failed: bool| -> Vec<Part> {
        let parts = done.parts.iter();
        parts
            .filter(|(_, d)| (*d == PartDone::Failed) == failed)
            .map(|(p, _)| *p)
            .collect()
    };
    let list = |parts: &[Part]| {
        let names: Vec<&str> = parts.iter().map(|p| named(*p)).collect();
        names.join(", ")
    };
    let (well, failed) = (of(false), of(true));
    let mut out = Vec::new();
    if !well.is_empty() {
        out.push(format!("Restored from {day}: {}.", list(&well)));
    }
    if let Some(m) = &done.marks {
        out.push(match m.changed {
            0 => "No title's marks had to change.".to_string(),
            1 => "1 title went back to how it was.".to_string(),
            n => format!("{n} titles went back to how they were."),
        });
        out.extend(others(m, m.changed > 0, true));
    }
    match failed.as_slice() {
        [] => {}
        [Part::WireGuard] => {
            out.push("WireGuard couldn't be restored and is as it was.".to_string())
        }
        [p] => out.push(format!(
            "{} couldn't be restored and are as they were.",
            label(*p)
        )),
        more => out.push(format!(
            "These couldn't be restored and are as they were: {}.",
            list(more)
        )),
    }
    if done.parts.iter().any(|(_, d)| *d == PartDone::AtNextStart) {
        out.push(RESTART.to_string());
    }
    out.join(" ")
}

/// Said when some of a restore is taken at the next start.
pub const RESTART: &str = "Restart Tern to use all of it (Power, Reboot).";

/// The journal's line on a request, for one that changes something: counts only.
pub fn asked_line(r: &BackupRequest) -> Option<String> {
    match r {
        BackupRequest::Restore { parts, .. } => {
            Some(format!("backup: a restore asked, parts: {}", parts.len()))
        }
        BackupRequest::List { .. } | BackupRequest::Look { .. } => None,
    }
}

/// The journal's line on the core's news: counts only.
pub fn news_line(e: &BackupEvent) -> Option<String> {
    let counts = |m: &Marks| {
        format!(
            "{} titles changed, {} gone, {} added since",
            m.changed, m.gone, m.since
        )
    };
    match e {
        BackupEvent::Changed | BackupEvent::Looked { .. } => None,
        BackupEvent::Listed { backups: Ok(b), .. } => Some(match b.held {
            None => format!("backup: {} kept", b.kept.len()),
            Some(h) => format!("backup: {} kept, a new one held back: {h:?}", b.kept.len()),
        }),
        BackupEvent::Listed {
            backups: Err(e), ..
        } => Some(format!("backup: not listed: {e:?}")),
        BackupEvent::Restored { done: Ok(d), .. } => {
            let parts = d.parts.iter();
            let failed = parts.filter(|(_, d)| *d == PartDone::Failed).count();
            let mut said = format!(
                "backup: parts restored: {}, not: {failed}",
                d.parts.len() - failed
            );
            if let Some(m) = &d.marks {
                said.push_str("; ");
                said.push_str(&counts(m));
            }
            Some(said)
        }
        BackupEvent::Restored { done: Err(e), .. } => {
            Some(format!("backup: nothing restored: {e:?}"))
        }
    }
}

#[cfg(test)]
mod tests;
