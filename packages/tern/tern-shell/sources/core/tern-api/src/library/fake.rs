// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library, for a UI's tests (`crate::fake::FakeCore` carries one): a small made-up
//! library of films, a show's episodes and a file not recognised, answered by the core's rules
//! (`crate::library`'s comment): rows and lists at once, by kind and order; `Play` opens the
//! item's file as a session of the fake player at its resume point less
//! [`RESUME_BACK`](super::RESUME_BACK) (a seek after the open, as the core does); the marks
//! answered with the item and the rows they change; a scan answered at once with its counts.
//! As the fake player plays an item's file (through the library or by its path), its position
//! is recorded at a pause, every [`SAVE_EVERY`](super::SAVE_EVERY), and at its end, by
//! [`Recording::at`]; a resume point recorded takes the watched mark away.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{
    Item, ItemId, Kind, LibraryError, LibraryEvent, LibraryRequest, List, MAX_ITEMS, MAX_ROW,
    NotYet, PlaceId, PlaceInfo, PlaceSetting, Recording, Row, SAVE_EVERY, ScanCounts, Sort, Title,
    UserState, start_at,
};
use crate::CoreEvent;
use crate::playback::fake::FakeSessions;
use crate::playback::{End, PlaybackEvent, PlaybackRequest, SessionId};

/// An item of the fake library, and what the core keeps beside it.
#[derive(Clone, Debug)]
struct Entry {
    item: Item,
    kind: Kind,
    path: PathBuf,
    /// The order the scans found them in (higher: later).
    added: u64,
    /// The order they were last played in (higher: later); 0 never.
    played: u64,
}

/// The item a session plays, and what was seen of it.
#[derive(Clone, Copy, Debug)]
struct Playing {
    session: SessionId,
    item: ItemId,
    /// The seek to the resume point hasn't landed yet: nothing is recorded until it has.
    seeking: bool,
    started: bool,
    duration: Option<Duration>,
    last_saved: Duration,
    /// Recorded once already in this session.
    saved: bool,
    watched: bool,
}

/// The fake library: see the module's comment.
#[derive(Clone, Debug)]
pub struct FakeLibrary {
    entries: Vec<Entry>,
    plays: u64,
    playing: Option<Playing>,
    scans: u32,
    places: Vec<PlaceInfo>,
}

impl Default for FakeLibrary {
    fn default() -> FakeLibrary {
        FakeLibrary::new()
    }
}

/// The fake's places.
pub const FILMS_PLACE: &str = "/storage/network/films";
pub const SHOWS_PLACE: &str = "/storage/network/shows";

fn film(title: &str, year: u16) -> (Title, Option<u16>) {
    (
        Title::Film {
            title: title.to_string(),
            edition: None,
            part: None,
        },
        Some(year),
    )
}

fn episode(e: u16) -> (Title, Option<u16>) {
    (
        Title::Episode {
            show: "Harbour Lights".to_string(),
            season: Some(1),
            episodes: vec![e],
            hint: None,
            aired: None,
        },
        Some(2015),
    )
}

/// A made-up file: its path below the places' folder, its title and year, its kind, its
/// resume point, whether it was watched, and when it was last played (0: never).
type Made = (
    &'static str,
    (Title, Option<u16>),
    Kind,
    Option<Duration>,
    bool,
    u64,
);

impl FakeLibrary {
    /// The made-up library: four films (one in progress, one watched), a show's three
    /// episodes (one watched, one in progress), a file not recognised.
    pub fn new() -> FakeLibrary {
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        let rows: [Made; 8] = [
            (
                "films/Ten Lanterns (1999).mkv",
                film("Ten Lanterns", 1999),
                Kind::Films,
                min(40),
                false,
                3,
            ),
            (
                "films/Quiet Meadow (2004).mkv",
                film("Quiet Meadow", 2004),
                Kind::Films,
                None,
                true,
                1,
            ),
            (
                "films/Paper Boat (2009).mkv",
                film("Paper Boat", 2009),
                Kind::Films,
                None,
                false,
                0,
            ),
            (
                "films/Orbit Station 2049 (2019).mkv",
                film("Orbit Station 2049", 2019),
                Kind::Films,
                min(10),
                false,
                5,
            ),
            (
                "shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
                episode(1),
                Kind::Shows,
                None,
                true,
                2,
            ),
            (
                "shows/Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
                episode(2),
                Kind::Shows,
                min(12),
                false,
                4,
            ),
            (
                "shows/Harbour Lights/Season 1/Harbour Lights S01E03.mkv",
                episode(3),
                Kind::Shows,
                None,
                false,
                0,
            ),
            (
                "films/[Grp] [1080p].mkv",
                (
                    Title::Unknown {
                        name: "[Grp] [1080p]".to_string(),
                    },
                    None,
                ),
                Kind::Films,
                None,
                false,
                0,
            ),
        ];
        let entries = rows
            .into_iter()
            .enumerate()
            .map(
                |(i, (rel, (title, year), kind, resume, watched, played))| Entry {
                    item: Item {
                        id: ItemId(i as u64 + 1),
                        title,
                        year,
                        state: UserState {
                            resume,
                            duration: (resume.is_some() || watched)
                                .then_some(crate::playback::fake::DEFAULT_DURATION),
                            watched,
                        },
                        artwork: None,
                    },
                    kind,
                    path: Path::new("/storage/network").join(rel),
                    added: i as u64 + 1,
                    played,
                },
            )
            .collect();
        let place = |id: u64, root: &str, holds: Kind, files: u64| PlaceInfo {
            id: PlaceId(id),
            root: PathBuf::from(root),
            setting: PlaceSetting::Auto,
            holds: Some(holds),
            files,
        };
        FakeLibrary {
            entries,
            plays: 5,
            playing: None,
            scans: 0,
            places: vec![
                place(1, FILMS_PLACE, Kind::Films, 5),
                place(2, SHOWS_PLACE, Kind::Shows, 3),
            ],
        }
    }

    /// Every item, in the order they were found.
    pub fn items(&self) -> Vec<Item> {
        self.entries.iter().map(|e| e.item.clone()).collect()
    }

    /// The item `id`, as the library has it now.
    pub fn item(&self, id: ItemId) -> Option<Item> {
        self.entry(id).map(|e| e.item.clone())
    }

    /// The file an item plays (what the fake player is given).
    pub fn path(&self, id: ItemId) -> Option<PathBuf> {
        self.entry(id).map(|e| e.path.clone())
    }

    /// Scans answered so far.
    pub fn scans(&self) -> u32 {
        self.scans
    }

    fn entry(&self, id: ItemId) -> Option<&Entry> {
        self.entries.iter().find(|e| e.item.id == id)
    }

    fn entry_mut(&mut self, id: ItemId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.item.id == id)
    }

    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.kind == kind)
    }

    fn row(&self, row: Row, kind: Kind, limit: u16) -> Result<Vec<Item>, LibraryError> {
        let limit = usize::from(limit.min(MAX_ROW));
        let mut picked: Vec<&Entry> = match row {
            Row::Resume => self
                .of_kind(kind)
                .filter(|e| e.item.state.resume.is_some() && !e.item.state.watched)
                .collect(),
            Row::RecentlyAdded => self.of_kind(kind).collect(),
            Row::TopOfYear => return Err(LibraryError::NotYet(NotYet::Ratings)),
            Row::Continue => return Err(LibraryError::NotYet(NotYet::Episodes)),
        };
        match row {
            Row::Resume => picked.sort_by_key(|a| std::cmp::Reverse(a.played)),
            Row::RecentlyAdded | Row::TopOfYear | Row::Continue => {
                picked.sort_by_key(|a| std::cmp::Reverse(a.added))
            }
        }
        Ok(picked
            .into_iter()
            .take(limit)
            .map(|e| e.item.clone())
            .collect())
    }

    fn list(&self, kind: Kind, sort: Sort) -> Result<List, LibraryError> {
        let mut picked: Vec<&Entry> = self.of_kind(kind).collect();
        let title = |e: &Entry| match &e.item.title {
            Title::Film { title, .. } => title.to_lowercase(),
            Title::Episode { show, .. } => show.to_lowercase(),
            Title::Unknown { name } => name.to_lowercase(),
        };
        let number = |e: &Entry| match &e.item.title {
            Title::Episode {
                season, episodes, ..
            } => (*season, episodes.first().copied()),
            Title::Film { .. } | Title::Unknown { .. } => (None, None),
        };
        match sort {
            Sort::Title => picked.sort_by(|a, b| {
                (title(a), a.item.year, number(a)).cmp(&(title(b), b.item.year, number(b)))
            }),
            Sort::Year => picked.sort_by(|a, b| {
                (
                    a.item.year.is_none(),
                    std::cmp::Reverse(a.item.year),
                    title(a),
                    number(a),
                )
                    .cmp(&(
                        b.item.year.is_none(),
                        std::cmp::Reverse(b.item.year),
                        title(b),
                        number(b),
                    ))
            }),
            Sort::DateAdded => picked.sort_by_key(|a| std::cmp::Reverse(a.added)),
            Sort::Rating => return Err(LibraryError::NotYet(NotYet::Ratings)),
            Sort::Runtime => return Err(LibraryError::NotYet(NotYet::Details)),
        }
        Ok(List {
            truncated: picked.len() > MAX_ITEMS,
            items: picked
                .into_iter()
                .take(MAX_ITEMS)
                .map(|e| e.item.clone())
                .collect(),
        })
    }

    /// A UI's request, answered as the core answers it; a `Play` gives `sessions` its open.
    pub fn request(&mut self, r: &LibraryRequest, sessions: &mut FakeSessions) -> Vec<CoreEvent> {
        let refused = |refusal| {
            vec![
                LibraryEvent::Refused {
                    request: r.clone(),
                    refusal,
                }
                .into(),
            ]
        };
        match r {
            LibraryRequest::Row {
                id,
                row,
                kind,
                limit,
            } => vec![
                LibraryEvent::Row {
                    id: *id,
                    row: *row,
                    kind: *kind,
                    items: self.row(*row, *kind, *limit),
                }
                .into(),
            ],
            LibraryRequest::All { id, kind, sort } => vec![
                LibraryEvent::All {
                    id: *id,
                    kind: *kind,
                    sort: *sort,
                    list: self.list(*kind, *sort),
                }
                .into(),
            ],
            LibraryRequest::Play { session, item } => {
                let Some(e) = self.entry(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                let (path, resume) = (e.path.clone(), e.item.state.resume);
                let open = PlaybackRequest::Open {
                    session: *session,
                    path,
                };
                let before = sessions.progress().map(|p| p.position);
                let mut out = sessions.request(&open);
                if let [PlaybackEvent::Refused { refusal, .. }] = out.as_slice() {
                    return refused(LibraryError::Playback(*refusal));
                }
                // the file it replaces recorded where it was, before the new one is followed
                let recorded = self.played(&out, before, None);
                let start = resume.map(start_at).filter(|s| !s.is_zero());
                if let Some(start) = start {
                    let millis = i64::try_from(start.as_millis()).unwrap_or(i64::MAX);
                    out.extend(sessions.request(&PlaybackRequest::SeekBy {
                        session: *session,
                        millis,
                    }));
                }
                self.begin(*session, *item, start.is_some());
                let mut out: Vec<CoreEvent> = out.into_iter().map(CoreEvent::from).collect();
                out.extend(recorded);
                out
            }
            LibraryRequest::SetWatched { item, watched } => {
                let Some(e) = self.entry_mut(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                e.item.state.watched = *watched;
                if *watched {
                    e.item.state.resume = None;
                }
                let kind = e.kind;
                vec![
                    LibraryEvent::Item {
                        item: e.item.clone(),
                    }
                    .into(),
                    LibraryEvent::RowChanged {
                        row: Row::Resume,
                        kind,
                    }
                    .into(),
                ]
            }
            LibraryRequest::ClearResume { item } => {
                let Some(e) = self.entry_mut(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                e.item.state.resume = None;
                let kind = e.kind;
                vec![
                    LibraryEvent::Item {
                        item: e.item.clone(),
                    }
                    .into(),
                    LibraryEvent::RowChanged {
                        row: Row::Resume,
                        kind,
                    }
                    .into(),
                ]
            }
            LibraryRequest::Scan => {
                self.scans += 1;
                let files = self.entries.len() as u64;
                let counts = ScanCounts {
                    places: 2,
                    places_done: 0,
                    ..ScanCounts::default()
                };
                let done = ScanCounts {
                    places: 2,
                    places_done: 2,
                    folders: 6,
                    files,
                    ..ScanCounts::default()
                };
                vec![
                    LibraryEvent::Scanning { counts }.into(),
                    LibraryEvent::Scanned { counts: done }.into(),
                ]
            }
            LibraryRequest::Places { id } => vec![
                LibraryEvent::Places {
                    id: *id,
                    places: Ok(self.places.clone()),
                }
                .into(),
            ],
            LibraryRequest::SetPlace { place, setting } => {
                let Some(p) = self.places.iter_mut().find(|p| p.id == *place) else {
                    return refused(LibraryError::NoSuchItem);
                };
                p.setting = *setting;
                vec![LibraryEvent::Place { place: p.clone() }.into()]
            }
        }
    }

    /// A file opened by its path (from the browser): recorded too if it is an item's.
    pub fn opened(&mut self, session: SessionId, path: &Path) {
        match self.entries.iter().find(|e| e.path == path) {
            Some(e) => {
                let item = e.item.id;
                self.begin(session, item, false);
            }
            None => self.playing = None,
        }
    }

    fn begin(&mut self, session: SessionId, item: ItemId, seeking: bool) {
        self.playing = Some(Playing {
            session,
            item,
            seeking,
            started: false,
            duration: None,
            last_saved: Duration::ZERO,
            saved: false,
            watched: false,
        });
    }

    /// What the fake player said of its sessions, with its position before (`before`) and
    /// after (`after`) what said it: the item it plays recorded at a pause, every
    /// [`SAVE_EVERY`] of play and at its end. The library's events that follow.
    pub fn played(
        &mut self,
        events: &[PlaybackEvent],
        before: Option<Duration>,
        after: Option<Duration>,
    ) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        for e in events {
            let Some(p) = self.playing.as_mut().filter(|p| p.session == e.session()) else {
                continue;
            };
            match e {
                PlaybackEvent::Media { media, .. } => p.duration = media.duration,
                PlaybackEvent::Started { .. } => p.started = true,
                PlaybackEvent::Seeked { .. } => p.seeking = false,
                PlaybackEvent::Paused { .. } => {
                    if let Some(at) = after {
                        out.extend(self.record(at, None));
                    }
                }
                PlaybackEvent::Ended { end, .. } => {
                    let end = *end;
                    let at = before.unwrap_or_default();
                    out.extend(self.record(at, Some(end)));
                    self.playing = None;
                }
                PlaybackEvent::Opening { .. }
                | PlaybackEvent::Resumed { .. }
                | PlaybackEvent::Seeking { .. }
                | PlaybackEvent::Fallback { .. }
                | PlaybackEvent::Decoding { .. }
                | PlaybackEvent::Output { .. }
                | PlaybackEvent::Audio { .. }
                | PlaybackEvent::Subtitles { .. }
                | PlaybackEvent::Progress { .. }
                | PlaybackEvent::Refused { .. } => {}
            }
        }
        // every SAVE_EVERY of play
        if let (Some(p), Some(at)) = (self.playing, after)
            && p.started
            && !p.seeking
            && at >= p.last_saved + SAVE_EVERY
        {
            out.extend(self.record(at, None));
        }
        out
    }

    /// Records the playing item at `at` (or its end): the item as it is then, and the resume
    /// row when it changed.
    fn record(&mut self, at: Duration, end: Option<End>) -> Vec<CoreEvent> {
        let Some(p) = self.playing else {
            return Vec::new();
        };
        if !p.started || p.seeking || p.watched {
            return Vec::new();
        }
        let Some(recording) = Recording::at(end, at, p.duration) else {
            return Vec::new();
        };
        self.plays += 1;
        let plays = self.plays;
        if let Some(p) = self.playing.as_mut() {
            p.last_saved = at;
            p.saved = true;
            p.watched = recording == Recording::Watched;
        }
        let Some(e) = self.entry_mut(p.item) else {
            return Vec::new();
        };
        let was = e.item.state;
        let first = !p.saved;
        e.played = plays;
        e.item.state.duration = p.duration.or(was.duration);
        match recording {
            // watched again: no longer watched
            Recording::Resume(at) => {
                e.item.state.resume = Some(at);
                e.item.state.watched = false;
            }
            Recording::NoResume => e.item.state.resume = None,
            Recording::Watched => {
                e.item.state.resume = None;
                e.item.state.watched = true;
            }
        }
        let mut out: Vec<CoreEvent> = vec![
            LibraryEvent::Item {
                item: e.item.clone(),
            }
            .into(),
        ];
        // in or out of the row, or to its front
        let in_row = |s: &UserState| s.resume.is_some() && !s.watched;
        if first || in_row(&was) != in_row(&e.item.state) {
            out.push(
                LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind: e.kind,
                }
                .into(),
            );
        }
        out
    }
}

/// The first id no item of the fake library has.
pub fn unknown_item() -> ItemId {
    ItemId(999)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::QueryId;
    use crate::playback::Refusal;

    fn row(lib: &mut FakeLibrary, row: Row, kind: Kind) -> Result<Vec<ItemId>, LibraryError> {
        let mut s = FakeSessions::new();
        let out = lib.request(
            &LibraryRequest::Row {
                id: QueryId(1),
                row,
                kind,
                limit: 50,
            },
            &mut s,
        );
        match out.as_slice() {
            [CoreEvent::Library(LibraryEvent::Row { items, .. })] => items
                .as_ref()
                .map(|i| i.iter().map(|i| i.id).collect())
                .map_err(|e| *e),
            other => panic!("not a row: {other:?}"),
        }
    }

    #[test]
    fn rows_by_kind() {
        let mut lib = FakeLibrary::new();
        assert_eq!(
            row(&mut lib, Row::Resume, Kind::Films),
            Ok(vec![ItemId(4), ItemId(1)])
        );
        assert_eq!(row(&mut lib, Row::Resume, Kind::Shows), Ok(vec![ItemId(6)]));
        assert_eq!(
            row(&mut lib, Row::RecentlyAdded, Kind::Shows),
            Ok(vec![ItemId(7), ItemId(6), ItemId(5)])
        );
        assert_eq!(
            row(&mut lib, Row::TopOfYear, Kind::Films),
            Err(LibraryError::NotYet(NotYet::Ratings))
        );
        assert_eq!(
            row(&mut lib, Row::Continue, Kind::Shows),
            Err(LibraryError::NotYet(NotYet::Episodes))
        );
    }

    #[test]
    fn a_play_of_an_unknown_item_or_a_refused_open_starts_nothing() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::new();
        let play = LibraryRequest::Play {
            session: SessionId(1),
            item: unknown_item(),
        };
        assert_eq!(
            lib.request(&play, &mut s),
            [LibraryEvent::Refused {
                request: play.clone(),
                refusal: LibraryError::NoSuchItem
            }
            .into()]
        );
        let play = LibraryRequest::Play {
            session: SessionId(1),
            item: ItemId(3),
        };
        let out = lib.request(&play, &mut s);
        assert_eq!(
            out,
            [CoreEvent::from(PlaybackEvent::Opening {
                session: SessionId(1)
            })]
        );
        // the same session again: refused as an Open would be
        assert_eq!(
            lib.request(&play, &mut s),
            [LibraryEvent::Refused {
                request: play,
                refusal: LibraryError::Playback(Refusal::InUse)
            }
            .into()]
        );
    }

    fn items(events: &[CoreEvent]) -> Vec<Item> {
        events
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Library(LibraryEvent::Item { item }) => Some(item.clone()),
                _ => None,
            })
            .collect()
    }

    /// The fake core plays an item from its resume point and records it as the core does.
    #[test]
    fn an_item_plays_from_its_resume_point_and_is_recorded() {
        use crate::Request;
        use crate::fake::{FakeCore, OPEN_TIME};
        let mut core = FakeCore::new();
        let session = SessionId(1);
        core.send(Request::Library(LibraryRequest::Play {
            session,
            item: ItemId(1),
        }));
        core.send(PlaybackRequest::Play { session }.into());
        assert_eq!(
            core.take_ready(),
            [CoreEvent::from(PlaybackEvent::Opening { session })]
        );
        let started = core.advance(OPEN_TIME);
        assert!(started.contains(&PlaybackEvent::Seeked { session }.into()));
        // 40 min less 5 s
        let at = |core: &FakeCore| core.progress().map(|p| p.position);
        assert_eq!(at(&core), Some(Duration::from_secs(2395)));
        // 30 s of play: recorded
        let saved = items(&core.advance(Duration::from_secs(31)));
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].state.resume, Some(Duration::from_secs(2426)));
        // a pause: recorded where it stopped
        core.send(PlaybackRequest::Pause { session }.into());
        let paused = items(&core.take_ready());
        assert_eq!(paused[0].state.resume, Some(Duration::from_secs(2426)));
        // to its end: watched, no resume point
        core.send(PlaybackRequest::Play { session }.into());
        core.take_ready();
        let end = core.advance(Duration::from_secs(4 * 3600));
        let last = items(&end);
        assert!(
            last.iter()
                .any(|i| i.state.watched && i.state.resume.is_none())
        );
        assert!(
            end.contains(
                &LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind: Kind::Films
                }
                .into()
            )
        );
        // a file opened by its path is an item too; stopped in its first minute: no point
        let path = core.library().path(ItemId(3)).expect("a file");
        let session = SessionId(2);
        core.send(PlaybackRequest::Open { session, path }.into());
        core.take_ready();
        core.advance(OPEN_TIME);
        core.advance(Duration::from_secs(20));
        core.send(PlaybackRequest::Stop { session }.into());
        let stopped = items(&core.take_ready());
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].state.resume, None);
        assert!(!stopped[0].state.watched);
    }

    /// The core's rules in the fake too: a watched film played again and stopped part of the
    /// way has a resume point and is no longer watched; a file that fails in its first minute
    /// keeps the point it had; a film another item's `Play` replaces is recorded where it was.
    #[test]
    fn a_rewatch_a_failure_and_a_replaced_film_are_recorded_as_the_core_does() {
        use crate::Request;
        use crate::fake::{FakeCore, OPEN_TIME};
        use crate::playback::{Failure, FailureKind};
        let mut core = FakeCore::new();
        let play = |core: &mut FakeCore, session, item| {
            core.send(Request::Library(LibraryRequest::Play { session, item }));
            core.send(PlaybackRequest::Play { session }.into());
            core.take_ready();
            core.advance(OPEN_TIME);
        };
        // Quiet Meadow, watched, played again for 20 minutes and stopped
        let meadow = ItemId(2);
        assert!(core.library().item(meadow).is_some_and(|i| i.state.watched));
        play(&mut core, SessionId(1), meadow);
        let mut told = core.advance(Duration::from_secs(20 * 60));
        core.send(
            PlaybackRequest::Stop {
                session: SessionId(1),
            }
            .into(),
        );
        told.extend(core.take_ready());
        let state = core.library().item(meadow).map(|i| i.state);
        assert!(
            state.is_some_and(|s| !s.watched && s.resume >= Some(Duration::from_secs(1200))),
            "{state:?}"
        );
        assert!(
            told.contains(
                &LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind: Kind::Films
                }
                .into()
            )
        );

        // Ten Lanterns, resumable at 40 min, opened from the browser (from its start) and
        // failing 20 s in: its point stays
        let lanterns = ItemId(1);
        let path = core.library().path(lanterns).expect("a file");
        let session = SessionId(2);
        core.send(PlaybackRequest::Open { session, path }.into());
        core.send(PlaybackRequest::Play { session }.into());
        core.take_ready();
        core.advance(OPEN_TIME);
        core.advance(Duration::from_secs(20));
        core.failed(Failure {
            kind: FailureKind::Unreadable,
            errno: Some(5),
        });
        assert_eq!(
            core.library().item(lanterns).and_then(|i| i.state.resume),
            Some(Duration::from_secs(40 * 60))
        );

        // Orbit Station 2049 played, then Paper Boat's Play replaces it: recorded where it
        // was, not only at its last timed record
        let orbit = ItemId(4);
        play(&mut core, SessionId(3), orbit);
        core.advance(Duration::from_secs(60));
        core.advance(Duration::from_secs(10));
        let at = core.progress().map(|p| p.position).expect("playing");
        core.send(Request::Library(LibraryRequest::Play {
            session: SessionId(4),
            item: ItemId(3),
        }));
        assert_eq!(
            core.library().item(orbit).and_then(|i| i.state.resume),
            Some(at)
        );
    }
}
