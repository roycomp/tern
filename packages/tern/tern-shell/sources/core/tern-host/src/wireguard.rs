// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! WireGuard for the whole box (docs/decisions/0020-wireguard-for-the-whole-box.md), through
//! the root helper `tern-wireguard` (packages/tern/tern-wireguard; the ADR's "The helper's
//! interface"), run as `crate::helper` runs one, within [`ANSWER_WITHIN`]:
//!
//! - `tern-wireguard status`: `key=value` lines ([`parse_status`]), exit 0. It reads files
//!   only, so a UI that shows the state asks again and again.
//! - `tern-wireguard import -`: the config on its standard input only, never on its command
//!   line, in its environment or in a file of ours. Exit 3 with
//!   `tern-wireguard: refused: <reason>` on its error output when it refuses it (nothing
//!   changed).
//! - `tern-wireguard on`, `off`, `remove`: exit 0 done, 1 failed.
//!
//! The config passes through memory only, in bytes zeroed after ([`Wiped`]). The journal
//! gets the verb, the exit code and the refusal's name; never the helper's own words, which
//! could hold a line of the config (the helper has its own journal), nor the server's
//! address.
//!
//! A UI's requests run on a thread of their own ([`WireGuardWorker`], `wireguard-helper`),
//! the setup page's on its server's; [`WireGuardGate`] keeps the two from running the helper
//! at once. Tests give a fake helper ([`WireGuardHelper`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tern_api::setup::{
    SetupEvent, WIREGUARD_CONFIG_MAX, WireGuardConfig, WireGuardError, WireGuardProblem,
    WireGuardState, WireGuardStatus, WireGuardTrouble,
};

use crate::helper::{self, NotAsked, NotRun, Ran, Worker};
use crate::ssh::Wiped;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// The helper on the box.
pub(crate) const HELPER: &str = "/usr/bin/tern-wireguard";
/// How long a call may take: the helper writes a file and asks systemd at most.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(20);
/// The longest server's address shown (a host name's 253 characters, a port).
const ENDPOINT_MAX: usize = 262;
/// The names of ignored lines shown at most, and each one's length.
const IGNORED_MAX: usize = 32;

/// What the core asks of the helper.
pub(crate) trait WireGuardHelper: Send + Sync {
    fn status(&self) -> Result<WireGuardStatus, WireGuardError>;
    /// A config's bytes (the caller zeroes them).
    fn import(&self, config: &[u8]) -> Result<(), WireGuardError>;
    fn switch(&self, on: bool) -> Result<(), WireGuardError>;
    fn remove(&self) -> Result<(), WireGuardError>;
}

/// The helper, one call at a time.
pub(crate) struct WireGuardGate {
    helper: Box<dyn WireGuardHelper>,
    busy: Mutex<()>,
}

impl WireGuardGate {
    pub(crate) fn new(helper: Box<dyn WireGuardHelper>) -> Arc<WireGuardGate> {
        Arc::new(WireGuardGate {
            helper,
            busy: Mutex::new(()),
        })
    }

    /// `f`, then the status after.
    fn with(
        &self,
        f: impl FnOnce(&dyn WireGuardHelper) -> Result<(), WireGuardError>,
    ) -> Result<WireGuardStatus, WireGuardError> {
        let _held = self.busy.lock().map_err(|_| WireGuardError::Failed)?;
        f(&*self.helper)?;
        self.helper.status()
    }

    pub(crate) fn status(&self) -> Result<WireGuardStatus, WireGuardError> {
        self.with(|_| Ok(()))
    }

    /// A new config: kept, on and connecting, or refused with nothing changed.
    pub(crate) fn import(&self, config: &Wiped) -> Result<WireGuardStatus, WireGuardError> {
        let refused = |p| Err(WireGuardError::Refused(p));
        if config.0.len() > WIREGUARD_CONFIG_MAX {
            return refused(WireGuardProblem::TooBig);
        }
        if config.0.iter().all(u8::is_ascii_whitespace) {
            return refused(WireGuardProblem::NotAConfig);
        }
        self.with(|h| h.import(&config.0))
    }

    /// On (with a config that can be used) or off.
    pub(crate) fn switch(&self, on: bool) -> Result<WireGuardStatus, WireGuardError> {
        self.with(|h| {
            if on {
                match h.status()?.config {
                    WireGuardConfig::None => return Err(WireGuardError::NoConfig),
                    WireGuardConfig::Invalid(p) => return Err(WireGuardError::Refused(p)),
                    WireGuardConfig::Ok => {}
                }
            }
            h.switch(on)
        })
    }

    pub(crate) fn remove(&self) -> Result<WireGuardStatus, WireGuardError> {
        self.with(|h| h.remove())
    }
}

/// The helper on the box ([`HELPER`]).
pub(crate) struct BoxWireGuard {
    program: PathBuf,
    within: Duration,
    /// The last status failed: said once, not at every look.
    failing: AtomicBool,
}

impl BoxWireGuard {
    pub(crate) fn on_the_box() -> BoxWireGuard {
        BoxWireGuard::at(PathBuf::from(HELPER), ANSWER_WITHIN)
    }

    fn at(program: PathBuf, within: Duration) -> BoxWireGuard {
        BoxWireGuard {
            program,
            within,
            failing: AtomicBool::new(false),
        }
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Result<Ran, WireGuardError> {
        helper::run("wireguard", &self.program, args, input, self.within).map_err(|e| match e {
            NotRun::Missing => WireGuardError::Unavailable,
            NotRun::CantStart => WireGuardError::Failed,
        })
    }

    /// A verb that changes something: done, refused or failed, and said.
    fn change(&self, args: &[&str], input: Option<&[u8]>) -> Result<(), WireGuardError> {
        let verb = args.first().copied().unwrap_or("");
        let ran = self.run(args, input)?;
        let refusal = (ran.code == Some(3))
            .then(|| parse_refusal(&ran.err))
            .flatten();
        match (ran.code, refusal) {
            (Some(0), _) => {
                log!("wireguard: {verb}: done");
                Ok(())
            }
            (_, Some(p)) => {
                log!("wireguard: {verb}: refused ({p:?})");
                Err(WireGuardError::Refused(p))
            }
            (code, None) => {
                log!("wireguard: {verb} failed ({code:?})");
                Err(WireGuardError::Failed)
            }
        }
    }
}

impl WireGuardHelper for BoxWireGuard {
    fn status(&self) -> Result<WireGuardStatus, WireGuardError> {
        let ran = self.run(&["status"], None)?;
        let status = (ran.code == Some(0))
            .then(|| parse_status(&ran.out))
            .flatten();
        let failed_before = self.failing.swap(status.is_none(), Ordering::Relaxed);
        if status.is_none() && !failed_before {
            log!("wireguard: status failed ({:?})", ran.code);
        }
        status.ok_or(WireGuardError::Failed)
    }

    fn import(&self, config: &[u8]) -> Result<(), WireGuardError> {
        self.change(&["import", "-"], Some(config))
    }

    fn switch(&self, on: bool) -> Result<(), WireGuardError> {
        self.change(&[if on { "on" } else { "off" }], None)
    }

    fn remove(&self) -> Result<(), WireGuardError> {
        self.change(&["remove"], None)
    }
}

/// A refusal's name, as the helper writes it.
fn problem(reason: &str) -> WireGuardProblem {
    use WireGuardProblem as P;
    match reason {
        "too-big" => P::TooBig,
        "not-a-config" => P::NotAConfig,
        "bad-private-key" => P::BadPrivateKey,
        "bad-address" => P::BadAddress,
        "no-peer" => P::NoPeer,
        "many-peers" => P::ManyPeers,
        "bad-public-key" => P::BadPublicKey,
        "bad-preshared-key" => P::BadPresharedKey,
        "bad-endpoint" => P::BadEndpoint,
        "not-all-traffic" => P::NotAllTraffic,
        "bad-value" => P::BadValue,
        _ => P::Other,
    }
}

/// The reason in the helper's error output (exit 3).
fn parse_refusal(err: &str) -> Option<WireGuardProblem> {
    err.lines()
        .find_map(|l| l.trim().strip_prefix("tern-wireguard: refused: "))
        .map(|r| problem(r.trim()))
}

/// `status`'s output; none without a config, whether it is enabled and a state it knows.
/// Lines with other names are left alone.
pub(crate) fn parse_status(out: &str) -> Option<WireGuardStatus> {
    let get = |key: &str| {
        out.lines()
            .filter_map(|l| l.trim().split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    };
    Some(WireGuardStatus {
        config: match get("config")? {
            "none" => WireGuardConfig::None,
            "ok" => WireGuardConfig::Ok,
            "invalid" => {
                WireGuardConfig::Invalid(get("reason").map_or(WireGuardProblem::Other, problem))
            }
            _ => return None,
        },
        enabled: match get("enabled")? {
            "yes" => true,
            "no" => false,
            _ => return None,
        },
        state: match get("state")? {
            "off" => WireGuardState::Off,
            "connecting" => WireGuardState::Connecting,
            "connected" => WireGuardState::Connected,
            "failed" => WireGuardState::Failed,
            _ => return None,
        },
        trouble: match get("problem") {
            Some("no-network") => Some(WireGuardTrouble::NoNetwork),
            Some("endpoint-lookup") => Some(WireGuardTrouble::EndpointLookup),
            Some("no-handshake") => Some(WireGuardTrouble::NoHandshake),
            Some("internal") => Some(WireGuardTrouble::Internal),
            _ => None,
        },
        endpoint: get("endpoint")
            .filter(|e| e.len() <= ENDPOINT_MAX && e.bytes().all(|b| b.is_ascii_graphic()))
            .map(String::from),
        handshake: get("handshake")
            .and_then(|s| s.parse().ok())
            .map(Duration::from_secs),
        // names only: anything else isn't one
        ignored: get("ignored")
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|n| {
                (1..=IGNORED_MAX).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .take(IGNORED_MAX)
            .map(String::from)
            .collect(),
    })
}

/// A UI's WireGuard request for the worker.
pub(crate) enum WireGuardJob {
    Status,
    Import(Wiped),
    Switch(bool),
    Remove,
}

/// The `wireguard-helper` thread.
pub(crate) type WireGuardWorker = Worker<WireGuardJob>;

impl WireGuardWorker {
    pub(crate) fn start(
        gate: Arc<WireGuardGate>,
        tell: Arc<dyn Fn(SetupEvent) + Send + Sync>,
    ) -> std::io::Result<WireGuardWorker> {
        let answer = move |id, job| {
            let status = match &job {
                WireGuardJob::Status => gate.status(),
                WireGuardJob::Import(config) => gate.import(config),
                WireGuardJob::Switch(on) => gate.switch(*on),
                WireGuardJob::Remove => gate.remove(),
            };
            SetupEvent::WireGuard { id, status }
        };
        Worker::spawn("wireguard-helper", answer, tell)
    }
}

impl From<NotAsked> for WireGuardError {
    fn from(e: NotAsked) -> WireGuardError {
        match e {
            NotAsked::Busy => WireGuardError::Busy,
            NotAsked::Gone => WireGuardError::Failed,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
