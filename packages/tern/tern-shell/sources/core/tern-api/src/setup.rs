// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Setting the box up (docs/decisions/0017-phone-setup-first-boot-and-ssh.md): the setup
//! page a phone opens while a UI's setup screen is up, whether the box is set up yet, SSH's
//! choice, and WireGuard (docs/decisions/0020-wireguard-for-the-whole-box.md).
//!
//! # Asking and being answered
//!
//! A UI asks with a [`SetupRequest`] under an id of its own minting ([`SetupId`], a new one
//! each time). Each is answered once, under its id: [`SetupEvent::Started`],
//! [`SetupEvent::Done`], [`SetupEvent::Ssh`] or [`SetupEvent::WireGuard`] by its kind, or
//! [`SetupEvent::Refused`] with why ([`SetupError`]; nothing was done then). The SSH and the
//! WireGuard requests' refusals come in their own events (the `status` an `Err`).
//!
//! # The setup session (point 1)
//!
//! [`SetupRequest::Start`] opens one: the core binds its own small server on
//! [`SETUP_PORT`] (only now: nothing of it exists otherwise, and only this request starts
//! it), makes a new code of [`CODE_DIGITS`] digits from the system's random source, and
//! answers [`SetupEvent::Started`] with a [`SetupSession`]: the page's address with the code
//! in it (`http://<the box's address>:8377/setup?code=NNNNNN`), the code alone (for typing),
//! the address as a QR code ([`QrMatrix`]) and how long the session has left
//! ([`SESSION_FOR`] at most). One session at a time: a `Start` while one is open is refused
//! [`SetupError::Busy`].
//!
//! The session ends ([`SetupEvent::Ended`], the server gone, its port closed) when a UI asks
//! ([`SetupRequest::End`]: a UI ends it as its setup screen closes), when its time is up,
//! after [`WRONG_CODES`] requests with a wrong code, or when the server fails.
//!
//! While it is open, each section the phone saves is told as [`SetupEvent::Section`]: which
//! ([`Section`]) and how it went ([`SectionResult`]), never a value. A section is saved by the
//! same paths as a UI's own requests (the settings, the media sources' files, SSH's and
//! WireGuard's helpers), so the settings' and the sources' own events follow as usual
//! ([`crate::settings::SettingsEvent::Changed`] with `by: None`,
//! [`crate::sources::SourcesEvent::Changed`]).
//!
//! The page never shows a key or a password: a secret set shows "set (…last 4)" for a key
//! (as [`crate::settings::Value::Secret`] has it) and "set" for a source's password.
//!
//! # Set up or not (point 3)
//!
//! `setup.done` ([`SETUP_DONE`]) is a setting ([`crate::settings::Kind::Switch`], on no
//! settings page: [`crate::settings::is_memory`]): a UI shows its first-boot wizard while it
//! is off. A box whose settings or media sources existed before this version first started
//! is set up already. [`SetupRequest::Finish`] switches it on (the wizard's last step),
//! answered [`SetupEvent::Done`], and the settings' own
//! [`crate::settings::SettingsEvent::Changed`] follows. Nothing switches it off again (the
//! user, 2026-12-31): the wizard run from Settings is a UI's own matter, and left early it
//! doesn't come back at the next start.
//!
//! # SSH (point 4)
//!
//! [`SetupRequest::SshStatus`] asks whether SSH is on and whether root's password is still
//! the image's default ([`SshStatus`]: a UI shows a warning line while it is on with the
//! default); [`SetupRequest::SshSwitch`] turns it on or off; [`SetupRequest::SshPassword`]
//! sets root's password (user and default stay root and the image's). Each is answered
//! [`SetupEvent::Ssh`] with the status after it, or why not ([`SshError`]). A password is
//! checked as the helper checks it ([`check_ssh_password`]: a UI may call it as the user
//! types); it crosses as a [`SecretText`], which no `Debug` shows, and the core never keeps,
//! logs or gives one back.
//!
//! # WireGuard (ADR-0020)
//!
//! [`SetupRequest::WireGuardStatus`], [`SetupRequest::WireGuardImport`],
//! [`SetupRequest::WireGuardSwitch`] and [`SetupRequest::WireGuardRemove`], each answered
//! [`SetupEvent::WireGuard`]. The state moves by itself, and a UI that shows it asks again:
//! [`wireguard`]'s comment.

use std::time::Duration;

pub use crate::sources::SecretText;
use crate::sources::SourcesError;

/// The fake's part, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod wireguard;

pub use wireguard::{
    WIREGUARD_ASK_EVERY, WIREGUARD_CONFIG_MAX, WireGuardConfig, WireGuardError, WireGuardProblem,
    WireGuardState, WireGuardStatus, WireGuardTrouble,
};

/// The setup page's port, open only while a session is.
pub const SETUP_PORT: u16 = 8377;
/// How long a session lasts at most.
pub const SESSION_FOR: Duration = Duration::from_secs(10 * 60);
/// Requests with a wrong code that end a session.
pub const WRONG_CODES: u32 = 5;
/// The code's digits.
pub const CODE_DIGITS: usize = 6;
/// The setting that says the box is set up.
pub const SETUP_DONE: &str = "setup.done";
/// The light modules a QR code needs around it on every side (its quiet zone), which a UI
/// adds when it draws one.
pub const QUIET_ZONE: usize = 4;
/// Root's password at least, in bytes (as the helper counts them).
pub const SSH_PASSWORD_MIN: usize = 8;
/// Root's password at most, in bytes.
pub const SSH_PASSWORD_MAX: usize = 128;

/// A setup request's id, minted by the UI; the core answers under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SetupId(pub u64);

/// A QR code: `size` × `size` modules, row by row from the top, each row from the left (true:
/// dark), without its quiet zone ([`QUIET_ZONE`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QrMatrix {
    pub size: u16,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    /// Whether the module at column `x`, row `y` is dark (light outside: the quiet zone).
    pub fn dark(&self, x: usize, y: usize) -> bool {
        let size = usize::from(self.size);
        x < size && y < size && self.modules.get(y * size + x).copied().unwrap_or(false)
    }
}

/// An open setup session, as a UI shows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SetupSession {
    /// The page's address with the code: what the QR code holds.
    pub url: String,
    /// The code, [`CODE_DIGITS`] digits, for typing.
    pub code: String,
    pub qr: QrMatrix,
    /// How long it has left from the answer (it ends by itself then).
    pub expires_in: Duration,
}

/// A part of the setup page, saved on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    /// A media source added, changed or removed.
    Sources,
    /// TMDB's key.
    Tmdb,
    /// MDBList's key.
    Mdblist,
    /// OpenSubtitles.com's key, and the account's name and password.
    OpenSubtitles,
    /// Radarr's address and key.
    Radarr,
    /// Sonarr's address and key.
    Sonarr,
    /// SSH on or off, root's password.
    Ssh,
    /// WireGuard's config given, on or off, removed.
    WireGuard,
}

impl Section {
    pub const ALL: [Section; 8] = [
        Section::Sources,
        Section::Tmdb,
        Section::Mdblist,
        Section::OpenSubtitles,
        Section::Radarr,
        Section::Sonarr,
        Section::Ssh,
        Section::WireGuard,
    ];
}

/// How a section's save went.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SectionResult {
    /// Saved, and checked: TMDB answered with the key, the instance answered with its key as
    /// itself, SSH's helper did it, WireGuard was switched or removed.
    Saved,
    /// Saved, with nothing to check now: MDBList's key, OpenSubtitles's key and account (only
    /// a search uses them), a key or an address cleared, a media source (mounted at its first
    /// access: the sources' states follow), a WireGuard config (kept and connecting:
    /// [`SetupRequest::WireGuardStatus`] tells when it is up).
    SavedUnchecked,
    /// Saved, but the check failed.
    CheckFailed(CheckFailure),
    /// Nothing saved, and why.
    Refused(SectionRefusal),
}

/// Why a saved section's check failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CheckFailure {
    /// The service refused the key.
    KeyRefused,
    /// No answer, or none in time.
    Unreachable,
    /// Something answers there, but not as that program would (another program, a Sonarr
    /// where the Radarr should be).
    NotTheApp,
}

/// Why a section wasn't saved.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SectionRefusal {
    /// A value its setting doesn't take (an address, a key's characters).
    Invalid,
    /// The media sources refused it.
    Sources(SourcesError),
    /// SSH's helper refused or failed.
    Ssh(SshError),
    /// WireGuard's config refused, or its helper failed.
    WireGuard(WireGuardError),
    /// The two passwords typed differ.
    Mismatch,
    /// The core couldn't keep it (a file couldn't be written; the core too busy to take it).
    Failed,
}

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndReason {
    /// A UI asked ([`SetupRequest::End`]).
    Asked,
    /// Its time was up ([`SESSION_FOR`]).
    Expired,
    /// [`WRONG_CODES`] requests came with a wrong code.
    WrongCodes,
    /// The server failed.
    Failed,
}

/// Whether root's password is still the image's default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SshPassword {
    /// The image's: anyone can look it up.
    Default,
    /// Changed.
    Changed,
    /// The helper couldn't tell (the system's password file has no root entry it can read).
    Unknown,
}

/// The box's shared folders, which open with the same login as SSH, whether SSH is on or off
/// (docs/decisions/0025-file-sharing-with-the-ssh-login.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SshSharing {
    /// The image has none.
    None,
    /// They open with root's password.
    Ready,
    /// They open for nobody: the password was set where file sharing couldn't learn it (by an
    /// older Tern, by `passwd`). Setting it once more, the same one too, opens them.
    PasswordNeeded,
}

/// SSH as it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SshStatus {
    pub on: bool,
    pub password: SshPassword,
    pub sharing: SshSharing,
}

impl SshStatus {
    /// Whether anything opens with root's password: SSH, or the shared folders.
    pub fn opens(&self) -> bool {
        self.on || self.sharing != SshSharing::None
    }

    /// Something opens with the image's default password: a UI warns.
    pub fn warn(&self) -> bool {
        self.opens() && self.password == SshPassword::Default
    }
}

/// What is wrong with a password ([`check_ssh_password`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PasswordProblem {
    /// Fewer than [`SSH_PASSWORD_MIN`] bytes.
    TooShort,
    /// More than [`SSH_PASSWORD_MAX`] bytes.
    TooLong,
    /// A control character (a tab, a line's end).
    BadCharacter,
}

/// Why an SSH request wasn't done.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SshError {
    /// The password refused, and why (nothing changed).
    Refused(PasswordProblem),
    /// No helper on this system (a development run).
    Unavailable,
    /// The helper failed: nothing, or not all of it, was done.
    Failed,
    /// Another SSH request is under way.
    Busy,
    /// The core never saw the request ([`crate::playback::Refusal::Backlog`]).
    Backlog,
}

/// Why a setup request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SetupError {
    /// A session is open already.
    Busy,
    /// No session is open (an `End`).
    NoSession,
    /// The box has no private address on the LAN for a phone to reach.
    NoAddress,
    /// The page's port can't be had, or this run has no setup page.
    Unavailable,
    /// The setting couldn't be kept.
    Failed,
    /// The core never saw the request ([`crate::playback::Refusal::Backlog`]).
    Backlog,
}

/// What a UI asks about the setup. Each is answered once, under its id (the module's
/// comment).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SetupRequest {
    /// Open a setup session: [`SetupEvent::Started`].
    Start { id: SetupId },
    /// End the session open: [`SetupEvent::Ended`] (`by` the id).
    End { id: SetupId },
    /// The box is set up (`setup.done` on): [`SetupEvent::Done`].
    Finish { id: SetupId },
    /// SSH's status: [`SetupEvent::Ssh`].
    SshStatus { id: SetupId },
    /// SSH on or off: [`SetupEvent::Ssh`].
    SshSwitch { id: SetupId, on: bool },
    /// Root's new password: [`SetupEvent::Ssh`].
    SshPassword { id: SetupId, password: SecretText },
    /// WireGuard's status: [`SetupEvent::WireGuard`]. Asked again every
    /// [`WIREGUARD_ASK_EVERY`] while a UI shows it.
    WireGuardStatus { id: SetupId },
    /// A config's text (`wg-quick`'s format), in place of the one kept: checked, kept,
    /// switched on and connecting: [`SetupEvent::WireGuard`].
    WireGuardImport { id: SetupId, config: SecretText },
    /// WireGuard on or off (the config kept): [`SetupEvent::WireGuard`].
    WireGuardSwitch { id: SetupId, on: bool },
    /// Off, and the config deleted: [`SetupEvent::WireGuard`].
    WireGuardRemove { id: SetupId },
}

impl SetupRequest {
    pub fn id(&self) -> SetupId {
        match self {
            SetupRequest::Start { id }
            | SetupRequest::End { id }
            | SetupRequest::Finish { id }
            | SetupRequest::SshStatus { id }
            | SetupRequest::SshSwitch { id, .. }
            | SetupRequest::SshPassword { id, .. }
            | SetupRequest::WireGuardStatus { id }
            | SetupRequest::WireGuardImport { id, .. }
            | SetupRequest::WireGuardSwitch { id, .. }
            | SetupRequest::WireGuardRemove { id } => *id,
        }
    }
}

/// What the core tells a UI about the setup.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SetupEvent {
    /// The session opened.
    Started { id: SetupId, session: SetupSession },
    /// The session ended: by a UI's `End` (its id), or by itself (none), and why.
    Ended {
        by: Option<SetupId>,
        reason: EndReason,
    },
    /// The phone saved a section.
    Section {
        section: Section,
        result: SectionResult,
    },
    /// `setup.done` as it is now, after a `Finish`.
    Done { id: SetupId, done: bool },
    /// SSH as it is now, or why the request wasn't done.
    Ssh {
        id: SetupId,
        status: Result<SshStatus, SshError>,
    },
    /// WireGuard as it is now, or why the request wasn't done.
    WireGuard {
        id: SetupId,
        status: Result<WireGuardStatus, WireGuardError>,
    },
    /// A request refused, and why (`Start`, `End`, `Finish`).
    Refused { id: SetupId, error: SetupError },
}

/// Whether the helper takes `password` as root's (bytes counted, as it counts them).
pub fn check_ssh_password(password: &str) -> Result<(), PasswordProblem> {
    if password.chars().any(char::is_control) {
        return Err(PasswordProblem::BadCharacter);
    }
    match password.len() {
        n if n < SSH_PASSWORD_MIN => Err(PasswordProblem::TooShort),
        n if n > SSH_PASSWORD_MAX => Err(PasswordProblem::TooLong),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_checked_as_the_helper_checks_it() {
        assert_eq!(check_ssh_password("short"), Err(PasswordProblem::TooShort));
        assert_eq!(check_ssh_password("eight888"), Ok(()));
        // bytes, not characters: four two-byte letters are eight
        assert_eq!(check_ssh_password("éééé"), Ok(()));
        assert_eq!(
            check_ssh_password(&"x".repeat(129)),
            Err(PasswordProblem::TooLong)
        );
        assert_eq!(check_ssh_password(&"x".repeat(128)), Ok(()));
        for bad in ["tab\there!!", "line\nbreak!", "cr\rhere!!!", "nul\0here!!"] {
            assert_eq!(check_ssh_password(bad), Err(PasswordProblem::BadCharacter));
        }
        // spaces are fine
        assert_eq!(check_ssh_password("a long pass phrase"), Ok(()));
    }

    #[test]
    fn no_password_or_config_shows_in_a_request_s_debug() {
        let r = SetupRequest::SshPassword {
            id: SetupId(1),
            password: SecretText::new("hunter2hunter2"),
        };
        assert!(!format!("{r:?}").contains("hunter2"));
        let r = SetupRequest::WireGuardImport {
            id: SetupId(2),
            config: SecretText::new("[Interface]\nPrivateKey = not-a-real-key"),
        };
        let shown = format!("{r:?}");
        assert!(!shown.contains("PrivateKey") && !shown.contains("not-a-real"));
    }

    #[test]
    fn a_qr_matrix_is_light_outside() {
        let qr = QrMatrix {
            size: 2,
            modules: vec![true, false, false, true],
        };
        assert!(qr.dark(0, 0) && qr.dark(1, 1));
        assert!(!qr.dark(1, 0) && !qr.dark(2, 0) && !qr.dark(0, 5));
        let warn = SshStatus {
            on: true,
            password: SshPassword::Default,
            sharing: SshSharing::None,
        };
        assert!(warn.warn());
        let off = SshStatus { on: false, ..warn };
        assert!(!off.warn());
        // the shared folders open with it all the same
        let sharing = SshSharing::Ready;
        assert!(SshStatus { sharing, ..off }.warn());
        let password = SshPassword::Changed;
        assert!(!SshStatus { password, ..warn }.warn());
    }
}
