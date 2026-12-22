// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! WireGuard as Settings shows it (docs/decisions/0020-wireguard-for-the-whole-box.md;
//! docs/ui/design.md, "Settings"), as decisions and words: the state as the core last said it
//! ([`WireGuardView`]), when it is asked again, a change on its way, and the words for each
//! state, for what is wrong with a config and for what the core refuses.
//!
//! The state moves by itself (the tunnel comes up, the server stops answering), and the core
//! sends nothing by itself: it is asked as the section comes into view and again
//! [`WIREGUARD_ASK_EVERY`] after each answer while it shows, one request at a time, and never
//! otherwise. An answer that says what shows already draws nothing: how long ago the server
//! answered differs each time and isn't shown, so it isn't kept.
//!
//! A config is given on the setup's page, on a phone or a computer (`crate::wizard`, its
//! phone's screen alone), or over SSH, never typed on the TV; no key of it is ever here to
//! show.

use std::time::Duration;

use tern_api::setup::{
    SetupId, WIREGUARD_ASK_EVERY, WireGuardConfig, WireGuardError, WireGuardProblem,
    WireGuardState, WireGuardStatus, WireGuardTrouble,
};

/// Settings' place for WireGuard: first in Network.
pub const SECTION: &str = crate::settings::words::NETWORK;
pub const CATEGORY: &str = "WireGuard";
/// The rows' labels.
pub const ADD: &str = "Add a config from your phone or computer";
pub const REPLACE: &str = "Replace the config\u{2026}";
pub const REMOVE: &str = "Remove";
/// The lines under the rows.
const ABOUT: &str = "Sends all internet traffic through a VPN. You need a config: a small file \
                     from your VPN provider";
const CONNECTING_NOTE: &str = "Connecting to the VPN server. The internet is blocked until it \
                               connects; your local network works";
const CONNECTED_NOTE: &str = "The internet goes through the VPN. At home use addresses: names \
                              only your router knows aren't found";
const TROUBLE_NOTE: &str = "Tern keeps trying. If this stays, get a new config from your VPN \
                            provider, or turn WireGuard off";
const INVALID_NOTE: &str = "Replace it with a new config from your VPN provider, or turn \
                            WireGuard off";
const OFF_NOTE: &str = "Off: this box uses the internet without the VPN. The config is kept";
pub const ADD_NOTE: &str = "Scan a code or open an address, and choose the file from your VPN \
                            provider: it connects at once";
pub const SERVER_NOTE: &str = "The VPN server the config names";
pub const REMOVE_NOTE: &str = "Deletes the config: this box uses the internet without the VPN then";
/// OK on the switch before the core's first answer.
pub const NOT_KNOWN: &str = "WireGuard's state isn't known yet: a moment";
/// The config taken from the phone, as its section says it.
pub const SAVED_CONNECTING: &str = "Saved. Connecting\u{2026}";
/// What a tunnel that is down means, after why it is.
const BLOCKED: &str = "The internet is blocked until it connects; your local network works.";

/// What a WireGuard row asks (a request's id is Home's to mint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Switch(bool),
    Remove,
    /// The phone's screen alone, for a config.
    Phone,
}

/// A change asked from Settings, on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Switch(bool),
    Remove,
}

/// The status asked again and again, while the section shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Poll {
    /// The last request (the status, or a change: its answer says the status too), not
    /// answered yet.
    waiting: Option<SetupId>,
    /// When the next goes; none: at once.
    at: Option<Duration>,
    /// This system has no WireGuard: not asked again until the section is opened anew.
    rests: bool,
}

/// WireGuard as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WireGuardView {
    /// As the core last said, but for how long ago the server answered; none before its
    /// first answer.
    pub status: Option<WireGuardStatus>,
    /// Why the state couldn't be read the last time, in words.
    pub unread: Option<String>,
    pub pending: Option<(SetupId, Change)>,
    /// Remove was chosen once: OK again removes.
    pub sure: bool,
    poll: Poll,
}

impl WireGuardView {
    /// The time moved on, the section showing or not: whether to ask the status now.
    pub fn due(&mut self, shown: bool, now: Duration) -> bool {
        if !shown {
            self.poll.at = None;
            self.poll.rests = false;
            return false;
        }
        self.poll.waiting.is_none() && !self.poll.rests && self.poll.at.is_none_or(|at| now >= at)
    }

    /// When the status is next asked (while the section shows).
    pub fn deadline(&self) -> Option<Duration> {
        self.poll
            .at
            .filter(|_| self.poll.waiting.is_none() && !self.poll.rests)
    }

    /// A request went out: the next follows its answer.
    pub fn asked(&mut self, id: SetupId, change: Option<Change>) {
        self.poll.waiting = Some(id);
        self.poll.at = None;
        if let Some(c) = change {
            self.pending = Some((id, c));
            self.sure = false;
        }
    }

    /// The core's answer to a WireGuard request, at `now`: a line to say when it answers a
    /// change of Settings'.
    pub fn answered(
        &mut self,
        id: SetupId,
        status: &Result<WireGuardStatus, WireGuardError>,
        now: Duration,
    ) -> Option<String> {
        if self.poll.waiting == Some(id) {
            self.poll.waiting = None;
            self.poll.at = Some(now + WIREGUARD_ASK_EVERY);
        }
        let own = self.pending.filter(|(p, _)| *p == id).map(|(_, c)| c);
        if own.is_some() {
            self.pending = None;
        }
        match status {
            Ok(s) => {
                self.status = Some(WireGuardStatus {
                    handshake: None,
                    ..s.clone()
                });
                self.unread = None;
                if s.config == WireGuardConfig::None {
                    self.sure = false;
                }
            }
            Err(WireGuardError::Unavailable) => {
                self.poll.rests = true;
                self.unread = Some(error(WireGuardError::Unavailable));
            }
            // a change refused says so for a moment; the state is asked again shortly
            Err(_) if own.is_some() => {}
            // what was shown stays: asked again shortly
            Err(WireGuardError::Busy | WireGuardError::Backlog) => {}
            Err(WireGuardError::Failed | WireGuardError::Refused(_) | WireGuardError::NoConfig) => {
                self.unread =
                    Some("WireGuard's state couldn't be read: Tern tries again".to_string());
            }
        }
        Some(match (status, own?) {
            (Ok(_), Change::Switch(true)) => "WireGuard is on".to_string(),
            (Ok(_), Change::Switch(false)) => {
                "WireGuard is off: the box uses the internet without it".to_string()
            }
            (Ok(_), Change::Remove) => "WireGuard's config is removed".to_string(),
            (Err(e), _) => error(*e),
        })
    }

    /// Whether the box keeps a config (one it can't use too).
    pub fn has_config(&self) -> bool {
        self.status
            .as_ref()
            .is_some_and(|s| s.config != WireGuardConfig::None)
    }

    /// The change on its way.
    pub fn changing(&self) -> Option<Change> {
        self.pending.map(|(_, c)| c)
    }

    /// The switch's state in words, and whether it is a failure (the warm red).
    pub fn state(&self) -> (&'static str, bool) {
        match self.changing() {
            Some(Change::Switch(true)) => return ("Turning on\u{2026}", false),
            Some(Change::Switch(false)) => return ("Turning off\u{2026}", false),
            Some(Change::Remove) => return ("Removing\u{2026}", false),
            None => {}
        }
        let Some(s) = &self.status else {
            return if self.unread.is_some() {
                ("Not available", false)
            } else {
                ("Checking\u{2026}", false)
            };
        };
        match (s.config, s.enabled, s.state) {
            (WireGuardConfig::None, _, _) => ("Not set up", false),
            (WireGuardConfig::Invalid(_), true, _) => ("On, not connected", true),
            (WireGuardConfig::Invalid(_) | WireGuardConfig::Ok, false, _) => ("Off", false),
            (WireGuardConfig::Ok, true, WireGuardState::Connected) => ("On, connected", false),
            (WireGuardConfig::Ok, true, WireGuardState::Connecting | WireGuardState::Off) => {
                ("On, connecting\u{2026}", false)
            }
            (WireGuardConfig::Ok, true, WireGuardState::Failed) => ("On, not connected", true),
        }
    }

    /// What is wrong and what it means, a line each, in the warm red under the switch: a
    /// config that can't be used, a tunnel that can't come up.
    pub fn warnings(&self) -> Vec<String> {
        let Some(s) = &self.status else {
            return Vec::new();
        };
        match (s.config, s.enabled) {
            (WireGuardConfig::None, _) | (WireGuardConfig::Ok, false) => Vec::new(),
            (WireGuardConfig::Invalid(p), on) => {
                let mut v = vec![format!("The config can't be used: {}.", problem(p))];
                if on {
                    v.push(BLOCKED.to_string());
                }
                v
            }
            (WireGuardConfig::Ok, true) => match (s.state, s.trouble) {
                (WireGuardState::Connected, _)
                | (WireGuardState::Connecting | WireGuardState::Off, None) => Vec::new(),
                (WireGuardState::Failed, None) => {
                    vec![format!("WireGuard can't connect. {BLOCKED}")]
                }
                (
                    WireGuardState::Failed | WireGuardState::Connecting | WireGuardState::Off,
                    Some(t),
                ) => vec![trouble(t)],
            },
        }
    }

    /// The config's lines Tern leaves out, named; none when it uses them all.
    pub fn ignored(&self) -> Option<String> {
        let names = &self.status.as_ref()?.ignored;
        (!names.is_empty())
            .then(|| format!("Lines of the config Tern doesn't use: {}", names.join(", ")))
    }

    /// The line under the rows while the switch has the focus.
    pub fn note(&self) -> String {
        if let Some(why) = &self.unread {
            return why.clone();
        }
        let Some(s) = &self.status else {
            return ABOUT.to_string();
        };
        match (s.config, s.enabled, s.state) {
            (WireGuardConfig::None, _, _) => ABOUT,
            (WireGuardConfig::Invalid(_) | WireGuardConfig::Ok, false, _) => OFF_NOTE,
            (WireGuardConfig::Invalid(_), true, _) => INVALID_NOTE,
            (WireGuardConfig::Ok, true, WireGuardState::Connected) => CONNECTED_NOTE,
            (WireGuardConfig::Ok, true, WireGuardState::Failed) => TROUBLE_NOTE,
            (WireGuardConfig::Ok, true, WireGuardState::Connecting | WireGuardState::Off) => {
                CONNECTING_NOTE
            }
        }
        .to_string()
    }
}

/// Why the tunnel isn't up and what that means, in words.
pub fn trouble(t: WireGuardTrouble) -> String {
    match t {
        WireGuardTrouble::NoNetwork => {
            "This box has no network. WireGuard connects by itself once it is back.".to_string()
        }
        WireGuardTrouble::EndpointLookup => {
            format!("The VPN server's name can't be found. {BLOCKED}")
        }
        WireGuardTrouble::NoHandshake => format!("No answer from the VPN server. {BLOCKED}"),
        WireGuardTrouble::Internal => format!("WireGuard failed on this box. {BLOCKED}"),
    }
}

/// What is wrong with a config, short: the phone's page says what to do about it. The names
/// are the config's own, for finding the line.
pub fn problem(p: WireGuardProblem) -> &'static str {
    match p {
        WireGuardProblem::TooBig => "the file is too large to be one",
        WireGuardProblem::NotAConfig => "that isn't a WireGuard config",
        WireGuardProblem::BadPrivateKey => "its PrivateKey is missing or wrong",
        WireGuardProblem::BadAddress => "its Address is missing or wrong",
        WireGuardProblem::NoPeer => "it names no server ([Peer])",
        WireGuardProblem::ManyPeers => "it names more than one server",
        WireGuardProblem::BadPublicKey => "its PublicKey is missing or wrong",
        WireGuardProblem::BadPresharedKey => "its PresharedKey is wrong",
        WireGuardProblem::BadEndpoint => "its Endpoint is missing or wrong",
        WireGuardProblem::NotAllTraffic => "its AllowedIPs leave traffic out",
        WireGuardProblem::BadValue => "one of its lines is wrong",
        WireGuardProblem::Other => "this box can't use it",
    }
}

/// Why a WireGuard request wasn't done, in words.
pub fn error(e: WireGuardError) -> String {
    match e {
        WireGuardError::Refused(p) => format!("The config can't be used: {}", problem(p)),
        WireGuardError::NoConfig => "There is no config yet: add one first".to_string(),
        WireGuardError::Unavailable => "WireGuard can't be used on this system".to_string(),
        WireGuardError::Failed => "WireGuard's change failed: try again".to_string(),
        WireGuardError::Busy | WireGuardError::Backlog => {
            "Tern is busy: try again in a moment".to_string()
        }
    }
}

/// Why the phone's config wasn't kept, after "Not saved: ".
pub fn not_saved(e: WireGuardError) -> &'static str {
    match e {
        WireGuardError::Refused(p) => problem(p),
        WireGuardError::NoConfig => "there is no config yet",
        WireGuardError::Unavailable => "WireGuard can't be used on this system",
        WireGuardError::Failed => "the box couldn't do it: try again",
        WireGuardError::Busy | WireGuardError::Backlog => "the box is busy: try again",
    }
}

/// The state for the journal: never the server, and nothing that differs at each answer.
pub fn journal(status: &Result<WireGuardStatus, WireGuardError>) -> String {
    match status {
        Ok(s) => {
            let mut out = format!(
                "WireGuard: config {:?}, {}, {:?}",
                s.config,
                if s.enabled { "on" } else { "off" },
                s.state
            );
            if let Some(t) = s.trouble {
                out.push_str(&format!(" ({t:?})"));
            }
            out
        }
        Err(e) => format!("WireGuard: {e:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn status(state: WireGuardState, trouble: Option<WireGuardTrouble>) -> WireGuardStatus {
        WireGuardStatus {
            config: WireGuardConfig::Ok,
            enabled: state != WireGuardState::Off,
            state,
            trouble,
            endpoint: Some("vpn.example.com:51820".to_string()),
            handshake: None,
            ignored: Vec::new(),
        }
    }

    fn view(s: WireGuardStatus) -> WireGuardView {
        WireGuardView {
            status: Some(s),
            ..WireGuardView::default()
        }
    }

    #[test]
    fn the_status_is_asked_two_seconds_after_each_answer_while_it_shows_only() {
        let mut v = WireGuardView::default();
        assert!(!v.due(false, S));
        assert_eq!(v.deadline(), None);
        assert!(v.due(true, S), "at once as it comes into view");
        v.asked(SetupId(1), None);
        // one at a time, however long the answer takes
        assert!(!v.due(true, S * 30));
        assert_eq!(v.deadline(), None);
        let on = Ok(status(WireGuardState::Connecting, None));
        assert_eq!(v.answered(SetupId(1), &on, S * 31), None);
        assert_eq!(
            v.deadline(),
            Some(S * 33),
            "from the answer, not the request"
        );
        assert!(!v.due(true, S * 32));
        assert!(v.due(true, S * 33));
        v.asked(SetupId(2), None);
        // left while the answer is on its way: not asked again, nor when it comes
        assert!(!v.due(false, S * 34));
        v.answered(SetupId(2), &on, S * 34);
        assert!(!v.due(false, S * 40));
        assert_eq!(v.deadline(), None);
        assert!(v.due(true, S * 41));
        // a busy core changes nothing and is asked again later
        v.asked(SetupId(3), None);
        let before = v.status.clone();
        v.answered(SetupId(3), &Err(WireGuardError::Busy), S * 41);
        assert_eq!((v.status.clone(), v.unread.clone()), (before, None));
        assert_eq!(v.deadline(), Some(S * 43));
        // no WireGuard here: not asked again until the section is opened anew
        assert!(v.due(true, S * 43));
        v.asked(SetupId(4), None);
        v.answered(SetupId(4), &Err(WireGuardError::Unavailable), S * 43);
        assert!(!v.due(true, S * 60));
        assert_eq!(v.deadline(), None);
        assert!(!v.due(false, S * 61));
        assert!(v.due(true, S * 62));
    }

    #[test]
    fn an_answer_that_says_the_same_leaves_the_view_as_it_was() {
        let mut v = WireGuardView::default();
        v.asked(SetupId(1), None);
        let mut s = status(WireGuardState::Connected, None);
        s.handshake = Some(S * 4);
        v.answered(SetupId(1), &Ok(s.clone()), S);
        let shown = (v.status.clone(), v.unread.clone());
        v.asked(SetupId(2), None);
        s.handshake = Some(S * 6);
        v.answered(SetupId(2), &Ok(s), S * 3);
        assert_eq!((v.status.clone(), v.unread.clone()), shown);
    }

    #[test]
    fn each_state_has_its_words_and_a_failure_what_it_means() {
        let mut v = WireGuardView::default();
        assert_eq!(v.state(), ("Checking\u{2026}", false));
        v.status = Some(WireGuardStatus::none());
        assert_eq!(v.state(), ("Not set up", false));
        assert!(v.warnings().is_empty() && !v.has_config());
        let v = view(status(WireGuardState::Off, None));
        assert_eq!(v.state(), ("Off", false));
        let v = view(status(WireGuardState::Connecting, None));
        assert_eq!(v.state(), ("On, connecting\u{2026}", false));
        assert!(v.warnings().is_empty() && v.note().contains("blocked until it connects"));
        let v = view(status(WireGuardState::Connected, None));
        assert_eq!(v.state(), ("On, connected", false));
        assert!(v.note().contains("use addresses"));
        let v = view(status(
            WireGuardState::Failed,
            Some(WireGuardTrouble::NoHandshake),
        ));
        assert_eq!(v.state(), ("On, not connected", true));
        assert_eq!(
            v.warnings(),
            [
                "No answer from the VPN server. The internet is blocked until it connects; your \
              local network works."
            ]
        );
        // still trying, why is known already: said, the state as it is
        let v = view(status(
            WireGuardState::Connecting,
            Some(WireGuardTrouble::EndpointLookup),
        ));
        assert_eq!(v.state(), ("On, connecting\u{2026}", false));
        assert_eq!(v.warnings().len(), 1);
        // a config copied in by hand that can't be used, on and off
        let mut s = status(WireGuardState::Failed, None);
        s.config = WireGuardConfig::Invalid(WireGuardProblem::BadEndpoint);
        let v = view(s.clone());
        assert_eq!(v.state(), ("On, not connected", true));
        assert_eq!(v.warnings().len(), 2);
        s.enabled = false;
        let v = view(s);
        assert_eq!(v.state(), ("Off", false));
        assert_eq!(v.warnings().len(), 1, "the internet isn't blocked");
        let mut s = status(WireGuardState::Connected, None);
        s.ignored = vec!["PostUp".to_string(), "Table".to_string()];
        assert_eq!(
            view(s).ignored().as_deref(),
            Some("Lines of the config Tern doesn't use: PostUp, Table")
        );
    }

    #[test]
    fn a_change_is_said_when_answered_and_a_refusal_keeps_the_state() {
        let mut v = view(status(WireGuardState::Off, None));
        v.sure = true;
        v.asked(SetupId(7), Some(Change::Switch(true)));
        assert!(!v.sure);
        assert_eq!(v.state().0, "Turning on\u{2026}");
        // an answer to an earlier request isn't the change's
        let off = Ok(status(WireGuardState::Off, None));
        assert_eq!(v.answered(SetupId(6), &off, S), None);
        assert_eq!(v.state().0, "Turning on\u{2026}");
        assert_eq!(v.deadline(), None, "the change's answer is awaited");
        let said = v.answered(SetupId(7), &Err(WireGuardError::Failed), S);
        assert_eq!(
            said.as_deref(),
            Some("WireGuard's change failed: try again")
        );
        assert_eq!((v.state().0, v.unread.clone()), ("Off", None));
        assert_eq!(v.deadline(), Some(S * 3));
    }

    #[test]
    fn the_journal_s_line_names_no_server_and_says_the_same_of_the_same_state() {
        let mut s = status(WireGuardState::Failed, Some(WireGuardTrouble::NoHandshake));
        let first = journal(&Ok(s.clone()));
        assert_eq!(first, "WireGuard: config Ok, on, Failed (NoHandshake)");
        s.handshake = Some(S * 200);
        assert_eq!(journal(&Ok(s)), first);
    }
}
