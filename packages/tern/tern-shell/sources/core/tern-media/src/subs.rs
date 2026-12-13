// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles in the player. The chosen stream is decoded on the demux thread as its packets
//! are read (decoding is cheap, and the demuxer reads ahead of the picture by its packet
//! queue, so each cue is ready before it is due); each picture goes into a display buffer of
//! its own there ([`Display::subtitle_buffer`]), and into the cue list. The presenter looks
//! the list up for each frame it shows ([`Cues::for_frame`]), so a picture changes in the
//! same commit as the frame whose pts enters or leaves it: subtitles follow the video clock,
//! the audio offset included, with no sync logic of their own.
//!
//! Packets read before the file's output is set (the first frame decides the mode and HDR)
//! wait, a bounded few, so their colours are mapped for the output they will be shown on.
//! A seek or a change of track empties the list (each generation of the player has its own,
//! [`Cues::clear_for`]); text events go to the text thread ([`crate::text`]), which renders
//! them and fills the same list.
//!
//! Memory: one picture is at most `MAX_PICTURE` (3840×2160, 33 MB), and the pictures the
//! list holds at most [`MAX_CUE_BYTES`]: their buffers are dumb buffers from the CMA the
//! video decoder's frames also come from. A picture past either is not made: the cue clears
//! the screen instead, said once a stream. The display holds up to two pictures more (the
//! one on the plane and the one its next commit brings).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use tern_core::status::Dynamic;
use tern_core::subtitle::{CueList, MAX_PICTURE, SubImage, TextEvent};
use tern_display::{Display, SubtitleBuffer};

use crate::backend::{PacketMeta, SubtitleDecoder, SubtitleEvent, SubtitleTarget};
use crate::text::{TextFeed, TextMsg};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("media: {}", format!($($arg)*)) };
}

/// Cues kept at most (a few seconds of read-ahead holds a handful).
pub const MAX_CUES: usize = 64;
/// The bytes the kept cues' pictures may hold (two 2160p screens; a line of text is a few
/// hundred kB).
pub const MAX_CUE_BYTES: usize = 64 << 20;
/// Packets held until the output is set.
const MAX_WAITING: usize = 32;
/// Passed pictures held for the demux thread to free.
const PASSED: usize = 2 * MAX_CUES;

/// The cue list the demux and text threads fill and the presenter reads. Each emptying (a
/// seek, a change of track) starts an epoch; a picture made for an older one is not taken.
pub struct Cues {
    inner: Mutex<CuesInner>,
    /// The latest packet time the demuxer has read (file time, µs): every embedded event
    /// starting before it is known.
    horizon: AtomicI64,
    /// The file's output is set: pictures can be made for it.
    ready: AtomicBool,
}

struct CuesInner {
    list: CueList<Arc<SubtitleBuffer>>,
    epoch: u64,
    /// The pts of the frame the presenter showed last, and the player's generation.
    position: Option<(u64, i64)>,
    /// The player's generation the list was last emptied for ([`Cues::seek`]).
    generation: u64,
    /// Pictures the presenter passed, freed by the demux thread ([`Cues::release`]): a
    /// buffer's unmap and ioctls stay off the presenter's thread. Its room is made there too.
    passed: Vec<Arc<SubtitleBuffer>>,
}

impl Default for Cues {
    fn default() -> Self {
        Cues::with_budget(MAX_CUE_BYTES)
    }
}

impl Cues {
    /// A list whose pictures hold at most `bytes`.
    pub fn with_budget(bytes: usize) -> Self {
        Cues {
            inner: Mutex::new(CuesInner {
                list: CueList::with_budget(MAX_CUES, bytes),
                epoch: 0,
                position: None,
                generation: 0,
                passed: Vec::with_capacity(PASSED),
            }),
            horizon: AtomicI64::new(i64::MIN),
            ready: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CuesInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds a cue of `epoch` whose picture holds `bytes`; `replaces`: the screen's whole
    /// subtitles (a bitmap event, a rendered text picture: [`CueList::push_sized`]). Not
    /// taken, false, for an older epoch than the list's.
    pub fn push(
        &self,
        epoch: u64,
        start_us: i64,
        end_us: Option<i64>,
        item: Option<Arc<SubtitleBuffer>>,
        bytes: usize,
        replaces: bool,
    ) -> bool {
        let mut gone = Vec::new();
        {
            let mut g = self.lock();
            if g.epoch != epoch {
                return false;
            }
            g.list
                .push_sized_with(start_us, end_us, item, bytes, replaces, |b| gone.push(b));
        }
        // a replaced picture is freed (unmap, DRM ioctls) outside the presenter's lock
        drop(gone);
        true
    }

    /// Whether a picture of `bytes` fits beside the cues kept.
    pub fn room_for(&self, bytes: usize) -> bool {
        self.lock().list.room_for(bytes)
    }

    /// The bytes the kept pictures hold.
    pub fn bytes(&self) -> usize {
        self.lock().list.bytes()
    }

    /// Empties the list (a seek, a change of track: its cues are stale) and starts the next
    /// epoch, which it returns.
    pub fn clear(&self) -> u64 {
        let mut gone = Vec::new();
        let epoch = {
            let mut g = self.lock();
            g.list.clear_with(|b| gone.push(b));
            gone.append(&mut g.passed);
            g.epoch += 1;
            g.epoch
        };
        drop(gone);
        epoch
    }

    /// [`Cues::clear`] for a seek of the player's `generation`: from now on a frame of an
    /// older one (the presenter still on the far side of the seek) neither prunes the list,
    /// whose cues are the new position's, nor sets the position.
    pub fn seek(&self, generation: u64) -> u64 {
        {
            let mut g = self.lock();
            g.generation = g.generation.max(generation);
        }
        self.clear()
    }

    /// The epoch now.
    pub fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// Drops the cues of `epoch` from `start_us` on (rendered again from there).
    pub fn truncate_from(&self, epoch: u64, start_us: i64) {
        let mut gone = Vec::new();
        {
            let mut g = self.lock();
            if g.epoch == epoch {
                g.list.truncate_from_with(start_us, |b| gone.push(b));
            }
        }
        drop(gone);
    }

    pub fn len(&self) -> usize {
        self.lock().list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The picture for a frame at `pts` (file time) of the player's `generation`: its cue's
    /// id and buffer. Cues over before it are dropped; the position is kept for the text
    /// thread.
    pub fn for_frame(&self, pts: i64, generation: u64) -> Option<(u64, Arc<SubtitleBuffer>)> {
        let mut g = self.lock();
        if generation < g.generation {
            return None;
        }
        g.position = Some((generation, pts));
        let CuesInner { list, passed, .. } = &mut *g;
        list.prune_with(pts, |b| {
            // kept for the demux thread while there is room (no allocation here)
            if passed.len() < passed.capacity() {
                passed.push(b);
            }
        });
        g.list.at(pts).map(|(id, b)| (id, b.clone()))
    }

    /// Frees the pictures the presenter passed (the demux thread, between packets).
    pub fn release(&self) {
        if self.lock().passed.is_empty() {
            return;
        }
        let mut spare = Vec::with_capacity(PASSED);
        std::mem::swap(&mut self.lock().passed, &mut spare);
        drop(spare);
    }

    /// The pts of the frame shown last, when it is of `generation`.
    pub fn position(&self, generation: u64) -> Option<i64> {
        self.lock()
            .position
            .filter(|(g, _)| *g == generation)
            .map(|(_, p)| p)
    }

    /// The demuxer has read up to `pts_us`.
    pub fn read_up_to(&self, pts_us: i64) {
        self.horizon.fetch_max(pts_us, Ordering::AcqRel);
    }

    /// A seek: the demuxer reads from before `pts_us` again (`i64::MAX`: to the end).
    pub fn set_horizon(&self, pts_us: i64) {
        self.horizon.store(pts_us, Ordering::Release);
    }

    pub fn horizon(&self) -> i64 {
        self.horizon.load(Ordering::Acquire)
    }

    pub fn set_ready(&self, on: bool) {
        self.ready.store(on, Ordering::Release);
    }

    /// The file's output is set (mode and HDR): pictures can be made.
    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
}

/// The chosen stream's decoder and what it has made.
pub struct Stage<D: SubtitleDecoder> {
    pub index: usize,
    pub forced_only: bool,
    decoder: D,
    video: Dynamic,
    video_size: (u32, u32),
    /// Text events go to the text thread; none: no renderer.
    text: Option<TextFeed>,
    /// The cue list's epoch the pictures are made for.
    epoch: u64,
    waiting: VecDeque<(PacketMeta, D::Packet)>,
    pub pictures: u64,
    pub errors: u64,
    /// Pictures not made: too large, or over the budget (said once each).
    pub dropped: u64,
    pub text_events: u64,
    /// A text stream (its events go to the text thread).
    pub text_stream: bool,
    said_large: bool,
    said_budget: bool,
    said_no_text: bool,
}

impl<D: SubtitleDecoder> Stage<D> {
    /// A stage for the stream `index`, its pictures for the cue list's `epoch`; `text`: the
    /// text thread (the caller tells it the stream).
    pub fn new(
        index: usize,
        forced_only: bool,
        decoder: D,
        video: Dynamic,
        video_size: (u32, u32),
        text: Option<TextFeed>,
        epoch: u64,
    ) -> Self {
        Stage {
            index,
            forced_only,
            decoder,
            video,
            video_size,
            text,
            epoch,
            waiting: VecDeque::new(),
            pictures: 0,
            errors: 0,
            dropped: 0,
            text_events: 0,
            text_stream: false,
            said_large: false,
            said_budget: false,
            said_no_text: false,
        }
    }

    /// The stream's ASS header (text streams).
    pub fn header(&self) -> String {
        self.decoder.header()
    }

    /// A packet of the stream: decoded now when `output_set`, else kept until it is (the
    /// oldest dropped past a few).
    pub fn packet(
        &mut self,
        meta: PacketMeta,
        pkt: D::Packet,
        display: &Display,
        cues: &Cues,
        output_set: bool,
    ) {
        self.waiting.push_back((meta, pkt));
        while self.waiting.len() > MAX_WAITING {
            self.waiting.pop_front();
        }
        if output_set {
            self.decode_waiting(display, cues);
        }
    }

    /// Packets waiting for the output.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Decodes the packets that waited for the output (call once it is set).
    pub fn decode_waiting(&mut self, display: &Display, cues: &Cues) {
        while let Some((meta, pkt)) = self.waiting.pop_front() {
            self.decode(&meta, &pkt, display, cues);
        }
    }

    fn decode(&mut self, meta: &PacketMeta, pkt: &D::Packet, display: &Display, cues: &Cues) {
        let out = display.output();
        let target = SubtitleTarget {
            forced_only: self.forced_only,
            video: self.video,
            output: out.dynamic,
            video_size: self.video_size,
        };
        let events = match self.decoder.decode(pkt, meta, &target) {
            Ok(e) => e,
            Err(e) => {
                self.errors += 1;
                if self.errors <= 3 {
                    log!("subtitle packet at {:?} µs skipped: {e}", meta.pts_us);
                }
                return;
            }
        };
        let mut texts = Vec::new();
        for ev in events {
            match ev {
                SubtitleEvent::Picture {
                    start_us,
                    end_us,
                    image,
                } => self.picture(start_us, end_us, image.as_ref(), display, cues),
                SubtitleEvent::Text(t) => texts.push(t.bounded()),
            }
        }
        if !texts.is_empty() {
            self.text(texts);
        }
    }

    /// A picture (or a clear) from `start_us`: a bitmap event, the screen's whole subtitles.
    fn picture(
        &mut self,
        start_us: i64,
        end_us: Option<i64>,
        image: Option<&SubImage>,
        display: &Display,
        cues: &Cues,
    ) {
        let image = image.filter(|i| self.fits(i, cues));
        let bytes = image.map_or(0, |i| i.pixels.len() * 4);
        let buf = match image.map(|i| display.subtitle_buffer(i)) {
            Some(Ok(b)) => b,
            Some(Err(e)) => {
                self.errors += 1;
                if self.errors <= 3 {
                    log!("no buffer for a subtitle picture: {e}");
                }
                None
            }
            None => None,
        };
        if buf.is_some() {
            self.pictures += 1;
        }
        let bytes = if buf.is_some() { bytes } else { 0 };
        cues.push(self.epoch, start_us, end_us, buf, bytes, true);
    }

    /// Whether a picture may be made: not past [`MAX_PICTURE`], and within the budget.
    fn fits(&mut self, image: &SubImage, cues: &Cues) -> bool {
        let (w, h) = (image.rect.w, image.rect.h);
        if w > MAX_PICTURE.0 || h > MAX_PICTURE.1 {
            self.dropped += 1;
            if !self.said_large {
                self.said_large = true;
                log!(
                    "subtitles #{}: a {w}x{h} picture is larger than {}x{}: not shown (said once)",
                    self.index,
                    MAX_PICTURE.0,
                    MAX_PICTURE.1
                );
            }
            return false;
        }
        if !cues.room_for(image.pixels.len() * 4) {
            self.dropped += 1;
            if !self.said_budget {
                self.said_budget = true;
                log!(
                    "subtitles #{}: the pictures read ahead hold {} MB already: a {w}x{h} one is not shown (said once)",
                    self.index,
                    cues.bytes() >> 20
                );
            }
            return false;
        }
        true
    }

    /// Text events: to the text thread, which renders them with the stream's others.
    fn text(&mut self, events: Vec<TextEvent>) {
        self.text_events += events.len() as u64;
        match &self.text {
            Some(feed) => feed.send(TextMsg::Events(events)),
            None if !self.said_no_text => {
                self.said_no_text = true;
                log!(
                    "subtitles #{}: text, and no text renderer: none shown (said once)",
                    self.index
                );
            }
            None => {}
        }
    }

    /// A seek to `at_us` (the player's `generation`), the cue list at `epoch`: the decoder
    /// forgets, the waiting packets are stale, and the text thread starts over from there.
    pub fn flush(&mut self, epoch: u64, generation: u64, at_us: i64) {
        self.decoder.flush();
        self.waiting.clear();
        self.epoch = epoch;
        if self.text_stream
            && let Some(feed) = &self.text
        {
            feed.send(TextMsg::Reset {
                epoch,
                generation,
                at_us,
                keep: false,
            });
        }
    }
}
