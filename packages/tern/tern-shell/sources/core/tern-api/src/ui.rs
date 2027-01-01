// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A front end and the core (ADR-0011, points 1, 4 and 6; step 8): the [`Ui`] trait a front
//! end implements, what it is given at start, and the link between the two, a pair of
//! bounded queues in one process.
//!
//! The core starts the front end the binary names on a thread of its own, `ui`, and calls
//! [`Ui::run`] there with the start's data ([`Start`]), its end of the link ([`Core`]) and the
//! UI's plane ([`crate::plane::Plane`]). The UI reads what happens with [`Core::next`] (the
//! core's events in order, the plane's news, then the stop) and asks with [`Core::ask`],
//! which never waits: the core's loop is woken and carries the request out on its next pass,
//! and the answer comes as an event. `run` returns once [`Next::Stop`] has come, within
//! [`STOP_WITHIN`].
//!
//! Neither side waits on the other. The core's loop answers the TV over CEC and never waits on
//! the UI: its events go into a queue of [`EVENTS`] at most, and a UI that falls behind loses
//! nothing silently. Some events stand for a state and only the latest matters: those are
//! merged while they wait ([`Link::send`]), the waiting one taken out and the new one put at
//! the back, so nothing is read before what was sent ahead of it; the rest (a session's
//! events, its end, a refusal, a listing, a library answer, the settings, the TV, a key's
//! press and release)
//! are kept, in order. A queue still full after that means the UI has stopped reading: the
//! send fails and the core ends the program, as for a UI that hangs. The UI's requests go
//! into a queue of [`REQUESTS`] at most; one that doesn't fit is refused at once with its
//! area's typed refusal, `Backlog` in each, even while the core's loop is well: a burst of
//! more than it takes between two passes is refused past the bound. A `Stop` is not: it is
//! never lost (the session rules), so the link takes it past the bound, one per session
//! ([`STOPS_BEYOND`]).
//!
//! The link carries what changes rarely. A UI that draws at the screen's rate paces itself
//! on its plane ([`crate::plane::Plane::present`], on its own thread), never on events.
//!
//! A UI that ends on its own (its `run` returns before the stop, or its thread panics) or
//! that hangs (an event left unread [`HANG_AFTER`], its queue full, or no return within
//! [`STOP_WITHIN`] of the stop) ends the program: the core stops playback and exits with an
//! error, and systemd starts the program again 2 s later (ADR-0011, point 4).
//!
//! What the transport's clock and waker are, and the core's side of it, are the core's
//! runtime's (`tern-host`); [`channel`] makes a pair for a UI's tests too.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::browse::{BrowseEvent, BrowseRequest, ListError, ListErrorKind, Place, Root};
use crate::input::{InputEvent, KeyEvent, KeyState};
use crate::library::{ExploreError, LibraryError, LibraryEvent, LibraryRequest};
use crate::plane::{Plane, PlaneEvent};
use crate::playback::{PlaybackEvent, PlaybackRequest, Refusal};
use crate::power::{PowerEvent, PowerRefusal};
use crate::settings::{self, SettingsEvent, Snapshot};
use crate::setup::{SetupError, SetupEvent, SetupRequest, SshError, WireGuardError};
use crate::sources::{SourcesError, SourcesEvent};
use crate::subtitles::{self, SubtitlesEvent};
use crate::{CoreEvent, Request};

/// Events waiting for the UI at most, after merging ([`Link::send`]).
pub const EVENTS: usize = 256;
/// Requests waiting for the core at most; one more is refused `Backlog` ([`Core::ask`]), but
/// a `Stop`.
pub const REQUESTS: usize = 64;
/// `Stop`s the link takes past [`REQUESTS`], one per session. A UI has one session at a time,
/// so it never asks so many; past them even a `Stop` is refused `Backlog`, so the queue stays
/// bounded whatever a UI asks.
pub const STOPS_BEYOND: usize = 64;
/// How long a UI has to return from [`Ui::run`] once [`Next::Stop`] is waiting for it.
pub const STOP_WITHIN: Duration = Duration::from_secs(2);
/// An event left unread this long means the UI hangs.
pub const HANG_AFTER: Duration = Duration::from_secs(10);

/// A front end: the binary names one, and the core runs it on the `ui` thread.
pub trait Ui: Send {
    /// Its name, for the journal ("text").
    fn name(&self) -> &'static str;

    /// Runs the front end until [`Next::Stop`] comes, then returns within [`STOP_WITHIN`].
    /// Returning earlier, or panicking, ends the program (the module's comment).
    fn run(self: Box<Self>, start: Start, core: Core, plane: Box<dyn Plane>);
}

/// What a UI is given at start: the places to browse and the settings as the core has them
/// now (with the UI mode the settings ask for and what the display made of it,
/// [`Snapshot::ui_mode`]). Their changes come as events; the plane says when it can be drawn
/// on ([`PlaneEvent::Ready`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Start {
    pub roots: Vec<Root>,
    pub settings: Snapshot,
}

/// What the UI reads next ([`Core::next`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Next {
    /// An event of the core's, in the order the core sent it.
    Event(CoreEvent),
    /// News of the UI's plane.
    Plane(PlaneEvent),
    /// The program stops: return from [`Ui::run`] within [`STOP_WITHIN`]. It comes after
    /// every event sent before it (the sessions' ends among them), and again at every call
    /// after it; requests asked after it are not carried out.
    Stop,
}

/// The clock both ends read: CLOCK_MONOTONIC on the box (the clock of the player's
/// [`crate::playback::status::Monotonic`]), a test's own in tests.
pub type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;
/// Wakes the core's loop (a byte down its wake-up pipe on the box).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A new link: the core's end and the UI's. `shares` is the network shares' folder (the root
/// of kind `Shares`, if any), which a refused listing's [`Place`] is told against.
pub fn channel(clock: Clock, wake: Wake, shares: Option<PathBuf>) -> (Link, Core) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        to_ui: Condvar::new(),
        answered: Condvar::new(),
        clock,
        wake,
        shares,
    });
    (
        Link {
            shared: shared.clone(),
        },
        Core { shared },
    )
}

/// A send that found the UI's queue full ([`Link::send`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Full;

/// An event waiting for the UI, with when it was sent and its place in the count of sends
/// (for one merged, the first send's of those it stands for).
struct Waiting {
    next: Next,
    seq: u64,
    at: Duration,
}

#[derive(Default)]
struct State {
    events: VecDeque<Waiting>,
    /// Sends kept (merged ones aren't counted): the next one's `seq`.
    sent: u64,
    /// Entries the UI has read, the stop's first included.
    read: u64,
    overflowed: bool,
    stop: bool,
    requests: VecDeque<Request>,
    /// Requests queued for the core, and how many it has taken and carried out.
    asked: u64,
    taken: u64,
    answered: u64,
    /// The core's end is gone.
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    /// The UI waits on it for an event; the core notifies it with each.
    to_ui: Condvar,
    /// The UI waits on it for its requests' answers ([`Core::catch_up`]).
    answered: Condvar,
    clock: Clock,
    wake: Wake,
    shares: Option<PathBuf>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // nothing here panics with the lock held; if a thread did, take the state as it is
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Whether `next` is the progress of `session`.
fn progress_of(next: &Next, session: crate::playback::SessionId) -> bool {
    matches!(next, Next::Event(CoreEvent::Playback(PlaybackEvent::Progress { session: s, .. })) if *s == session)
}

/// Whether the library's `new`, sent now, stands for `waiting` (only the latest matters).
fn library_covers(waiting: &Next, new: &LibraryEvent) -> bool {
    let Next::Event(CoreEvent::Library(old)) = waiting else {
        return false;
    };
    match (old, new) {
        (LibraryEvent::Scanning { .. }, LibraryEvent::Scanning { .. })
        | (LibraryEvent::Matching { .. }, LibraryEvent::Matching { .. }) => true,
        (LibraryEvent::RowChanged { .. }, LibraryEvent::RowChanged { .. })
        | (LibraryEvent::ListChanged { .. }, LibraryEvent::ListChanged { .. }) => old == new,
        (LibraryEvent::Item { item: a }, LibraryEvent::Item { item: b })
        | (LibraryEvent::ItemChanged { item: a }, LibraryEvent::ItemChanged { item: b }) => {
            a.id == b.id
        }
        (LibraryEvent::PictureReady { .. }, LibraryEvent::PictureReady { .. })
        | (LibraryEvent::RatingsChanged { .. }, LibraryEvent::RatingsChanged { .. })
        | (LibraryEvent::EpisodesChanged { .. }, LibraryEvent::EpisodesChanged { .. })
        | (LibraryEvent::ExploreChanged { .. }, LibraryEvent::ExploreChanged { .. })
        | (LibraryEvent::ArrTitleGone { .. }, LibraryEvent::ArrTitleGone { .. })
        | (LibraryEvent::ArrTitleChanged { .. }, LibraryEvent::ArrTitleChanged { .. }) => {
            old == new
        }
        // only the latest search is answered further, and its last answer is the whole list;
        // an answer to an older search never stands for a newer one's (a UI's ids rise)
        (LibraryEvent::Search { id: a, .. }, LibraryEvent::Search { id: b, .. }) => b >= a,
        (
            LibraryEvent::Row { .. }
            | LibraryEvent::All { .. }
            | LibraryEvent::Places { .. }
            | LibraryEvent::Place { .. }
            | LibraryEvent::Item { .. }
            | LibraryEvent::RowChanged { .. }
            | LibraryEvent::ListChanged { .. }
            | LibraryEvent::Scanning { .. }
            | LibraryEvent::Scanned { .. }
            | LibraryEvent::Playing { .. }
            | LibraryEvent::Marks { .. }
            | LibraryEvent::Refused { .. }
            | LibraryEvent::Picture { .. }
            | LibraryEvent::PictureReady { .. }
            | LibraryEvent::Episodes { .. }
            | LibraryEvent::EpisodesChanged { .. }
            | LibraryEvent::Details { .. }
            | LibraryEvent::Artwork { .. }
            | LibraryEvent::ItemChanged { .. }
            | LibraryEvent::ArtworkReset { .. }
            | LibraryEvent::StoreChecked { .. }
            | LibraryEvent::StoreRepairing
            | LibraryEvent::StoreRepaired { .. }
            | LibraryEvent::Matching { .. }
            | LibraryEvent::RatingsChanged { .. }
            | LibraryEvent::Explore { .. }
            | LibraryEvent::ExploreChanged { .. }
            | LibraryEvent::ExploreDetails { .. }
            | LibraryEvent::Search { .. }
            | LibraryEvent::TitleRequested { .. }
            | LibraryEvent::ArrStatus { .. }
            | LibraryEvent::ArrHookPreview { .. }
            | LibraryEvent::ArrHookDone { .. }
            | LibraryEvent::ArrTitleState { .. }
            | LibraryEvent::ArrChoices { .. }
            | LibraryEvent::ArrTitleGone { .. }
            | LibraryEvent::ArrTitleChanged { .. }
            | LibraryEvent::FileInfo { .. }
            | LibraryEvent::Arrived { .. },
            _,
        ) => false,
    }
}

/// The last key event waiting, if any, and where it waits.
fn last_key(events: &VecDeque<Waiting>) -> Option<(usize, KeyEvent)> {
    events
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, w)| match &w.next {
            Next::Event(CoreEvent::Input(InputEvent::Key(k))) => Some((i, *k)),
            Next::Event(_) | Next::Plane(_) | Next::Stop => None,
        })
}

impl State {
    /// Puts `next` at the back of the queue. Where only the latest matters, one waiting that
    /// it covers is taken out first, so nothing comes before what was sent ahead of it:
    /// - a plane's news, the same news waiting (one redraw covers both);
    /// - a session's progress, its progress waiting (the latest answer covers the earlier
    ///   question too);
    /// - a key's repeat, the same key's repeat when that is the last key event waiting (a
    ///   slow UI doesn't run on after the key is let go);
    /// - the library's scan progress, its progress waiting; a row or a list said changed, the
    ///   same news waiting; an item's state, the same item's waiting; an item's details, the
    ///   same item's waiting; a picture there, the same picture's waiting; a show's episodes
    ///   said changed, the same show's waiting; a search's answer,
    ///   the answer waiting to the same search or an older one (only the latest search
    ///   counts, its last answer whole);
    /// - the sources' list said changed, the same news waiting.
    ///
    /// The merged one keeps the first send's place in the count and its time, so a UI that
    /// never reads ages as it would have. Nothing else is merged or dropped. Full after that:
    /// `Full`, and the queue says so from then on ([`Link::overflowed`]).
    fn push(&mut self, next: Next, at: Duration) -> Result<(), Full> {
        let covered = match &next {
            Next::Plane(_) => self.events.iter().position(|w| w.next == next),
            Next::Event(CoreEvent::Playback(PlaybackEvent::Progress { session, .. })) => self
                .events
                .iter()
                .position(|w| progress_of(&w.next, *session)),
            // a scan's progress: the latest covers the earlier; a row, a list or an item said
            // changed, the same news waiting (an item's: the latest state)
            Next::Event(CoreEvent::Library(e)) => {
                self.events.iter().position(|w| library_covers(&w.next, e))
            }
            // the sources' list said changed: the same news waiting
            Next::Event(CoreEvent::Sources(SourcesEvent::Changed)) => self
                .events
                .iter()
                .position(|w| w.next == Next::Event(CoreEvent::Sources(SourcesEvent::Changed))),
            Next::Event(CoreEvent::Input(InputEvent::Key(k))) if k.state == KeyState::Repeated => {
                last_key(&self.events)
                    .filter(|(_, last)| last == k)
                    .map(|(i, _)| i)
            }
            Next::Event(_) | Next::Stop => None,
        };
        if let Some(w) = covered.and_then(|i| self.events.remove(i)) {
            self.events.push_back(Waiting {
                next,
                seq: w.seq,
                at: w.at,
            });
            return Ok(());
        }
        if self.events.len() >= EVENTS {
            self.overflowed = true;
            return Err(Full);
        }
        self.events.push_back(Waiting {
            next,
            seq: self.sent,
            at,
        });
        self.sent += 1;
        Ok(())
    }
}

/// What the link answers for a request the core's queue had no room for: its area's
/// refusal, `Backlog`.
fn refused(request: Request, shares: Option<&Path>) -> CoreEvent {
    match request {
        Request::Playback(request) => PlaybackEvent::Refused {
            request,
            refusal: Refusal::Backlog,
        }
        .into(),
        Request::Settings(r) => SettingsEvent::Refused {
            id: r.id(),
            refusal: settings::Refusal::Backlog,
        }
        .into(),
        Request::Power(request) => PowerEvent::Refused {
            request,
            refusal: PowerRefusal::Backlog,
        }
        .into(),
        Request::Library(r) => library_backlog(r),
        Request::Sources(r) => SourcesEvent::Sources {
            id: r.id(),
            sources: Err(SourcesError::Backlog),
        }
        .into(),
        Request::Setup(r) => match r {
            SetupRequest::SshStatus { id }
            | SetupRequest::SshSwitch { id, .. }
            | SetupRequest::SshPassword { id, .. } => SetupEvent::Ssh {
                id,
                status: Err(SshError::Backlog),
            },
            SetupRequest::WireGuardStatus { id }
            | SetupRequest::WireGuardImport { id, .. }
            | SetupRequest::WireGuardSwitch { id, .. }
            | SetupRequest::WireGuardRemove { id } => SetupEvent::WireGuard {
                id,
                status: Err(WireGuardError::Backlog),
            },
            SetupRequest::Start { id } | SetupRequest::End { id } | SetupRequest::Finish { id } => {
                SetupEvent::Refused {
                    id,
                    error: SetupError::Backlog,
                }
            }
        }
        .into(),
        Request::Backup(r) => r.refused(crate::backup::BackupError::Backlog).into(),
        Request::Subtitles(request) => SubtitlesEvent::Refused {
            request,
            refusal: subtitles::Refusal::Backlog,
        }
        .into(),
        Request::Browse(BrowseRequest::List { id, dir }) => {
            let place = match shares {
                Some(shares) => Place::of(&dir, shares),
                None => Place::Local,
            };
            BrowseEvent::Listed {
                id,
                dir,
                listing: Err(ListError {
                    place,
                    kind: ListErrorKind::Backlog,
                }),
            }
            .into()
        }
    }
}

/// A library request the link had no room for: a query's answer `Backlog`, the rest refused
/// so.
fn library_backlog(request: LibraryRequest) -> CoreEvent {
    let refusal = LibraryError::Backlog;
    match request {
        LibraryRequest::Row { id, row, kind, .. } => LibraryEvent::Row {
            id,
            row,
            kind,
            items: Err(refusal),
        },
        LibraryRequest::All { id, kind, sort } => LibraryEvent::All {
            id,
            kind,
            sort,
            list: Err(refusal),
        },
        LibraryRequest::Places { id } => LibraryEvent::Places {
            id,
            places: Err(refusal),
        },
        LibraryRequest::Picture { id, picture, .. } => LibraryEvent::Picture {
            id,
            picture,
            image: Err(refusal),
        },
        LibraryRequest::Episodes { id, show } => LibraryEvent::Episodes {
            id,
            show,
            episodes: Err(refusal),
        },
        LibraryRequest::Details { id, item } => LibraryEvent::Details {
            id,
            item,
            details: Err(refusal),
        },
        LibraryRequest::Artwork { item } => LibraryEvent::Artwork {
            item,
            choices: Err(refusal),
        },
        LibraryRequest::Explore { id, list } => LibraryEvent::Explore {
            id,
            list,
            explore: Err(ExploreError::Library(refusal)),
        },
        LibraryRequest::ExploreDetails { id, kind, tmdb_id } => LibraryEvent::ExploreDetails {
            id,
            kind,
            tmdb_id,
            details: Err(ExploreError::Library(refusal)),
        },
        LibraryRequest::Search { id, .. } => LibraryEvent::Search {
            id,
            results: Err(refusal),
        },
        LibraryRequest::RequestTitle { id, kind, tmdb_id } => LibraryEvent::TitleRequested {
            id,
            kind,
            tmdb_id,
            result: Err(crate::library::RequestError::Backlog),
        },
        LibraryRequest::RequestSeasons { id, tmdb_id, .. } => LibraryEvent::TitleRequested {
            id,
            kind: crate::library::Kind::Shows,
            tmdb_id,
            result: Err(crate::library::RequestError::Backlog),
        },
        LibraryRequest::ArrHookPreview { id, app } => LibraryEvent::ArrHookPreview {
            id,
            app,
            result: Err(crate::library::HookFailure::Backlog),
        },
        LibraryRequest::ArrHookInstall { id, app } => LibraryEvent::ArrHookDone {
            id,
            app,
            action: crate::library::HookAction::Install,
            result: Err(crate::library::HookFailure::Backlog),
        },
        LibraryRequest::ArrHookRemove { id, app } => LibraryEvent::ArrHookDone {
            id,
            app,
            action: crate::library::HookAction::Remove,
            result: Err(crate::library::HookFailure::Backlog),
        },
        LibraryRequest::ArrTitleState { id, kind, tmdb_id } => LibraryEvent::ArrTitleState {
            id,
            kind,
            tmdb_id,
            state: Err(crate::library::RequestError::Backlog),
            seasons: Vec::new(),
        },
        LibraryRequest::ArrChoices { id, app } => LibraryEvent::ArrChoices {
            id,
            app,
            choices: Err(crate::library::RequestError::Backlog),
        },
        LibraryRequest::FileInfo { id, item } => LibraryEvent::FileInfo {
            id,
            item,
            info: Err(refusal),
        },
        LibraryRequest::Play { .. }
        | LibraryRequest::SetWatched { .. }
        | LibraryRequest::ClearResume { .. }
        | LibraryRequest::Remove { .. }
        | LibraryRequest::SetSeasonWatched { .. }
        | LibraryRequest::RemoveSeason { .. }
        | LibraryRequest::SetArtwork { .. }
        | LibraryRequest::ResetArtwork
        | LibraryRequest::CheckStore
        | LibraryRequest::RepairStore
        | LibraryRequest::Scan
        | LibraryRequest::SetPlace { .. }
        | LibraryRequest::ArrStatus { .. } => LibraryEvent::Refused { request, refusal },
    }
    .into()
}

/// The UI's end of the link, given to [`Ui::run`]. Its calls take `&self`: a UI may share it
/// between its threads (behind an `Arc`); events go to whichever reads first.
pub struct Core {
    shared: Arc<Shared>,
}

impl Core {
    /// The next thing to read, waiting up to `timeout` (none: until something comes); none
    /// when nothing came in time. After [`Next::Stop`], `Stop` at every call.
    pub fn next(&self, timeout: Option<Duration>) -> Option<Next> {
        let mut state = self.shared.lock();
        let empty = |s: &mut State| s.events.is_empty() && !s.stop && !s.closed;
        state = match timeout {
            Some(t) => {
                self.shared
                    .to_ui
                    .wait_timeout_while(state, t, empty)
                    .unwrap_or_else(|p| p.into_inner())
                    .0
            }
            None => self
                .shared
                .to_ui
                .wait_while(state, empty)
                .unwrap_or_else(|p| p.into_inner()),
        };
        if let Some(w) = state.events.pop_front() {
            state.read += 1;
            return Some(w.next);
        }
        if state.stop || state.closed {
            if state.stop {
                // counted once: the core waits for it to be read no longer than the rest
                state.stop = false;
                state.read += 1;
                state.closed = true;
            }
            return Some(Next::Stop);
        }
        None
    }

    /// Asks the core: queued and the core's loop woken; never waits. A progress or a stop for
    /// a session whose progress or stop is already asked is the same request (one answer).
    /// Refused at once (`Backlog`, as an event to read) when [`REQUESTS`] wait already, but a
    /// `Stop`, which is taken past them ([`STOPS_BEYOND`]): a `Stop` the UI sent for the
    /// current session always ends it. Not carried out after [`Next::Stop`].
    pub fn ask(&self, request: Request) {
        {
            let mut state = self.shared.lock();
            if state.closed {
                return;
            }
            let stop = matches!(request, Request::Playback(PlaybackRequest::Stop { .. }));
            let progress = matches!(request, Request::Playback(PlaybackRequest::Progress { .. }));
            if (stop || progress) && state.requests.contains(&request) {
                return;
            }
            let room = if stop {
                REQUESTS + STOPS_BEYOND
            } else {
                REQUESTS
            };
            if state.requests.len() >= room {
                let event = refused(request, self.shared.shares.as_deref());
                let now = (self.shared.clock)();
                // the UI's own queue full too: it has stopped reading, which the core finds
                let _ = state.push(Next::Event(event), now);
                self.shared.to_ui.notify_all();
                return;
            }
            state.requests.push_back(request);
            state.asked += 1;
        }
        (self.shared.wake)();
    }

    /// Waits up to `within` for the core to have carried out every request asked so far (the
    /// answers it gives at once are then waiting to be read); whether it has. A UI that draws
    /// what it asked for waits for this first, so it draws the answer, not the question.
    pub fn catch_up(&self, within: Duration) -> bool {
        let state = self.shared.lock();
        let (state, _) = self
            .shared
            .answered
            .wait_timeout_while(state, within, |s| {
                s.answered < s.asked && !s.closed && !s.stop
            })
            .unwrap_or_else(|p| p.into_inner());
        state.answered >= state.asked
    }

    /// The link's clock now: the clock the player's times are on.
    pub fn now(&self) -> Duration {
        (self.shared.clock)()
    }
}

/// The core's end of the link. Dropping it ends the link: the UI reads [`Next::Stop`] after
/// what waits.
pub struct Link {
    shared: Arc<Shared>,
}

impl Link {
    /// Sends `event` to the UI (merged as [`State::push`] says) and wakes it. `Full`: the UI
    /// has [`EVENTS`] unread, so has stopped reading; nothing was queued.
    pub fn send(&self, event: CoreEvent) -> Result<(), Full> {
        self.put(Next::Event(event))
    }

    /// Tells the UI news of its plane, merged with the same news waiting.
    pub fn plane(&self, event: PlaneEvent) -> Result<(), Full> {
        self.put(Next::Plane(event))
    }

    fn put(&self, next: Next) -> Result<(), Full> {
        let now = (self.shared.clock)();
        let out = self.shared.lock().push(next, now);
        self.shared.to_ui.notify_all();
        out
    }

    /// Asks the UI to stop: [`Next::Stop`] once it has read what waits.
    pub fn stop(&self) {
        self.shared.lock().stop = true;
        self.shared.to_ui.notify_all();
        self.shared.answered.notify_all();
    }

    /// The UI's requests waiting, oldest first; [`Link::answered`] once they are carried out.
    pub fn take_requests(&self) -> Vec<Request> {
        let mut state = self.shared.lock();
        let taken: Vec<Request> = state.requests.drain(..).collect();
        state.taken += taken.len() as u64;
        taken
    }

    /// Every request taken so far is carried out (and what it answered at once sent): a UI
    /// waiting in [`Core::catch_up`] goes on.
    pub fn answered(&self) {
        let mut state = self.shared.lock();
        if state.answered != state.taken {
            state.answered = state.taken;
            self.shared.answered.notify_all();
        }
    }

    /// Entries waiting for the UI.
    pub fn waiting(&self) -> usize {
        self.shared.lock().events.len()
    }

    /// Entries the UI has read so far.
    pub fn read(&self) -> u64 {
        self.shared.lock().read
    }

    /// Sends kept so far: a mark for [`Link::unread_since`].
    pub fn sent(&self) -> u64 {
        self.shared.lock().sent
    }

    /// When the oldest event waiting was sent (on the link's clock), if one sent before the
    /// mark `before` ([`Link::sent`]) still waits (a merged one counts from its first send).
    pub fn unread_since(&self, before: u64) -> Option<Duration> {
        let state = self.shared.lock();
        state
            .events
            .iter()
            .filter(|w| w.seq < before)
            .map(|w| w.at)
            .min()
    }

    /// Whether a send has found the queue full.
    pub fn overflowed(&self) -> bool {
        self.shared.lock().overflowed
    }

    /// The link's clock now.
    pub fn now(&self) -> Duration {
        (self.shared.clock)()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.to_ui.notify_all();
        self.shared.answered.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::{ListId, RootKind};
    use crate::input::Key;
    use crate::playback::status::{Monotonic, PlayState, Progress};
    use crate::playback::{End, SessionId};
    use crate::settings::{SettingsId, SettingsRequest};
    use crate::tv::TvEvent;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    const S1: SessionId = SessionId(1);

    /// A link on a clock the test sets, counting the wake-ups.
    fn link() -> (Link, Core, Arc<AtomicU64>, Arc<AtomicUsize>) {
        let clock = Arc::new(AtomicU64::new(1_000));
        let wakes = Arc::new(AtomicUsize::new(0));
        let (c, w) = (clock.clone(), wakes.clone());
        let (link, core) = channel(
            Arc::new(move || Duration::from_millis(c.load(Ordering::SeqCst))),
            Arc::new(move || {
                w.fetch_add(1, Ordering::SeqCst);
            }),
            Some(PathBuf::from("/storage/network")),
        );
        (link, core, clock, wakes)
    }

    fn key(key: Key, state: KeyState) -> CoreEvent {
        CoreEvent::Input(InputEvent::Key(KeyEvent::new(key, state)))
    }

    fn progress(session: SessionId, millis: u64) -> CoreEvent {
        let progress = Progress {
            state: PlayState::Playing,
            position: Duration::from_millis(millis),
            at: Monotonic::from_nanos(millis * 1_000_000),
            advancing: true,
            chapter: None,
            counters: Default::default(),
            av_offset_micros: 0,
        };
        PlaybackEvent::Progress { session, progress }.into()
    }

    fn ended(session: SessionId) -> CoreEvent {
        PlaybackEvent::Ended {
            session,
            end: End::Stopped,
        }
        .into()
    }

    fn drain(core: &Core) -> Vec<Next> {
        std::iter::from_fn(|| core.next(Some(Duration::ZERO)))
            .take_while(|n| *n != Next::Stop)
            .collect()
    }

    #[test]
    fn events_come_in_order_then_the_stop_again_and_again() {
        let (link, core, _, _) = link();
        assert_eq!(
            core.next(Some(Duration::ZERO)),
            None,
            "nothing yet, no wait"
        );
        link.send(TvEvent::Standby.into()).expect("room");
        link.plane(PlaneEvent::Ready).expect("room");
        link.send(ended(S1)).expect("room");
        link.stop();
        assert_eq!(link.waiting(), 3);
        assert_eq!(core.next(None), Some(Next::Event(TvEvent::Standby.into())));
        assert_eq!(core.next(None), Some(Next::Plane(PlaneEvent::Ready)));
        assert_eq!(
            core.next(None),
            Some(Next::Event(ended(S1))),
            "before the stop"
        );
        assert_eq!(core.next(None), Some(Next::Stop));
        assert_eq!(
            core.next(None),
            Some(Next::Stop),
            "and again, never waiting"
        );
        assert_eq!(link.read(), 4, "the stop counted once");
    }

    #[test]
    fn a_waiting_ui_wakes_for_an_event_from_another_thread() {
        let (link, core, _, _) = link();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            link.send(TvEvent::On.into()).expect("room");
            link
        });
        assert_eq!(core.next(None), Some(Next::Event(TvEvent::On.into())));
        let link = t.join().expect("the sender");
        drop(link);
        assert_eq!(core.next(None), Some(Next::Stop), "the core's end gone");
    }

    #[test]
    fn state_like_events_merge_while_they_wait_and_the_rest_never() {
        let (link, core, _, _) = link();
        let s2 = SessionId(2);
        for e in [
            progress(S1, 1_000),
            key(Key::Down, KeyState::Pressed),
            key(Key::Down, KeyState::Repeated),
            key(Key::Down, KeyState::Repeated),
            progress(S1, 2_000),
            key(Key::Down, KeyState::Repeated),
            progress(s2, 5_000),
            key(Key::Down, KeyState::Released),
            key(Key::Down, KeyState::Repeated),
            key(Key::Up, KeyState::Repeated),
            ended(S1),
            ended(S1),
        ] {
            link.send(e).expect("room");
        }
        link.plane(PlaneEvent::Redraw).expect("room");
        link.plane(PlaneEvent::Ready).expect("room");
        link.plane(PlaneEvent::Redraw).expect("room");
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(key(Key::Down, KeyState::Pressed)),
                // the latest progress, where it was sent: after the key it followed
                Next::Event(progress(S1, 2_000)),
                // repeats of a held key: one while it waits, also past a progress, where
                // the last was sent
                Next::Event(key(Key::Down, KeyState::Repeated)),
                // another session's progress apart
                Next::Event(progress(s2, 5_000)),
                Next::Event(key(Key::Down, KeyState::Released)),
                // after the release, a repeat is the key's again
                Next::Event(key(Key::Down, KeyState::Repeated)),
                Next::Event(key(Key::Up, KeyState::Repeated)),
                // ends are never merged, not even the same twice
                Next::Event(ended(S1)),
                Next::Event(ended(S1)),
                // the plane's news: the redraw after the readiness it was sent after
                Next::Plane(PlaneEvent::Ready),
                Next::Plane(PlaneEvent::Redraw),
            ]
        );
    }

    /// A search's answer covers one waiting to the same search or an older one, never one
    /// to a newer search: the newest search's refusal isn't replaced by an older's answer.
    #[test]
    fn the_sources_changed_merges_and_their_answers_never() {
        use crate::sources::SourcesId;
        let (link, core, _, _) = link();
        let answer = |id| -> CoreEvent {
            SourcesEvent::Sources {
                id: SourcesId(id),
                sources: Ok(Vec::new()),
            }
            .into()
        };
        for e in [
            answer(1),
            SourcesEvent::Changed.into(),
            answer(2),
            SourcesEvent::Changed.into(),
            answer(2),
        ] {
            link.send(e).expect("room");
        }
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(answer(1)),
                Next::Event(answer(2)),
                Next::Event(SourcesEvent::Changed.into()),
                Next::Event(answer(2)),
            ]
        );
    }

    #[test]
    fn a_search_s_answer_merges_only_over_an_older_or_the_same_search() {
        use crate::library::{
            LibraryError, QueryId, SearchEntry, SearchResults, TmdbSearch, TmdbUnavailable,
        };
        let answer = |id: u64, tmdb| -> CoreEvent {
            LibraryEvent::Search {
                id: QueryId(id),
                results: Ok(SearchResults {
                    entries: Vec::<SearchEntry>::new(),
                    tmdb,
                }),
            }
            .into()
        };
        let backlog = |id: u64| -> CoreEvent {
            LibraryEvent::Search {
                id: QueryId(id),
                results: Err(LibraryError::Backlog),
            }
            .into()
        };
        // older first: the newer search's answers stand for it, the latest of them last
        let (l, core, _, _) = link();
        l.send(answer(4, TmdbSearch::Pending)).expect("room");
        l.send(TvEvent::On.into()).expect("room");
        l.send(answer(5, TmdbSearch::Pending)).expect("room");
        l.send(answer(5, TmdbSearch::Done)).expect("room");
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(TvEvent::On.into()),
                Next::Event(answer(5, TmdbSearch::Done)),
            ]
        );
        // newer first: the newest search's refusal stays, the older one's answer after it
        let (l, core, _, _) = link();
        l.send(backlog(7)).expect("room");
        let late = answer(6, TmdbSearch::Unavailable(TmdbUnavailable::Unreachable));
        l.send(late.clone()).expect("room");
        assert_eq!(
            drain(&core),
            vec![Next::Event(backlog(7)), Next::Event(late)]
        );
    }

    /// Matching's progress: only the latest waits, where it was sent.
    #[test]
    fn matching_progress_merges_while_it_waits() {
        use crate::library::{MatchActivity, MatchCounts, MatchProgress};
        let (link, core, _, _) = link();
        let at = |matched: u32, activity| -> CoreEvent {
            LibraryEvent::Matching {
                progress: MatchProgress {
                    activity,
                    films: MatchCounts {
                        total: 140,
                        matched,
                        unmatched: 0,
                        to_do: 140 - matched,
                    },
                    shows: MatchCounts::default(),
                    pictures: 0,
                    picture_bytes: 0,
                    pictures_to_fetch: 0,
                },
            }
            .into()
        };
        link.send(at(10, MatchActivity::Running)).expect("room");
        link.send(TvEvent::On.into()).expect("room");
        link.send(at(20, MatchActivity::Running)).expect("room");
        link.send(at(140, MatchActivity::Done)).expect("room");
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(TvEvent::On.into()),
                Next::Event(at(140, MatchActivity::Done)),
            ]
        );
    }

    #[test]
    fn a_merged_event_is_read_after_what_was_sent_before_it() {
        let (link, core, _, _) = link();
        link.send(progress(S1, 1_000)).expect("room");
        let paused: CoreEvent = PlaybackEvent::Paused { session: S1 }.into();
        link.send(paused.clone()).expect("room");
        link.send(progress(S1, 2_000)).expect("room");
        assert_eq!(
            drain(&core),
            vec![Next::Event(paused), Next::Event(progress(S1, 2_000))],
            "the answer after the pause, never before it"
        );
        link.plane(PlaneEvent::Redraw).expect("room");
        link.send(TvEvent::On.into()).expect("room");
        link.plane(PlaneEvent::Redraw).expect("room");
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(TvEvent::On.into()),
                Next::Plane(PlaneEvent::Redraw)
            ]
        );
    }

    #[test]
    fn a_full_queue_refuses_a_send_and_says_so() {
        let (link, core, _, _) = link();
        link.send(progress(S1, 1)).expect("room");
        for i in 1..EVENTS {
            link.send(TvEvent::Standby.into())
                .unwrap_or_else(|_| panic!("room for {i}"));
        }
        assert!(!link.overflowed());
        assert_eq!(link.send(ended(S1)), Err(Full));
        assert!(link.overflowed(), "and it stays said");
        // a send that covers one waiting still goes in when full; a new one doesn't
        link.send(progress(S1, 2)).expect("merged");
        link.send(progress(SessionId(2), 1)).expect_err("full");
        assert_eq!(link.waiting(), EVENTS);
        let read = drain(&core);
        assert_eq!(read.len(), EVENTS);
        assert_eq!(read.last(), Some(&Next::Event(progress(S1, 2))));
        link.send(ended(S1)).expect("room again");
        assert!(link.overflowed());
    }

    #[test]
    fn requests_wake_the_core_and_are_taken_in_order() {
        let (link, core, _, wakes) = link();
        let play: Request = PlaybackRequest::Play { session: S1 }.into();
        let pause: Request = PlaybackRequest::Pause { session: S1 }.into();
        core.ask(play.clone());
        core.ask(pause.clone());
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        assert_eq!(link.take_requests(), vec![play, pause]);
        assert_eq!(link.take_requests(), Vec::new());
        // a progress already asked is the same question
        let p: Request = PlaybackRequest::Progress { session: S1 }.into();
        core.ask(p.clone());
        core.ask(p.clone());
        core.ask(
            PlaybackRequest::Progress {
                session: SessionId(2),
            }
            .into(),
        );
        assert_eq!(link.take_requests().len(), 2);
        core.ask(p);
        assert_eq!(link.take_requests().len(), 1, "asked again once answered");
    }

    #[test]
    fn a_request_with_no_room_is_refused_by_its_area_at_once() {
        let (link, core, _, wakes) = link();
        for i in 0..REQUESTS {
            core.ask(
                PlaybackRequest::SeekBy {
                    session: S1,
                    millis: i as i64,
                }
                .into(),
            );
        }
        let play: Request = PlaybackRequest::Play { session: S1 }.into();
        core.ask(play.clone());
        core.ask(
            SettingsRequest::Reset {
                id: SettingsId(4),
                key: "audio.dts".into(),
            }
            .into(),
        );
        let share = PathBuf::from("/storage/network/films");
        core.ask(
            BrowseRequest::List {
                id: ListId(9),
                dir: share.clone(),
            }
            .into(),
        );
        core.ask(crate::power::PowerRequest::Reboot.into());
        let sources = crate::sources::SourcesId(5);
        core.ask(crate::sources::SourcesRequest::List { id: sources }.into());
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            REQUESTS,
            "a refusal wakes no one"
        );
        let Request::Playback(play) = play else {
            unreachable!()
        };
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(
                    PlaybackEvent::Refused {
                        request: play,
                        refusal: Refusal::Backlog
                    }
                    .into()
                ),
                Next::Event(
                    SettingsEvent::Refused {
                        id: SettingsId(4),
                        refusal: settings::Refusal::Backlog
                    }
                    .into()
                ),
                Next::Event(
                    BrowseEvent::Listed {
                        id: ListId(9),
                        dir: share,
                        listing: Err(ListError {
                            place: Place::Share,
                            kind: ListErrorKind::Backlog
                        })
                    }
                    .into()
                ),
                Next::Event(
                    PowerEvent::Refused {
                        request: crate::power::PowerRequest::Reboot,
                        refusal: PowerRefusal::Backlog
                    }
                    .into()
                ),
                Next::Event(
                    SourcesEvent::Sources {
                        id: sources,
                        sources: Err(SourcesError::Backlog),
                    }
                    .into()
                ),
            ]
        );
        assert_eq!(link.take_requests().len(), REQUESTS);
    }

    #[test]
    fn a_request_to_radarr_with_no_room_is_answered_backlog_and_a_status_refused() {
        use crate::library::{Kind, QueryId, RequestError};
        let (_link, core, _, _) = link();
        for i in 0..REQUESTS {
            core.ask(
                PlaybackRequest::SeekBy {
                    session: S1,
                    millis: i as i64,
                }
                .into(),
            );
        }
        core.ask(
            LibraryRequest::RequestTitle {
                id: QueryId(3),
                kind: Kind::Films,
                tmdb_id: 603,
            }
            .into(),
        );
        let status = LibraryRequest::ArrStatus { id: QueryId(4) };
        core.ask(status.clone().into());
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(
                    LibraryEvent::TitleRequested {
                        id: QueryId(3),
                        kind: Kind::Films,
                        tmdb_id: 603,
                        result: Err(RequestError::Backlog),
                    }
                    .into()
                ),
                Next::Event(
                    LibraryEvent::Refused {
                        request: status,
                        refusal: LibraryError::Backlog,
                    }
                    .into()
                ),
            ]
        );
        assert_eq!(
            format!(
                "{:?}",
                RequestError::Refused("Path /x/A Film exists".into())
            ),
            "Refused(<21 characters>)"
        );
    }

    #[test]
    fn a_stop_is_taken_past_a_full_queue_once_per_session() {
        let (link, core, _, wakes) = link();
        for i in 0..REQUESTS {
            core.ask(
                PlaybackRequest::Pause {
                    session: SessionId(i as u64 + 100),
                }
                .into(),
            );
        }
        let stop = |s| Request::from(PlaybackRequest::Stop { session: s });
        core.ask(stop(S1));
        assert_eq!(drain(&core), Vec::new(), "not refused");
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            REQUESTS + 1,
            "the core woken for it"
        );
        // the same stop again is the same request: the queue doesn't grow
        core.ask(stop(S1));
        assert_eq!(wakes.load(Ordering::SeqCst), REQUESTS + 1);
        // one per session past the bound, up to its own
        for i in 1..STOPS_BEYOND {
            core.ask(stop(SessionId(1_000 + i as u64)));
        }
        assert_eq!(drain(&core), Vec::new());
        let runaway = SessionId(9_999);
        core.ask(stop(runaway));
        assert_eq!(
            drain(&core),
            vec![Next::Event(
                PlaybackEvent::Refused {
                    request: PlaybackRequest::Stop { session: runaway },
                    refusal: Refusal::Backlog
                }
                .into()
            )],
            "past both bounds, even a stop"
        );
        let taken = link.take_requests();
        assert_eq!(taken.len(), REQUESTS + STOPS_BEYOND);
        assert_eq!(taken[REQUESTS], stop(S1), "in the order asked");
        // within the bound too, a stop waiting is the one answer
        core.ask(stop(S1));
        core.ask(stop(S1));
        assert_eq!(link.take_requests(), vec![stop(S1)]);
    }

    #[test]
    fn catching_up_waits_for_the_core_to_carry_out_what_was_asked() {
        let (link, core, _, _) = link();
        assert!(core.catch_up(Duration::ZERO), "nothing asked");
        core.ask(PlaybackRequest::Progress { session: S1 }.into());
        assert!(!core.catch_up(Duration::from_millis(10)), "not taken yet");
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let taken = link.take_requests();
            assert_eq!(taken.len(), 1);
            link.send(progress(S1, 1)).expect("room");
            link.answered();
            link
        });
        assert!(core.catch_up(Duration::from_secs(10)));
        assert_eq!(
            core.next(Some(Duration::ZERO)),
            Some(Next::Event(progress(S1, 1))),
            "the answer waits when it returns"
        );
        let link = t.join().expect("the core");
        // the core's end gone: no one will answer, so no waiting
        core.ask(PlaybackRequest::Play { session: S1 }.into());
        drop(link);
        assert!(!core.catch_up(Duration::from_secs(10)));
        core.ask(PlaybackRequest::Pause { session: S1 }.into());
    }

    #[test]
    fn the_oldest_unread_event_tells_its_age() {
        let (link, core, clock, _) = link();
        let mark = link.sent();
        assert_eq!(link.unread_since(mark), None);
        link.send(TvEvent::On.into()).expect("room");
        assert_eq!(link.unread_since(mark), None, "sent after the mark");
        let mark = link.sent();
        clock.store(5_000, Ordering::SeqCst);
        link.send(TvEvent::Standby.into()).expect("room");
        assert_eq!(link.unread_since(mark), Some(Duration::from_millis(1_000)));
        assert_eq!(link.now(), Duration::from_millis(5_000));
        assert_eq!(core.now(), Duration::from_millis(5_000));
        core.next(None);
        assert_eq!(link.unread_since(mark), None, "the old one read");
        assert_eq!(
            link.unread_since(link.sent()),
            Some(Duration::from_millis(5_000))
        );
        core.next(None);
        // a merged event ages from its first send, wherever it now waits
        clock.store(6_000, Ordering::SeqCst);
        link.send(progress(S1, 1)).expect("room");
        clock.store(7_000, Ordering::SeqCst);
        link.send(TvEvent::On.into()).expect("room");
        clock.store(9_000, Ordering::SeqCst);
        link.send(progress(S1, 2)).expect("room");
        assert_eq!(
            link.unread_since(link.sent()),
            Some(Duration::from_millis(6_000))
        );
        assert_eq!(
            drain(&core),
            vec![
                Next::Event(TvEvent::On.into()),
                Next::Event(progress(S1, 2))
            ]
        );
    }

    #[test]
    fn a_ui_gets_its_start_and_ends_when_told() {
        struct Recorder(std::sync::mpsc::Sender<(Start, Vec<Next>)>);
        struct NoPlane;
        impl Plane for NoPlane {
            fn info(&self) -> Option<crate::plane::PlaneInfo> {
                None
            }
            fn present(
                &mut self,
                _draw: &mut dyn FnMut(&mut crate::plane::Frame<'_>) -> bool,
            ) -> Result<crate::plane::Presented, crate::plane::PlaneError> {
                Err(crate::plane::PlaneError::NotReady)
            }
            fn hide(&mut self) -> Result<(), crate::plane::PlaneError> {
                Err(crate::plane::PlaneError::NotReady)
            }
        }
        impl Ui for Recorder {
            fn name(&self) -> &'static str {
                "recorder"
            }
            fn run(self: Box<Self>, start: Start, core: Core, _plane: Box<dyn Plane>) {
                let mut seen = Vec::new();
                loop {
                    let next = core.next(None);
                    let stop = next == Some(Next::Stop);
                    seen.extend(next);
                    if stop {
                        break;
                    }
                }
                let _ = self.0.send((start, seen));
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ui: Box<dyn Ui> = Box::new(Recorder(tx));
        assert_eq!(ui.name(), "recorder");
        let (link, core, _, _) = link();
        let start = Start {
            roots: vec![Root {
                kind: RootKind::Videos,
                path: PathBuf::from("/storage/videos"),
            }],
            settings: crate::fake::FakeCore::new().settings(),
        };
        let given = start.clone();
        let t = std::thread::spawn(move || ui.run(given, core, Box::new(NoPlane)));
        link.send(TvEvent::On.into()).expect("room");
        link.stop();
        t.join().expect("the UI returns");
        let (got, seen) = rx.recv().expect("its record");
        assert_eq!(got, start);
        assert_eq!(seen, vec![Next::Event(TvEvent::On.into()), Next::Stop]);
    }
}
