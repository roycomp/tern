// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The check and the repair of the library's database as Settings shows them (Media, Library,
//! the last row; docs/ui/design.md, "Settings"), as decisions and words, no drawing.
//!
//! One row does both ([`StoreCheck`]): OK checks at once, since a check changes nothing; when
//! it found damage the row becomes the repair's, and OK asks for OK again (any other key lets
//! it be), the second OK repairs: the program restarts, and the one started next says how it
//! went ([`repaired`], a message on Home). What a check found is kept while Settings stays
//! open, and forgotten as it closes; one still running then is kept until its answer has been
//! seen, so leaving and coming back never loses it.

use tern_api::library::{LibraryError, LibraryRequest, MarksLost, StoreHealth, StoreRepair};

use crate::library::words;

/// The row's labels.
pub const CHECK: &str = "Check the library database";
pub const CHECKING: &str = "Checking\u{2026}";
pub const REPAIR: &str = "Repair the library database";
pub const SURE: &str = "Press OK again to repair and restart Tern";
pub const REPAIRING: &str = "Repairing\u{2026}";
/// The lines under the rows.
pub const CHECK_NOTE: &str = "Looks for damage in Tern's record of your library, what you've \
                              watched and where you left off. It changes nothing.";
pub const CHECKING_NOTE: &str = "Reading all of it. This can take a moment.";
pub const SOUND_NOTE: &str = "No problems found.";
pub const DAMAGED_NOTE: &str = "Part of it is damaged, but watched marks and resume points are \
                                fine. Repairing restarts Tern and takes a few seconds.";
pub const MARKS_NOTE: &str = "It is damaged, and some watched marks or resume points may be \
                              lost. Repairing saves what it can, restarts Tern and takes a few \
                              seconds.";
pub const REPAIRING_NOTE: &str = "Tern restarts in a moment.";

/// Where the row stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Step {
    #[default]
    Rest,
    /// The check asked of the core, not answered yet: the row is inactive.
    Checking,
    /// OK once on the repair: OK again repairs (any other key, and it is at rest again).
    Sure,
    /// The repair asked, until the program ends: the row is inactive.
    Repairing,
    /// The core refused what was asked: why, in words.
    Refused(String),
}

/// The check and the repair, as their row shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreCheck {
    step: Step,
    /// What the last check found; none before one, and once forgotten.
    found: Option<StoreHealth>,
}

impl StoreCheck {
    /// The row's label and the line under the rows.
    pub fn row(&self) -> (&'static str, String) {
        let (label, note) = match self.found {
            None => (CHECK, CHECK_NOTE),
            Some(StoreHealth::Sound) => (CHECK, SOUND_NOTE),
            Some(StoreHealth::Damaged { marks: true }) => (REPAIR, DAMAGED_NOTE),
            Some(StoreHealth::Damaged { marks: false }) => (REPAIR, MARKS_NOTE),
        };
        match &self.step {
            Step::Rest => (label, note.to_string()),
            Step::Checking => (CHECKING, CHECKING_NOTE.to_string()),
            Step::Sure => (SURE, note.to_string()),
            Step::Repairing => (REPAIRING, REPAIRING_NOTE.to_string()),
            Step::Refused(why) => {
                let what = if self.damaged() {
                    "repaired"
                } else {
                    "checked"
                };
                (label, format!("The database couldn't be {what}: {why}"))
            }
        }
    }

    /// Whether the core is at it: the row is dimmed, OK does nothing.
    pub fn runs(&self) -> bool {
        matches!(self.step, Step::Checking | Step::Repairing)
    }

    fn damaged(&self) -> bool {
        matches!(self.found, Some(StoreHealth::Damaged { .. }))
    }

    /// The repair asked about once let be; whether it was.
    pub fn let_be(&mut self) -> bool {
        let sure = self.step == Step::Sure;
        if sure {
            self.step = Step::Rest;
        }
        sure
    }

    /// OK on the row (`sure`: it had just asked for OK again): what to ask of the core.
    pub fn ok(&mut self, sure: bool) -> Option<LibraryRequest> {
        if self.runs() {
            return None;
        }
        if !self.damaged() {
            self.found = None;
            self.step = Step::Checking;
            return Some(LibraryRequest::CheckStore);
        }
        if !sure {
            self.step = Step::Sure;
            return None;
        }
        self.step = Step::Repairing;
        Some(LibraryRequest::RepairStore)
    }

    /// The check's answer.
    pub fn checked(&mut self, health: StoreHealth) {
        self.step = Step::Rest;
        self.found = Some(health);
    }

    /// The core repairs: the program ends in a moment.
    pub fn repairing(&mut self) {
        self.step = Step::Repairing;
    }

    /// The core refused the check or the repair.
    pub fn refused(&mut self, e: LibraryError) {
        self.step = Step::Refused(refusal(e).to_string());
    }

    /// Settings closed: what was found is forgotten, unless the core is still at it.
    pub fn closed(&mut self) {
        if !self.runs() {
            *self = StoreCheck::default();
        }
    }
}

/// Why the core doesn't check or repair now, as a clause: it is also busy while a file is open.
fn refusal(e: LibraryError) -> &'static str {
    if e == LibraryError::Busy {
        "something is playing or Tern is busy, try again in a moment"
    } else {
        words::refusal(e)
    }
}

/// How a repair went, for the message on Home (none: it couldn't be done).
pub fn repaired(repair: Option<StoreRepair>) -> String {
    match repair.map(|r| r.marks_lost) {
        None => "The library database couldn't be repaired. Nothing was changed.".to_string(),
        Some(MarksLost::Files(0)) => "Library database repaired".to_string(),
        Some(MarksLost::Anew) => {
            "The library database couldn't be read, so Tern started a new one. \
                           Your files are being found again."
                .to_string()
        }
        Some(MarksLost::Files(1)) => {
            "Library database repaired, but the watched mark or resume point of 1 file \
                    couldn't be saved"
                .to_string()
        }
        Some(MarksLost::Some) => "Library database repaired, but some watched marks and resume \
                                  points couldn't be saved"
            .to_string(),
        Some(MarksLost::All) => "Library database repaired, but your watched marks and resume \
                                 points couldn't be saved"
            .to_string(),
        Some(MarksLost::Files(n)) => format!(
            "Library database repaired, but the watched marks or resume points of {n} files \
             couldn't be saved"
        ),
    }
}

/// The same message with where the marks lost can be had from, said in its place once a
/// backup kept is known to have marks; none when the repair lost none.
pub fn restorable(repair: Option<StoreRepair>) -> Option<String> {
    let what = match repair?.marks_lost {
        MarksLost::Files(0) => return None,
        MarksLost::Files(1) => "it",
        // the sentence before is on the files
        MarksLost::Anew => "your watched marks",
        MarksLost::Files(_) | MarksLost::Some | MarksLost::All => "them",
    };
    let said = repaired(repair);
    Some(format!(
        "{}. You can restore {what} from a backup in Settings, System.",
        said.trim_end_matches('.')
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: StoreHealth = StoreHealth::Damaged { marks: true };
    const MARKS: StoreHealth = StoreHealth::Damaged { marks: false };

    fn found(health: StoreHealth) -> StoreCheck {
        let mut s = StoreCheck::default();
        assert_eq!(s.ok(false), Some(LibraryRequest::CheckStore));
        s.checked(health);
        s
    }

    #[test]
    fn ok_checks_at_once_and_a_sound_database_can_be_checked_again() {
        let mut s = StoreCheck::default();
        assert_eq!(s.row(), (CHECK, CHECK_NOTE.to_string()));
        assert!(!s.runs());
        assert_eq!(s.ok(false), Some(LibraryRequest::CheckStore));
        assert_eq!(s.row(), (CHECKING, CHECKING_NOTE.to_string()));
        assert!(s.runs());
        assert_eq!(s.ok(false), None, "once, while it runs");
        s.checked(StoreHealth::Sound);
        assert_eq!(s.row(), (CHECK, "No problems found.".to_string()));
        assert!(!s.runs());
        assert_eq!(s.ok(false), Some(LibraryRequest::CheckStore));
    }

    #[test]
    fn damage_makes_it_the_repair_s_which_needs_ok_twice() {
        for (health, note) in [(WHOLE, DAMAGED_NOTE), (MARKS, MARKS_NOTE)] {
            let mut s = found(health);
            assert_eq!(s.row(), (REPAIR, note.to_string()));
            assert_eq!(s.ok(false), None);
            assert_eq!(s.row(), (SURE, note.to_string()));
            // another key lets it be
            assert!(s.let_be());
            assert!(!s.let_be());
            assert_eq!(s.row(), (REPAIR, note.to_string()));
            assert_eq!(s.ok(false), None);
            let sure = s.let_be();
            assert_eq!(s.ok(sure), Some(LibraryRequest::RepairStore));
            assert_eq!(s.row(), (REPAIRING, REPAIRING_NOTE.to_string()));
            assert_eq!(s.ok(false), None);
            s.repairing();
            assert_eq!(s.row(), (REPAIRING, REPAIRING_NOTE.to_string()));
            assert!(s.runs());
        }
    }

    #[test]
    fn a_refusal_says_what_couldn_t_be_done_and_why_and_it_can_be_asked_again() {
        let mut s = StoreCheck::default();
        s.ok(false);
        s.refused(LibraryError::Busy);
        assert_eq!(
            s.row(),
            (
                CHECK,
                "The database couldn't be checked: something is playing or Tern is busy, try \
                 again in a moment"
                    .to_string()
            )
        );
        assert_eq!(s.ok(false), Some(LibraryRequest::CheckStore));
        s.refused(LibraryError::NoLibrary);
        assert_eq!(
            s.row().1,
            "The database couldn't be checked: the library isn't available on this box"
        );
        // the repair refused: still the repair's row, OK twice again
        let mut s = found(WHOLE);
        s.ok(false);
        s.let_be();
        s.ok(true);
        s.refused(LibraryError::Backlog);
        assert_eq!(
            s.row(),
            (
                REPAIR,
                "The database couldn't be repaired: Tern is busy, try again in a moment"
                    .to_string()
            )
        );
        assert_eq!(s.ok(false), None);
        assert_eq!(s.row().0, SURE);
        s.let_be();
        assert_eq!(s.ok(true), Some(LibraryRequest::RepairStore));
    }

    #[test]
    fn closing_settings_forgets_what_was_found_but_not_what_the_core_is_at() {
        for health in [StoreHealth::Sound, WHOLE, MARKS] {
            let mut s = found(health);
            s.closed();
            assert_eq!(s, StoreCheck::default());
        }
        // a check answered while Settings is closed: there as it opens
        let mut s = StoreCheck::default();
        s.ok(false);
        s.closed();
        assert_eq!(s.row().0, CHECKING);
        s.checked(WHOLE);
        assert_eq!(s.row().0, REPAIR);
        s.ok(false);
        s.let_be();
        s.ok(true);
        s.closed();
        assert_eq!(s.row().0, REPAIRING);
    }

    #[test]
    fn how_a_repair_went_is_said_with_what_was_lost() {
        let lost = |marks_lost| {
            repaired(Some(StoreRepair {
                refetched: 7,
                marks_lost,
            }))
        };
        assert_eq!(lost(MarksLost::Files(0)), "Library database repaired");
        assert_eq!(
            lost(MarksLost::Files(1)),
            "Library database repaired, but the watched mark or resume point of 1 file couldn't \
             be saved"
        );
        assert_eq!(
            lost(MarksLost::Files(12)),
            "Library database repaired, but the watched marks or resume points of 12 files \
             couldn't be saved"
        );
        assert_eq!(
            lost(MarksLost::Some),
            "Library database repaired, but some watched marks and resume points couldn't be saved"
        );
        assert_eq!(
            lost(MarksLost::All),
            "Library database repaired, but your watched marks and resume points couldn't be saved"
        );
        assert_eq!(
            lost(MarksLost::Anew),
            "The library database couldn't be read, so Tern started a new one. Your files are \
             being found again."
        );
        assert_eq!(
            repaired(None),
            "The library database couldn't be repaired. Nothing was changed."
        );
    }
}
