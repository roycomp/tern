// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The setup as a UI's tests see it (`crate::fake::FakeCore` carries it): a session with an
//! invented address ([`FAKE_URL`]) and its QR code, the sections the phone saves as a test
//! says ([`FakeSetup::phone_saved`]), the session's end by a UI, its time
//! ([`FakeSetup::advance`]) or wrong codes ([`FakeSetup::wrong_codes`]), and SSH's states (on
//! with the image's password at first, as a new box is), its requests answered as the core
//! answers them, a failure a test chooses ([`FakeSetup::fail_ssh`]). `setup.done` is a
//! setting: the fake core keeps it with the other settings.
//!
//! WireGuard has no config at first. An import is refused as a test says
//! ([`FakeSetup::refuse_wireguard`]; an empty text always, `NotAConfig`), else it is on and
//! connecting to [`FAKE_ENDPOINT`]; it goes on to another state only when the test says so
//! ([`FakeSetup::wireguard_connects`], [`FakeSetup::wireguard_fails`], or any status with
//! [`FakeSetup::set_wireguard`]), which a UI sees when it asks again, as with the core.
//! [`FakeSetup::fail_wireguard`] fails every request.

use std::time::Duration;

use super::{
    EndReason, QrMatrix, SESSION_FOR, Section, SectionResult, SetupError, SetupEvent, SetupId,
    SetupRequest, SetupSession, SshError, SshPassword, SshSharing, SshStatus, WIREGUARD_CONFIG_MAX,
    WireGuardConfig, WireGuardError, WireGuardProblem, WireGuardState, WireGuardStatus,
    WireGuardTrouble, check_ssh_password,
};

/// The fake session's page address (an invented private address).
pub const FAKE_URL: &str = "http://10.11.12.13:8377/setup?code=482916";
/// Its code.
pub const FAKE_CODE: &str = "482916";

/// The server of every config the fake takes (an invented name).
pub const FAKE_ENDPOINT: &str = "vpn.example.test:51820";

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
    wireguard: WireGuardStatus,
    /// What every WireGuard request is answered with instead (none: done).
    wireguard_failure: Option<WireGuardError>,
    /// What an import is refused with (none: taken).
    wireguard_refusal: Option<WireGuardProblem>,
    /// Configs taken (the fake keeps none).
    configs: u32,
}

impl Default for FakeSetup {
    fn default() -> FakeSetup {
        FakeSetup::new()
    }
}

impl FakeSetup {
    /// No session; SSH on with the image's password; no WireGuard config.
    pub fn new() -> FakeSetup {
        FakeSetup {
            open: None,
            ssh: SshStatus {
                on: true,
                password: SshPassword::Default,
                sharing: SshSharing::Ready,
            },
            ssh_failure: None,
            passwords: 0,
            wireguard: WireGuardStatus::none(),
            wireguard_failure: None,
            wireguard_refusal: None,
            configs: 0,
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
            SetupRequest::Finish { .. } => Vec::new(),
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
            SetupRequest::WireGuardStatus { .. }
            | SetupRequest::WireGuardImport { .. }
            | SetupRequest::WireGuardSwitch { .. }
            | SetupRequest::WireGuardRemove { .. } => vec![SetupEvent::WireGuard {
                id,
                status: self.wireguard_answer(r),
            }],
        }
    }

    fn wireguard_answer(&mut self, r: &SetupRequest) -> Result<WireGuardStatus, WireGuardError> {
        if let Some(e) = self.wireguard_failure {
            return Err(e);
        }
        match r {
            SetupRequest::WireGuardImport { config, .. } => {
                let problem = match config.expose() {
                    t if t.len() > WIREGUARD_CONFIG_MAX => Some(WireGuardProblem::TooBig),
                    t if t.trim().is_empty() => Some(WireGuardProblem::NotAConfig),
                    _ => self.wireguard_refusal,
                };
                if let Some(p) = problem {
                    return Err(WireGuardError::Refused(p));
                }
                self.configs += 1;
                self.wireguard = WireGuardStatus {
                    config: WireGuardConfig::Ok,
                    enabled: true,
                    state: WireGuardState::Connecting,
                    endpoint: Some(FAKE_ENDPOINT.into()),
                    ..WireGuardStatus::none()
                };
            }
            SetupRequest::WireGuardSwitch { on: true, .. } => {
                match self.wireguard.config {
                    WireGuardConfig::None => return Err(WireGuardError::NoConfig),
                    WireGuardConfig::Invalid(p) => return Err(WireGuardError::Refused(p)),
                    WireGuardConfig::Ok => {}
                }
                if !self.wireguard.enabled {
                    self.wireguard.enabled = true;
                    self.wireguard.state = WireGuardState::Connecting;
                }
            }
            SetupRequest::WireGuardSwitch { on: false, .. } => {
                self.wireguard.enabled = false;
                self.wireguard.state = WireGuardState::Off;
                self.wireguard.trouble = None;
                self.wireguard.handshake = None;
            }
            SetupRequest::WireGuardRemove { .. } => self.wireguard = WireGuardStatus::none(),
            _ => {}
        }
        Ok(self.wireguard.clone())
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

    pub fn wireguard(&self) -> &WireGuardStatus {
        &self.wireguard
    }

    /// WireGuard as the helper would now report it.
    pub fn set_wireguard(&mut self, status: WireGuardStatus) {
        self.wireguard = status;
    }

    /// The server answered `ago`: connected (nothing while it is off).
    pub fn wireguard_connects(&mut self, ago: Duration) {
        if self.wireguard.enabled {
            self.wireguard.state = WireGuardState::Connected;
            self.wireguard.trouble = None;
            self.wireguard.handshake = Some(ago);
        }
    }

    /// The tunnel can't come up, and why (nothing while it is off).
    pub fn wireguard_fails(&mut self, trouble: WireGuardTrouble) {
        if self.wireguard.enabled {
            self.wireguard.state = WireGuardState::Failed;
            self.wireguard.trouble = Some(trouble);
        }
    }

    /// What every WireGuard request is answered with from now on (none: done).
    pub fn fail_wireguard(&mut self, failure: Option<WireGuardError>) {
        self.wireguard_failure = failure;
    }

    /// What an import is refused with from now on (none: taken).
    pub fn refuse_wireguard(&mut self, problem: Option<WireGuardProblem>) {
        self.wireguard_refusal = problem;
    }

    /// How many configs were taken (none is kept).
    pub fn configs_imported(&self) -> u32 {
        self.configs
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

    #[test]
    fn wireguard_connects_when_the_test_says_and_a_refusal_changes_nothing() {
        let mut s = FakeSetup::new();
        let ask = |s: &mut FakeSetup, r: SetupRequest| match s.request(&r).pop() {
            Some(SetupEvent::WireGuard { id, status }) => {
                assert_eq!(id, r.id());
                status
            }
            other => panic!("wireguard: {other:?}"),
        };
        let status = SetupRequest::WireGuardStatus { id: SetupId(1) };
        let import = |text: &str| SetupRequest::WireGuardImport {
            id: SetupId(2),
            config: SecretText::new(text),
        };
        let switch = |on| SetupRequest::WireGuardSwitch { id: SetupId(3), on };
        assert_eq!(ask(&mut s, status.clone()), Ok(WireGuardStatus::none()));
        assert_eq!(ask(&mut s, switch(true)), Err(WireGuardError::NoConfig));
        assert_eq!(
            ask(&mut s, import(" ")),
            Err(WireGuardError::Refused(WireGuardProblem::NotAConfig))
        );
        s.refuse_wireguard(Some(WireGuardProblem::NotAllTraffic));
        assert_eq!(
            ask(&mut s, import("a config")),
            Err(WireGuardError::Refused(WireGuardProblem::NotAllTraffic))
        );
        assert_eq!(s.wireguard(), &WireGuardStatus::none());
        s.refuse_wireguard(None);
        let now = ask(&mut s, import("a config")).expect("taken");
        assert_eq!((now.enabled, now.state), (true, WireGuardState::Connecting));
        assert_eq!(now.endpoint.as_deref(), Some(FAKE_ENDPOINT));
        assert_eq!(s.configs_imported(), 1);
        s.wireguard_connects(Duration::from_secs(4));
        let now = ask(&mut s, status.clone()).expect("status");
        assert_eq!(now.state, WireGuardState::Connected);
        assert_eq!(now.handshake, Some(Duration::from_secs(4)));
        s.wireguard_fails(WireGuardTrouble::NoHandshake);
        assert!(ask(&mut s, status.clone()).expect("status").blocking());
        let now = ask(&mut s, switch(false)).expect("off");
        assert_eq!((now.config, now.enabled), (WireGuardConfig::Ok, false));
        assert_eq!((now.state, now.trouble), (WireGuardState::Off, None));
        s.fail_wireguard(Some(WireGuardError::Unavailable));
        assert_eq!(ask(&mut s, status), Err(WireGuardError::Unavailable));
        s.fail_wireguard(None);
        assert_eq!(
            ask(&mut s, SetupRequest::WireGuardRemove { id: SetupId(4) }),
            Ok(WireGuardStatus::none())
        );
    }
}
