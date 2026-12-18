// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Requests to the user's own Radarr (films) and Sonarr (shows), as decisions, no drawing
//! (docs/decisions/0015-requests-to-radarr-and-sonarr.md; docs/ui/design.md, "Radarr and Sonarr").
//!
//! A title not in the library (an Explore title's screen, a TMDB search result's: the "Not in
//! your library" screen) has a Request button where Play would be. OK asks the core
//! (`LibraryRequest::RequestTitle`, by the title's kind and TMDB id); while the answer is on its
//! way the button says "Requesting…" and takes no OK. Added or already there: the button says
//! so and stays inactive for that title until Tern starts again. Any other answer: the button
//! is Request again and the line under it says why, in plain words ([`button`]). The core
//! cleans an instance's own message before Home shows it; a key is never shown.
//!
//! Settings' section Radarr and Sonarr holds the core's settings for both instances (placed by
//! `crate::settings::words`) and a status row under each address ([`ArrPoll`]): the instances
//! asked (`LibraryRequest::ArrStatus`) when the section shows, every [`POLL`] while it shows,
//! [`SETTLE`] after an address or a key changed, and at once after Tern's entry was added,
//! updated or removed; nothing once it closes.
//!
//! Tern's notification entry on an instance (docs/decisions/0016-radarr-and-sonarr-tell-tern.md)
//! has a row of its own while the instance is connected ([`hook_row`]); OK on it opens a
//! confirmation over the rows ([`HookDialog`]), never anything by itself: what an install would
//! add is asked first (`ArrHookPreview`, read-only), shown, and only the user's Add, Update or
//! Remove asks the core to write anything to the instance.

use std::collections::HashMap;
use std::time::Duration;

use tern_api::library::{
    ArrApp, ArrState, HookAction, HookChange, HookEvent, HookFailure, HookPreview, HookState, Kind,
    RequestError, RequestOutcome,
};
use tern_api::settings::{Snapshot, Value};

use crate::sources::Dot;

/// The section in Settings' column (after Media sources).
pub const SECTION: &str = "Radarr and Sonarr";
/// How often the instances are asked while the section shows.
pub const POLL: Duration = Duration::from_secs(10);
/// How long after a URL or a key changed they are asked (a few changes in a row: once).
pub const SETTLE: Duration = Duration::from_secs(1);

/// One of the user's instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Arr {
    Radarr,
    Sonarr,
}

impl Arr {
    pub const ALL: [Arr; 2] = [Arr::Radarr, Arr::Sonarr];

    /// The instance a title of `kind` is asked of.
    pub fn of(kind: Kind) -> Arr {
        match kind {
            Kind::Films => Arr::Radarr,
            Kind::Shows => Arr::Sonarr,
        }
    }

    /// The API's name for it.
    pub fn app(self) -> ArrApp {
        match self {
            Arr::Radarr => ArrApp::Radarr,
            Arr::Sonarr => ArrApp::Sonarr,
        }
    }

    /// The oldest version Tern's entry works with (ADR-0016), in words.
    fn minimum(self) -> &'static str {
        match self {
            Arr::Radarr => "5.0",
            Arr::Sonarr => "4.0.5",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Arr::Radarr => "Radarr",
            Arr::Sonarr => "Sonarr",
        }
    }

    /// Its settings' prefix (`radarr.`).
    fn prefix(self) -> &'static str {
        match self {
            Arr::Radarr => "radarr.",
            Arr::Sonarr => "sonarr.",
        }
    }

    /// Its URL's setting.
    pub fn url_key(self) -> &'static str {
        match self {
            Arr::Radarr => "radarr.url",
            Arr::Sonarr => "sonarr.url",
        }
    }

    /// Its API key's setting.
    pub fn key_key(self) -> &'static str {
        match self {
            Arr::Radarr => "radarr.api_key",
            Arr::Sonarr => "sonarr.api_key",
        }
    }

    /// The instance a setting is of, if any.
    pub fn of_key(key: &str) -> Option<Arr> {
        Arr::ALL.into_iter().find(|a| key.starts_with(a.prefix()))
    }

    /// The port it answers on unless set otherwise, for the URL's example.
    fn port(self) -> u16 {
        match self {
            Arr::Radarr => 7878,
            Arr::Sonarr => 8989,
        }
    }

    /// What it fetches, in words.
    fn what(self) -> &'static str {
        match self {
            Arr::Radarr => "film",
            Arr::Sonarr => "show",
        }
    }
}

/// A title's request, once asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asking {
    /// Asked; the answer is on its way.
    Waiting,
    Answered(Result<RequestOutcome, RequestError>),
}

/// The Request button as it shows: its word, whether OK acts on it, the line under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub active: bool,
    pub hint: String,
}

pub const REQUEST: &str = "Request";
pub const REQUESTING: &str = "Requesting\u{2026}";
pub const REQUESTED: &str = "Requested";

/// The button of a title of `kind`, as `asking` stands (none: never asked).
pub fn button(kind: Kind, asking: Option<&Asking>) -> Button {
    let arr = Arr::of(kind);
    let n = arr.name();
    let again = |hint: String| Button {
        label: REQUEST.to_string(),
        active: true,
        hint,
    };
    match asking {
        None => again(format!("Asks {n} to add this {}", arr.what())),
        Some(Asking::Waiting) => Button {
            label: REQUESTING.to_string(),
            active: false,
            hint: format!("Asking {n}\u{2026}"),
        },
        Some(Asking::Answered(Ok(RequestOutcome::Added))) => Button {
            label: REQUESTED.to_string(),
            active: false,
            hint: format!("Added to {n}: it shows in your library once its files are found"),
        },
        Some(Asking::Answered(Ok(RequestOutcome::AlreadyThere))) => Button {
            label: format!("Already in {n}"),
            active: false,
            hint: format!("{n} has it already: it shows in your library once its files are found"),
        },
        Some(Asking::Answered(Err(e))) => again(error(arr, e)),
    }
}

/// Why a request wasn't carried out, in words.
pub fn error(arr: Arr, e: &RequestError) -> String {
    let n = arr.name();
    match e {
        RequestError::NotConfigured => {
            format!("Set up {n} in Settings > {SECTION}")
        }
        RequestError::Unreachable => format!("{n} isn't answering"),
        RequestError::KeyRefused => format!("{n} refused the API key"),
        RequestError::NoMatch => format!("{n} couldn't match this title"),
        RequestError::Refused(why) => format!("{n} said: {}", why.trim()),
        RequestError::Busy | RequestError::Backlog => "Try again in a moment".to_string(),
    }
}

/// Every title asked this session, by its kind and TMDB id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Requests {
    titles: HashMap<(Kind, u64), Asking>,
}

impl Requests {
    pub fn get(&self, kind: Kind, tmdb: u64) -> Option<&Asking> {
        self.titles.get(&(kind, tmdb))
    }

    /// OK on a title's button: whether to ask the core (not while an answer is on its way,
    /// nor once the instance has it).
    pub fn ask(&mut self, kind: Kind, tmdb: u64) -> bool {
        if !button(kind, self.get(kind, tmdb)).active {
            return false;
        }
        self.titles.insert((kind, tmdb), Asking::Waiting);
        true
    }

    /// The core's answer for a title: whether it was waited for.
    pub fn answered(
        &mut self,
        kind: Kind,
        tmdb: u64,
        result: Result<RequestOutcome, RequestError>,
    ) -> bool {
        match self.titles.get_mut(&(kind, tmdb)) {
            Some(a) if *a == Asking::Waiting => {
                *a = Asking::Answered(result);
                true
            }
            Some(_) | None => false,
        }
    }
}

/// What `ArrStatus` answered: each instance's state, and its entry's when it answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statuses {
    pub radarr: ArrState,
    pub sonarr: ArrState,
    pub radarr_hook: Option<HookState>,
    pub sonarr_hook: Option<HookState>,
}

/// The instances' states for Settings › Radarr and Sonarr, and when to ask them next.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArrPoll {
    /// The last answer; none before the first.
    pub last: Option<Statuses>,
    /// When they are asked next; none while the section doesn't show.
    next: Option<Duration>,
    /// Asked, not answered yet.
    asking: bool,
    /// Asked to be asked again at once while an answer was on its way: once it comes.
    again: bool,
    /// The URLs and keys as last seen (a change asks again, [`SETTLE`] later).
    seen: Option<Vec<Option<Value>>>,
}

/// What of the settings a status depends on: each instance's URL and key (a key by whether it
/// is set and its last characters only, as the snapshot carries it).
pub fn setup(snap: &Snapshot) -> Vec<Option<Value>> {
    Arr::ALL
        .iter()
        .flat_map(|a| [a.url_key(), a.key_key()])
        .map(|k| snap.get(k).map(|s| s.value.clone()))
        .collect()
}

impl ArrPoll {
    /// The time moved on, the section showing (`open`) or not, the settings `setup` says:
    /// whether to ask the instances now.
    pub fn poll(&mut self, open: bool, setup: Vec<Option<Value>>, now: Duration) -> bool {
        let changed = self.seen.as_ref().is_some_and(|s| *s != setup);
        self.seen = Some(setup);
        if !open {
            self.next = None;
            return false;
        }
        if changed {
            self.next = Some(now + SETTLE);
        }
        let due = *self.next.get_or_insert(now);
        if now < due || self.asking {
            return false;
        }
        self.asking = true;
        self.next = Some(now + POLL);
        true
    }

    /// When they are asked next (while the section shows).
    pub fn deadline(&self) -> Option<Duration> {
        self.next.filter(|_| !self.asking)
    }

    /// Whether they are followed (the section shows).
    #[cfg(test)]
    pub fn polling(&self) -> bool {
        self.next.is_some()
    }

    /// The core's answer (none: it couldn't ask now, asked again at the next poll): whether
    /// what shows changed.
    pub fn answered(&mut self, states: Option<Statuses>) -> bool {
        self.asking = false;
        if std::mem::take(&mut self.again) {
            self.next = self.next.map(|_| Duration::ZERO);
        }
        let Some(states) = states else {
            return false;
        };
        let changed = self.last.as_ref() != Some(&states);
        self.last = Some(states);
        changed
    }

    /// Ask again at once (Tern's entry changed), while the section shows.
    pub fn refresh(&mut self) {
        if self.asking {
            self.again = true;
        } else {
            self.next = self.next.map(|_| Duration::ZERO);
        }
    }

    pub fn state(&self, arr: Arr) -> Option<&ArrState> {
        let s = self.last.as_ref()?;
        Some(match arr {
            Arr::Radarr => &s.radarr,
            Arr::Sonarr => &s.sonarr,
        })
    }

    /// Tern's entry on `arr`, as last answered (none: not connected, or never asked).
    pub fn hook(&self, arr: Arr) -> Option<&HookState> {
        let s = self.last.as_ref()?;
        match arr {
            Arr::Radarr => s.radarr_hook.as_ref(),
            Arr::Sonarr => s.sonarr_hook.as_ref(),
        }
    }
}

/// A status row: its dot (none for Off and before the first answer), its words, its note.
pub fn status(arr: Arr, state: Option<&ArrState>) -> (Option<Dot>, String, String) {
    let n = arr.name();
    match state {
        None => (
            None,
            "Checking\u{2026}".to_string(),
            format!("Asking {n} whether it answers"),
        ),
        Some(ArrState::Off) => (
            None,
            "Off".to_string(),
            format!(
                "Set {n}'s URL and API key to request {}s from Tern",
                arr.what()
            ),
        ),
        Some(ArrState::Connected { version }) => (
            Some(Dot::Mounted),
            format!("Connected ({n} {})", version.trim()),
            format!("{n} answers with this URL and key; checked every 10 seconds here"),
        ),
        Some(ArrState::Unreachable) => (
            Some(Dot::Offline),
            "Not answering".to_string(),
            format!("Check the URL, and that {n} is running and on this network"),
        ),
        Some(ArrState::KeyRefused) => (
            Some(Dot::Invalid),
            "API key refused".to_string(),
            format!("Type the key again: {n}'s Settings > General > API Key"),
        ),
        Some(ArrState::Invalid) => (
            Some(Dot::Invalid),
            format!("Not {n}"),
            format!("Something answers there, but not as {n} would: check the URL and its port"),
        ),
    }
}

/// An address's note: where it runs, as http://address:port (its usual port).
pub fn url_note(arr: Arr) -> String {
    format!(
        "Where {} runs on your network: http://address:port ({} unless changed); empty: off",
        arr.name(),
        arr.port()
    )
}

/// What the keyboard starts with for an empty URL.
pub const URL_START: &str = "http://";

/// The entry's row's label.
pub const HOOK_LABEL: &str = "Tell Tern about new and deleted files";

/// The entry's row as it shows: its value, its note, whether OK opens a dialog.
pub fn hook_row(arr: Arr, state: &HookState) -> (String, String, bool) {
    let n = arr.name();
    let what = arr.what();
    match state {
        HookState::NotInstalled => (
            "Not set up".to_string(),
            format!(
                "Tern looks at {n}'s history every 5 minutes; OK shows what Tern would add to {n} \
                 so it tells Tern at once, and asks you first"
            ),
            true,
        ),
        HookState::Installed => (
            "On".to_string(),
            format!("{n} tells Tern at once when a {what} is imported or deleted; OK to remove it"),
            true,
        ),
        HookState::NeedsUpdate(c) => {
            let (short, why) = match c {
                HookChange::BoxAddress => (
                    "address changed".to_string(),
                    "The box's address changed and Tern's entry still calls the old one"
                        .to_string(),
                ),
                HookChange::EntryAltered => (
                    format!("changed in {n}"),
                    format!("Tern's entry was changed in {n}"),
                ),
                HookChange::Sender => (
                    "new sender".to_string(),
                    format!("{n}'s calls now come from another address than the one confirmed"),
                ),
            };
            (
                format!("Needs updating: {short}"),
                format!("{why}; OK shows the update and asks you first"),
                true,
            )
        }
        HookState::Missing => (
            format!("Removed in {n}"),
            format!("Tern's entry was removed in {n}; OK shows what adding it again would do"),
            true,
        ),
        HookState::Unsupported { version } => {
            (format!("{n} too old"), too_old(arr, version), false)
        }
    }
}

fn too_old(arr: Arr, version: &str) -> String {
    format!(
        "{n} {} is too old: Tern needs {n} {} or later",
        version.trim(),
        arr.minimum(),
        n = arr.name()
    )
}

/// What a dialog asks of the core, for an instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookAsk {
    /// What an install would add (read-only).
    Preview,
    /// Add Tern's entry, or update it: the user's Add or Update.
    Install,
    /// Remove Tern's entry: the user's Remove.
    Remove,
}

/// Why a preview, an install or a removal didn't happen, in one sentence.
pub fn failure(arr: Arr, e: &HookFailure) -> String {
    let n = arr.name();
    match e {
        HookFailure::NotConfigured => format!("Set {n}'s address and API key first"),
        HookFailure::Unreachable => {
            format!("{n} isn't answering: check its address, and that it is running")
        }
        HookFailure::KeyRefused => format!("{n} refused the API key: type it again"),
        HookFailure::WrongApp => {
            format!("Something other than {n} answers at that address: check its port")
        }
        HookFailure::TooOld { version } => too_old(arr, version),
        HookFailure::NoWebhook => format!("This {n} offers no Webhook connection"),
        HookFailure::NoBoxAddress => {
            format!("Tern couldn't tell the box's own address toward {n}: check the box's network")
        }
        HookFailure::NotPrivate => format!(
            "The box reaches {n} from an address outside your home network: Tern adds its \
             entry only on a private network"
        ),
        HookFailure::NameTaken => format!(
            "An entry not made by Tern already has that name in {n}: rename or remove it there"
        ),
        HookFailure::NotOurs => format!("That entry in {n} isn't Tern's: Tern leaves it alone"),
        HookFailure::NotInstalled => format!("{n} has no entry of Tern's to remove"),
        HookFailure::TestFailed => {
            format!("{n} didn't pass Tern's test call: check the box is reachable from {n}")
        }
        HookFailure::TestNotReceived => {
            format!("{n}'s test call never reached the box: check the box is reachable from {n}")
        }
        HookFailure::ReadBackDiffers => {
            format!("{n} kept the entry differently from what Tern sent, so Tern removed it again")
        }
        HookFailure::Refused(why) => format!("{n} said: {}", why.trim()),
        HookFailure::Busy => "Tern is already changing an entry: try again in a moment".to_string(),
        HookFailure::PortInUse => {
            "The port Tern listens on is in use: another program on the box has it".to_string()
        }
        HookFailure::BoxState => {
            "The box couldn't keep its part of the connection: try again".to_string()
        }
        HookFailure::Backlog => "Tern is busy: try again in a moment".to_string(),
    }
}

/// An event an entry tells, in words (`it`: a film, an episode).
fn event_words(arr: Arr, e: HookEvent) -> String {
    let (one, title) = match arr {
        Arr::Radarr => ("a film", "a film"),
        Arr::Sonarr => ("an episode", "a show"),
    };
    match e {
        HookEvent::Import => format!("{one} is imported"),
        HookEvent::Upgrade => "a file is replaced by a better one".to_string(),
        HookEvent::Rename => "files are renamed".to_string(),
        HookEvent::FileDeleted => "a file is deleted".to_string(),
        HookEvent::TitleDeleted => format!("{title} is deleted"),
    }
}

/// Items in a sentence: "a, b or c".
fn either(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
}

/// The host (and port) of an instance's address, as typed: no scheme, no path, nothing before
/// an `@`.
pub fn host(url: &str) -> String {
    let rest = url.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    rest.rsplit_once('@').map_or(rest, |(_, h)| h).to_string()
}

/// A dialog's button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookButton {
    Cancel,
    Add,
    Update,
    Remove,
    Close,
}

impl HookButton {
    pub fn word(self) -> &'static str {
        match self {
            HookButton::Cancel => "Cancel",
            HookButton::Add => "Add",
            HookButton::Update => "Update",
            HookButton::Remove => "Remove",
            HookButton::Close => "Close",
        }
    }

    /// The button that writes to the instance.
    pub fn acts(self) -> bool {
        matches!(
            self,
            HookButton::Add | HookButton::Update | HookButton::Remove
        )
    }
}

/// Where a dialog stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// What an install would add, asked; its answer on its way.
    Loading,
    /// What an install (or an update) would add, for the user to confirm.
    Confirm(HookPreview),
    /// Remove Tern's entry?
    ConfirmRemove,
    /// Asked of the core (an update: `true`); its answer on its way.
    Working(HookAction, bool),
    Done(HookAction, bool),
    /// The preview (none), the install or the removal didn't happen: why.
    Failed(Option<HookAction>, String),
}

/// A line of a dialog's body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub kind: LineKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Plain,
    /// The address the instance will call: smaller, cut at its start when too long.
    Url,
    /// A failure, in the warm red the editor's refusal has.
    Warn,
}

/// What a key on a dialog did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HookOut {
    pub close: bool,
    pub ask: Option<HookAsk>,
}

/// The dialog of Tern's entry on an instance, over Settings' rows: opened by OK on its row only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookDialog {
    pub arr: Arr,
    /// The instance's address as set (its host shows), for the confirmation's line.
    pub host: String,
    pub stage: Stage,
    /// The focused button.
    pub focus: usize,
}

impl HookDialog {
    /// OK on the entry's row, the entry as `state` says: removing an entry asks the user at
    /// once; anything else asks the core what an install would add first.
    pub fn open(arr: Arr, state: &HookState, url: &str) -> Option<(HookDialog, Option<HookAsk>)> {
        let (stage, ask) = match state {
            HookState::Installed => (Stage::ConfirmRemove, None),
            HookState::NotInstalled | HookState::NeedsUpdate(_) | HookState::Missing => {
                (Stage::Loading, Some(HookAsk::Preview))
            }
            HookState::Unsupported { .. } => return None,
        };
        let d = HookDialog {
            arr,
            host: host(url),
            stage,
            focus: 0,
        };
        Some((d, ask))
    }

    /// The buttons, in order (Cancel first and focused when it writes nothing).
    pub fn buttons(&self) -> Vec<HookButton> {
        match &self.stage {
            Stage::Loading => vec![HookButton::Cancel],
            Stage::Confirm(p) if p.update => vec![HookButton::Cancel, HookButton::Update],
            Stage::Confirm(_) => vec![HookButton::Cancel, HookButton::Add],
            Stage::ConfirmRemove => vec![HookButton::Cancel, HookButton::Remove],
            Stage::Working(..) => Vec::new(),
            Stage::Done(..) | Stage::Failed(..) => vec![HookButton::Close],
        }
    }

    pub fn title(&self) -> String {
        let n = self.arr.name();
        match &self.stage {
            Stage::Loading => HOOK_LABEL.to_string(),
            Stage::Confirm(p) if p.update => format!("Update Tern's entry in {n}?"),
            Stage::Confirm(_) => format!("Add Tern's entry to {n}?"),
            Stage::ConfirmRemove => format!("Remove Tern's entry from {n}?"),
            Stage::Working(HookAction::Install, false) => format!("Adding Tern's entry to {n}"),
            Stage::Working(HookAction::Install, true) => format!("Updating Tern's entry in {n}"),
            Stage::Working(HookAction::Remove, _) => format!("Removing Tern's entry from {n}"),
            Stage::Done(..) => "Done".to_string(),
            Stage::Failed(None, _) => format!("Tern's entry can't be added to {n} now"),
            Stage::Failed(Some(HookAction::Install), _) => {
                format!("Tern's entry wasn't added to {n}")
            }
            Stage::Failed(Some(HookAction::Remove), _) => {
                format!("Tern's entry wasn't removed from {n}")
            }
        }
    }

    /// The line under the title: which instance, where.
    pub fn subtitle(&self) -> String {
        let n = self.arr.name();
        let at = if self.host.is_empty() {
            String::new()
        } else {
            format!(" at {}", self.host)
        };
        match &self.stage {
            Stage::Confirm(p) => {
                let named = p.instance_name.trim();
                let named = if named.is_empty() || named == n {
                    String::new()
                } else {
                    format!(" (\u{201c}{named}\u{201d})")
                };
                format!("{n} {}{named}{at}", p.version.trim())
            }
            Stage::Loading
            | Stage::ConfirmRemove
            | Stage::Working(..)
            | Stage::Done(..)
            | Stage::Failed(..) => format!("{n}{at}"),
        }
    }

    /// The body, line by line.
    pub fn lines(&self) -> Vec<Line> {
        let n = self.arr.name();
        let plain = |t: String| Line {
            text: t,
            kind: LineKind::Plain,
        };
        let nothing_else = plain(format!("Tern changes nothing else in {n}."));
        match &self.stage {
            Stage::Loading => vec![plain(format!("Asking {n} what would change\u{2026}"))],
            Stage::Confirm(p) => {
                let events: Vec<String> =
                    p.events.iter().map(|e| event_words(self.arr, *e)).collect();
                let entry = if p.update {
                    format!(
                        "Updates Tern's entry under Settings > Connect, \u{201c}{}\u{201d}",
                        p.name
                    )
                } else {
                    format!(
                        "Adds an entry under Settings > Connect named \u{201c}{}\u{201d}",
                        p.name
                    )
                };
                vec![
                    plain(entry),
                    plain("A Webhook calling this box, at:".to_string()),
                    Line {
                        text: p.url.clone(),
                        kind: LineKind::Url,
                    },
                    plain(format!("It tells Tern when {}.", either(&events))),
                    nothing_else,
                ]
            }
            Stage::ConfirmRemove => vec![
                plain(format!(
                    "{n} stops telling Tern at once; Tern still looks at its history every 5 \
                     minutes."
                )),
                nothing_else,
            ],
            Stage::Working(HookAction::Install, _) => vec![plain(format!(
                "{n} tests the call to the box first: this takes a few seconds\u{2026}"
            ))],
            Stage::Working(HookAction::Remove, _) => {
                vec![plain(format!("Asking {n}\u{2026}"))]
            }
            Stage::Done(HookAction::Install, false) => vec![plain(format!(
                "{n} now tells Tern about new and deleted files."
            ))],
            Stage::Done(HookAction::Install, true) => {
                vec![plain(format!("Tern's entry in {n} is up to date."))]
            }
            Stage::Done(HookAction::Remove, _) => vec![plain(format!(
                "Tern's entry is gone from {n}; Tern still looks at its history every 5 minutes."
            ))],
            Stage::Failed(_, why) => vec![
                Line {
                    text: why.clone(),
                    kind: LineKind::Warn,
                },
                plain(format!("Nothing was changed in {n}.")),
            ],
        }
    }

    /// A key: Up and Left, Down and Right move between the buttons, OK presses the focused
    /// one, Back closes (an answer on its way still comes, and the row follows it).
    pub fn key(&mut self, nav: crate::settings::Nav) -> HookOut {
        use crate::settings::Nav;
        let buttons = self.buttons();
        let mut out = HookOut::default();
        match nav {
            Nav::Up | Nav::Left => self.focus = self.focus.saturating_sub(1),
            Nav::Down | Nav::Right => {
                self.focus = (self.focus + 1).min(buttons.len().saturating_sub(1));
            }
            Nav::Back => out.close = true,
            Nav::Char(_) => {}
            Nav::Ok => match buttons.get(self.focus) {
                Some(HookButton::Cancel | HookButton::Close) => out.close = true,
                Some(HookButton::Add) => {
                    self.stage = Stage::Working(HookAction::Install, false);
                    out.ask = Some(HookAsk::Install);
                }
                Some(HookButton::Update) => {
                    self.stage = Stage::Working(HookAction::Install, true);
                    out.ask = Some(HookAsk::Install);
                }
                Some(HookButton::Remove) => {
                    self.stage = Stage::Working(HookAction::Remove, false);
                    out.ask = Some(HookAsk::Remove);
                }
                None => {}
            },
        }
        if out.ask.is_some() {
            self.focus = 0;
        }
        out
    }

    /// The preview's answer: whether it was waited for.
    pub fn preview(&mut self, result: Result<HookPreview, HookFailure>) -> bool {
        if self.stage != Stage::Loading {
            return false;
        }
        self.focus = 0;
        self.stage = match result {
            Ok(p) => Stage::Confirm(p),
            Err(e) => Stage::Failed(None, failure(self.arr, &e)),
        };
        true
    }

    /// An install's or a removal's answer: whether it was waited for.
    pub fn done(&mut self, action: HookAction, result: Result<(), HookFailure>) -> bool {
        let Stage::Working(a, update) = self.stage else {
            return false;
        };
        if a != action {
            return false;
        }
        self.focus = 0;
        self.stage = match result {
            Ok(()) => Stage::Done(action, update),
            Err(e) => Stage::Failed(Some(action), failure(self.arr, &e)),
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn each_answer_reads_in_plain_words_and_names_the_instance() {
        let shown = |kind, r: Result<RequestOutcome, RequestError>| {
            button(kind, Some(&Asking::Answered(r)))
        };
        let b = shown(Kind::Films, Ok(RequestOutcome::Added));
        assert_eq!((b.label.as_str(), b.active), ("Requested", false));
        let b = shown(Kind::Shows, Ok(RequestOutcome::AlreadyThere));
        assert_eq!((b.label.as_str(), b.active), ("Already in Sonarr", false));
        for (e, film, show) in [
            (
                RequestError::NotConfigured,
                "Set up Radarr in Settings > Radarr and Sonarr",
                "Set up Sonarr in Settings > Radarr and Sonarr",
            ),
            (
                RequestError::Unreachable,
                "Radarr isn't answering",
                "Sonarr isn't answering",
            ),
            (
                RequestError::KeyRefused,
                "Radarr refused the API key",
                "Sonarr refused the API key",
            ),
            (
                RequestError::NoMatch,
                "Radarr couldn't match this title",
                "Sonarr couldn't match this title",
            ),
            (
                RequestError::Refused("Path is not valid".into()),
                "Radarr said: Path is not valid",
                "Sonarr said: Path is not valid",
            ),
            (
                RequestError::Busy,
                "Try again in a moment",
                "Try again in a moment",
            ),
            (
                RequestError::Backlog,
                "Try again in a moment",
                "Try again in a moment",
            ),
        ] {
            let b = shown(Kind::Films, Err(e.clone()));
            assert_eq!((b.label.as_str(), b.active), (REQUEST, true), "{e:?}");
            assert_eq!(b.hint, film);
            assert_eq!(shown(Kind::Shows, Err(e)).hint, show);
        }
        let b = button(Kind::Films, None);
        assert_eq!(
            (b.label.as_str(), b.active, b.hint.as_str()),
            (REQUEST, true, "Asks Radarr to add this film")
        );
        let b = button(Kind::Shows, Some(&Asking::Waiting));
        assert_eq!((b.label.as_str(), b.active), (REQUESTING, false));
    }

    #[test]
    fn a_title_is_asked_once_at_a_time_and_never_again_once_there() {
        let mut r = Requests::default();
        assert!(r.ask(Kind::Films, 1));
        assert!(!r.ask(Kind::Films, 1), "blocked while pending");
        // another title, or the same id as a show, is its own
        assert!(r.ask(Kind::Shows, 1));
        assert!(r.answered(Kind::Films, 1, Err(RequestError::Busy)));
        assert!(
            !r.answered(Kind::Films, 1, Ok(RequestOutcome::Added)),
            "not waited for"
        );
        assert!(r.ask(Kind::Films, 1), "again after an error");
        assert!(r.answered(Kind::Films, 1, Ok(RequestOutcome::Added)));
        assert!(!r.ask(Kind::Films, 1), "added: inactive");
        assert!(r.answered(Kind::Shows, 1, Ok(RequestOutcome::AlreadyThere)));
        assert!(!r.ask(Kind::Shows, 1));
        assert!(
            !r.answered(Kind::Films, 2, Ok(RequestOutcome::Added)),
            "never asked"
        );
    }

    #[test]
    fn the_status_is_asked_on_open_every_poll_a_second_after_a_change_and_not_when_closed() {
        let setup = |url: &str| vec![Some(Value::Text(url.to_string())), None, None, None];
        let mut p = ArrPoll::default();
        let t = Duration::from_secs(100);
        assert!(!p.poll(false, setup(""), t));
        assert_eq!(p.deadline(), None);
        assert!(p.poll(true, setup(""), t), "on open");
        assert!(!p.poll(true, setup(""), t + S), "waiting for its answer");
        let off = || Statuses {
            radarr: ArrState::Off,
            sonarr: ArrState::Off,
            radarr_hook: None,
            sonarr_hook: None,
        };
        assert!(p.answered(Some(off())));
        assert!(!p.answered(Some(off())), "the same");
        assert_eq!(p.deadline(), Some(t + POLL));
        assert!(!p.poll(true, setup(""), t + POLL - S));
        assert!(p.poll(true, setup(""), t + POLL));
        assert!(!p.answered(None));
        // a URL typed: a second later, however many changes before it
        let at = t + POLL + S;
        assert!(!p.poll(true, setup("http://192.0.2.10"), at));
        assert!(!p.poll(true, setup("http://192.0.2.10:7878"), at + S / 2));
        assert_eq!(p.deadline(), Some(at + S / 2 + SETTLE));
        assert!(p.poll(true, setup("http://192.0.2.10:7878"), at + S / 2 + SETTLE));
        p.answered(None);
        // closed: none asked, however long
        assert!(!p.poll(false, setup("http://192.0.2.10:7878"), at + 10 * POLL));
        assert!(!p.polling());
        assert_eq!(p.deadline(), None);
    }

    #[test]
    fn statuses_read_as_people_expect() {
        let words = |s| status(Arr::Radarr, Some(&s)).1;
        assert_eq!(
            words(ArrState::Connected {
                version: "5.0.0.1".into()
            }),
            "Connected (Radarr 5.0.0.1)"
        );
        assert_eq!(words(ArrState::Unreachable), "Not answering");
        assert_eq!(words(ArrState::KeyRefused), "API key refused");
        assert_eq!(words(ArrState::Off), "Off");
        assert_eq!(
            status(Arr::Sonarr, Some(&ArrState::Invalid)).1,
            "Not Sonarr"
        );
        assert_eq!(status(Arr::Sonarr, None).1, "Checking\u{2026}");
        assert_eq!(Arr::of_key("sonarr.root_folder"), Some(Arr::Sonarr));
        assert_eq!(Arr::of_key("library.tmdb_key"), None);
    }

    fn preview(update: bool) -> HookPreview {
        HookPreview {
            app: ArrApp::Sonarr,
            instance_name: "Sonarr".into(),
            version: "4.0.5.1".into(),
            name: "Tern (example-box)".into(),
            url: "http://192.0.2.20:8376/tern/0123456789abcdef/sonarr".into(),
            events: vec![HookEvent::Import, HookEvent::TitleDeleted],
            update,
        }
    }

    #[test]
    fn the_entrys_row_reads_in_plain_words_and_opens_only_what_it_should() {
        let v = |s: HookState| hook_row(Arr::Radarr, &s).0;
        assert_eq!(v(HookState::NotInstalled), "Not set up");
        assert_eq!(v(HookState::Installed), "On");
        assert_eq!(
            v(HookState::NeedsUpdate(HookChange::BoxAddress)),
            "Needs updating: address changed"
        );
        assert_eq!(
            v(HookState::NeedsUpdate(HookChange::EntryAltered)),
            "Needs updating: changed in Radarr"
        );
        assert_eq!(
            v(HookState::NeedsUpdate(HookChange::Sender)),
            "Needs updating: new sender"
        );
        assert_eq!(v(HookState::Missing), "Removed in Radarr");
        let old = HookState::Unsupported {
            version: "4.7.5".into(),
        };
        assert_eq!(v(old.clone()), "Radarr too old");
        let (_, note, opens) = hook_row(Arr::Radarr, &old);
        assert!(!opens);
        assert_eq!(
            note,
            "Radarr 4.7.5 is too old: Tern needs Radarr 5.0 or later"
        );
        assert!(HookDialog::open(Arr::Radarr, &old, "").is_none());
        // removal asks the user first, anything else the preview first
        let (d, ask) = HookDialog::open(Arr::Radarr, &HookState::Installed, "http://h:7878")
            .expect("a dialog");
        assert_eq!((d.stage, ask), (Stage::ConfirmRemove, None));
        for s in [
            HookState::NotInstalled,
            HookState::Missing,
            HookState::NeedsUpdate(HookChange::Sender),
        ] {
            let (d, ask) = HookDialog::open(Arr::Sonarr, &s, "").expect("a dialog");
            assert_eq!((d.stage, ask), (Stage::Loading, Some(HookAsk::Preview)));
        }
    }

    #[test]
    fn a_dialog_asks_the_core_only_on_add_update_or_remove() {
        use crate::settings::Nav;
        let (mut d, _) = HookDialog::open(
            Arr::Sonarr,
            &HookState::NeedsUpdate(HookChange::BoxAddress),
            "https://user@192.0.2.30:8989/sonarr",
        )
        .expect("a dialog");
        assert_eq!(d.host, "192.0.2.30:8989");
        assert_eq!(d.buttons(), vec![HookButton::Cancel]);
        assert_eq!(d.lines()[0].text, "Asking Sonarr what would change\u{2026}");
        // keys while it loads ask nothing; a late answer of another kind is ignored
        assert_eq!(d.key(Nav::Down), HookOut::default());
        assert!(!d.done(HookAction::Install, Ok(())));
        assert!(d.preview(Ok(preview(true))));
        assert!(!d.preview(Ok(preview(true))), "answered once");
        assert_eq!(d.title(), "Update Tern's entry in Sonarr?");
        assert_eq!(d.subtitle(), "Sonarr 4.0.5.1 at 192.0.2.30:8989");
        assert_eq!(d.buttons(), vec![HookButton::Cancel, HookButton::Update]);
        assert_eq!(d.focus, 0, "Cancel focused");
        let lines: Vec<String> = d.lines().into_iter().map(|l| l.text).collect();
        assert_eq!(
            lines,
            vec![
                "Updates Tern's entry under Settings > Connect, \u{201c}Tern (example-box)\u{201d}",
                "A Webhook calling this box, at:",
                "http://192.0.2.20:8376/tern/0123456789abcdef/sonarr",
                "It tells Tern when an episode is imported or a show is deleted.",
                "Tern changes nothing else in Sonarr.",
            ]
        );
        assert_eq!(d.key(Nav::Up), HookOut::default());
        assert_eq!(d.key(Nav::Right), HookOut::default());
        assert_eq!(d.key(Nav::Right).ask, None, "no further than the last");
        assert_eq!(
            d.key(Nav::Ok),
            HookOut {
                close: false,
                ask: Some(HookAsk::Install)
            }
        );
        assert_eq!(d.stage, Stage::Working(HookAction::Install, true));
        assert!(d.buttons().is_empty());
        assert_eq!(d.key(Nav::Ok), HookOut::default(), "nothing twice");
        assert!(!d.done(HookAction::Remove, Ok(())), "not this one's");
        assert!(d.done(HookAction::Install, Err(HookFailure::PortInUse)));
        assert_eq!(d.title(), "Tern's entry wasn't added to Sonarr");
        assert_eq!(
            d.lines()[0],
            Line {
                text: "The port Tern listens on is in use: another program on the box has it"
                    .into(),
                kind: LineKind::Warn
            }
        );
        assert_eq!(d.buttons(), vec![HookButton::Close]);
        assert!(d.key(Nav::Ok).close);
    }

    #[test]
    fn a_failed_preview_says_why_and_offers_only_close() {
        use crate::settings::Nav;
        let (mut d, _) =
            HookDialog::open(Arr::Radarr, &HookState::NotInstalled, "").expect("a dialog");
        assert!(d.preview(Err(HookFailure::NameTaken)));
        assert_eq!(d.buttons(), vec![HookButton::Close]);
        assert_eq!(
            d.lines()[0].text,
            "An entry not made by Tern already has that name in Radarr: rename or remove it there"
        );
        assert_eq!(d.subtitle(), "Radarr");
        assert!(d.key(Nav::Back).close);
        // every failure is a sentence naming nothing secret
        for e in [
            HookFailure::NotConfigured,
            HookFailure::Unreachable,
            HookFailure::KeyRefused,
            HookFailure::WrongApp,
            HookFailure::TooOld {
                version: "3.2.1".into(),
            },
            HookFailure::NoWebhook,
            HookFailure::NoBoxAddress,
            HookFailure::NotPrivate,
            HookFailure::NameTaken,
            HookFailure::NotOurs,
            HookFailure::NotInstalled,
            HookFailure::TestFailed,
            HookFailure::TestNotReceived,
            HookFailure::ReadBackDiffers,
            HookFailure::Refused("Bad request".into()),
            HookFailure::Busy,
            HookFailure::PortInUse,
            HookFailure::BoxState,
            HookFailure::Backlog,
        ] {
            let w = failure(Arr::Radarr, &e);
            assert!(!w.is_empty() && !w.ends_with('.'), "{e:?}: {w}");
        }
        assert_eq!(
            failure(Arr::Radarr, &HookFailure::TestFailed),
            "Radarr didn't pass Tern's test call: check the box is reachable from Radarr"
        );
    }

    #[test]
    fn a_refresh_asks_again_at_once_even_with_an_answer_on_its_way() {
        let setup = || vec![None, None, None, None];
        let mut p = ArrPoll::default();
        let t = Duration::from_secs(100);
        assert!(p.poll(true, setup(), t));
        // asked; a refresh meanwhile waits for the answer, then is due at once
        p.refresh();
        assert!(!p.poll(true, setup(), t + S));
        p.answered(None);
        assert!(p.poll(true, setup(), t + S));
        p.answered(None);
        p.refresh();
        assert_eq!(p.deadline(), Some(Duration::ZERO));
        assert!(p.poll(true, setup(), t + 2 * S));
        p.answered(None);
        // closed: a refresh asks nothing
        assert!(!p.poll(false, setup(), t + 3 * S));
        p.refresh();
        assert_eq!(p.deadline(), None);
    }
}
