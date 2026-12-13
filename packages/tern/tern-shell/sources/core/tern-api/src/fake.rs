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
//! Playback requests are only kept: the player's state isn't in the API until step 9, and
//! until then a UI's tests take the player's state from a fake player of their own (the text
//! UI's `fake::FakePlayer`), which moves in here with it.
//! Settings requests are answered at once ([`FakeCore::take_ready`]) by the core's rules
//! ([`FakeSettings`]): the box's settings, nothing detected until a test connects a TV
//! ([`FakeCore::connect`]).
//!
//! Compiled always, not behind a feature: the text UI's reference screens build on it outside
//! its tests. ADR-0011's tightening step (10) gates it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::browse::{
    BrowseEvent, BrowseRequest, Entry, EntryKind, ListError, ListErrorKind, ListId, Listing, Place,
    Root, RootKind,
};
use crate::display::UiModeOutcome;
use crate::playback::PlaybackRequest;
use crate::settings::Snapshot;
pub use crate::settings::fake::{FakeSettings, FakeTv};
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
    /// ([`FakeCore::take_ready`]). A settings request is answered at once, there too.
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
            Request::Playback(
                PlaybackRequest::Open { .. }
                | PlaybackRequest::Play
                | PlaybackRequest::Pause
                | PlaybackRequest::SeekBy { .. }
                | PlaybackRequest::Chapter(_)
                | PlaybackRequest::Stop
                | PlaybackRequest::CycleSubtitles
                | PlaybackRequest::CycleAudio,
            ) => {}
            Request::Settings(r) => {
                let answer = self.settings.request(r);
                self.ready.push(answer.into());
            }
        }
        self.requests.push(request);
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

/// What a folder is to the core, on the box ([`Place`]).
fn place_of(dir: &Path) -> Place {
    let shares = Path::new(SHARES);
    if dir == shares {
        Place::Shares
    } else if dir.parent() == Some(shares) {
        Place::Share
    } else if dir.starts_with(shares) {
        Place::InShare
    } else {
        Place::Local
    }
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
        CoreEvent::Input(_) | CoreEvent::Tv(_) | CoreEvent::Display(_) | CoreEvent::Settings(_) => {
            None
        }
    }
}

/// The id a listing event answers (for a test's checks).
pub fn listed_id(event: &CoreEvent) -> Option<ListId> {
    match event {
        CoreEvent::Browse(BrowseEvent::Listed { id, .. }) => Some(*id),
        CoreEvent::Input(_) | CoreEvent::Tv(_) | CoreEvent::Display(_) | CoreEvent::Settings(_) => {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::MAX_ENTRIES;
    use crate::playback::ChapterStep;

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
                | CoreEvent::Display(_)
                | CoreEvent::Settings(_) => panic!("not a listing: {e:?}"),
            })
            .collect()
    }

    #[test]
    fn requests_are_kept_and_listings_wait_for_an_answer() {
        let mut core = FakeCore::new();
        assert!(core.answer::<&str>(&[]).is_empty(), "nothing asked");
        core.send(list(1, "/storage/videos"));
        core.send(PlaybackRequest::Chapter(ChapterStep::Next).into());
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
        assert!(core.take_ready().is_empty());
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
}
