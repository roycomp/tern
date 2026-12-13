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
//! A seek or a change of track empties the list; text events go to the text renderer
//! ([`TextRenderer`]; [`NoTextRenderer`], a stand-in that draws nothing, until the next
//! step).
//!
//! Memory: one picture is at most `MAX_PICTURE` (3840×2160, 33 MB), and the pictures the
//! list holds at most [`MAX_CUE_BYTES`]: their buffers are dumb buffers from the CMA the
//! video decoder's frames also come from. A picture past either is not made: the cue clears
//! the screen instead, said once a stream.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tern_core::status::Dynamic;
use tern_core::subtitle::{
    ColourMap, CueList, MAX_PICTURE, PaletteSource, SubImage, TextEvent, TextRenderer, merge,
};
use tern_display::{Display, SubtitleBuffer};

use crate::backend::{PacketMeta, SubtitleDecoder, SubtitleEvent, SubtitleTarget};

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
/// Text events kept for overlaps.
const MAX_TEXT: usize = 16;

/// The cue list the demux thread fills and the presenter reads.
pub struct Cues {
    list: Mutex<CueList<Arc<SubtitleBuffer>>>,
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
            list: Mutex::new(CueList::with_budget(MAX_CUES, bytes)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CueList<Arc<SubtitleBuffer>>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds a cue whose picture holds `bytes`; `replaces`: a bitmap event, the screen's whole
    /// subtitles ([`CueList::push_sized`]).
    pub fn push(
        &self,
        start_us: i64,
        end_us: Option<i64>,
        item: Option<Arc<SubtitleBuffer>>,
        bytes: usize,
        replaces: bool,
    ) {
        self.lock()
            .push_sized(start_us, end_us, item, bytes, replaces);
    }

    /// Whether a picture of `bytes` fits beside the cues kept.
    pub fn room_for(&self, bytes: usize) -> bool {
        self.lock().room_for(bytes)
    }

    /// The bytes the kept pictures hold.
    pub fn bytes(&self) -> usize {
        self.lock().bytes()
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The picture for a frame at `pts` (file time): its cue's id and buffer. Cues over before
    /// it are dropped.
    pub fn for_frame(&self, pts: i64) -> Option<(u64, Arc<SubtitleBuffer>)> {
        let mut l = self.lock();
        l.prune(pts);
        l.at(pts).map(|(id, b)| (id, b.clone()))
    }
}

/// The chosen stream's decoder and what it has made.
pub struct Stage<D: SubtitleDecoder> {
    pub index: usize,
    pub forced_only: bool,
    decoder: D,
    video: Dynamic,
    video_size: (u32, u32),
    text: Box<dyn TextRenderer>,
    text_events: VecDeque<TextEvent>,
    header_given: bool,
    waiting: VecDeque<(PacketMeta, D::Packet)>,
    pub pictures: u64,
    pub errors: u64,
    /// Pictures not made: too large, or over the budget (said once each).
    pub dropped: u64,
    said_large: bool,
    said_budget: bool,
}

impl<D: SubtitleDecoder> Stage<D> {
    pub fn new(
        index: usize,
        forced_only: bool,
        decoder: D,
        video: Dynamic,
        video_size: (u32, u32),
        text: Box<dyn TextRenderer>,
    ) -> Self {
        Stage {
            index,
            forced_only,
            decoder,
            video,
            video_size,
            text,
            text_events: VecDeque::new(),
            header_given: false,
            waiting: VecDeque::new(),
            pictures: 0,
            errors: 0,
            dropped: 0,
            said_large: false,
            said_budget: false,
        }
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
        let screen = (u32::from(out.mode.hdisplay), u32::from(out.mode.vdisplay));
        for ev in events {
            match ev {
                SubtitleEvent::Picture {
                    start_us,
                    end_us,
                    image,
                } => self.picture(start_us, end_us, image.as_ref(), true, display, cues),
                SubtitleEvent::Text(t) => self.text_event(t, screen, display, cues),
            }
        }
    }

    /// A picture (or a clear) from `start_us`; `replaces`: a bitmap event.
    fn picture(
        &mut self,
        start_us: i64,
        end_us: Option<i64>,
        image: Option<&SubImage>,
        replaces: bool,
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
        cues.push(start_us, end_us, buf, bytes, replaces);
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

    /// A text event: drawn with the events it overlaps (the renderer's to lay out).
    fn text_event(&mut self, ev: TextEvent, screen: (u32, u32), display: &Display, cues: &Cues) {
        if !self.header_given {
            self.header_given = true;
            self.text.header(&self.decoder.header());
        }
        let start = ev.start_us;
        self.text_events
            .retain(|e| e.end_us.is_none_or(|end| end > start));
        self.text_events.push_back(ev.clone());
        while self.text_events.len() > MAX_TEXT {
            self.text_events.pop_front();
        }
        let showing: Vec<&TextEvent> = self
            .text_events
            .iter()
            .filter(|e| e.start_us <= start)
            .collect();
        let boxes = self.text.render(&showing, screen);
        let mut image = merge(&boxes);
        if let Some(img) = image.as_mut() {
            let output = display.output().dynamic;
            ColourMap::new(PaletteSource::Sdr, output).map_premultiplied(&mut img.pixels);
        }
        self.picture(start, ev.end_us, image.as_ref(), false, display, cues);
    }

    /// A seek: the decoder forgets, the waiting packets are stale.
    pub fn flush(&mut self) {
        self.decoder.flush();
        self.waiting.clear();
        self.text_events.clear();
    }
}

/// The stand-in until the text renderer exists: draws nothing, says so once.
#[derive(Debug, Default)]
pub struct NoTextRenderer {
    said: bool,
}

impl TextRenderer for NoTextRenderer {
    fn header(&mut self, _header: &str) {}

    fn render(&mut self, _events: &[&TextEvent], _screen: (u32, u32)) -> Vec<SubImage> {
        if !self.said {
            self.said = true;
            log!("text subtitles need the renderer (not written yet): none shown");
        }
        Vec::new()
    }

    fn ready(&self) -> bool {
        false
    }
}
