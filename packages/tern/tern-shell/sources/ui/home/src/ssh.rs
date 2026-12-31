// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! SSH's choice as decisions and words (docs/decisions/0017-phone-setup-first-boot-and-ssh.md,
//! point 4), shared by the wizard (`crate::wizard`) and Settings > Network: SSH's
//! status as the core last said it, the new password typed twice on the on-screen keyboard
//! ([`PasswordEntry`]), and the words for what the core answers. The user and the default stay
//! root / tern; changing the password is offered and recommended, never forced.
//!
//! A password is typed masked and never shown, not even the character just typed; it leaves
//! the entry only as a [`SecretText`], which no `Debug` shows, and is never logged.

use std::time::Duration;

use tern_api::setup::{
    PasswordProblem, SecretText, SetupId, SshError, SshPassword, SshSharing, SshStatus,
    check_ssh_password,
};

use crate::keyboard::{self, Keyboard, Press, Step};

/// What SSH is, in the wizard and on its row.
pub const ABOUT: &str = "SSH lets a computer on your network control this box. Most people \
                         don't need it.";
/// The question after SSH's choice, while something opens with the image's password.
pub const CHANGE_ASK: &str = "SSH and the box's shared folders open with root / tern, which \
                              anyone can look up. Change the password? (strongly recommended)";
/// The warning while SSH or the shared folders open with the image's password (Settings, the
/// wizard's summary).
pub const WARN: &str = "Anyone on your network can log in with Tern's default password. \
                        Change it.";
/// While the shared folders open for nobody (`SshSharing::PasswordNeeded`).
pub const SHARING_CLOSED: &str = "Shared folders stay closed until you set the password again. \
                                  It can be the same one.";
/// The line under the password's row.
pub const PASSWORD_NOTE: &str = "The login is root, for SSH and for the box's shared folders. \
                                 Tern's default password is tern, which anyone can look up.";
/// Settings' place for SSH: in Network, after WireGuard.
pub const SECTION: &str = crate::settings::words::NETWORK;
pub const CATEGORY: &str = "SSH";

/// The setup's request ids, minted by Home for the wizard and Settings alike: the core
/// answers each under its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetupIds(u64);

impl SetupIds {
    pub fn next(&mut self) -> SetupId {
        self.0 += 1;
        SetupId(self.0)
    }
}

/// An SSH request asked of the core (its id minted by Home).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshAsk {
    Status,
    Switch(bool),
    Password(SecretText),
}

/// SSH as Settings shows it: the core's last status, a change on its way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshView {
    /// As the core last said; none before its first answer.
    pub status: Option<SshStatus>,
    /// Why the last request failed, in words (the status shown is the last known).
    pub failed: Option<String>,
    /// A change of Settings' on its way: its id and what it was.
    pub pending: Option<(SetupId, Change)>,
    /// The status was asked since the section came into view.
    pub asked: bool,
}

/// A change asked from Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Switch(bool),
    Password,
}

impl SshView {
    /// The core's answer to any SSH request (the wizard's too): the status kept; a line to
    /// say when it answers Settings' own change.
    pub fn answered(
        &mut self,
        id: SetupId,
        status: &Result<SshStatus, SshError>,
    ) -> Option<String> {
        match status {
            Ok(s) => {
                self.status = Some(*s);
                self.failed = None;
            }
            Err(e) => self.failed = Some(error(e)),
        }
        let (pid, change) = self.pending?;
        if pid != id {
            return None;
        }
        self.pending = None;
        Some(match (status, change) {
            (Ok(_), Change::Switch(true)) => "SSH is on".to_string(),
            (Ok(_), Change::Switch(false)) => "SSH is off".to_string(),
            (Ok(_), Change::Password) => "SSH's password is changed".to_string(),
            (Err(e), _) => error(e),
        })
    }

    /// Whether to warn: something opens with the image's password.
    pub fn warn(&self) -> bool {
        self.status.is_some_and(|s| s.warn())
    }

    /// Whether the shared folders wait for the password to be set once more.
    pub fn sharing_closed(&self) -> bool {
        (self.status).is_some_and(|s| s.sharing == SshSharing::PasswordNeeded)
    }
}

/// SSH's state in a word: "On", "Off", "Checking…".
pub fn state_word(s: Option<SshStatus>) -> &'static str {
    match s {
        None => "Checking\u{2026}",
        Some(s) if s.on => "On",
        Some(_) => "Off",
    }
}

/// The password's state in words.
pub fn password_word(p: SshPassword) -> &'static str {
    match p {
        SshPassword::Default => "Tern's default",
        SshPassword::Changed => "Changed",
        SshPassword::Unknown => "Unknown",
    }
}

/// What is wrong with a password, in words.
pub fn problem(p: PasswordProblem) -> &'static str {
    match p {
        PasswordProblem::TooShort => "Too short: at least 8 characters",
        PasswordProblem::TooLong => "Too long: at most 128 characters",
        PasswordProblem::BadCharacter => "A password can't hold a tab or a line break",
    }
}

/// Why an SSH request wasn't done, in words.
pub fn error(e: &SshError) -> String {
    match e {
        SshError::Refused(p) => format!("The password wasn't taken: {}", problem(*p)),
        SshError::Unavailable => "SSH can't be changed on this system".to_string(),
        SshError::Failed => "SSH's change failed: try again".to_string(),
        SshError::Busy => "Another change of SSH is under way: try again in a moment".to_string(),
        SshError::Backlog => "Tern is busy: try again in a moment".to_string(),
    }
}

/// A new password typed twice: the first checked as the helper checks it, the second
/// compared with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordEntry {
    pub kb: Keyboard,
    /// The first typing, once taken (never shown).
    first: Option<SecretText>,
    /// What was wrong with the last Done, in words.
    pub problem: Option<&'static str>,
}

/// What a press on the entry did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    Stay,
    /// Cancel or Back: nothing changed.
    Cancel,
    /// Typed twice, the same, and taken by the check.
    Done(SecretText),
}

impl Default for PasswordEntry {
    fn default() -> PasswordEntry {
        PasswordEntry::new()
    }
}

/// A password's keyboard: a source's layout (letters, digits, signs, Space), masked, nothing
/// ever in the clear.
fn keys() -> Keyboard {
    Keyboard::new(keyboard::SOURCE, true, "").unrevealed()
}

impl PasswordEntry {
    pub fn new() -> PasswordEntry {
        PasswordEntry {
            kb: keys(),
            first: None,
            problem: None,
        }
    }

    /// Whether the password is being typed again.
    pub fn again(&self) -> bool {
        self.first.is_some()
    }

    /// The keyboard's title: what to type, or what was wrong.
    pub fn title(&self) -> String {
        match (self.problem, self.again()) {
            (Some(p), _) => p.to_string(),
            (None, false) => "New SSH password (at least 8 characters)".to_string(),
            (None, true) => "The new SSH password again".to_string(),
        }
    }

    /// What its empty field says.
    pub fn empty(&self) -> &'static str {
        if self.again() {
            "Type it again"
        } else {
            "Type the new password"
        }
    }

    pub fn press(&mut self, p: Press, now: Duration) -> Typed {
        let text = match self.kb.press(p, now) {
            Step::Stay => return Typed::Stay,
            Step::Cancel => return Typed::Cancel,
            Step::Done(t) => SecretText::new(t),
        };
        match self.first.take() {
            None => match check_ssh_password(text.expose()) {
                Ok(()) => {
                    self.first = Some(text);
                    self.problem = None;
                }
                Err(p) => self.problem = Some(problem(p)),
            },
            Some(first) if first == text => return Typed::Done(text),
            Some(_) => self.problem = Some("The two differed: type the new password again"),
        }
        self.kb = keys();
        Typed::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_in(e: &mut PasswordEntry, s: &str) -> Typed {
        // the remote's digits type themselves; letters by Char as a keyboard's would
        for c in s.chars() {
            assert_eq!(e.press(Press::Char(c), Duration::ZERO), Typed::Stay);
        }
        // Done: the last key of the last row
        e.kb.row = e.kb.layout.rows.len() - 1;
        e.kb.at = e.kb.layout.rows[e.kb.row].len() - 1;
        e.press(Press::Ok, Duration::ZERO)
    }

    #[test]
    fn a_password_is_typed_twice_checked_and_never_shown() {
        let mut e = PasswordEntry::new();
        assert_eq!(type_in(&mut e, "1234"), Typed::Stay);
        assert_eq!(e.problem, Some("Too short: at least 8 characters"));
        assert!(!e.again());
        assert_eq!(type_in(&mut e, "12345678"), Typed::Stay);
        assert!(e.again() && e.problem.is_none());
        assert_eq!(e.kb.shown(), "", "the keyboard starts afresh");
        assert_eq!(type_in(&mut e, "12345679"), Typed::Stay);
        assert_eq!(
            e.problem,
            Some("The two differed: type the new password again")
        );
        assert!(!e.again(), "a mismatch starts over");
        type_in(&mut e, "87654321");
        assert!(!format!("{e:?}").contains("8765"));
        let mut typed = PasswordEntry::new();
        typed.press(Press::Char('9'), Duration::ZERO);
        assert!(
            !typed.kb.shown().contains('9'),
            "not even the last one shown"
        );
        let done = type_in(&mut e, "87654321");
        assert_eq!(done, Typed::Done(SecretText::new("87654321")));
    }

    #[test]
    fn settings_hears_its_own_answer_and_keeps_any_status() {
        let mut v = SshView::default();
        let on = SshStatus {
            on: true,
            password: SshPassword::Default,
            sharing: SshSharing::Ready,
        };
        assert_eq!(v.answered(SetupId(3), &Ok(on)), None);
        assert!(v.warn());
        v.pending = Some((SetupId(4), Change::Password));
        let changed = SshStatus {
            password: SshPassword::Changed,
            ..on
        };
        assert_eq!(
            v.answered(SetupId(4), &Ok(changed)).as_deref(),
            Some("SSH's password is changed")
        );
        assert!(!v.warn());
        v.pending = Some((SetupId(5), Change::Switch(false)));
        assert_eq!(
            v.answered(SetupId(5), &Err(SshError::Busy)).as_deref(),
            Some("Another change of SSH is under way: try again in a moment")
        );
        assert_eq!(v.status, Some(changed), "the last known kept");
    }
}
