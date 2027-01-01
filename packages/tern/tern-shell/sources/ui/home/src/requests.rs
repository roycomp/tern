// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Requests to the user's own Radarr (films) and Sonarr (shows), as decisions, no drawing
//! (docs/decisions/0015-requests-to-radarr-and-sonarr.md; docs/ui/design.md, "Radarr and Sonarr").
//!
//! A title not in the library (Explore's hero, an Explore title's screen, a TMDB search
//! result's: the "Not in your library" screen) has a Request button where Play would be,
//! showing the title's state on its instance as the instance says it
//! (`LibraryRequest::ArrTitleState`, [`Requests`]): asked when the screen shows (Explore's
//! hero: once it has settled on the title, `crate::home::ASKS_AFTER`), again every
//! [`DOWNLOAD_EVERY`] while a download shows, after a request's answer, on the core's news of
//! the title (taken out, a file imported) and [`BUSY_AGAIN`] after a busy core; never while
//! it doesn't show. Not there: Request (OK asks the core, `LibraryRequest::RequestTitle`;
//! "Requesting…" while its answer is on its way, taking no OK). Wanted, downloading,
//! downloaded, not monitored: said, inactive ([`state_button`]). Not answered yet: Request,
//! taking no OK for [`ANSWER_WAIT`]. An instance that can't answer, or a request that failed:
//! Request, the line under it saying why, in plain words ([`error`]). What was last answered
//! of a title is kept for the session and shows until the next answer. The core cleans an
//! instance's own message before Home shows it; a key is never shown.
//!
//! A show is asked by its seasons ([`crate::seasons`]): its Request opens the list of them
//! (Sonarr's, or TMDB's while Sonarr hasn't it; `RequestSeasons`), and a show Sonarr has with
//! some season not complete offers Request more ([`Requests::more`]) on its Explore screen and
//! on the show's own, listing those. The show's screen follows its state as Explore's does.
//!
//! The quality profile and the root folder of each instance open a pick list ([`Pick`]): its
//! choices fetched when it opens (`LibraryRequest::ArrChoices`), "Loading…" meanwhile, then the
//! instance's default first and its profiles by name (its folders by path, with their free
//! space); an instance that can't answer says why and offers typing instead.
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

use std::collections::HashSet;
use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{
    ArrApp, ArrSeason, ArrState, EpisodeCount, HookAction, HookChange, HookEvent, HookFailure,
    HookPreview, HookState, InstanceChoices, Kind, RequestError, RequestOutcome, RootFolder,
    SeasonPick, TitleState,
};
use tern_api::settings::{Snapshot, Value};

use crate::seasons::{PickerOut, SeasonPicker};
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

/// How often a title's state is asked again while its download shows.
pub const DOWNLOAD_EVERY: Duration = Duration::from_secs(5);
/// How long after a busy core (another request under way) a title's state, or an instance's
/// choices, are asked again.
pub const BUSY_AGAIN: Duration = Duration::from_secs(2);
/// How long a title's first answer is waited for before its Request can be asked all the same.
pub const ANSWER_WAIT: Duration = Duration::from_millis(1500);
/// How long one title's question waits at most for another's answer.
pub const TURN: Duration = Duration::from_secs(3);
/// How many titles' last answers are kept.
const KEPT: usize = 100;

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
pub const DOWNLOADED: &str = "Downloaded";
pub const QUEUED: &str = "Queued";

/// A show's episodes, in words ("3 of 10 episodes").
fn episodes(e: EpisodeCount) -> String {
    let word = if e.episodes == 1 {
        "episode"
    } else {
        "episodes"
    };
    format!("{} of {} {word}", e.files, e.episodes)
}

/// How long a download has still, in words ("about 12 min left").
pub fn eta(left: Duration) -> String {
    let min = left.as_secs().div_ceil(60);
    match min {
        0 | 1 => "less than a minute left".to_string(),
        2..=59 => format!("about {min} min left"),
        60..=1439 => {
            let (h, m) = (min / 60, min % 60);
            if m == 0 {
                format!("about {h} h left")
            } else {
                format!("about {h} h {m} min left")
            }
        }
        _ => {
            let d = min.div_ceil(1440);
            format!("about {d} days left")
        }
    }
}

/// The button of a title of `kind` its instance has (`NotThere` is the active Request).
pub fn state_button(kind: Kind, state: &TitleState) -> Button {
    let arr = Arr::of(kind);
    let n = arr.name();
    let shown = |label: String, hint: String| Button {
        label,
        active: false,
        hint,
    };
    match state {
        TitleState::NotThere => Button {
            label: REQUEST.to_string(),
            active: true,
            hint: format!("Asks {n} to add this {}", arr.what()),
        },
        TitleState::Unmonitored => shown(
            format!("In {n}, not monitored"),
            format!("{n} has it but won't fetch it: monitor it in {n}"),
        ),
        TitleState::Wanted => shown(REQUESTED.to_string(), format!("{n} is looking for it")),
        TitleState::Downloading {
            percent,
            eta: left,
            episodes: count,
        } => {
            let parts: Vec<String> = count
                .map(episodes)
                .into_iter()
                .chain(left.map(eta))
                .collect();
            // 0%: in the download queue, nothing fetched yet
            let queued = *percent == 0;
            let hint = if parts.is_empty() {
                if queued {
                    format!("Waiting in {n}'s download queue")
                } else {
                    format!("{n} is downloading it")
                }
            } else {
                // a sentence's start: "About 12 min left"
                let line = parts.join(", ");
                let mut c = line.chars();
                c.next()
                    .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
            };
            let label = if queued {
                QUEUED.to_string()
            } else {
                format!("Downloading {}%", (*percent).min(100))
            };
            shown(label, hint)
        }
        TitleState::Downloaded { episodes: count } => {
            let after = "It shows in your library after the next scan";
            let hint = match count {
                Some(c) => format!("{}; {}", episodes(*c), after.to_lowercase()),
                None => after.to_string(),
            };
            shown(DOWNLOADED.to_string(), hint)
        }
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

/// Whether an answer that failed so is asked again by itself, shortly.
fn busy(e: &RequestError) -> bool {
    matches!(e, RequestError::Busy | RequestError::Backlog)
}

/// A title's state on its instance, as last answered this session.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Watch {
    kind: Kind,
    tmdb: u64,
    /// The instance's last answer (none: not answered yet, or asked again after a request).
    state: Option<Result<TitleState, RequestError>>,
    /// A request's answer, shown until the instance's state comes.
    outcome: Option<RequestOutcome>,
    /// A request that failed, shown until another is made (or the state says it's there), or
    /// the title is left.
    failed: Option<RequestError>,
    /// Asked, not answered yet: when.
    asked: Option<Duration>,
    /// Asked to be asked again while an answer was on its way: once it comes.
    again: bool,
    /// When it is asked next; none: only on news.
    next: Option<Duration>,
    /// Since when it shows with nothing known of it.
    since: Option<Duration>,
    /// Its answer was waited for long enough ([`ANSWER_WAIT`]): its Request can be asked.
    waited: bool,
    /// A show's seasons on Sonarr (TMDB's while Sonarr hasn't it), as last answered.
    seasons: Vec<ArrSeason>,
}

/// Requests under way, and the states of the titles shown (docs/ui/design.md, "Radarr and
/// Sonarr"): the title whose screen is open, or which Explore's hero shows, is followed; what
/// was last answered of the others is kept for the session (the last [`KEPT`]), shown at
/// once when they show again, until the instance's new answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Requests {
    /// Titles asked of their instance (`RequestTitle`), not answered yet.
    pending: HashSet<(Kind, u64)>,
    /// The titles followed this session, the last one last.
    titles: Vec<Watch>,
    /// The title followed now: it shows.
    shown: Option<(Kind, u64)>,
    /// Its screen was opened: asked at once, whatever else is on its way.
    at_once: bool,
    /// The seasons to request, open over the title shown.
    pub pick: Option<SeasonPicker>,
}

impl Requests {
    /// A title's screen opened: its state asked at once (once showing, [`Requests::poll`]),
    /// unless it was followed already. What is known of it stays.
    pub fn open(&mut self, kind: Kind, tmdb: u64) {
        self.show(kind, tmdb);
        self.at_once = true;
        self.pick = None;
    }

    /// The title that shows now, if any: followed from then on (one already followed goes
    /// on as it is), no longer once none does.
    pub fn follow(&mut self, shown: Option<(Kind, u64)>) {
        match shown {
            None => self.close(),
            Some((k, t)) if self.shown != Some((k, t)) => {
                self.show(k, t);
                self.at_once = false;
                self.pick = None;
            }
            Some(_) => {}
        }
    }

    fn show(&mut self, kind: Kind, tmdb: u64) {
        if self.shown == Some((kind, tmdb)) {
            return;
        }
        self.shown = Some((kind, tmdb));
        let at = self.titles.iter().position(|w| w.is(kind, tmdb));
        let mut w = match at {
            Some(i) => self.titles.remove(i),
            None => Watch::new(kind, tmdb),
        };
        w.failed = None;
        w.asked = None;
        w.again = false;
        w.since = None;
        w.next = Some(Duration::ZERO);
        if self.titles.len() >= KEPT {
            self.titles.remove(0);
        }
        self.titles.push(w);
    }

    /// The title followed now.
    pub fn followed(&self) -> Option<(Kind, u64)> {
        self.shown
    }

    /// Nothing shows: nothing more is asked. What was answered stays, and an answer still on
    /// its way is kept too.
    pub fn close(&mut self) {
        self.shown = None;
        self.pick = None;
    }

    /// Whether a request of the title is on its way.
    pub fn requesting(&self, kind: Kind, tmdb: u64) -> bool {
        self.pending.contains(&(kind, tmdb))
    }

    /// Whether a show's screen offers Request more: Sonarr has the show, some season of it
    /// isn't all there, and no request of it is on its way.
    pub fn more(&self, kind: Kind, tmdb: u64) -> bool {
        kind == Kind::Shows
            && !self.requesting(kind, tmdb)
            && self.of(kind, tmdb).is_some_and(|w| {
                matches!(&w.state, Some(Ok(s)) if *s != TitleState::NotThere)
                    && w.seasons.iter().any(|s| !s.complete)
            })
    }

    /// OK on a show's Request (`more`: on its Request more): its seasons to choose from open,
    /// if they are known (whether they did; a show whose seasons aren't is asked whole).
    pub fn open_pick(&mut self, kind: Kind, tmdb: u64, more: bool) -> bool {
        if kind != Kind::Shows || self.requesting(kind, tmdb) || self.shown != Some((kind, tmdb)) {
            return false;
        }
        let Some(w) = self.of(kind, tmdb) else {
            return false;
        };
        self.pick = SeasonPicker::new(&w.seasons, more);
        self.pick.is_some()
    }

    /// A key on the seasons open: what to ask of the core, if a row was chosen (the list
    /// closes; the show's button says "Requesting…" until the answer).
    pub fn pick_key(&mut self, key: Key) -> Option<(u64, SeasonPick)> {
        let p = self.pick.as_mut()?;
        match p.key(key) {
            PickerOut::Nothing => None,
            PickerOut::Close => {
                self.pick = None;
                None
            }
            PickerOut::Chose(seasons) => {
                self.pick = None;
                let (_, tmdb) = self.shown?;
                self.pending.insert((Kind::Shows, tmdb));
                if let Some(w) = self.of_mut(Kind::Shows, tmdb) {
                    w.failed = None;
                }
                Some((tmdb, seasons))
            }
        }
    }

    fn of(&self, kind: Kind, tmdb: u64) -> Option<&Watch> {
        self.titles.iter().rev().find(|w| w.is(kind, tmdb))
    }

    fn of_mut(&mut self, kind: Kind, tmdb: u64) -> Option<&mut Watch> {
        self.titles.iter_mut().rev().find(|w| w.is(kind, tmdb))
    }

    /// The button of a title, as it stands: with nothing known of it yet, Request, taking no
    /// OK until its instance answered (or [`ANSWER_WAIT`] went by), so it never offers what
    /// is about to read "Requested".
    pub fn button(&self, kind: Kind, tmdb: u64) -> Button {
        let arr = Arr::of(kind);
        let n = arr.name();
        if self.requesting(kind, tmdb) {
            return Button {
                label: REQUESTING.to_string(),
                active: false,
                hint: format!("Asking {n}\u{2026}"),
            };
        }
        let again = |hint: String| Button {
            label: REQUEST.to_string(),
            active: true,
            hint,
        };
        let Some(w) = self.of(kind, tmdb).filter(|w| w.known() || w.waited) else {
            return Button {
                active: false,
                ..state_button(kind, &TitleState::NotThere)
            };
        };
        match (&w.state, &w.outcome, &w.failed) {
            (Some(Ok(s)), _, _) if *s != TitleState::NotThere => state_button(kind, s),
            (_, Some(RequestOutcome::Added), _) => Button {
                label: REQUESTED.to_string(),
                active: false,
                hint: format!("Added to {n}: it shows in your library once its files are found"),
            },
            (_, Some(RequestOutcome::AlreadyThere), _) => Button {
                label: format!("Already in {n}"),
                active: false,
                hint: format!(
                    "{n} has it already: it shows in your library once its files are found"
                ),
            },
            (_, None, Some(e)) => again(error(arr, e)),
            (Some(Err(e)), None, None) => again(error(arr, e)),
            (Some(Ok(s)), None, None) => state_button(kind, s),
            // waited for long enough: Request all the same (an instance that has it says so)
            (None, None, None) => state_button(kind, &TitleState::NotThere),
        }
    }

    /// OK on a title's button: whether to ask the core (not while an answer is on its way,
    /// nor while the instance has it).
    pub fn ask(&mut self, kind: Kind, tmdb: u64) -> bool {
        if !self.button(kind, tmdb).active {
            return false;
        }
        self.pending.insert((kind, tmdb));
        if let Some(w) = self.of_mut(kind, tmdb) {
            w.failed = None;
        }
        true
    }

    /// The core's answer to a request: whether it was waited for. Carried out, the title's
    /// state is asked again (while it shows).
    pub fn answered(
        &mut self,
        kind: Kind,
        tmdb: u64,
        result: Result<RequestOutcome, RequestError>,
    ) -> bool {
        if !self.pending.remove(&(kind, tmdb)) {
            return false;
        }
        if let Some(w) = self.of_mut(kind, tmdb) {
            match result {
                Ok(o) => {
                    w.outcome = Some(o);
                    w.state = None;
                    w.failed = None;
                    w.refresh();
                }
                Err(e) => w.failed = Some(e),
            }
        }
        true
    }

    /// The time moved on, the title followed showing or not: the title to ask its state of
    /// now. One at a time: another's answer still on its way is waited for ([`TURN`] at
    /// most), unless the title's screen was opened.
    pub fn poll(&mut self, showing: bool, now: Duration) -> Option<(Kind, u64)> {
        let (kind, tmdb) = self.shown.filter(|_| showing)?;
        if self.busy_until().is_some_and(|at| now < at) {
            return None;
        }
        let w = self.of_mut(kind, tmdb)?;
        if w.asked.is_some() || w.next.is_none_or(|at| now < at) {
            return None;
        }
        w.asked = Some(now);
        w.next = None;
        Some((kind, tmdb))
    }

    /// Until when the title followed waits for another's answer.
    fn busy_until(&self) -> Option<Duration> {
        if self.at_once {
            return None;
        }
        self.titles
            .iter()
            .filter(|w| Some((w.kind, w.tmdb)) != self.shown)
            .filter_map(|w| w.asked)
            .max()
            .map(|at| at + TURN)
    }

    /// The time moved on, the title followed showing or not: whether its button changed, its
    /// answer waited for long enough.
    pub fn wait(&mut self, showing: bool, now: Duration) -> bool {
        let Some((kind, tmdb)) = self.shown.filter(|_| showing) else {
            return false;
        };
        let Some(w) = self.of_mut(kind, tmdb).filter(|w| w.unanswered()) else {
            return false;
        };
        let since = *w.since.get_or_insert(now);
        w.waited = now >= since + ANSWER_WAIT;
        w.waited
    }

    /// When the title followed is asked next, or its answer was waited for long enough.
    pub fn deadline(&self) -> Option<Duration> {
        let (kind, tmdb) = self.shown?;
        let w = self.of(kind, tmdb)?;
        let ask = w
            .next
            .filter(|_| w.asked.is_none())
            .map(|at| self.busy_until().map_or(at, |b| at.max(b)));
        let wait = w
            .since
            .filter(|_| w.unanswered())
            .map(|at| at + ANSWER_WAIT);
        [ask, wait].into_iter().flatten().min()
    }

    /// A title's state, as its instance answered (a busy core: asked again shortly): whether
    /// its button changed (the same answer again draws nothing).
    pub fn state(
        &mut self,
        kind: Kind,
        tmdb: u64,
        result: Result<TitleState, RequestError>,
        seasons: Vec<ArrSeason>,
        now: Duration,
    ) -> bool {
        let before = (self.button(kind, tmdb), self.more(kind, tmdb));
        let Some(w) = self.of_mut(kind, tmdb).filter(|w| w.asked.is_some()) else {
            return false;
        };
        w.asked = None;
        let again = std::mem::take(&mut w.again);
        let mut listed = false;
        if let Err(e) = &result
            && busy(e)
        {
            w.next = Some(now + BUSY_AGAIN);
        } else if again && w.outcome.is_some() && matches!(result, Ok(TitleState::NotThere)) {
            // asked before the request was carried out: its outcome stands till the next
        } else {
            let downloading = matches!(result, Ok(TitleState::Downloading { .. }));
            w.next = downloading.then_some(now + DOWNLOAD_EVERY);
            w.state = Some(result);
            w.outcome = None;
            listed = w.seasons != seasons;
            w.seasons = seasons;
        }
        if again {
            w.next = Some(now);
        }
        listed || (self.button(kind, tmdb), self.more(kind, tmdb)) != before
    }

    /// The core says a title's state changed on its instance (taken out, a file imported):
    /// asked again if it shows (one that doesn't is when it does).
    pub fn news(&mut self, kind: Kind, tmdb: u64) -> bool {
        if self.shown != Some((kind, tmdb)) {
            return false;
        }
        match self.of_mut(kind, tmdb) {
            Some(w) => {
                w.refresh();
                true
            }
            None => false,
        }
    }
}

impl Watch {
    fn new(kind: Kind, tmdb: u64) -> Watch {
        Watch {
            kind,
            tmdb,
            state: None,
            outcome: None,
            failed: None,
            asked: None,
            again: false,
            next: None,
            since: None,
            waited: false,
            seasons: Vec::new(),
        }
    }

    fn is(&self, kind: Kind, tmdb: u64) -> bool {
        (self.kind, self.tmdb) == (kind, tmdb)
    }

    /// Whether anything was answered of it.
    fn known(&self) -> bool {
        self.state.is_some() || self.outcome.is_some() || self.failed.is_some()
    }

    /// Whether its first answer is still waited for.
    fn unanswered(&self) -> bool {
        !self.known() && !self.waited
    }

    /// Ask again at once (after the answer on its way, if any).
    fn refresh(&mut self) {
        if self.asked.is_some() {
            self.again = true;
        } else {
            self.next = Some(Duration::ZERO);
        }
    }
}

/// Which of an instance's settings a pick list is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickOf {
    /// `radarr.quality_profile`, `sonarr.quality_profile`: a profile's name.
    Profile,
    /// `radarr.root_folder`, `sonarr.root_folder`: a folder's path.
    Folder,
}

impl PickOf {
    /// The instance and the list a setting opens, if it opens one.
    pub fn of_key(key: &str) -> Option<(Arr, PickOf)> {
        let arr = Arr::of_key(key)?;
        match key.strip_prefix(arr.prefix())? {
            "quality_profile" => Some((arr, PickOf::Profile)),
            "root_folder" => Some((arr, PickOf::Folder)),
            _ => None,
        }
    }
}

/// What an instance answered for a pick list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetch {
    /// Asked (or to be asked again: the core was busy).
    Loading,
    Got(InstanceChoices),
    Failed(RequestError),
}

/// A pick list's item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickItem {
    /// A line of words, not picked ("Loading…").
    Note(String),
    /// Why the instance couldn't answer, in the warm red.
    Warn(String),
    /// The instance's default: the setting emptied.
    Default,
    /// A profile's name or a folder's path (`value`), as it shows (`label`).
    Value { value: String, label: String },
    /// The keyboard instead (the setting's editor before the lists).
    Type,
}

impl PickItem {
    /// Whether OK acts on it.
    pub fn pickable(&self) -> bool {
        !matches!(self, PickItem::Note(_) | PickItem::Warn(_))
    }
}

pub const LOADING: &str = "Loading\u{2026}";
pub const PICK_DEFAULT: &str = "The instance's default";
pub const PICK_TYPE: &str = "Type it instead";

/// The pick list open for an instance's profile or folder: fetched when it opens
/// (`LibraryRequest::ArrChoices`), never before; forgotten when it closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub arr: Arr,
    pub of: PickOf,
    pub fetch: Fetch,
    /// Asked, not answered yet.
    asking: bool,
    /// When it is asked (again: a busy core); none once answered.
    next: Option<Duration>,
}

/// Bytes in whole gigabytes, grouped by thousands ("2,000").
fn gigabytes(bytes: u64) -> String {
    let gb = bytes.saturating_add(500_000_000) / 1_000_000_000;
    let digits = gb.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A folder as its item shows it: its path, its free space when the instance says.
pub fn folder_label(f: &RootFolder) -> String {
    match f.free_bytes {
        Some(b) => format!("{} ({} GB free)", f.path, gigabytes(b)),
        None => f.path.clone(),
    }
}

impl Pick {
    /// OK on the row: the list opens loading, its choices asked at once.
    pub fn open(arr: Arr, of: PickOf) -> Pick {
        Pick {
            arr,
            of,
            fetch: Fetch::Loading,
            asking: false,
            next: Some(Duration::ZERO),
        }
    }

    /// The time moved on: whether to ask the instance's choices now.
    pub fn poll(&mut self, now: Duration) -> bool {
        if self.asking || self.next.is_none_or(|at| now < at) {
            return false;
        }
        self.asking = true;
        self.next = None;
        true
    }

    /// When they are asked (again).
    pub fn deadline(&self) -> Option<Duration> {
        self.next.filter(|_| !self.asking)
    }

    /// The instance's answer (a busy core: asked again shortly): whether it was waited for.
    pub fn answered(
        &mut self,
        app: ArrApp,
        choices: Result<InstanceChoices, RequestError>,
        now: Duration,
    ) -> bool {
        if app != self.arr.app() || !self.asking {
            return false;
        }
        self.asking = false;
        match choices {
            Err(e) if busy(&e) => self.next = Some(now + BUSY_AGAIN),
            Ok(c) => self.fetch = Fetch::Got(c),
            Err(e) => self.fetch = Fetch::Failed(e),
        }
        true
    }

    /// The list's title: which instance's, which setting.
    pub fn title(&self) -> String {
        let what = match self.of {
            PickOf::Profile => "quality profile",
            PickOf::Folder => "root folder",
        };
        format!("{} {what}", self.arr.name())
    }

    /// Its items, the setting's value now `value`: loading, the instance's choices after its
    /// default (the value set kept as an item when the instance no longer has it), or why it
    /// couldn't answer with typing offered.
    pub fn items(&self, value: &str) -> Vec<PickItem> {
        let n = self.arr.name();
        match &self.fetch {
            Fetch::Loading => vec![PickItem::Note(LOADING.to_string())],
            Fetch::Failed(e) => {
                let why = match e {
                    RequestError::NotConfigured => format!("Set {n}'s URL and API key first"),
                    RequestError::Unreachable
                    | RequestError::KeyRefused
                    | RequestError::NoMatch
                    | RequestError::Refused(_)
                    | RequestError::Busy
                    | RequestError::Backlog => error(self.arr, e),
                };
                vec![PickItem::Warn(why), PickItem::Type]
            }
            Fetch::Got(c) => {
                let found: Vec<(String, String)> = match self.of {
                    PickOf::Profile => c
                        .profiles
                        .iter()
                        .map(|p| (p.name.clone(), p.name.clone()))
                        .collect(),
                    PickOf::Folder => c
                        .folders
                        .iter()
                        .map(|f| (f.path.clone(), folder_label(f)))
                        .collect(),
                };
                let gone =
                    (!value.is_empty() && !found.iter().any(|(v, _)| v == value)).then(|| {
                        PickItem::Value {
                            value: value.to_string(),
                            label: format!("{value} (not in {n} now)"),
                        }
                    });
                std::iter::once(PickItem::Default)
                    .chain(gone)
                    .chain(
                        found
                            .into_iter()
                            .map(|(value, label)| PickItem::Value { value, label }),
                    )
                    .collect()
            }
        }
    }

    /// Where the focus starts among `items`: on the value set, else on the first item OK acts
    /// on.
    pub fn start(items: &[PickItem], value: &str) -> usize {
        items
            .iter()
            .position(|i| match i {
                PickItem::Default => value.is_empty(),
                PickItem::Value { value: v, .. } => v == value,
                PickItem::Note(_) | PickItem::Warn(_) | PickItem::Type => false,
            })
            .or_else(|| items.iter().position(PickItem::pickable))
            .unwrap_or(0)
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
            "{n} already has an entry with Tern's name, perhaps from before this box was set up \
             again: delete it in {n} under Settings, Connect"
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

    /// The button of a title answered so.
    fn shown(kind: Kind, r: Result<RequestOutcome, RequestError>) -> Button {
        let mut q = Requests::default();
        q.open(kind, 1);
        q.poll(true, Duration::ZERO);
        q.state(
            kind,
            1,
            Ok(TitleState::NotThere),
            Vec::new(),
            Duration::ZERO,
        );
        assert!(q.ask(kind, 1));
        assert!(q.answered(kind, 1, r));
        q.button(kind, 1)
    }

    #[test]
    fn each_answer_reads_in_plain_words_and_names_the_instance() {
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
        // nothing known yet: Request, taking no OK
        let b = Requests::default().button(Kind::Films, 1);
        assert_eq!(
            (b.label.as_str(), b.active, b.hint.as_str()),
            (REQUEST, false, "Asks Radarr to add this film")
        );
    }

    #[test]
    fn each_state_reads_in_plain_words() {
        let b = |kind, s: TitleState| {
            let b = state_button(kind, &s);
            (b.label, b.active, b.hint)
        };
        let t = |l: &str, a, h: &str| (l.to_string(), a, h.to_string());
        assert_eq!(
            b(Kind::Films, TitleState::NotThere),
            t("Request", true, "Asks Radarr to add this film")
        );
        assert_eq!(
            b(Kind::Films, TitleState::Wanted),
            t("Requested", false, "Radarr is looking for it")
        );
        assert_eq!(
            b(Kind::Shows, TitleState::Wanted),
            t("Requested", false, "Sonarr is looking for it")
        );
        assert_eq!(
            b(Kind::Films, TitleState::Unmonitored),
            t(
                "In Radarr, not monitored",
                false,
                "Radarr has it but won't fetch it: monitor it in Radarr"
            )
        );
        assert_eq!(
            b(
                Kind::Films,
                TitleState::Downloading {
                    percent: 45,
                    eta: Some(Duration::from_secs(12 * 60)),
                    episodes: None
                }
            ),
            t("Downloading 45%", false, "About 12 min left")
        );
        assert_eq!(
            b(
                Kind::Shows,
                TitleState::Downloading {
                    percent: 7,
                    eta: None,
                    episodes: Some(EpisodeCount {
                        files: 3,
                        episodes: 10
                    })
                }
            ),
            t("Downloading 7%", false, "3 of 10 episodes")
        );
        assert_eq!(
            b(
                Kind::Films,
                TitleState::Downloading {
                    percent: 0,
                    eta: None,
                    episodes: None
                }
            ),
            t("Queued", false, "Waiting in Radarr's download queue")
        );
        assert_eq!(
            b(Kind::Films, TitleState::Downloaded { episodes: None }),
            t(
                "Downloaded",
                false,
                "It shows in your library after the next scan"
            )
        );
        assert_eq!(
            b(
                Kind::Shows,
                TitleState::Downloaded {
                    episodes: Some(EpisodeCount {
                        files: 8,
                        episodes: 10
                    })
                }
            ),
            t(
                "Downloaded",
                false,
                "8 of 10 episodes; it shows in your library after the next scan"
            )
        );
        assert_eq!(eta(Duration::from_secs(20)), "less than a minute left");
        assert_eq!(eta(Duration::from_secs(90 * 60)), "about 1 h 30 min left");
        assert_eq!(eta(Duration::from_secs(2 * 3600)), "about 2 h left");
        assert_eq!(eta(Duration::from_secs(50 * 3600)), "about 3 days left");
    }

    #[test]
    fn a_title_is_asked_once_at_a_time_and_not_while_its_instance_has_it() {
        let mut r = Requests::default();
        r.open(Kind::Films, 1);
        assert!(!r.ask(Kind::Films, 1), "not before the instance answers");
        assert_eq!(r.poll(true, S), Some((Kind::Films, 1)));
        r.state(Kind::Films, 1, Ok(TitleState::NotThere), Vec::new(), S);
        assert!(r.ask(Kind::Films, 1));
        assert!(!r.ask(Kind::Films, 1), "blocked while pending");
        // the same id as a show is its own
        assert!(!r.requesting(Kind::Shows, 1));
        assert!(!r.answered(Kind::Shows, 1, Ok(RequestOutcome::Added)));
        assert!(r.answered(Kind::Films, 1, Err(RequestError::Busy)));
        assert!(
            !r.answered(Kind::Films, 1, Ok(RequestOutcome::Added)),
            "not waited for"
        );
        assert!(r.ask(Kind::Films, 1), "again after an error");
        assert!(r.answered(Kind::Films, 1, Ok(RequestOutcome::Added)));
        assert!(
            !r.ask(Kind::Films, 1),
            "added: inactive until the state says"
        );
        // the state asked again at once after the request
        assert_eq!(r.deadline(), Some(Duration::ZERO));
        assert_eq!(r.poll(true, 2 * S), Some((Kind::Films, 1)));
        r.state(Kind::Films, 1, Ok(TitleState::Wanted), Vec::new(), 2 * S);
        assert_eq!(r.button(Kind::Films, 1).label, REQUESTED);
        assert_eq!(r.deadline(), None, "nothing downloading: not again");
        assert!(!r.ask(Kind::Films, 1));
        // taken out of Radarr: Request again
        assert!(r.news(Kind::Films, 1));
        assert!(!r.news(Kind::Films, 2), "not this screen's");
        assert_eq!(r.poll(true, 3 * S), Some((Kind::Films, 1)));
        r.state(Kind::Films, 1, Ok(TitleState::NotThere), Vec::new(), 3 * S);
        assert!(r.ask(Kind::Films, 1));
        assert!(
            !r.answered(Kind::Films, 2, Ok(RequestOutcome::Added)),
            "never asked"
        );
    }

    #[test]
    fn a_download_is_followed_every_five_seconds_and_a_busy_core_shortly() {
        let mut r = Requests::default();
        let t = Duration::from_secs(100);
        r.follow(Some((Kind::Shows, 7)));
        assert_eq!(r.poll(false, t), None, "not showing");
        assert_eq!(r.poll(true, t), Some((Kind::Shows, 7)));
        assert_eq!(r.poll(true, t), None, "its answer on its way");
        assert_eq!(r.deadline(), None);
        // news while asked: again once it comes
        r.news(Kind::Shows, 7);
        r.state(Kind::Shows, 7, Err(RequestError::Busy), Vec::new(), t);
        assert_eq!(r.deadline(), Some(t));
        assert_eq!(r.poll(true, t), Some((Kind::Shows, 7)));
        r.state(Kind::Shows, 7, Err(RequestError::Busy), Vec::new(), t);
        assert_eq!(r.deadline(), Some(t + BUSY_AGAIN));
        assert_eq!(r.poll(true, t + BUSY_AGAIN), Some((Kind::Shows, 7)));
        let down = TitleState::Downloading {
            percent: 10,
            eta: None,
            episodes: None,
        };
        r.state(Kind::Shows, 7, Ok(down.clone()), Vec::new(), t + BUSY_AGAIN);
        assert_eq!(r.deadline(), Some(t + BUSY_AGAIN + DOWNLOAD_EVERY));
        // the same answer again: nothing to draw
        let again = t + BUSY_AGAIN + DOWNLOAD_EVERY;
        assert_eq!(r.poll(true, again), Some((Kind::Shows, 7)));
        assert!(!r.state(Kind::Shows, 7, Ok(down), Vec::new(), again));
        // an answer not asked for, or for another title, is dropped
        assert!(!r.state(Kind::Shows, 7, Ok(TitleState::Wanted), Vec::new(), t));
        assert!(!r.state(Kind::Films, 7, Ok(TitleState::Wanted), Vec::new(), t));
        assert_eq!(r.button(Kind::Shows, 7).label, "Downloading 10%");
        // the same title followed goes on as it is; none: nothing is asked
        r.follow(Some((Kind::Shows, 7)));
        assert_eq!(r.button(Kind::Shows, 7).label, "Downloading 10%");
        assert_eq!(r.poll(true, again), None);
        r.follow(None);
        assert_eq!(r.deadline(), None);
        assert_eq!(r.poll(true, t + 60 * S), None);
        // followed again: what was last answered shows, and it is asked anew
        r.follow(Some((Kind::Shows, 7)));
        assert_eq!(r.button(Kind::Shows, 7).label, "Downloading 10%");
        assert_eq!(r.poll(true, t + 60 * S), Some((Kind::Shows, 7)));
    }

    #[test]
    fn a_first_answer_is_waited_for_a_while_and_one_title_waits_for_another_s() {
        let mut r = Requests::default();
        r.follow(Some((Kind::Films, 1)));
        assert_eq!(r.poll(true, S), Some((Kind::Films, 1)));
        assert!(!r.wait(true, S), "the wait begins");
        assert_eq!(r.deadline(), Some(S + ANSWER_WAIT));
        assert!(!r.button(Kind::Films, 1).active);
        assert!(r.wait(true, S + ANSWER_WAIT));
        assert!(r.button(Kind::Films, 1).active);
        assert!(!r.wait(true, 2 * S + ANSWER_WAIT), "once");
        assert_eq!(r.deadline(), None);
        // the next title's question after that answer, or [`TURN`]
        r.follow(Some((Kind::Films, 2)));
        assert_eq!(r.poll(true, 2 * S), None);
        assert_eq!(r.deadline(), Some(S + TURN));
        assert_eq!(r.poll(true, S + TURN), Some((Kind::Films, 2)));
        // the first one's answer, late: kept, not lost
        r.state(Kind::Films, 1, Ok(TitleState::Wanted), Vec::new(), 5 * S);
        assert_eq!(r.button(Kind::Films, 1).label, REQUESTED);
        // a title's screen opened doesn't wait
        r.open(Kind::Films, 3);
        assert_eq!(r.poll(true, 5 * S), Some((Kind::Films, 3)));
    }

    #[test]
    fn an_answer_from_before_the_request_doesn_t_undo_it() {
        let mut r = Requests::default();
        r.open(Kind::Films, 1);
        r.poll(true, S);
        r.state(Kind::Films, 1, Ok(TitleState::NotThere), Vec::new(), S);
        // asked again (news), and a request carried out before that answer comes
        r.news(Kind::Films, 1);
        assert_eq!(r.poll(true, S), Some((Kind::Films, 1)));
        assert!(r.ask(Kind::Films, 1));
        assert!(r.answered(Kind::Films, 1, Ok(RequestOutcome::Added)));
        r.state(Kind::Films, 1, Ok(TitleState::NotThere), Vec::new(), S);
        assert_eq!(r.button(Kind::Films, 1).label, REQUESTED);
        assert_eq!(r.poll(true, S), Some((Kind::Films, 1)), "asked anew");
    }

    #[test]
    fn the_states_kept_are_bounded() {
        let mut r = Requests::default();
        for t in 0..3 * KEPT as u64 {
            r.follow(Some((Kind::Films, t)));
            r.poll(true, S + TURN * t as u32);
            r.state(Kind::Films, t, Ok(TitleState::Wanted), Vec::new(), S);
        }
        assert_eq!(r.titles.len(), KEPT);
        let last = 3 * KEPT as u64 - 1;
        assert_eq!(r.button(Kind::Films, last).label, REQUESTED);
        assert_eq!(r.button(Kind::Films, 0).label, REQUEST);
    }

    #[test]
    fn a_pick_list_shows_the_instances_choices_after_its_default() {
        use tern_api::library::QualityProfile;
        let mut p = Pick::open(Arr::Radarr, PickOf::Profile);
        assert_eq!(p.items(""), vec![PickItem::Note(LOADING.into())]);
        let t = Duration::from_secs(5);
        assert!(p.poll(t));
        assert!(!p.poll(t), "once");
        assert!(!p.answered(ArrApp::Sonarr, Err(RequestError::Unreachable), t));
        assert!(p.answered(ArrApp::Radarr, Err(RequestError::Busy), t));
        assert_eq!(p.fetch, Fetch::Loading);
        assert_eq!(p.deadline(), Some(t + BUSY_AGAIN));
        assert!(p.poll(t + BUSY_AGAIN));
        let choices = InstanceChoices {
            profiles: vec![
                QualityProfile {
                    id: 1,
                    name: "Any".into(),
                },
                QualityProfile {
                    id: 4,
                    name: "HD-1080p".into(),
                },
            ],
            folders: vec![
                RootFolder {
                    path: "/films".into(),
                    free_bytes: Some(1_234_600_000_000),
                },
                RootFolder {
                    path: "/films-uhd".into(),
                    free_bytes: None,
                },
            ],
        };
        assert!(p.answered(ArrApp::Radarr, Ok(choices.clone()), t));
        assert_eq!(p.deadline(), None);
        let items = p.items("HD-1080p");
        assert_eq!(items[0], PickItem::Default);
        assert_eq!(Pick::start(&items, "HD-1080p"), 2);
        assert_eq!(Pick::start(&items, ""), 0);
        // a profile set that Radarr no longer has stays, said so
        let items = p.items("Gone");
        assert_eq!(
            items[1],
            PickItem::Value {
                value: "Gone".into(),
                label: "Gone (not in Radarr now)".into()
            }
        );
        assert_eq!(items.len(), 4);
        let mut f = Pick::open(Arr::Radarr, PickOf::Folder);
        f.poll(t);
        f.answered(ArrApp::Radarr, Ok(choices), t);
        let labels: Vec<String> = f
            .items("")
            .into_iter()
            .filter_map(|i| match i {
                PickItem::Value { label, .. } => Some(label),
                PickItem::Note(_) | PickItem::Warn(_) | PickItem::Default | PickItem::Type => None,
            })
            .collect();
        assert_eq!(labels, vec!["/films (1,235 GB free)", "/films-uhd"]);
        assert_eq!(f.title(), "Radarr root folder");
        // an instance that can't answer: why, and typing
        let mut e = Pick::open(Arr::Sonarr, PickOf::Profile);
        e.poll(t);
        e.answered(ArrApp::Sonarr, Err(RequestError::NotConfigured), t);
        let items = e.items("");
        assert_eq!(
            items,
            vec![
                PickItem::Warn("Set Sonarr's URL and API key first".into()),
                PickItem::Type
            ]
        );
        assert_eq!(Pick::start(&items, ""), 1, "on Type");
        assert_eq!(
            PickOf::of_key("sonarr.root_folder"),
            Some((Arr::Sonarr, PickOf::Folder))
        );
        assert_eq!(PickOf::of_key("sonarr.url"), None);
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
            "Radarr already has an entry with Tern's name, perhaps from before this box was set \
             up again: delete it in Radarr under Settings, Connect"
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
