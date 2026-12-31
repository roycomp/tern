// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's pictures' thread (`library-pictures`): a UI's `Picture` requests, from a
//! bounded queue ([`super::PICTURE_JOBS`]: past it a request is answered `Busy`), each read
//! from the box's cache and decoded (`tern_library::pictures`), so neither the loop nor the
//! worker ever waits on a decoder. A picture not in the cache yet is answered
//! `NotYet(Picture)`, marked wanted and the TMDB thread woken: `PictureReady` follows when it
//! comes. One TMDB has none of, or that failed, is `NoPicture`.
//!
//! **Answered before anything is written.** What an answer leaves to write in the store waits
//! until no request does, then goes in one transaction ([`PictureThread::write`]), so that a
//! card slow to write holds no poster up: that a picture is wanted, gone or bad at once (the
//! TMDB thread waits for it); that pictures were used (each at most once a day) only when
//! nothing was asked for [`USED_AFTER`], as a write the card holds up holds up the next
//! request too.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use tern_api::library::{Image, LibraryError, LibraryEvent, NotYet, PictureId, QueryId};
use tern_library::pictures::{Cache, Decoder, premultiply, sniff};
use tern_library::store::Library;
use tern_library::store::meta::{PICTURE_TRIES, PictureId as StoreId};

use super::fetcher::FetchShared;
use super::{LibraryNote, Notify, WallClock};
use crate::api::library as conv;

/// The largest a picture is decoded to, whatever is asked (0 asks for its own size): a
/// 4K screen's, so a picture of up to FFmpeg's 8192x8192 never makes a buffer larger.
pub(super) const MAX_DECODED: (u32, u32) = (3840, 2160);

/// The bounds a picture is decoded within: those asked, each at most [`MAX_DECODED`]'s (0,
/// "its own size", is that).
pub(super) fn decode_bounds(max_width: u16, max_height: u16) -> (u32, u32) {
    let bound = |asked: u16, most: u32| match u32::from(asked) {
        0 => most,
        n => n.min(most),
    };
    (
        bound(max_width, MAX_DECODED.0),
        bound(max_height, MAX_DECODED.1),
    )
}

/// A picture asked for.
pub(super) struct PictureJob {
    pub(super) id: QueryId,
    pub(super) picture: PictureId,
    pub(super) max_width: u16,
    pub(super) max_height: u16,
}

/// What an answer leaves to write for the TMDB thread.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Note {
    /// It isn't in the cache: to be fetched.
    Wanted(StoreId),
    /// Its file isn't there, or can't be read; to be fetched again if `again`.
    Gone { id: StoreId, again: bool },
    /// Its file is no picture: to be removed.
    Bad { id: StoreId, file: String },
}

impl Note {
    fn id(&self) -> StoreId {
        match self {
            Note::Wanted(id) | Note::Gone { id, .. } | Note::Bad { id, .. } => *id,
        }
    }
}

/// What is left to write.
#[derive(Default)]
struct Notes {
    now: Vec<Note>,
    /// Pictures used.
    used: BTreeSet<StoreId>,
}

/// The TMDB thread's notes are written at the latest at this many, however many requests
/// wait.
const NOTES: usize = super::PICTURE_JOBS;
/// The pictures used are written once nothing was asked for this long.
const USED_AFTER: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 10_000 });

pub(super) struct PictureThread {
    pub(super) path: PathBuf,
    pub(super) cache: Cache,
    pub(super) decoder: Box<dyn Decoder>,
    pub(super) wall: WallClock,
    pub(super) notify: Notify,
    pub(super) fetch: Arc<FetchShared>,
    /// The requests not answered yet (counted up as each is queued).
    pub(super) waiting: Arc<AtomicUsize>,
}

impl PictureThread {
    pub(super) fn run(mut self, jobs: Receiver<PictureJob>, ready: Receiver<bool>) {
        let mut lib = if ready.recv().unwrap_or(false) {
            super::open(&self.path)
        } else {
            None
        };
        let mut notes = Notes::default();
        while let Some(job) = self.next(&jobs, lib.as_mut(), &mut notes) {
            let asked = conv::store_picture(job.picture);
            // what this answer turns on, or too many
            if notes.now.len() >= NOTES || notes.now.iter().any(|n| Some(n.id()) == asked) {
                self.write(
                    lib.as_mut(),
                    std::mem::take(&mut notes.now),
                    BTreeSet::new(),
                );
            }
            let image = match (lib.as_mut(), asked) {
                (Some(lib), Some(id)) => self.picture(lib, id, &job, &mut notes),
                (Some(_), None) => Err(LibraryError::NoPicture),
                (None, _) => Err(LibraryError::NoLibrary),
            };
            (self.notify)(LibraryNote::Event(
                LibraryEvent::Picture {
                    id: job.id,
                    picture: job.picture,
                    image,
                },
                Vec::new(),
            ));
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// The next request; the notes written while none waits. None at the end, which isn't
    /// held up for the notes (what they say comes up again).
    fn next(
        &self,
        jobs: &Receiver<PictureJob>,
        mut lib: Option<&mut Library>,
        notes: &mut Notes,
    ) -> Option<PictureJob> {
        match jobs.try_recv() {
            Ok(job) => return Some(job),
            Err(TryRecvError::Disconnected) => return None,
            Err(TryRecvError::Empty) => {}
        }
        let now = std::mem::take(&mut notes.now);
        self.write(lib.as_deref_mut(), now, BTreeSet::new());
        if !notes.used.is_empty() {
            match jobs.recv_timeout(USED_AFTER) {
                Ok(job) => return Some(job),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {
                    self.write(lib, Vec::new(), std::mem::take(&mut notes.used));
                }
            }
        }
        jobs.recv().ok()
    }

    /// `notes` and the pictures `used` written, in one transaction, and the TMDB thread woken
    /// for what is wanted.
    fn write(&self, lib: Option<&mut Library>, notes: Vec<Note>, used: BTreeSet<StoreId>) {
        let Some(lib) = lib.filter(|_| !(notes.is_empty() && used.is_empty())) else {
            return;
        };
        for n in &notes {
            if let Note::Bad { file, .. } = n {
                let _ = self.cache.remove(file);
            }
        }
        let now = (self.wall)();
        let written = lib.transaction(|lib| {
            for id in &used {
                lib.touch_picture(*id, now)?;
            }
            for n in &notes {
                match n {
                    Note::Wanted(id) => lib.want_picture(*id)?,
                    Note::Gone { id, again } => {
                        lib.picture_dropped(*id)?;
                        if *again {
                            lib.want_picture(*id)?;
                        }
                    }
                    Note::Bad { id, .. } => {
                        lib.picture_dropped(*id)?;
                        lib.picture_failed(*id)?;
                    }
                }
            }
            Ok(())
        });
        if let Err(e) = written {
            log!("library: what pictures were asked for can't be written: {e}");
        }
        if notes
            .iter()
            .any(|n| matches!(n, Note::Wanted(_) | Note::Gone { again: true, .. }))
        {
            self.fetch.kick();
        }
    }

    /// The picture `id` as `job` asks for it; what is left to write goes to `notes`.
    fn picture(
        &mut self,
        lib: &mut Library,
        id: StoreId,
        job: &PictureJob,
        notes: &mut Notes,
    ) -> Result<Image, LibraryError> {
        let row = lib
            .picture(id)
            .map_err(|e| conv::error(&e))?
            .ok_or(LibraryError::NoPicture)?;
        // one that failed too often isn't fetched again
        let again = row.failures < PICTURE_TRIES;
        let not_yet = if again {
            LibraryError::NotYet(NotYet::Picture)
        } else {
            LibraryError::NoPicture
        };
        let Some(file) = row.file.as_deref() else {
            if again {
                notes.now.push(Note::Wanted(id));
            }
            return Err(not_yet);
        };
        let bytes = match self.cache.read(file) {
            Ok(b) => b,
            Err(e) => {
                // gone from the cache (or unreadable): fetched again
                if e.kind() != std::io::ErrorKind::NotFound {
                    log!("library: picture {} unreadable in the cache: {e}", id.0);
                }
                notes.now.push(Note::Gone { id, again });
                return Err(not_yet);
            }
        };
        let bad = || Note::Bad {
            id,
            file: file.to_string(),
        };
        let Some(format) = sniff(&bytes) else {
            notes.now.push(bad());
            return Err(LibraryError::NoPicture);
        };
        let (width, height) = decode_bounds(job.max_width, job.max_height);
        let decoded = match self.decoder.decode(&bytes, format, width, height) {
            Ok(d) => d,
            Err(e) => {
                // as a file that isn't a picture: dropped, and fetched again when asked until
                // it has failed `PICTURE_TRIES` times
                log!("library: picture {} can't be decoded: {e}", id.0);
                notes.now.push(bad());
                return Err(LibraryError::NoPicture);
            }
        };
        let expected = (decoded.width as usize)
            .checked_mul(decoded.height as usize)
            .and_then(|n| n.checked_mul(4));
        if decoded.width == 0 || decoded.height == 0 || expected != Some(decoded.pixels.len()) {
            return Err(LibraryError::NoPicture);
        }
        if row.use_due((self.wall)()) {
            notes.used.insert(id);
        }
        let mut rgba = decoded.pixels;
        premultiply(&mut rgba);
        Ok(Image {
            width: decoded.width,
            height: decoded.height,
            rgba: Arc::new(rgba),
        })
    }
}
