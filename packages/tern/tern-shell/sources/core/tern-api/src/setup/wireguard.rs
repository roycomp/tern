// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! WireGuard for the whole box (docs/decisions/0020-wireguard-for-the-whole-box.md): what a
//! UI shows of it and why a request about it wasn't done. The requests are
//! [`super::SetupRequest`]'s `WireGuard*`, each answered once, under its id, by
//! [`super::SetupEvent::WireGuard`] with the status after it ([`WireGuardStatus`]) or why not
//! ([`WireGuardError`]).
//!
//! # A state that moves by itself
//!
//! An answer says how things are at that moment: right after an import or a switch on, that
//! is [`WireGuardState::Connecting`], and the tunnel comes up (or goes down) later. The core
//! sends nothing by itself, so it costs nothing while no UI shows it: a UI that shows the
//! state asks [`super::SetupRequest::WireGuardStatus`] again [`WIREGUARD_ASK_EVERY`] after
//! each answer, for as long as it is shown, and stops then. One request at a time: the next
//! one after the answer to the last (more than a couple waiting are answered
//! [`WireGuardError::Busy`], which leaves what was shown as it is).
//!
//! The setup page has a section of its own ([`super::Section::WireGuard`]): a config the
//! phone sends is told as that section saved ([`super::SectionResult::SavedUnchecked`]: the
//! tunnel is still connecting); a UI that shows the state then asks for it.
//!
//! # What never comes back
//!
//! A config crosses as a [`super::SecretText`] and is never given back, whole or in part, but
//! for its server's address ([`WireGuardStatus::endpoint`]), which is shown to the user and
//! left out of `Debug`.

use std::time::Duration;

/// How long after a status a UI that shows it asks for the next.
pub const WIREGUARD_ASK_EVERY: Duration = Duration::from_secs(2);
/// The largest config the core takes, in bytes (a real one is under 1 KB).
pub const WIREGUARD_CONFIG_MAX: usize = 64 * 1024;

/// What is wrong with a config: why it was refused, or why the one kept isn't used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireGuardProblem {
    /// Too large to be one.
    TooBig,
    /// Not a WireGuard config (another file, an empty text).
    NotAConfig,
    /// The interface's `PrivateKey` is missing or isn't a key.
    BadPrivateKey,
    /// The interface's `Address` is missing or isn't one.
    BadAddress,
    /// No `[Peer]`: no server to connect to.
    NoPeer,
    /// More than one `[Peer]`.
    ManyPeers,
    /// The peer's `PublicKey` is missing or isn't a key.
    BadPublicKey,
    /// The peer's `PresharedKey` isn't a key.
    BadPresharedKey,
    /// The peer's `Endpoint` is missing or isn't `host:port`.
    BadEndpoint,
    /// `AllowedIPs` leaves some of the internet outside the tunnel.
    NotAllTraffic,
    /// Another line has a value it can't have.
    BadValue,
    /// Something this version has no name for.
    Other,
}

impl WireGuardProblem {
    /// Every one, for a UI's tests of its words.
    pub const ALL: [WireGuardProblem; 12] = [
        WireGuardProblem::TooBig,
        WireGuardProblem::NotAConfig,
        WireGuardProblem::BadPrivateKey,
        WireGuardProblem::BadAddress,
        WireGuardProblem::NoPeer,
        WireGuardProblem::ManyPeers,
        WireGuardProblem::BadPublicKey,
        WireGuardProblem::BadPresharedKey,
        WireGuardProblem::BadEndpoint,
        WireGuardProblem::NotAllTraffic,
        WireGuardProblem::BadValue,
        WireGuardProblem::Other,
    ];
}

/// The config the box keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireGuardConfig {
    /// None given: nothing to switch on.
    None,
    Ok,
    /// One is there that can't be used (a file copied in by hand), and why. While enabled,
    /// the internet is blocked all the same.
    Invalid(WireGuardProblem),
}

/// The tunnel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireGuardState {
    /// Off: the box's connections go straight to the internet.
    Off,
    /// On, no answer from the server yet: nothing reaches the internet meanwhile.
    Connecting,
    /// On and up: everything to the internet goes through it.
    Connected,
    /// On, and it can't come up as things are ([`WireGuardStatus::trouble`]): nothing
    /// reaches the internet.
    Failed,
}

/// Why the tunnel isn't up, when it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireGuardTrouble {
    /// The box has no network.
    NoNetwork,
    /// The server's name can't be looked up.
    EndpointLookup,
    /// The server doesn't answer (it is down, or the config's keys aren't its own any more).
    NoHandshake,
    /// The box's own part failed: the journal says more.
    Internal,
}

/// WireGuard as it is now.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct WireGuardStatus {
    pub config: WireGuardConfig,
    /// Switched on: it connects now and at every start, and without it nothing reaches the
    /// internet.
    pub enabled: bool,
    pub state: WireGuardState,
    /// Why it isn't connected, when it is known.
    pub trouble: Option<WireGuardTrouble>,
    /// The server, `host:port`, to show (never in `Debug`).
    pub endpoint: Option<String>,
    /// How long ago the server last answered.
    pub handshake: Option<Duration>,
    /// The config's lines that are not used, by their names (`PostUp`: commands are never
    /// run).
    pub ignored: Vec<String>,
}

impl WireGuardStatus {
    /// No config, off: a new box.
    pub fn none() -> WireGuardStatus {
        WireGuardStatus {
            config: WireGuardConfig::None,
            enabled: false,
            state: WireGuardState::Off,
            trouble: None,
            endpoint: None,
            handshake: None,
            ignored: Vec::new(),
        }
    }

    /// Enabled and not connected: the box has no internet now, and a UI says so.
    pub fn blocking(&self) -> bool {
        self.enabled && self.state != WireGuardState::Connected
    }
}

impl std::fmt::Debug for WireGuardStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireGuardStatus")
            .field("config", &self.config)
            .field("enabled", &self.enabled)
            .field("state", &self.state)
            .field("trouble", &self.trouble)
            .field("endpoint", &self.endpoint.as_ref().map(|_| ".."))
            .field("handshake", &self.handshake)
            .field("ignored", &self.ignored)
            .finish()
    }
}

/// Why a WireGuard request wasn't done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WireGuardError {
    /// The config refused, and why (nothing changed: the one kept before stays).
    Refused(WireGuardProblem),
    /// Switched on with no config kept.
    NoConfig,
    /// No helper on this system (a development run).
    Unavailable,
    /// The helper failed: nothing, or not all of it, was done.
    Failed,
    /// Other WireGuard requests are under way.
    Busy,
    /// The core never saw the request ([`crate::playback::Refusal::Backlog`]).
    Backlog,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_s_debug_names_no_server() {
        let mut s = WireGuardStatus::none();
        assert!(!s.blocking());
        s.config = WireGuardConfig::Ok;
        s.enabled = true;
        s.state = WireGuardState::Connecting;
        s.endpoint = Some("vpn.example.test:51820".into());
        assert!(s.blocking());
        let shown = format!("{s:?}");
        assert!(!shown.contains("example") && !shown.contains("51820"));
        assert!(shown.contains("Connecting") && shown.contains("endpoint: Some"));
        s.state = WireGuardState::Connected;
        assert!(!s.blocking());
    }
}
