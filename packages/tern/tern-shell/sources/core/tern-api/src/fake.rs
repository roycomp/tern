// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A fake core for a UI's tests: the core as a UI sees it through this crate, with no device,
//! thread, clock or file system.
//!
//! As far as the API goes now (ADR-0011's step 5): it takes a UI's requests and keeps them, in
//! order, for the test to look at. A folder to list waits until the test answers it, fails it
//! or times it out, and the answers are the events the core sends, under the requests' ids,
//! by the core's contract (`crate::browse`'s comment): a folder asked again while it waits
//! shares its answers; a timed-out folder may still get its late result, to the ids that
//! asked before; asked again after it timed out, it is answered `StillWaiting` at once. The
//! entries are made as the core makes them (each path the folder's and the name's, byte for
//! byte; at most [`MAX_ENTRIES`](crate::browse::MAX_ENTRIES), cut and said so beyond). Unlike
//! the core it lists any number of folders at once (no `Busy`).
//! Playback requests are answered by the core's session rules ([`FakeSessions`]): at once
//! where the core answers at once, and as the player goes, which plays a file made up from its
//! name: as the test moves its clock ([`FakeCore::advance`]) or says what it did (the file
//! opened, ended, failed: [`FakeCore::started`] and the rest). What the file is and how it
//! plays come as the core tells them (`crate::playback::status`), its tracks can be chosen,
//! and its progress is answered when asked.
//! Settings requests are answered at once ([`FakeCore::take_ready`]) by the core's rules
//! ([`FakeSettings`]): the box's settings, nothing detected until a test connects a TV
//! ([`FakeCore::connect`]).
//!
//! A sources request is answered at once too ([`FakeCore::take_ready`]), by the core's rules
//! ([`FakeSources`]: four invented sources from the image, one in each state).
//!
//! A setup request is answered at once too ([`FakeCore::take_ready`]), by the core's rules
//! ([`FakeSetup`]: a session with an invented address and its QR code, SSH on with the image's
//! password at first); `setup.done` is one of the settings. The phone's saves, the
//! session's time and wrong codes come as a test says ([`FakeCore::phone_saved`],
//! [`FakeCore::setup_advance`], [`FakeCore::setup_wrong_codes`]).
//!
//! A search for subtitles online begins at once and goes as the test says
//! ([`FakeSubtitles`]: [`FakeCore::subtitles_mut`], [`FakeCore::subtitles_found`]).
//!
//! A power request is answered at once too ([`FakeCore::take_ready`]), as the core answers
//! it: the current file stopped first, then `Accepted`, or the refusal a test chose
//! ([`FakeCore::refuse_power`]); once one is accepted, every later one is refused `Busy`. The
//! fake never asks the system for anything.
//!
//! The UI's plane on the GPU path has a fake display of its own ([`FakeDisplay`], whose
//! [`FakePlane`] a GPU front end is given): the plane's buffers lent with real descriptors,
//! flips on a clock the test moves, fences the test signals, a mode change that revokes the
//! buffers (`crate::plane::fake`).
//!
//! Behind the feature `fake` (since ADR-0011's step 10): a UI enables it for its tests and
//! examples only, as a dev-dependency, so none of it is compiled into the program.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use crate::backup::fake::{FAKE_BACKUP, FakeBackups};
use crate::browse::{
    BrowseEvent, BrowseRequest, Entry, EntryKind, ListError, ListErrorKind, ListId, Listing, Place,
    Root, RootKind,
};
use crate::display::UiModeOutcome;
pub use crate::library::fake::FakeLibrary;
pub use crate::plane::fake::{FakeDisplay, FakePlane, FakeVideo};
pub use crate::playback::fake::FakeSessions;
pub use crate::playback::fake::{DEFAULT_DURATION, OPEN_TIME};
use crate::playback::status::{Counters, Monotonic, Progress};
use crate::playback::{Failure, Fallback, PlaybackEvent, PlaybackRequest, SessionId};
use crate::power::{PowerEvent, PowerRefusal, PowerRequest};
use crate::settings::Snapshot;
pub use crate::settings::fake::{FakeSettings, FakeTv};
pub use crate::setup::fake::{FAKE_CODE, FAKE_ENDPOINT, FAKE_URL, FakeSetup, fake_qr};
use crate::setup::{SETUP_DONE, SetupEvent, SetupRequest};
pub use crate::sources::fake::FakeSources;
pub use crate::subtitles::fake::{FAKE_RELEASE, FakeSubtitles};
use crate::subtitles::{Match, Timing};
use crate::tv::TvEvent;
use crate::{CoreEvent, Request};

/// The network shares' folder on the box.
const SHARES: &str = "/storage/network";

/// A folder being listed, and the ids its answers go to.
#[derive(Clone, Debug)]
struct Folder {
    dir: PathBuf,
    ids: Vec<ListId>,
    timed_out: bool,
}

/// The fake core: see the module's comment.
#[derive(Clone, Debug, Default)]
pub struct FakeCore {
    requests: Vec<Request>,
    /// Folders asked for and not answered for good yet, oldest first.
    waiting: Vec<Folder>,
    /// Answers given without a listing, for [`FakeCore::take_ready`].
    ready: Vec<CoreEvent>,
    settings: FakeSettings,
    sessions: FakeSessions,
    /// The power request accepted, if one was.
    power: Option<PowerRequest>,
    /// What the next power requests get instead of `Accepted`.
    power_refusal: Option<PowerRefusal>,
    library: FakeLibrary,
    sources: FakeSources,
    setup: FakeSetup,
    subtitles: FakeSubtitles,
    backups: FakeBackups,
}

impl FakeCore {
    pub fn new() -> FakeCore {
        FakeCore::default()
    }

    /// The places the core offers on the box: the network shares' folder, the SD card's
    /// videos, the USB drives' folder (tern-host's tests hold these to the core's).
    pub fn roots() -> Vec<Root> {
        [
            (RootKind::Shares, SHARES),
            (RootKind::Videos, "/storage/videos"),
            (RootKind::Usb, "/var/media"),
        ]
        .into_iter()
        .map(|(kind, path)| Root {
            kind,
            path: PathBuf::from(path),
        })
        .collect()
    }

    /// Takes a request as the core does: kept, in order. A folder to list waits for
    /// [`FakeCore::answer`], [`FakeCore::fail`] or [`FakeCore::time_out`]; one already
    /// waiting takes the id among its own; one that timed out is answered `StillWaiting`
    /// ([`FakeCore::take_ready`]). A settings request is answered at once, there too; so is a
    /// playback request, as far as the core answers it before the player has done anything.
    pub fn send(&mut self, request: Request) {
        match &request {
            Request::Browse(BrowseRequest::List { id, dir }) => {
                match self.waiting.iter_mut().find(|f| f.dir == *dir) {
                    Some(f) if f.timed_out => {
                        let error = ListError {
                            place: place_of(dir),
                            kind: ListErrorKind::StillWaiting,
                        };
                        self.ready.push(listed(*id, dir.clone(), Err(error)));
                    }
                    Some(f) => f.ids.push(*id),
                    None => self.waiting.push(Folder {
                        dir: dir.clone(),
                        ids: vec![*id],
                        timed_out: false,
                    }),
                }
            }
            Request::Playback(r) => {
                let answers = self.play(|s| s.request(r));
                let opening =
                    |e: &CoreEvent| matches!(e, CoreEvent::Playback(PlaybackEvent::Opening { .. }));
                if let PlaybackRequest::Open { session, path } = r
                    && answers.iter().any(opening)
                {
                    self.library.opened(*session, path);
                }
                self.ready.extend(answers);
            }
            Request::Library(r) => {
                let answers = self.library.request(r, &mut self.sessions);
                self.ready.extend(answers);
            }
            Request::Settings(r) => {
                let answer = self.settings.request(r);
                self.ready.push(answer.into());
                // the library follows the score Explore's "Top rated" is ordered by
                let by = self
                    .settings
                    .snapshot()
                    .settings
                    .iter()
                    .find(|s| s.key.as_str() == "explore.top_rated_by")
                    .and_then(|s| match &s.value {
                        crate::settings::Value::Choice(c) => match c.as_str() {
                            "imdb" => Some(crate::library::RatingSource::Imdb),
                            "rt_critics" => Some(crate::library::RatingSource::RtCritics),
                            "rt_audience" => Some(crate::library::RatingSource::RtAudience),
                            _ => None,
                        },
                        _ => None,
                    });
                if let Some(by) = by {
                    let changed = self.library.set_top_rated_by(by);
                    self.ready.extend(changed);
                }
                // and leaves out of the marks what is switched off
                let on = |key: &str| {
                    let settings = &self.settings.snapshot().settings;
                    settings
                        .iter()
                        .find(|s| s.key.as_str() == key)
                        .is_none_or(|s| s.value == crate::settings::Value::Switch(true))
                };
                let (up_next, skip_intro) = (on("player.up_next"), on("player.skip_intro"));
                self.library.set_marked(up_next, skip_intro);
            }
            Request::Power(r) => self.power_request(*r),
            Request::Sources(r) => {
                let answers = self.sources.request(r);
                self.ready.extend(answers.into_iter().map(CoreEvent::from));
            }
            Request::Setup(r) => self.setup_request(r),
            Request::Backup(r) => {
                let playing = self.sessions.current().is_some();
                self.ready.push(self.backups.request(r, playing).into());
            }
            Request::Subtitles(r) => {
                let settings = self.settings.snapshot();
                let answers = self
                    .subtitles
                    .request(r, &settings, self.sessions.current());
                self.ready.extend(answers);
            }
        }
        // (a library's play opened another session)
        let over = self.subtitles.follow(self.sessions.current());
        self.ready.extend(over);
        self.requests.push(request);
    }

    /// A power request, as the core answers it: refused `Busy` once one was accepted; else the
    /// current file stopped (its session ends `Stopped`), then `Accepted`, or the refusal set
    /// by [`FakeCore::refuse_power`] (files open again then).
    fn power_request(&mut self, request: PowerRequest) {
        if self.power.is_some() {
            let refusal = PowerRefusal::Busy;
            self.ready
                .push(PowerEvent::Refused { request, refusal }.into());
            return;
        }
        let stopped = self.play(|s| s.going_down());
        self.ready.extend(stopped);
        let answer = match self.power_refusal {
            Some(refusal) => {
                self.sessions.staying_up();
                PowerEvent::Refused { request, refusal }
            }
            None => {
                self.power = Some(request);
                PowerEvent::Accepted { request }
            }
        };
        self.ready.push(answer.into());
    }

    /// A setup request, as the core answers it: `Finish` switches `setup.done` on
    /// (the settings' change first, then the answer); the rest are the setup's ([`FakeSetup`]).
    fn setup_request(&mut self, r: &SetupRequest) {
        if !matches!(r, SetupRequest::Finish { .. }) {
            let answers = self.setup.request(r);
            self.ready.extend(answers.into_iter().map(CoreEvent::from));
            return;
        }
        let done = true;
        let changed = self
            .settings
            .set_by_the_core(SETUP_DONE, crate::settings::Value::Switch(done));
        self.ready.extend(changed.map(CoreEvent::from));
        self.ready
            .push(SetupEvent::Done { id: r.id(), done }.into());
    }

    /// The setup, as the core has it now.
    pub fn setup(&self) -> &FakeSetup {
        &self.setup
    }

    /// The setup, for a test to move SSH's state ([`FakeSetup::set_ssh`]) or WireGuard's
    /// ([`FakeSetup::wireguard_connects`], [`FakeSetup::set_wireguard`]), or make their
    /// requests fail ([`FakeSetup::fail_ssh`], [`FakeSetup::fail_wireguard`]).
    pub fn setup_mut(&mut self) -> &mut FakeSetup {
        &mut self.setup
    }

    /// The phone saved a section of the open session: the event the core sends.
    pub fn phone_saved(
        &mut self,
        section: crate::setup::Section,
        result: crate::setup::SectionResult,
    ) -> Vec<CoreEvent> {
        let events = self.setup.phone_saved(section, result);
        events.into_iter().map(CoreEvent::from).collect()
    }

    /// The setup session's clock moves on: it ends once its time is up.
    pub fn setup_advance(&mut self, dt: Duration) -> Vec<CoreEvent> {
        let events = self.setup.advance(dt);
        events.into_iter().map(CoreEvent::from).collect()
    }

    /// Wrong codes end the open session.
    pub fn setup_wrong_codes(&mut self) -> Vec<CoreEvent> {
        let events = self.setup.wrong_codes();
        events.into_iter().map(CoreEvent::from).collect()
    }

    /// What the next power requests are refused with (none: they are accepted, the default).
    pub fn refuse_power(&mut self, refusal: Option<PowerRefusal>) {
        self.power_refusal = refusal;
    }

    /// The power request accepted, if one was: the box would be going down.
    pub fn power(&self) -> Option<PowerRequest> {
        self.power
    }

    /// The settings as the core would send them now.
    pub fn settings(&self) -> Snapshot {
        self.settings.snapshot()
    }

    /// A TV connects: the Auto groups follow it. The event the core sends, if any.
    pub fn connect(&mut self, tv: FakeTv) -> Vec<CoreEvent> {
        self.settings
            .connect(tv)
            .map(CoreEvent::from)
            .into_iter()
            .collect()
    }

    /// The TV goes: its detection stands in, as the last one.
    pub fn disconnect(&mut self) -> Vec<CoreEvent> {
        self.settings
            .disconnect()
            .map(CoreEvent::from)
            .into_iter()
            .collect()
    }

    /// The display's answer about the UI mode.
    pub fn ui_mode_applied(&mut self, outcome: UiModeOutcome) -> Vec<CoreEvent> {
        self.settings
            .ui_mode_applied(outcome)
            .map(CoreEvent::from)
            .into_iter()
            .collect()
    }

    /// The playback session current now, if any.
    pub fn session(&self) -> Option<SessionId> {
        self.sessions.current()
    }

    /// The player's clock moves on by `dt` ([`FakeSessions::advance`]): the events the core
    /// sends for what the player did meanwhile (the file opened or failed; it ended).
    pub fn advance(&mut self, dt: Duration) -> Vec<CoreEvent> {
        self.play(|s| s.advance(dt))
    }

    /// The current file's progress, as a `Progress` request is answered.
    pub fn progress(&self) -> Option<Progress> {
        self.sessions.progress()
    }

    /// The player's clock, as [`Progress::at`] reads it ([`FakeSessions::clock`]).
    pub fn clock(&self) -> Monotonic {
        self.sessions.clock()
    }

    /// Sets the player's clock to `now`, as a test's own clock reads, without moving the
    /// player ([`FakeSessions::set_clock`]).
    pub fn set_clock(&mut self, now: Monotonic) {
        self.sessions.set_clock(now);
    }

    /// Sets the current file's counters, as a test wants them shown.
    pub fn set_counters(&mut self, set: impl FnOnce(&mut Counters)) {
        self.sessions.set_counters(set);
    }

    /// Sets the current file's A/V offset.
    pub fn set_av_offset(&mut self, micros: i64) {
        self.sessions.set_av_offset(micros);
    }

    /// The player has opened the current file: the events the core sends (what the file is
    /// and how it plays, it plays, then what was asked meanwhile).
    pub fn started(&mut self) -> Vec<CoreEvent> {
        self.play(|s| s.started())
    }

    /// The current file played to its end.
    pub fn finished(&mut self) -> Vec<CoreEvent> {
        self.play(|s| s.finished())
    }

    /// Opening or playing the current file failed.
    pub fn failed(&mut self, failure: Failure) -> Vec<CoreEvent> {
        self.play(|s| s.failed(failure))
    }

    /// Something failed and the current file goes on without it.
    pub fn fallback(&mut self, fallback: Fallback, errno: Option<i32>) -> Vec<CoreEvent> {
        playback(self.sessions.fallback(fallback, errno))
    }

    /// The TV goes to standby: the core says so, and its policy (its default) stops the
    /// current file, its session ending `TvStandby`.
    pub fn tv_standby(&mut self) -> Vec<CoreEvent> {
        let mut out = vec![CoreEvent::Tv(TvEvent::Standby)];
        out.extend(self.play(|s| s.tv_standby()));
        out
    }

    /// The TV changed and no longer takes the playing file's mode: the core stops the file
    /// and its session ends so. Nothing when no file is current.
    pub fn mode_gone(&mut self) -> Vec<CoreEvent> {
        self.play(|s| s.mode_gone())
    }

    /// What the fake player did, as the core tells it: its sessions' events, then what the
    /// library recorded of the item playing ([`FakeLibrary::played`]).
    fn play(&mut self, f: impl FnOnce(&mut FakeSessions) -> Vec<PlaybackEvent>) -> Vec<CoreEvent> {
        let before = self.sessions.progress().map(|p| p.position);
        let events = f(&mut self.sessions);
        let after = self.sessions.progress().map(|p| p.position);
        let recorded = self.library.played(&events, before, after);
        let mut out = Vec::new();
        for e in events {
            // an episode's marks, right after its `Media`
            let marks = self.library.marks(&e);
            out.push(e.into());
            out.extend(marks);
        }
        out.extend(self.subtitles.follow(self.sessions.current()));
        out.extend(recorded);
        out
    }

    /// The search for subtitles online, as the core has it now.
    pub fn subtitles(&self) -> &FakeSubtitles {
        &self.subtitles
    }

    /// The search, for a test to move it on ([`FakeSubtitles::step`]), end it with nothing
    /// ([`FakeSubtitles::fail`]) or have the key or the account refused.
    pub fn subtitles_mut(&mut self) -> &mut FakeSubtitles {
        &mut self.subtitles
    }

    /// The search that runs found one: its track in the session, on the screen, then its end.
    /// Nothing when none runs.
    pub fn subtitles_found(
        &mut self,
        matched: Match,
        timing: Timing,
        left_today: Option<u32>,
    ) -> Vec<CoreEvent> {
        self.subtitles
            .found(matched, timing, left_today, &mut self.sessions)
    }

    /// The fake library, as the core has it now.
    pub fn library(&self) -> &FakeLibrary {
        &self.library
    }

    /// The fake library, for a test to set what it answers
    /// ([`FakeLibrary::set_arr_state`], [`FakeLibrary::arr_news`]).
    pub fn library_mut(&mut self) -> &mut FakeLibrary {
        &mut self.library
    }

    /// The backups, for a test to change what they hold and how a restore goes.
    pub fn backups_mut(&mut self) -> &mut FakeBackups {
        &mut self.backups
    }

    /// The media sources, as the core has them now.
    pub fn sources(&self) -> &FakeSources {
        &self.sources
    }

    /// The media sources, for a test to move their states ([`FakeSources::set_state`]) or
    /// make their writes fail ([`FakeSources::fail_writes`]).
    pub fn sources_mut(&mut self) -> &mut FakeSources {
        &mut self.sources
    }

    /// Every request taken, oldest first.
    pub fn requests(&self) -> &[Request] {
        &self.requests
    }

    /// The requests taken since the last call, oldest first.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// The folders being listed (timed-out ones too), oldest first.
    pub fn waiting(&self) -> Vec<PathBuf> {
        self.waiting.iter().map(|f| f.dir.clone()).collect()
    }

    /// The answers given at once, without a listing (`StillWaiting`), oldest first.
    pub fn take_ready(&mut self) -> Vec<CoreEvent> {
        std::mem::take(&mut self.ready)
    }

    /// Answers the folder asked for last: these entries in it (names, folders or videos), in
    /// this order, at most [`MAX_ENTRIES`](crate::browse::MAX_ENTRIES). The events the core
    /// sends, one for each id waiting on the folder; none when no folder waits.
    pub fn answer<N: AsRef<OsStr>>(&mut self, entries: &[(N, EntryKind)]) -> Vec<CoreEvent> {
        let Some(folder) = self.waiting.pop() else {
            return Vec::new();
        };
        let listing: Listing = entries
            .iter()
            .map(|(name, kind)| Entry::new(&folder.dir, name.as_ref(), *kind))
            .collect();
        answers(&folder, Ok(listing))
    }

    /// Answers the folder asked for last with a failure, for each id waiting on it; none when
    /// no folder waits.
    pub fn fail(&mut self, error: ListError) -> Vec<CoreEvent> {
        let Some(folder) = self.waiting.pop() else {
            return Vec::new();
        };
        answers(&folder, Err(error))
    }

    /// The deadline passes for the folder asked for last that hasn't timed out:
    /// `TimedOut { after }` for each id waiting on it. It stays waiting for its late result
    /// ([`FakeCore::answer`], [`FakeCore::fail`]), which goes to the same ids.
    pub fn time_out(&mut self, after: Duration) -> Vec<CoreEvent> {
        let Some(folder) = self.waiting.iter_mut().rev().find(|f| !f.timed_out) else {
            return Vec::new();
        };
        folder.timed_out = true;
        let error = ListError {
            place: place_of(&folder.dir),
            kind: ListErrorKind::TimedOut { after },
        };
        answers(folder, Err(error))
    }
}

fn playback(events: Vec<PlaybackEvent>) -> Vec<CoreEvent> {
    events.into_iter().map(CoreEvent::from).collect()
}

/// What a folder is to the core, on the box ([`Place`]).
fn place_of(dir: &Path) -> Place {
    Place::of(dir, Path::new(SHARES))
}

fn answers(folder: &Folder, listing: Result<Listing, ListError>) -> Vec<CoreEvent> {
    folder
        .ids
        .iter()
        .map(|&id| listed(id, folder.dir.clone(), listing.clone()))
        .collect()
}

fn listed(id: ListId, dir: PathBuf, listing: Result<Listing, ListError>) -> CoreEvent {
    CoreEvent::Browse(BrowseEvent::Listed { id, dir, listing })
}

/// The folder a listing event is about (for a test's checks).
pub fn listed_dir(event: &CoreEvent) -> Option<&Path> {
    match event {
        CoreEvent::Browse(BrowseEvent::Listed { dir, .. }) => Some(dir),
        CoreEvent::Input(_)
        | CoreEvent::Tv(_)
        | CoreEvent::Settings(_)
        | CoreEvent::Playback(_)
        | CoreEvent::Power(_)
        | CoreEvent::Library(_)
        | CoreEvent::Sources(_)
        | CoreEvent::Setup(_)
        | CoreEvent::Backup(_)
        | CoreEvent::Subtitles(_) => None,
    }
}

/// The id a listing event answers (for a test's checks).
pub fn listed_id(event: &CoreEvent) -> Option<ListId> {
    match event {
        CoreEvent::Browse(BrowseEvent::Listed { id, .. }) => Some(*id),
        CoreEvent::Input(_)
        | CoreEvent::Tv(_)
        | CoreEvent::Settings(_)
        | CoreEvent::Playback(_)
        | CoreEvent::Power(_)
        | CoreEvent::Library(_)
        | CoreEvent::Sources(_)
        | CoreEvent::Setup(_)
        | CoreEvent::Backup(_)
        | CoreEvent::Subtitles(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::MAX_ENTRIES;
    use crate::playback::{ChapterStep, End, FailureKind, PlaybackRequest, Refusal};

    fn list(id: u64, dir: &str) -> Request {
        BrowseRequest::List {
            id: ListId(id),
            dir: PathBuf::from(dir),
        }
        .into()
    }

    /// Each answer's id and what it says (entries' names, or the failure).
    fn said(events: &[CoreEvent]) -> Vec<(u64, Result<Vec<String>, ListErrorKind>)> {
        events
            .iter()
            .map(|e| match e {
                CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => (
                    id.0,
                    listing
                        .as_ref()
                        .map(|l| l.entries().iter().map(|e| e.name.clone()).collect())
                        .map_err(|e| e.kind),
                ),
                CoreEvent::Input(_)
                | CoreEvent::Tv(_)
                | CoreEvent::Settings(_)
                | CoreEvent::Playback(_)
                | CoreEvent::Power(_)
                | CoreEvent::Library(_)
                | CoreEvent::Sources(_)
                | CoreEvent::Setup(_)
                | CoreEvent::Backup(_)
                | CoreEvent::Subtitles(_) => panic!("not a listing: {e:?}"),
            })
            .collect()
    }

    #[test]
    fn requests_are_kept_and_listings_wait_for_an_answer() {
        let mut core = FakeCore::new();
        assert!(core.answer::<&str>(&[]).is_empty(), "nothing asked");
        core.send(list(1, "/storage/videos"));
        let chapter = PlaybackRequest::Chapter {
            session: SessionId(1),
            step: ChapterStep::Next,
        };
        core.send(chapter.clone().into());
        core.send(list(2, "/storage/videos/Films"));
        assert_eq!(
            core.waiting(),
            [
                PathBuf::from("/storage/videos"),
                PathBuf::from("/storage/videos/Films")
            ]
        );
        assert_eq!(core.requests().len(), 3);
        // the last asked is answered first, entries made in it, under its id
        let answer = core.answer(&[("Film.mkv", EntryKind::Video)]);
        let [answer] = answer.as_slice() else {
            panic!("one answer: {answer:?}")
        };
        assert_eq!(listed_dir(answer), Some(Path::new("/storage/videos/Films")));
        assert_eq!(listed_id(answer), Some(ListId(2)));
        let CoreEvent::Browse(BrowseEvent::Listed {
            listing: Ok(listing),
            ..
        }) = answer
        else {
            panic!("a listing: {answer:?}")
        };
        assert_eq!(
            listing.entries(),
            [Entry {
                name: "Film.mkv".into(),
                path: PathBuf::from("/storage/videos/Films/Film.mkv"),
                kind: EntryKind::Video,
            }]
        );
        let error = ListError {
            place: Place::Local,
            kind: ListErrorKind::NotFound,
        };
        assert_eq!(
            core.fail(error),
            [CoreEvent::Browse(BrowseEvent::Listed {
                id: ListId(1),
                dir: PathBuf::from("/storage/videos"),
                listing: Err(error)
            })]
        );
        assert!(core.waiting().is_empty());
        // the chapter step named no session that was opened
        assert_eq!(
            core.take_ready(),
            [CoreEvent::Playback(PlaybackEvent::Refused {
                request: chapter,
                refusal: Refusal::NotCurrent
            })]
        );
        assert_eq!(core.take_requests().len(), 3);
        assert!(core.requests().is_empty());
    }

    /// The core's contract (`browse`'s comment): what each id gets.
    #[test]
    fn answers_go_by_id_as_the_core_gives_them() {
        let mut core = FakeCore::new();
        let films = "/storage/network/films";
        // asked twice while on its way: one listing, both ids answered with it
        core.send(list(1, films));
        core.send(list(2, films));
        assert_eq!(core.waiting().len(), 1);
        let both = core.answer(&[("a.mkv", EntryKind::Video)]);
        let a = || Ok(vec!["a.mkv".to_string()]);
        assert_eq!(said(&both), [(1, a()), (2, a())]);
        // past the deadline: TimedOut to each, then the late result to the same ids
        core.send(list(3, films));
        core.send(list(4, films));
        let after = Duration::from_secs(10);
        let timed_out = core.time_out(after);
        let late = Err(ListErrorKind::TimedOut { after });
        assert_eq!(said(&timed_out), [(3, late.clone()), (4, late)]);
        assert_eq!(
            timed_out.first().and_then(|e| match e {
                CoreEvent::Browse(BrowseEvent::Listed {
                    listing: Err(e), ..
                }) => Some(e.place),
                _ => None,
            }),
            Some(Place::Share)
        );
        // asked again meanwhile: StillWaiting at once, final, and no part of the late result
        core.send(list(5, films));
        assert_eq!(
            said(&core.take_ready()),
            [(5, Err(ListErrorKind::StillWaiting))]
        );
        assert_eq!(
            said(&core.answer(&[("a.mkv", EntryKind::Video)])),
            [(3, a()), (4, a())]
        );
        // nothing more comes for any of them
        assert!(core.waiting().is_empty());
        assert!(core.time_out(after).is_empty());
        assert!(core.take_ready().is_empty());
    }

    #[test]
    fn an_answer_is_cut_at_the_cap_as_the_core_cuts_it() {
        let mut core = FakeCore::new();
        core.send(list(1, "/storage/network/films"));
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("{i}.mkv")).collect();
        let entries: Vec<(&str, EntryKind)> = names
            .iter()
            .map(|n| (n.as_str(), EntryKind::Video))
            .collect();
        let answer = core.answer(&entries);
        let [
            CoreEvent::Browse(BrowseEvent::Listed {
                listing: Ok(listing),
                ..
            }),
        ] = answer.as_slice()
        else {
            panic!("a listing")
        };
        assert_eq!(listing.len(), MAX_ENTRIES);
        assert!(listing.truncated());
    }

    #[test]
    fn the_places_on_the_box() {
        let roots = FakeCore::roots();
        let kinds: Vec<RootKind> = roots.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [RootKind::Shares, RootKind::Videos, RootKind::Usb]);
        let places = [
            "/storage/network",
            "/storage/network/films",
            "/storage/network/films/Old",
            "/storage/videos",
            "/var/media/stick",
        ]
        .map(|d| place_of(Path::new(d)));
        assert_eq!(
            places,
            [
                Place::Shares,
                Place::Share,
                Place::InShare,
                Place::Local,
                Place::Local
            ]
        );
    }

    /// A settings request is kept and answered at once, under its id; a TV connecting is the
    /// core's own change.
    #[test]
    fn settings_requests_are_answered_at_once() {
        use crate::settings::{AutoGroup, SettingsEvent, SettingsId, SettingsRequest, Value};
        let mut core = FakeCore::new();
        assert!(core.settings().auto(AutoGroup::Audio));
        let tv = FakeTv {
            sink: "Example TV".into(),
            modes: Vec::new(),
            preferred: None,
            pq: false,
            hlg: false,
            formats: vec!["ac3".into()],
            channels: 2,
        };
        let connected = core.connect(tv);
        assert!(matches!(
            connected.as_slice(),
            [CoreEvent::Settings(SettingsEvent::Changed { by: None, .. })]
        ));
        let id = SettingsId(9);
        core.send(
            SettingsRequest::Auto {
                id,
                group: AutoGroup::Audio,
                on: false,
            }
            .into(),
        );
        core.send(
            SettingsRequest::Set {
                id: SettingsId(10),
                key: "audio.ac3".into(),
                value: Value::Switch(true),
            }
            .into(),
        );
        let answers = core.take_ready();
        assert!(
            matches!(
                answers.as_slice(),
                [
                    CoreEvent::Settings(SettingsEvent::Changed {
                        by: Some(SettingsId(9)),
                        ..
                    }),
                    CoreEvent::Settings(SettingsEvent::Unchanged { id: SettingsId(10) })
                ]
            ),
            "{answers:?}"
        );
        assert_eq!(core.requests().len(), 2);
        assert!(!core.settings().auto(AutoGroup::Audio));
        assert_eq!(core.disconnect().len(), 1);
        assert_eq!(core.ui_mode_applied(UiModeOutcome::Auto).len(), 1);
    }

    /// A UI test drives a session: its requests answered at once as the core answers them,
    /// the player's doing told by the test, the core's policies applied.
    #[test]
    fn a_session_is_played_as_the_core_plays_it() {
        let mut core = FakeCore::new();
        let session = SessionId(1);
        core.send(
            PlaybackRequest::Open {
                session,
                path: PathBuf::from("/storage/videos/a.mkv"),
            }
            .into(),
        );
        core.send(PlaybackRequest::Play { session }.into());
        assert_eq!(
            core.take_ready(),
            [CoreEvent::Playback(PlaybackEvent::Opening { session })]
        );
        assert_eq!(core.session(), Some(session));
        let started = core.started();
        // what the file is and how it plays, then the session's moves
        assert_eq!(started.len(), 7);
        assert_eq!(
            started[5..],
            [
                CoreEvent::Playback(PlaybackEvent::Started { session }),
                CoreEvent::Playback(PlaybackEvent::Resumed { session })
            ]
        );
        assert_eq!(core.fallback(Fallback::Silent, None).len(), 1);
        assert_eq!(
            core.mode_gone(),
            [CoreEvent::Playback(PlaybackEvent::Ended {
                session,
                end: End::ModeGone
            })]
        );
        assert!(core.mode_gone().is_empty(), "nothing plays");
        assert!(core.finished().is_empty());
        // the TV's standby: told, and the current file stopped; with none, told only
        let standby = SessionId(3);
        core.send(
            PlaybackRequest::Open {
                session: standby,
                path: PathBuf::from("/storage/videos/c.mkv"),
            }
            .into(),
        );
        core.take_ready();
        core.started();
        assert_eq!(
            core.tv_standby(),
            [
                CoreEvent::Tv(TvEvent::Standby),
                CoreEvent::Playback(PlaybackEvent::Ended {
                    session: standby,
                    end: End::TvStandby
                })
            ]
        );
        assert_eq!(core.tv_standby(), [CoreEvent::Tv(TvEvent::Standby)]);
        let other = SessionId(2);
        core.send(
            PlaybackRequest::Open {
                session: other,
                path: PathBuf::from("/storage/videos/b.mkv"),
            }
            .into(),
        );
        core.take_ready();
        let failure = Failure {
            kind: FailureKind::NotFound,
            errno: Some(2),
        };
        assert_eq!(
            core.failed(failure),
            [CoreEvent::Playback(PlaybackEvent::Ended {
                session: other,
                end: End::Failed(failure)
            })]
        );
        assert_eq!(core.session(), None);
    }

    /// A power request: the file stopped first, then the answer; one accepted, the rest
    /// `Busy`; a refusal lets files open again.
    #[test]
    fn a_power_request_stops_the_file_then_is_answered() {
        let mut core = FakeCore::new();
        let open = |core: &mut FakeCore, session| {
            core.send(
                PlaybackRequest::Open {
                    session,
                    path: PathBuf::from("/storage/videos/a.mkv"),
                }
                .into(),
            );
            core.take_ready()
        };
        let s = SessionId(1);
        open(&mut core, s);
        let refusal = PowerRefusal::Failed { status: Some(1) };
        core.refuse_power(Some(refusal));
        let request = PowerRequest::ShutDown;
        core.send(request.into());
        assert_eq!(
            core.take_ready(),
            [
                CoreEvent::Playback(PlaybackEvent::Ended {
                    session: s,
                    end: End::Stopped
                }),
                CoreEvent::Power(PowerEvent::Refused { request, refusal })
            ]
        );
        assert_eq!(core.power(), None);
        // refused: files open again
        let t = SessionId(2);
        assert_eq!(
            open(&mut core, t),
            [CoreEvent::Playback(PlaybackEvent::Opening { session: t })]
        );
        core.refuse_power(None);
        let request = PowerRequest::Reboot;
        core.send(request.into());
        assert_eq!(
            core.take_ready(),
            [
                CoreEvent::Playback(PlaybackEvent::Ended {
                    session: t,
                    end: End::Stopped
                }),
                CoreEvent::Power(PowerEvent::Accepted { request })
            ]
        );
        assert_eq!(core.power(), Some(request));
        // accepted: no file opens, and another request is Busy
        let u = SessionId(3);
        let refused = open(&mut core, u);
        assert!(
            matches!(
                refused.as_slice(),
                [CoreEvent::Playback(PlaybackEvent::Refused {
                    refusal: Refusal::NoPlayer,
                    ..
                })]
            ),
            "{refused:?}"
        );
        core.send(PowerRequest::ShutDown.into());
        assert_eq!(
            core.take_ready(),
            [CoreEvent::Power(PowerEvent::Refused {
                request: PowerRequest::ShutDown,
                refusal: PowerRefusal::Busy
            })]
        );
        assert_eq!(
            core.requests()
                .iter()
                .filter(|r| matches!(r, Request::Power(_)))
                .count(),
            3
        );
    }
}

#[cfg(test)]
mod setup_tests {
    use super::*;
    use crate::settings::{SettingsEvent, Value};
    use crate::setup::{Section, SectionResult, SetupId};

    fn done(core: &FakeCore) -> Option<Value> {
        core.settings().get(SETUP_DONE).map(|s| s.value.clone())
    }

    #[test]
    fn setup_done_is_a_setting_finish_switches_on() {
        let mut core = FakeCore::new();
        assert_eq!(done(&core), Some(Value::Switch(false)));
        assert!(
            !core
                .settings()
                .pages()
                .settings
                .iter()
                .any(|s| s.key.as_str() == SETUP_DONE)
        );
        core.send(SetupRequest::Finish { id: SetupId(1) }.into());
        let ready = core.take_ready();
        assert!(matches!(
            ready.as_slice(),
            [
                CoreEvent::Settings(SettingsEvent::Changed { by: None, .. }),
                CoreEvent::Setup(SetupEvent::Done {
                    id: SetupId(1),
                    done: true
                })
            ]
        ));
        assert_eq!(done(&core), Some(Value::Switch(true)));
    }

    #[test]
    fn a_session_s_sections_come_as_a_test_says() {
        let mut core = FakeCore::new();
        core.send(SetupRequest::Start { id: SetupId(1) }.into());
        assert!(matches!(
            core.take_ready().as_slice(),
            [CoreEvent::Setup(SetupEvent::Started { .. })]
        ));
        assert_eq!(
            core.phone_saved(Section::Radarr, SectionResult::SavedUnchecked)
                .len(),
            1
        );
        assert_eq!(core.setup_wrong_codes().len(), 1);
        assert!(!core.setup().open());
    }
}
