// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's worker thread: the store opened, then the UI's library requests and the
//! loop's records carried out in order, each answer and change sent to the loop.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use tern_api::library::{
    Item, ItemId, Kind, LibraryError, LibraryEvent, LibraryRequest, List, MAX_ITEMS, MAX_ROW,
    NotYet, Recording, Row,
};
use tern_library::scan::Source;
use tern_library::store::{FileId, Library};

use super::recorder::Save;
use super::{Job, LibraryNote, WallClock};
use crate::api::library as conv;

/// Sends news to the loop (a `Note` and a wake-up; nothing once the loop is gone).
pub(crate) type Notify = Arc<dyn Fn(LibraryNote) + Send + Sync>;

pub(super) struct Worker {
    pub(super) path: PathBuf,
    /// For the `stat` of a file played between two scans.
    pub(super) source: Box<dyn Source + Send>,
    pub(super) wall: WallClock,
    pub(super) notify: Notify,
}

impl Worker {
    /// Opens the store (saying so to the scanner, which waits for it), then carries out the
    /// jobs until the loop's end of the queue goes and none waits.
    pub(super) fn run(mut self, jobs: Receiver<Job>, ready: Sender<bool>) {
        let mut lib = super::open(&self.path);
        let _ = ready.send(lib.is_some());
        drop(ready);
        if lib.is_some() {
            log!("library: {} open", self.path.display());
        }
        for job in jobs {
            match job {
                Job::Ask(r) => self.ask(lib.as_mut(), r),
                Job::Save(s) => {
                    if let Some(lib) = lib.as_mut() {
                        self.save(lib, s);
                    }
                }
            }
        }
    }

    fn tell(&self, e: LibraryEvent) {
        (self.notify)(LibraryNote::Event(e, Vec::new()));
    }

    /// `e`, about `items` of the store: their files go with it, for the loop.
    fn tell_with(&self, e: LibraryEvent, items: &[tern_library::store::Item]) {
        let files = items
            .iter()
            .map(|i| (conv::item_id(i.file), i.path.clone()))
            .collect();
        (self.notify)(LibraryNote::Event(e, files));
    }

    fn ask(&mut self, lib: Option<&mut Library>, r: LibraryRequest) {
        let Some(lib) = lib else {
            return self.refuse(r, LibraryError::NoLibrary);
        };
        match r {
            LibraryRequest::Row {
                id,
                row,
                kind,
                limit,
            } => {
                let limit = usize::from(limit.min(MAX_ROW));
                let k = conv::kind(kind);
                let found = match row {
                    Row::Resume => lib.resume_row(k, limit),
                    Row::RecentlyAdded => lib.recent_row(k, limit),
                    Row::TopOfYear => {
                        return self.tell(LibraryEvent::Row {
                            id,
                            row,
                            kind,
                            items: Err(LibraryError::NotYet(NotYet::Ratings)),
                        });
                    }
                    Row::Continue => {
                        return self.tell(LibraryEvent::Row {
                            id,
                            row,
                            kind,
                            items: Err(LibraryError::NotYet(NotYet::Episodes)),
                        });
                    }
                };
                match found {
                    Ok(stored) => self.tell_with(
                        LibraryEvent::Row {
                            id,
                            row,
                            kind,
                            items: Ok(stored.iter().map(conv::item).collect()),
                        },
                        &stored,
                    ),
                    Err(e) => self.tell(LibraryEvent::Row {
                        id,
                        row,
                        kind,
                        items: Err(conv::error(&e)),
                    }),
                }
            }
            LibraryRequest::All { id, kind, sort } => {
                let found = match conv::order(sort) {
                    Err(wait) => Err(LibraryError::NotYet(wait)),
                    Ok(order) => lib
                        .list(conv::kind(kind), order, MAX_ITEMS + 1)
                        .map_err(|e| conv::error(&e)),
                };
                match found {
                    Ok(mut stored) => {
                        let truncated = stored.len() > MAX_ITEMS;
                        stored.truncate(MAX_ITEMS);
                        let list = List {
                            truncated,
                            items: stored.iter().map(conv::item).collect(),
                        };
                        self.tell_with(
                            LibraryEvent::All {
                                id,
                                kind,
                                sort,
                                list: Ok(list),
                            },
                            &stored,
                        );
                    }
                    Err(e) => self.tell(LibraryEvent::All {
                        id,
                        kind,
                        sort,
                        list: Err(e),
                    }),
                }
            }
            LibraryRequest::Play { session, item } => {
                let found = resolve(lib, item);
                (self.notify)(LibraryNote::Resolved {
                    session,
                    item,
                    found,
                });
            }
            LibraryRequest::SetWatched { item, watched } => {
                let now = (self.wall)();
                self.mark(
                    lib,
                    LibraryRequest::SetWatched { item, watched },
                    |lib, f| lib.set_watched(f, watched, now),
                );
            }
            LibraryRequest::ClearResume { item } => {
                self.mark(lib, LibraryRequest::ClearResume { item }, |lib, f| {
                    lib.clear_resume(f)
                });
            }
            LibraryRequest::Places { id } => {
                let places = lib
                    .place_summaries()
                    .map(|p| p.into_iter().map(conv::place).collect())
                    .map_err(|e| conv::error(&e));
                self.tell(LibraryEvent::Places { id, places });
            }
            LibraryRequest::SetPlace { place, setting } => {
                let r = LibraryRequest::SetPlace { place, setting };
                let Some(id) = conv::store_place(place) else {
                    return self.refuse(r, LibraryError::NoSuchItem);
                };
                let done = lib
                    .set_place_kind(id, conv::setting(setting))
                    .and_then(|()| lib.place_summaries());
                match done {
                    Ok(all) => match all.into_iter().find(|p| p.place.id == id) {
                        Some(p) => self.tell(LibraryEvent::Place {
                            place: conv::place(p),
                        }),
                        None => self.refuse(r, LibraryError::NoSuchItem),
                    },
                    Err(e) => self.refuse(r, conv::error(&e)),
                }
            }
            // the scanner's, never sent here
            LibraryRequest::Scan => {}
        }
    }

    fn refuse(&self, request: LibraryRequest, refusal: LibraryError) {
        match request {
            LibraryRequest::Row { id, row, kind, .. } => self.tell(LibraryEvent::Row {
                id,
                row,
                kind,
                items: Err(refusal),
            }),
            LibraryRequest::All { id, kind, sort } => self.tell(LibraryEvent::All {
                id,
                kind,
                sort,
                list: Err(refusal),
            }),
            LibraryRequest::Places { id } => self.tell(LibraryEvent::Places {
                id,
                places: Err(refusal),
            }),
            LibraryRequest::Play { session, item } => (self.notify)(LibraryNote::Resolved {
                session,
                item,
                found: Err(refusal),
            }),
            LibraryRequest::SetWatched { .. }
            | LibraryRequest::ClearResume { .. }
            | LibraryRequest::Scan
            | LibraryRequest::SetPlace { .. } => {
                self.tell(LibraryEvent::Refused { request, refusal })
            }
        }
    }

    /// A user's mark on an item: done, then the item as it is and its resume row changed.
    fn mark(
        &self,
        lib: &mut Library,
        r: LibraryRequest,
        f: impl FnOnce(&mut Library, FileId) -> tern_library::store::Result<()>,
    ) {
        let item = match &r {
            LibraryRequest::SetWatched { item, .. } | LibraryRequest::ClearResume { item } => *item,
            LibraryRequest::Row { .. }
            | LibraryRequest::All { .. }
            | LibraryRequest::Play { .. }
            | LibraryRequest::Scan
            | LibraryRequest::Places { .. }
            | LibraryRequest::SetPlace { .. } => return,
        };
        let Some(file) = conv::file_id(item) else {
            return self.refuse(r, LibraryError::NoSuchItem);
        };
        match lib.item(file) {
            Ok(Some(_)) => {}
            Ok(None) => return self.refuse(r, LibraryError::NoSuchItem),
            Err(e) => return self.refuse(r, conv::error(&e)),
        }
        if let Err(e) = f(lib, file) {
            return self.refuse(r, conv::error(&e));
        }
        self.changed(lib, file, true);
    }

    /// The item of `file` as it is now, and its resume row when `row` (it entered, left or
    /// moved in it).
    fn changed(&self, lib: &mut Library, file: FileId, row: bool) {
        let item = match lib.item(file) {
            Ok(Some((item, _))) => item,
            Ok(None) => return,
            Err(e) => return log!("library: can't read a file's state: {e}"),
        };
        self.tell_with(
            LibraryEvent::Item {
                item: conv::item(&item),
            },
            std::slice::from_ref(&item),
        );
        if row && let Ok(Some(k)) = lib.kind_of(file) {
            self.tell(LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: conv::api_kind(k),
            });
        }
    }

    /// A record of a file played: its file found (the item it was played as, else by its
    /// path, else added to its place if a scan hasn't found it yet), the record written, the
    /// item and its row said changed.
    fn save(&mut self, lib: &mut Library, s: Save) {
        let file = match self.file_of(lib, &s) {
            Ok(Some(f)) => f,
            Ok(None) => {
                return log!(
                    "library: {} is in no place of the library: its position isn't kept",
                    s.path.display()
                );
            }
            Err(e) => return log!("library: can't find {}: {e}", s.path.display()),
        };
        let now = (self.wall)();
        let before = lib.state(file).unwrap_or_default();
        let duration = s.duration.map(ms);
        let written = match s.recording {
            Recording::Resume(at) => lib.save_progress(file, ms(at), duration, now),
            Recording::NoResume => lib.save_progress(file, 0, duration, now),
            Recording::Watched => lib
                .set_watched(file, true, now)
                .and_then(|()| match duration {
                    Some(d) => lib.save_progress(file, 0, Some(d), now),
                    None => Ok(()),
                }),
        };
        if let Err(e) = written {
            return log!(
                "library: can't keep where {} stopped: {e}",
                s.path.display()
            );
        }
        let after = lib.state(file).unwrap_or_default();
        // in the resume row: a point, and not watched (a point takes the mark away)
        let in_row = |st: &tern_library::store::State| st.position_ms > 0 && !st.watched;
        let row = s.first || in_row(&before) != in_row(&after);
        self.changed(lib, file, row);
    }

    fn file_of(
        &mut self,
        lib: &mut Library,
        s: &Save,
    ) -> tern_library::store::Result<Option<FileId>> {
        if let Some(f) = s.item.and_then(conv::file_id) {
            return Ok(Some(f));
        }
        if let Some(f) = lib.file_at(&s.path)? {
            return Ok(Some(f));
        }
        let Some((place, rel)) = lib.place_of(&s.path)? else {
            return Ok(None);
        };
        let Ok(st) = self.source.stat(&s.path) else {
            return Ok(None);
        };
        // a row whose file isn't at its path any more may be this one, moved: only a file
        // that is surely not there (any other answer keeps the row as it is)
        let source = &mut self.source;
        let mut there = |p: &std::path::Path| !matches!(source.stat(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        lib.adopt(
            place.id,
            &rel,
            st.size,
            st.mtime_ns,
            (self.wall)(),
            &mut there,
        )
    }
}

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// An item's file and resume point, for a `Play`; or why it can't be played.
pub(super) fn resolve(
    lib: &mut Library,
    item: ItemId,
) -> Result<(PathBuf, Option<Duration>), LibraryError> {
    let file = conv::file_id(item).ok_or(LibraryError::NoSuchItem)?;
    match lib.item(file) {
        Ok(Some((_, true))) => Err(LibraryError::Missing),
        Ok(Some((i, false))) => {
            let api: Item = conv::item(&i);
            Ok((i.path, api.state.resume))
        }
        Ok(None) => Err(LibraryError::NoSuchItem),
        Err(e) => Err(conv::error(&e)),
    }
}

/// Every kind (for the changes a scan makes).
pub(super) const KINDS: [Kind; 2] = [Kind::Films, Kind::Shows];
