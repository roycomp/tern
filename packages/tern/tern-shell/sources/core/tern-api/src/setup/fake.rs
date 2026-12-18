// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The setup as a UI's tests see it (`crate::fake::FakeCore` carries it): a session with an
//! invented address ([`FAKE_URL`]) and its QR code, the sections the phone saves as a test
//! says ([`FakeSetup::phone_saved`]), the session's end by a UI, its time
//! ([`FakeSetup::advance`]) or wrong codes ([`FakeSetup::wrong_codes`]), and SSH's states (on
//! with the image's password at first, as a new box is), its requests answered as the core
//! answers them, a failure a test chooses ([`FakeSetup::fail_ssh`]). `setup.done` is a
//! setting: the fake core keeps it with the other settings.

use std::time::Duration;

use super::{
    EndReason, QrMatrix, SESSION_FOR, Section, SectionResult, SetupError, SetupEvent, SetupId,
    SetupRequest, SetupSession, SshError, SshPassword, SshStatus, check_ssh_password,
};

/// The fake session's page address (an invented private address).
pub const FAKE_URL: &str = "http://10.11.12.13:8377/setup?code=482916";
/// Its code.
pub const FAKE_CODE: &str = "482916";

/// [`FAKE_URL`] as Tern's encoder makes it (version 3, mask 2): tern-host's tests hold the
/// two together.
const FAKE_QR: [&str; 29] = [
    "#######...##.##....#..#######",
    "#.....#..#.#...#.#..#.#.....#",
    "#.###.#.#......##..##.#.###.#",
    "#.###.#.#.#..#.####.#.#.###.#",
    "#.###.#.#.....#..###..#.###.#",
    "#.....#.##...#.###..#.#.....#",
    "#######.#.#.#.#.#.#.#.#######",
    "........#####..##..#.........",
    "#.#####..#####..##..#.#####..",
    ".#.#...#.....##....#.##.#...#",
    "..###.#.#..##..####...###....",
    "#.#..#.###.##.###....##.#..#.",
    ".##...#.#..#.#.#.#.###.#.##..",
    "#.####..#.###.#.#.##..#.#.#.#",
    ".#.#..##.#.##..#.....#.##.#..",
    "....#...#..#..###..#....#..#.",
    ".#.######.##.#.#.#.###.#..#..",
    "##...#.#.#.##.#.#..#..#.###.#",
    "#.#.###...#.#####...##...##..",
    "#...#..###.##...#.##.###...#.",
    "#.###.##.#.#.....#..#####.###",
    "........#..###..#..##...#####",
    "#######..##..####..##.#.###..",
    "#.....#.#..#.#......#...#....",
    "#.###.#.##..#.##.#..#########",
    "#.###.#.#.#.##..#..#.#.....##",
    "#.###.#.##.######.#..##.##.#.",
    "#.....#..####.#.#.###.#.#..#.",
    "#######.#....##.###..##.###..",
];

/// The fake session's QR code.
pub fn fake_qr() -> QrMatrix {
    QrMatrix {
        size: FAKE_QR.len() as u16,
        modules: FAKE_QR
            .iter()
            .flat_map(|row| row.bytes().map(|b| b == b'#'))
            .collect(),
    }
}

/// The fake's setup: see the module's comment.
#[derive(Clone, Debug)]
pub struct FakeSetup {
    /// The session open, and how long it has left.
    open: Option<Duration>,
    ssh: SshStatus,
    /// What every SSH request is answered with instead (none: done).
    ssh_failure: Option<SshError>,
    /// Passwords set (the fake keeps none).
    passwords: u32,
}

impl Default for FakeSetup {
    fn default() -> FakeSetup {
        FakeSetup::new()
    }
}

impl FakeSetup {
    /// No session; SSH on with the image's password.
    pub fn new() -> FakeSetup {
        FakeSetup {
            open: None,
            ssh: SshStatus {
                on: true,
                password: SshPassword::Default,
            },
            ssh_failure: None,
            passwords: 0,
        }
    }

    /// A request, answered as the core answers it; `Finish` and `Again` are the fake core's
    /// (a setting): none here.
    pub fn request(&mut self, r: &SetupRequest) -> Vec<SetupEvent> {
        let id = r.id();
        let refused = |error| vec![SetupEvent::Refused { id, error }];
        match r {
            SetupRequest::Start { .. } => {
                if self.open.is_some() {
                    return refused(SetupError::Busy);
                }
                self.open = Some(SESSION_FOR);
                vec![SetupEvent::Started {
                    id,
                    session: SetupSession {
                        url: FAKE_URL.into(),
                        code: FAKE_CODE.into(),
                        qr: fake_qr(),
                        expires_in: SESSION_FOR,
                    },
                }]
            }
            SetupRequest::End { .. } => match self.open.take() {
                Some(_) => vec![SetupEvent::Ended {
                    by: Some(id),
                    reason: EndReason::Asked,
                }],
                None => refused(SetupError::NoSession),
            },
            SetupRequest::Finish { .. } | SetupRequest::Again { .. } => Vec::new(),
            SetupRequest::SshStatus { .. } => vec![self.ssh_answer(id, |_| Ok(()))],
            SetupRequest::SshSwitch { on, .. } => {
                let on = *on;
                vec![self.ssh_answer(id, |s| {
                    s.on = on;
                    Ok(())
                })]
            }
            SetupRequest::SshPassword { password, .. } => {
                let checked = check_ssh_password(password.expose());
                vec![self.ssh_answer(id, |s| {
                    checked.map_err(SshError::Refused)?;
                    s.password = SshPassword::Changed;
                    Ok(())
                })]
            }
        }
    }

    fn ssh_answer(
        &mut self,
        id: SetupId,
        change: impl FnOnce(&mut SshStatus) -> Result<(), SshError>,
    ) -> SetupEvent {
        if let Some(e) = &self.ssh_failure {
            return SetupEvent::Ssh {
                id,
                status: Err(e.clone()),
            };
        }
        let mut next = self.ssh;
        let status = change(&mut next).map(|()| {
            if next.password != self.ssh.password {
                self.passwords += 1;
            }
            self.ssh = next;
            next
        });
        SetupEvent::Ssh { id, status }
    }

    /// Whether a session is open.
    pub fn open(&self) -> bool {
        self.open.is_some()
    }

    /// The phone saved `section` (while a session is open; else nothing): the event the core
    /// sends. A section of SSH's saved moves the fake's SSH as a test then sets it
    /// ([`FakeSetup::set_ssh`]).
    pub fn phone_saved(&mut self, section: Section, result: SectionResult) -> Vec<SetupEvent> {
        if self.open.is_none() {
            return Vec::new();
        }
        vec![SetupEvent::Section { section, result }]
    }

    /// Time passes: the session ends once its time is up.
    pub fn advance(&mut self, dt: Duration) -> Vec<SetupEvent> {
        let Some(left) = self.open else {
            return Vec::new();
        };
        if dt < left {
            self.open = Some(left - dt);
            return Vec::new();
        }
        self.open = None;
        vec![SetupEvent::Ended {
            by: None,
            reason: EndReason::Expired,
        }]
    }

    /// Wrong codes came, enough to end the session.
    pub fn wrong_codes(&mut self) -> Vec<SetupEvent> {
        match self.open.take() {
            Some(_) => vec![SetupEvent::Ended {
                by: None,
                reason: EndReason::WrongCodes,
            }],
            None => Vec::new(),
        }
    }

    /// SSH as the helper would now report it.
    pub fn set_ssh(&mut self, status: SshStatus) {
        self.ssh = status;
    }

    pub fn ssh(&self) -> SshStatus {
        self.ssh
    }

    /// What every SSH request is answered with from now on (none: done).
    pub fn fail_ssh(&mut self, failure: Option<SshError>) {
        self.ssh_failure = failure;
    }

    /// How many passwords were set (none is kept).
    pub fn passwords_set(&self) -> u32 {
        self.passwords
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::SecretText;

    #[test]
    fn a_session_opens_once_and_ends_by_a_ui_its_time_or_wrong_codes() {
        let mut s = FakeSetup::new();
        let start = |n| SetupRequest::Start { id: SetupId(n) };
        let Some(SetupEvent::Started { session, .. }) = s.request(&start(1)).pop() else {
            panic!("started");
        };
        assert_eq!(session.url, FAKE_URL);
        assert_eq!(session.qr.size, 29);
        assert!(session.qr.dark(0, 0) && !session.qr.dark(7, 0));
        assert_eq!(
            s.request(&start(2)),
            [SetupEvent::Refused {
                id: SetupId(2),
                error: SetupError::Busy
            }]
        );
        assert_eq!(
            s.phone_saved(Section::Tmdb, SectionResult::Saved),
            [SetupEvent::Section {
                section: Section::Tmdb,
                result: SectionResult::Saved
            }]
        );
        assert!(s.advance(SESSION_FOR / 2).is_empty());
        assert_eq!(
            s.advance(SESSION_FOR / 2),
            [SetupEvent::Ended {
                by: None,
                reason: EndReason::Expired
            }]
        );
        assert!(
            s.phone_saved(Section::Tmdb, SectionResult::Saved)
                .is_empty()
        );
        s.request(&start(3));
        assert_eq!(s.wrong_codes().len(), 1);
        s.request(&start(4));
        assert_eq!(
            s.request(&SetupRequest::End { id: SetupId(5) }),
            [SetupEvent::Ended {
                by: Some(SetupId(5)),
                reason: EndReason::Asked
            }]
        );
    }

    #[test]
    fn ssh_s_requests_move_its_state_and_a_failure_stands() {
        let mut s = FakeSetup::new();
        assert!(s.ssh().warn());
        let pw = |n, p: &str| SetupRequest::SshPassword {
            id: SetupId(n),
            password: SecretText::new(p),
        };
        let status = match s.request(&pw(1, "short")).pop() {
            Some(SetupEvent::Ssh { status, .. }) => status,
            other => panic!("ssh: {other:?}"),
        };
        assert_eq!(
            status,
            Err(SshError::Refused(super::super::PasswordProblem::TooShort))
        );
        s.request(&pw(2, "a good long one"));
        assert_eq!(s.ssh().password, SshPassword::Changed);
        assert_eq!(s.passwords_set(), 1);
        s.request(&SetupRequest::SshSwitch {
            id: SetupId(3),
            on: false,
        });
        assert!(!s.ssh().on);
        s.fail_ssh(Some(SshError::Failed));
        assert_eq!(
            s.request(&SetupRequest::SshStatus { id: SetupId(4) }),
            [SetupEvent::Ssh {
                id: SetupId(4),
                status: Err(SshError::Failed)
            }]
        );
    }
}
