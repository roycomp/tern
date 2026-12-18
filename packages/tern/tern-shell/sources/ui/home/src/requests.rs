// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Requests to the user's own Radarr (films) and Sonarr (shows), as decisions, no drawing
//! (docs/decisions/0015-requests-to-radarr-and-sonarr.md; docs/ui/design.md, "Requests").
//!
//! A title not in the library (an Explore title's screen, a TMDB search result's: the "Not in
//! your library" screen) has a Request button where Play would be. OK asks the core
//! (`LibraryRequest::RequestTitle`, by the title's kind and TMDB id); while the answer is on its
//! way the button says "Requesting…" and takes no OK. Added or already there: the button says
//! so and stays inactive for that title until Tern starts again. Any other answer: the button
//! is Request again and the line under it says why, in plain words ([`button`]). The core
//! cleans an instance's own message before Home shows it; a key is never shown.
//!
//! Settings' section Requests holds the core's settings for both instances (placed by
//! `crate::settings::words`) and a status row under each URL ([`ArrPoll`]): the instances
//! asked (`LibraryRequest::ArrStatus`) when the section shows, every [`POLL`] while it shows,
//! and [`SETTLE`] after a URL or a key changed; nothing once it closes.

use std::collections::HashMap;
use std::time::Duration;

use tern_api::library::{ArrState, Kind, RequestError, RequestOutcome};
use tern_api::settings::{Snapshot, Value};

use crate::sources::Dot;

/// The section in Settings' column (after Media sources).
pub const SECTION: &str = "Requests";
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
        RequestError::NotConfigured => format!("Set up {n} in Settings \u{203a} Requests"),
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

/// The instances' states for Settings › Requests, and when to ask them next.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArrPoll {
    /// Each one's last answer; none before the first.
    pub radarr: Option<ArrState>,
    pub sonarr: Option<ArrState>,
    /// When they are asked next; none while the section doesn't show.
    next: Option<Duration>,
    /// Asked, not answered yet.
    asking: bool,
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
    pub fn answered(&mut self, states: Option<(ArrState, ArrState)>) -> bool {
        self.asking = false;
        let Some((radarr, sonarr)) = states else {
            return false;
        };
        let changed =
            self.radarr.as_ref() != Some(&radarr) || self.sonarr.as_ref() != Some(&sonarr);
        self.radarr = Some(radarr);
        self.sonarr = Some(sonarr);
        changed
    }

    pub fn state(&self, arr: Arr) -> Option<&ArrState> {
        match arr {
            Arr::Radarr => self.radarr.as_ref(),
            Arr::Sonarr => self.sonarr.as_ref(),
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
            format!("Type the key again: {n}'s Settings \u{203a} General \u{203a} API Key"),
        ),
        Some(ArrState::Invalid) => (
            Some(Dot::Invalid),
            format!("Not {n}"),
            format!("Something answers there, but not as {n} would: check the URL and its port"),
        ),
    }
}

/// A URL's note: where it runs, with a made-up example (a documentation address).
pub fn url_note(arr: Arr) -> String {
    format!(
        "Where {} runs on your network, e.g. http://192.0.2.10:{}; empty: off",
        arr.name(),
        arr.port()
    )
}

/// What the keyboard starts with for an empty URL.
pub const URL_START: &str = "http://";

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
                "Set up Radarr in Settings \u{203a} Requests",
                "Set up Sonarr in Settings \u{203a} Requests",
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
        assert!(p.answered(Some((ArrState::Off, ArrState::Off))));
        assert!(
            !p.answered(Some((ArrState::Off, ArrState::Off))),
            "the same"
        );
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
}
