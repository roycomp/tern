// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The first-start wizard as decisions, no drawing (docs/decisions/0017-phone-setup-first-boot-and-ssh.md,
//! point 3; docs/ui/design.md, "The setup wizard"). Shown over Home at the start while the
//! core's `setup.done` is off, and again from Settings > System > "Setup wizard".
//!
//! The steps: Welcome; "How would you like to set up Tern?" (Use your phone, recommended and
//! focused, or Continue on the TV); then the phone's screen (a setup session: the QR code,
//! the address and its code, each section as the phone saves it, the time left) or the TV's
//! steps (Settings' own rows, scoped to one part at a time: the media sources, the TMDB and
//! MDBList keys, Radarr and Sonarr, each with Skip or Next at its end); then SSH's choice
//! (unless the phone saved it), its password's question once it is on, the new password
//! typed twice; then a summary and Finish.
//!
//! Back goes one step back (from Welcome, when opened from Settings, to Settings). The setup
//! session lives only while the phone's screen shows: leaving it, whichever way, ends it
//! (`SetupRequest::End`), and a session that opens after its screen was left is ended at
//! once, so the core's server never outlives the screen. Nothing is forced: every part but
//! SSH's choice can be skipped, and the default SSH password kept (the summary warns).
//!
//! The phone's screen also shows alone ([`Wizard::alone`]), for one section of the page:
//! Settings' "Add a config from your phone or computer" (WireGuard). No other step,
//! `setup.done` as it is; Done or Back ends the session and returns to the rows it was opened from.

use std::time::Duration;

use tern_api::setup::{
    CheckFailure, EndReason, Section, SectionRefusal, SectionResult, SetupError, SetupEvent,
    SetupId, SetupRequest, SetupSession, SshPassword, SshStatus,
};

use crate::keyboard::Press;
use crate::requests;
use crate::sources as media;
use crate::ssh::{self, PasswordEntry, SetupIds, Typed};
use crate::wireguard;

/// A part of the setup done on the TV, through Settings' rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TvPart {
    Sources,
    Keys,
    Arr,
}

impl TvPart {
    pub const ALL: [TvPart; 3] = [TvPart::Sources, TvPart::Keys, TvPart::Arr];

    /// Its name in the column.
    pub fn name(self) -> &'static str {
        match self {
            TvPart::Sources => media::SECTION,
            TvPart::Keys => "TMDB and MDBList",
            TvPart::Arr => requests::SECTION,
        }
    }

    /// The Settings section its rows are.
    pub fn section(self) -> &'static str {
        match self {
            TvPart::Sources => media::SECTION,
            TvPart::Keys => "Media",
            TvPart::Arr => requests::SECTION,
        }
    }

    /// The settings shown, when not all of the section's.
    pub fn keys(self) -> Option<&'static [&'static str]> {
        match self {
            TvPart::Keys => Some(&["library.tmdb_key", "library.mdblist_key"]),
            TvPart::Sources | TvPart::Arr => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            TvPart::Sources => 0,
            TvPart::Keys => 1,
            TvPart::Arr => 2,
        }
    }

    fn after(self) -> Step {
        match self {
            TvPart::Sources => Step::Tv(TvPart::Keys),
            TvPart::Keys => Step::Tv(TvPart::Arr),
            TvPart::Arr => Step::Ssh,
        }
    }
}

/// The steps a TV's column lists: the parts, then SSH.
pub const TV_STEPS: [&str; 4] = [media::SECTION, "TMDB and MDBList", requests::SECTION, "SSH"];

/// Where the wizard is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Welcome,
    Choice,
    Phone,
    Tv(TvPart),
    /// SSH: Off or On.
    Ssh,
    /// SSH on: change the password, or keep the default.
    SshChange,
    /// The new password, typed twice.
    Password,
    Summary,
}

/// A button of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Begin,
    Phone,
    Tv,
    /// The phone's screen: what the phone saved is enough.
    Done,
    /// The phone's screen: the page closed, open it again.
    Again,
    Off,
    On,
    Change,
    Keep,
    Finish,
}

impl Button {
    pub fn word(self) -> &'static str {
        match self {
            Button::Begin => "Begin",
            Button::Phone => "Use your phone (recommended)",
            Button::Tv => "Continue on the TV",
            Button::Done => "Done",
            Button::Again => "Open the page again",
            Button::Off => "Off",
            Button::On => "On",
            Button::Change => "Change password (recommended)",
            Button::Keep => "Keep the default",
            Button::Finish => "Finish",
        }
    }

    /// The line under it, where it has one.
    pub fn detail(self) -> &'static str {
        match self {
            Button::Phone => "Scan a code; type the keys and addresses on your phone",
            Button::Tv => "Use the remote and the on-screen keyboard",
            Button::Off => "Nobody can log in to the box over the network",
            Button::On => "Log in as root from a computer on your network",
            Button::Change => "Typed twice on the on-screen keyboard",
            Button::Keep => "root / tern: anyone on your network could log in",
            Button::Begin | Button::Done | Button::Again | Button::Finish => "",
        }
    }

    /// Whether it is the step's way forward, a little brighter.
    pub fn primary(self) -> bool {
        matches!(
            self,
            Button::Begin | Button::Phone | Button::Done | Button::Change | Button::Finish
        )
    }
}

/// The setup session, as the phone's screen shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Session {
    None,
    /// Asked, not answered yet.
    Starting(SetupId),
    /// Open until `until` (on Home's clock).
    Open {
        session: SetupSession,
        until: Duration,
    },
    /// Ended by itself or refused: why, in words.
    Closed(String),
}

/// An answer the wizard waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Switch(bool),
    Password,
    Finish,
}

/// What a key or an answer asks of Home.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub setup: Vec<SetupRequest>,
    /// Back from Welcome, opened from Settings: the wizard closes (nothing finished).
    pub close: bool,
    /// Finished: the core has `setup.done` on.
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wizard {
    pub step: Step,
    /// The focused button.
    pub focus: usize,
    /// The steps before this one, and their focus: Back's way.
    trail: Vec<(Step, usize)>,
    /// Opened from Settings' button (Back from Welcome returns there).
    pub from_settings: bool,
    /// The phone's screen alone, for this section of the page: no other step.
    pub only: Option<Section>,
    pub session: Session,
    /// The sections the phone saved this time, the last result of each, in the page's order.
    pub phone: Vec<(Section, SectionResult)>,
    /// The phone saved SSH's choice: the TV doesn't ask it.
    pub ssh_on_phone: bool,
    /// "Keep the default" was chosen.
    pub kept_default: bool,
    /// The new password, typed (the step Password).
    pub entry: Option<PasswordEntry>,
    waiting: Option<(SetupId, Wait)>,
    /// What failed last, in words (the warm red), until the next key.
    pub message: Option<String>,
    /// A `Start` refused as busy was ended and asked again once.
    retried: bool,
    /// The time left as last shown, in whole seconds.
    shown_left: Option<u64>,
}

/// A session's end, in words.
fn ended(reason: EndReason) -> String {
    match reason {
        EndReason::Asked => "The setup page is closed".to_string(),
        EndReason::Expired => "The setup page closed after 10 minutes".to_string(),
        EndReason::WrongCodes => "The setup page closed: a wrong code was used 5 times".to_string(),
        EndReason::Failed => "The setup page stopped working".to_string(),
    }
}

/// A setup request refused, in words.
pub fn refused(e: SetupError) -> String {
    match e {
        SetupError::Busy => "Another setup page is open: try again in a moment".to_string(),
        SetupError::NoSession => "The setup page is closed".to_string(),
        SetupError::NoAddress => {
            "The box has no address on your network for a phone to reach: continue on the TV"
                .to_string()
        }
        SetupError::Unavailable => "The setup page can't be opened on this box".to_string(),
        SetupError::Failed => "The box couldn't keep the setting: try again".to_string(),
        SetupError::Backlog => "Tern is busy: try again in a moment".to_string(),
    }
}

/// [`refused`] on the phone's screen alone, where the TV has no other way to offer.
fn refused_alone(e: SetupError) -> String {
    match e {
        SetupError::NoAddress => "The box has no address on your network for a phone to reach: \
                                  check its network, then try again"
            .to_string(),
        SetupError::Busy
        | SetupError::NoSession
        | SetupError::Unavailable
        | SetupError::Failed
        | SetupError::Backlog => refused(e),
    }
}

/// A section of the page, by name.
pub fn section_name(s: Section) -> &'static str {
    match s {
        Section::Sources => "Media sources",
        Section::Tmdb => "TMDB key",
        Section::Mdblist => "MDBList key",
        Section::OpenSubtitles => "OpenSubtitles",
        Section::Radarr => "Radarr",
        Section::Sonarr => "Sonarr",
        Section::Ssh => "SSH",
        Section::WireGuard => "WireGuard",
    }
}

/// How a section's save went, as its row shows it: the dot's colour and the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Waiting,
    Ok,
    Warn,
    Failed,
}

/// A section's result in words, with its mark; none saved yet: waiting.
pub fn section_words(s: Section, r: Option<&SectionResult>) -> (Mark, String) {
    let app = match s {
        Section::Radarr => "Radarr",
        Section::Sonarr => "Sonarr",
        Section::Sources
        | Section::Tmdb
        | Section::Mdblist
        | Section::OpenSubtitles
        | Section::Ssh
        | Section::WireGuard => "the service",
    };
    match r {
        None => (Mark::Waiting, "Not yet".to_string()),
        // switched or removed: nothing was checked; a config kept connects now
        Some(SectionResult::Saved) if s == Section::WireGuard => (Mark::Ok, "Saved".to_string()),
        Some(SectionResult::SavedUnchecked) if s == Section::WireGuard => {
            (Mark::Ok, wireguard::SAVED_CONNECTING.to_string())
        }
        Some(SectionResult::Saved) => (Mark::Ok, "Saved and checked".to_string()),
        Some(SectionResult::SavedUnchecked) => (Mark::Ok, "Saved".to_string()),
        Some(SectionResult::CheckFailed(f)) => (
            Mark::Warn,
            match f {
                CheckFailure::KeyRefused => "Saved, but the key was refused".to_string(),
                CheckFailure::Unreachable => format!("Saved, but {app} doesn't answer"),
                CheckFailure::NotTheApp => format!("Saved, but that isn't {app}"),
            },
        ),
        Some(SectionResult::Refused(why)) => (
            Mark::Failed,
            match why {
                SectionRefusal::Invalid => "Not saved: Tern doesn't take that value".to_string(),
                SectionRefusal::Sources(e) => format!("Not saved: {}", media::refusal(e)),
                SectionRefusal::Ssh(e) => format!("Not saved: {}", ssh::error(e)),
                SectionRefusal::WireGuard(e) => {
                    format!("Not saved: {}", wireguard::not_saved(*e))
                }
                SectionRefusal::Mismatch => "Not saved: the two passwords differed".to_string(),
                SectionRefusal::Failed => "Not saved: the box couldn't keep it".to_string(),
            },
        ),
    }
}

/// Seconds left, a part of one counted whole (10:00 shows until a second has gone).
fn whole_seconds(left: Duration) -> u64 {
    left.as_secs() + u64::from(left.subsec_nanos() > 0)
}

/// `m:ss left`.
pub fn left_words(left: Duration) -> String {
    let s = whole_seconds(left);
    format!("{}:{:02} left", s / 60, s % 60)
}

impl Wizard {
    /// On Welcome; `from_settings` when Settings' button opened it.
    pub fn new(from_settings: bool) -> Wizard {
        Wizard {
            step: Step::Welcome,
            focus: 0,
            trail: Vec::new(),
            from_settings,
            only: None,
            session: Session::None,
            phone: Vec::new(),
            ssh_on_phone: false,
            kept_default: false,
            entry: None,
            waiting: None,
            message: None,
            retried: false,
            shown_left: None,
        }
    }

    /// The phone's screen alone, for `section` of the page (Settings opened it), and its
    /// session asked.
    pub fn alone(section: Section, ids: &mut SetupIds) -> (Wizard, Out) {
        let mut w = Wizard {
            step: Step::Phone,
            only: Some(section),
            ..Wizard::new(true)
        };
        let mut out = Out::default();
        w.start(ids, &mut out);
        (w, out)
    }

    /// The step's buttons, in order.
    pub fn buttons(&self) -> Vec<Button> {
        match self.step {
            Step::Welcome => vec![Button::Begin],
            Step::Choice => vec![Button::Phone, Button::Tv],
            Step::Phone if self.only.is_some() => match self.session {
                Session::Closed(_) => vec![Button::Again, Button::Done],
                Session::None | Session::Starting(_) | Session::Open { .. } => vec![Button::Done],
            },
            Step::Phone => match self.session {
                Session::Closed(_) => vec![Button::Again, Button::Tv, Button::Done],
                Session::None | Session::Starting(_) | Session::Open { .. } => {
                    vec![Button::Done, Button::Tv]
                }
            },
            Step::Ssh => vec![Button::Off, Button::On],
            Step::SshChange => vec![Button::Change, Button::Keep],
            Step::Summary => vec![Button::Finish],
            Step::Tv(_) | Step::Password => Vec::new(),
        }
    }

    /// Whether the step is a part on the TV (Settings' rows show it).
    pub fn on_tv(&self) -> bool {
        matches!(self.step, Step::Tv(_))
    }

    /// Whether an answer is awaited (the buttons dimmed, OK does nothing).
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// The time left on the phone's screen, at `now`.
    pub fn left(&self, now: Duration) -> Option<Duration> {
        match &self.session {
            Session::Open { until, .. } if self.step == Step::Phone => {
                Some(until.saturating_sub(now))
            }
            Session::None | Session::Starting(_) | Session::Open { .. } | Session::Closed(_) => {
                None
            }
        }
    }

    /// The time moved on: whether the time left shown changed.
    pub fn tick(&mut self, now: Duration) -> bool {
        let left = self.left(now).map(whole_seconds);
        let changed = left != self.shown_left;
        self.shown_left = left;
        changed
    }

    /// When the time left shown changes next.
    pub fn deadline(&self, now: Duration) -> Option<Duration> {
        let left = self.left(now)?;
        let frac = left.subsec_nanos();
        let to_next = if frac == 0 {
            Duration::from_secs(1)
        } else {
            Duration::from_nanos(u64::from(frac))
        };
        Some(now + to_next)
    }

    /// Goes to `to`: the session ended if the phone's screen is left, opened if it is
    /// entered; what the step needs asked.
    fn go(&mut self, to: Step, focus: usize, ids: &mut SetupIds, out: &mut Out) {
        if self.step == Step::Phone && to != Step::Phone {
            self.end(ids, out);
        }
        if to == Step::Phone && self.step != Step::Phone {
            self.start(ids, out);
        }
        if to == Step::Summary || to == Step::Ssh {
            out.setup.push(SetupRequest::SshStatus { id: ids.next() });
        }
        self.entry = (to == Step::Password).then(PasswordEntry::new);
        self.step = to;
        self.focus = focus;
        self.message = None;
        self.waiting = None;
    }

    /// The phone's screen left: its session, open or opening, ended.
    fn end(&mut self, ids: &mut SetupIds, out: &mut Out) {
        match self.session {
            Session::Starting(_) | Session::Open { .. } => {
                out.setup.push(SetupRequest::End { id: ids.next() });
            }
            Session::None | Session::Closed(_) => {}
        }
        self.session = Session::None;
        self.shown_left = None;
    }

    /// Forward to `to`, this step kept for Back.
    fn forward(&mut self, to: Step, ids: &mut SetupIds, out: &mut Out) {
        self.trail.push((self.step, self.focus));
        self.go(to, 0, ids, out);
    }

    fn start(&mut self, ids: &mut SetupIds, out: &mut Out) {
        let id = ids.next();
        self.session = Session::Starting(id);
        self.phone.clear();
        self.retried = false;
        out.setup.push(SetupRequest::Start { id });
    }

    /// One step back.
    pub fn back(&mut self, ids: &mut SetupIds) -> Out {
        let mut out = Out::default();
        match self.trail.pop() {
            Some((step, focus)) => self.go(step, focus, ids, &mut out),
            None => {
                if self.only.is_some() {
                    self.end(ids, &mut out);
                }
                out.close = self.from_settings;
            }
        }
        out
    }

    /// The TV's part ended with Next or Skip: on to the next.
    pub fn next(&mut self, ids: &mut SetupIds) -> Out {
        let mut out = Out::default();
        if let Step::Tv(part) = self.step {
            self.forward(part.after(), ids, &mut out);
        }
        out
    }

    /// After the phone: SSH, unless the phone saved it.
    fn after_phone(&self) -> Step {
        if self.ssh_on_phone {
            Step::Summary
        } else {
            Step::Ssh
        }
    }

    /// A key on a step of the wizard's own (not the TV's parts, which are Settings').
    pub fn key(&mut self, p: Press, now: Duration, ids: &mut SetupIds) -> Out {
        let mut out = Out::default();
        if self.step == Step::Password {
            return self.key_password(p, now, ids);
        }
        if p == Press::Back {
            return self.back(ids);
        }
        let n = self.buttons().len();
        match p {
            Press::Up | Press::Left => self.focus = self.focus.saturating_sub(1),
            Press::Down | Press::Right => self.focus = (self.focus + 1).min(n.saturating_sub(1)),
            Press::Char(_) | Press::Back => {}
            Press::Ok if self.waiting.is_some() => {}
            Press::Ok => {
                let Some(b) = self.buttons().get(self.focus).copied() else {
                    return out;
                };
                self.press(b, ids, &mut out);
            }
        }
        out
    }

    fn press(&mut self, b: Button, ids: &mut SetupIds, out: &mut Out) {
        self.message = None;
        match b {
            Button::Begin => self.forward(Step::Choice, ids, out),
            Button::Phone => self.forward(Step::Phone, ids, out),
            Button::Tv => self.forward(Step::Tv(TvPart::Sources), ids, out),
            Button::Done if self.only.is_some() => {
                self.end(ids, out);
                out.close = true;
            }
            Button::Done => self.forward(self.after_phone(), ids, out),
            Button::Again => {
                self.start(ids, out);
                self.focus = 0;
            }
            Button::Off | Button::On => {
                let on = b == Button::On;
                let id = ids.next();
                self.waiting = Some((id, Wait::Switch(on)));
                out.setup.push(SetupRequest::SshSwitch { id, on });
            }
            Button::Change => self.forward(Step::Password, ids, out),
            Button::Keep => {
                self.kept_default = true;
                self.forward(Step::Summary, ids, out);
            }
            Button::Finish => {
                let id = ids.next();
                self.waiting = Some((id, Wait::Finish));
                out.setup.push(SetupRequest::Finish { id });
            }
        }
    }

    fn key_password(&mut self, p: Press, now: Duration, ids: &mut SetupIds) -> Out {
        let mut out = Out::default();
        if self.waiting.is_some() {
            if p == Press::Back {
                self.waiting = None;
                return self.back(ids);
            }
            return out;
        }
        let Some(e) = self.entry.as_mut() else {
            return self.back(ids);
        };
        match e.press(p, now) {
            Typed::Stay => {}
            Typed::Cancel => return self.back(ids),
            Typed::Done(password) => {
                let id = ids.next();
                self.waiting = Some((id, Wait::Password));
                self.message = None;
                out.setup.push(SetupRequest::SshPassword { id, password });
            }
        }
        out
    }

    /// The core's news of the setup, at `now`.
    pub fn on_event(&mut self, e: &SetupEvent, now: Duration, ids: &mut SetupIds) -> Out {
        let mut out = Out::default();
        match e {
            SetupEvent::Started { id, session } => {
                if self.session == Session::Starting(*id) && self.step == Step::Phone {
                    self.session = Session::Open {
                        session: session.clone(),
                        until: now + session.expires_in,
                    };
                } else {
                    // its screen was left meanwhile: the server never outlives it
                    out.setup.push(SetupRequest::End { id: ids.next() });
                }
            }
            SetupEvent::Ended { by: None, reason } => {
                if matches!(self.session, Session::Open { .. } | Session::Starting(_)) {
                    self.session = Session::Closed(ended(*reason));
                    self.focus = 0;
                }
            }
            // ended at a UI's asking: the wizard's own End (its state moved on already)
            SetupEvent::Ended { by: Some(_), .. } => {}
            SetupEvent::Section { section, result } => {
                if matches!(self.session, Session::Open { .. }) {
                    match self.phone.iter_mut().find(|(s, _)| s == section) {
                        Some(slot) => slot.1 = result.clone(),
                        None => self.phone.push((*section, result.clone())),
                    }
                    self.phone.sort_by_key(|(s, _)| {
                        Section::ALL.iter().position(|a| a == s).unwrap_or(0)
                    });
                    if *section == Section::Ssh
                        && matches!(result, SectionResult::Saved | SectionResult::SavedUnchecked)
                    {
                        self.ssh_on_phone = true;
                    }
                }
            }
            SetupEvent::Refused { id, error } => {
                if self.session == Session::Starting(*id) {
                    if *error == SetupError::Busy && !self.retried {
                        // a session left open (by an earlier start of the UI): ended, asked
                        // again once
                        self.retried = true;
                        out.setup.push(SetupRequest::End { id: ids.next() });
                        let id = ids.next();
                        self.session = Session::Starting(id);
                        out.setup.push(SetupRequest::Start { id });
                    } else {
                        self.session = Session::Closed(if self.only.is_some() {
                            refused_alone(*error)
                        } else {
                            refused(*error)
                        });
                        self.focus = 0;
                    }
                } else if self.waiting.is_some_and(|(w, _)| w == *id) {
                    self.waiting = None;
                    self.message = Some(refused(*error));
                }
            }
            SetupEvent::Done { id, done } => {
                if self.waiting == Some((*id, Wait::Finish)) {
                    self.waiting = None;
                    if *done {
                        out.done = true;
                    } else {
                        self.message = Some(refused(SetupError::Failed));
                    }
                }
            }
            SetupEvent::Ssh { id, status } => {
                let Some((w, wait)) = self.waiting else {
                    return out;
                };
                if w != *id {
                    return out;
                }
                self.waiting = None;
                match (wait, status) {
                    (Wait::Switch(_), Ok(s)) => {
                        // with SSH off too: the shared folders open with the same password
                        let next = if s.opens() && s.password != SshPassword::Changed {
                            Step::SshChange
                        } else {
                            Step::Summary
                        };
                        self.forward(next, ids, &mut out);
                    }
                    (Wait::Password, Ok(_)) => {
                        self.kept_default = false;
                        self.forward(Step::Summary, ids, &mut out);
                    }
                    (Wait::Switch(_) | Wait::Password, Err(e)) => {
                        self.message = Some(ssh::error(e));
                        if wait == Wait::Password {
                            self.entry = Some(PasswordEntry::new());
                        }
                    }
                    (Wait::Finish, _) => {}
                }
            }
            // the wizard asks nothing of WireGuard: Settings' rows do
            SetupEvent::WireGuard { .. } => {}
        }
        out
    }
}

/// A line of the summary: what, its value in words, whether it is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub label: &'static str,
    pub value: String,
    pub set: bool,
}

/// The summary: what is set and what was skipped, from the core's settings and sources and
/// SSH's status as last said.
pub fn summary(settings: &crate::settings::SettingsView, ssh: Option<SshStatus>) -> Vec<Line> {
    use tern_api::settings::Value;
    let mut out = Vec::new();
    let sources = settings.sources.sources();
    out.push(if sources.is_empty() {
        Line {
            label: "Media sources",
            value: "None yet: Settings > Media sources".to_string(),
            set: false,
        }
    } else {
        Line {
            label: "Media sources",
            value: sources
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            set: true,
        }
    });
    let key = |label: &'static str, key: &str, skipped: &str| {
        let set = settings
            .snap
            .get(key)
            .filter(|s| matches!(s.value, Value::Secret { set: true, .. }));
        match set {
            Some(s) => Line {
                label,
                value: crate::settings::words::value(s, &settings.snap),
                set: true,
            },
            None => Line {
                label,
                value: skipped.to_string(),
                set: false,
            },
        }
    };
    out.push(key(
        "TMDB key",
        "library.tmdb_key",
        "Not set: Explore and the pictures need it",
    ));
    out.push(key(
        "MDBList key",
        "library.mdblist_key",
        "Not set (optional)",
    ));
    for arr in requests::Arr::ALL {
        let url = match settings.snap.get(arr.url_key()).map(|s| &s.value) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        };
        out.push(Line {
            label: arr.name(),
            set: !url.is_empty(),
            value: if url.is_empty() {
                "Off (optional)".to_string()
            } else {
                url
            },
        });
    }
    out.push(Line {
        label: "SSH",
        value: match ssh {
            None => "Checking\u{2026}".to_string(),
            Some(s) if !s.on => "Off".to_string(),
            Some(s) => match s.password {
                SshPassword::Changed => "On, its password changed".to_string(),
                SshPassword::Default => "On, with Tern's default password".to_string(),
                SshPassword::Unknown => "On".to_string(),
            },
        },
        set: ssh.is_some_and(|s| !s.warn()),
    });
    out
}

#[cfg(test)]
mod tests;
