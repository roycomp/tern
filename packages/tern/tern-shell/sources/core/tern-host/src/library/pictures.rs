// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's pictures' thread (`library-pictures`): a UI's `Picture` requests, from a
//! bounded queue ([`super::PICTURE_JOBS`]: past it a request is answered `Busy`), each read
//! from the box's cache and decoded (`tern_library::pictures`), so neither the loop nor the
//! worker ever waits on a decoder. A picture not in the cache yet is answered
//! `NotYet(Picture)`, marked wanted and the TMDB thread woken: `PictureReady` follows when it
//! comes. One TMDB has none of, or that failed, is `NoPicture`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use tern_api::library::{Image, LibraryError, LibraryEvent, NotYet, PictureId, QueryId};
use tern_library::pictures::{Cache, Decoder, premultiply, sniff};
use tern_library::store::Library;
use tern_library::store::meta::PICTURE_TRIES;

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

pub(super) struct PictureThread {
    pub(super) path: PathBuf,
    pub(super) cache: Cache,
    pub(super) decoder: Box<dyn Decoder>,
    pub(super) wall: WallClock,
    pub(super) notify: Notify,
    pub(super) fetch: Arc<FetchShared>,
}

impl PictureThread {
    pub(super) fn run(mut self, jobs: Receiver<PictureJob>, ready: Receiver<bool>) {
        let mut lib = if ready.recv().unwrap_or(false) {
            super::open(&self.path)
        } else {
            None
        };
        for job in jobs {
            let image = match lib.as_mut() {
                Some(lib) => self.picture(lib, &job),
                None => Err(LibraryError::NoLibrary),
            };
            (self.notify)(LibraryNote::Event(
                LibraryEvent::Picture {
                    id: job.id,
                    picture: job.picture,
                    image,
                },
                Vec::new(),
            ));
        }
    }

    fn picture(&mut self, lib: &mut Library, job: &PictureJob) -> Result<Image, LibraryError> {
        let id = conv::store_picture(job.picture).ok_or(LibraryError::NoPicture)?;
        let row = lib
            .picture(id)
            .map_err(|e| conv::error(&e))?
            .ok_or(LibraryError::NoPicture)?;
        let not_yet = |lib: &mut Library, fetch: &FetchShared| {
            if row.failures >= PICTURE_TRIES {
                return Err(LibraryError::NoPicture);
            }
            lib.want_picture(id).map_err(|e| conv::error(&e))?;
            fetch.kick();
            Err(LibraryError::NotYet(NotYet::Picture))
        };
        let Some(file) = row.file.as_deref() else {
            return not_yet(lib, &self.fetch);
        };
        let bytes = match self.cache.read(file) {
            Ok(b) => b,
            Err(e) => {
                // gone from the cache (or unreadable): fetched again
                if e.kind() != std::io::ErrorKind::NotFound {
                    log!("library: picture {} unreadable in the cache: {e}", id.0);
                }
                lib.picture_dropped(id).map_err(|e| conv::error(&e))?;
                return not_yet(lib, &self.fetch);
            }
        };
        let Some(format) = sniff(&bytes) else {
            let _ = self.cache.remove(file);
            let _ = lib.picture_dropped(id);
            let _ = lib.picture_failed(id);
            return Err(LibraryError::NoPicture);
        };
        let (width, height) = decode_bounds(job.max_width, job.max_height);
        let decoded = self
            .decoder
            .decode(&bytes, format, width, height)
            .map_err(|e| {
                // as a file that isn't a picture: dropped, and fetched again when asked until
                // it has failed `PICTURE_TRIES` times
                log!("library: picture {} can't be decoded: {e}", id.0);
                let _ = self.cache.remove(file);
                let _ = lib.picture_dropped(id);
                let _ = lib.picture_failed(id);
                LibraryError::NoPicture
            })?;
        let expected = (decoded.width as usize)
            .checked_mul(decoded.height as usize)
            .and_then(|n| n.checked_mul(4));
        if decoded.width == 0 || decoded.height == 0 || expected != Some(decoded.pixels.len()) {
            return Err(LibraryError::NoPicture);
        }
        let _ = lib.touch_picture(id, (self.wall)());
        let mut rgba = decoded.pixels;
        premultiply(&mut rgba);
        Ok(Image {
            width: decoded.width,
            height: decoded.height,
            rgba: Arc::new(rgba),
        })
    }
}
