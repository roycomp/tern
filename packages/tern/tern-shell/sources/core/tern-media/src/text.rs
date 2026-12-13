// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The text thread: text subtitles rendered (libass on the Pi, [`TextRenderer`]) into
//! pictures ahead of the picture on screen, put in the same cue list as bitmap subtitles.
//!
//! The demux thread tells it the stream ([`TextMsg::Track`]), its events as they are read
//! ([`TextMsg::Events`]; an external file's all at once) and each seek ([`TextMsg::Reset`]);
//! the presenter tells it, through the cue list, the pts it shows. It renders when
//! [`TextSchedule`] says (each start and end; every frame while an event moves), up to a
//! second ahead of the picture and never past what the demuxer has read, and makes a picture
//! only when the renderer says the result changed. A render that can't keep up (moving text
//! at 2160p) skips to where the picture is instead of falling behind; the presenter then
//! keeps the last picture a little longer. Nothing here blocks another thread for long: the
//! demux thread's messages go into a bounded queue, and what finds it full waits 20 ms, then
//! is held behind it ([`TextFeed::send`]: control messages and a file's events are never
//! lost; a stream's events are dropped, counted, only past 64 held messages); the pictures'
//! buffers are made here, outside the display's lock.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tern_core::subtitle::{
    ColourMap, FontFile, MAX_PICTURE, PaletteSource, Rendered, TextEvent, TextLayout, TextRenderer,
    TextSchedule,
};
use tern_display::Display;

use crate::queue::{Pop, Queue};
use crate::subs::{Cues, MAX_CUE_BYTES};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("media: {}", format!($($arg)*)) };
}

/// Messages queued for the text thread at most.
pub(crate) const MAX_MESSAGES: usize = 256;
/// Messages held behind a full queue at most, `Track`, `Reset` and `Off` aside.
pub(crate) const MAX_HELD: usize = 64;
/// How long a message waits for room in the queue before it is held.
const ROOM_WAIT: Duration = Duration::from_millis(20);
// The thread waits while the pictures ahead hold half the cue budget, which only the
// presenter passing them ends: one picture of the largest size must stay under that half.
const _: () = assert!(
    MAX_PICTURE.0 as usize * MAX_PICTURE.1 as usize * 4 < MAX_CUE_BYTES / 2,
    "a largest text picture would hold half the cue budget"
);
/// How long the text thread waits for a message when nothing is due.
const IDLE: Duration = Duration::from_millis(10);
/// Embedded events kept this long after they ended (a short seek back finds nothing anyway:
/// a seek forgets them).
const KEEP_US: i64 = 30_000_000;

/// What the text thread is told.
#[derive(Debug)]
pub enum TextMsg {
    /// A stream to render from now on: its ASS header (`styled`: its own; else Tern's), the
    /// file's fonts.
    Track {
        header: String,
        styled: bool,
        fonts: Vec<FontFile>,
    },
    /// Events of the stream.
    Events(Vec<TextEvent>),
    /// A seek, or the stream's start: cues of the list's `epoch` from `at_us`, the picture
    /// in the player's `generation`; `keep`: the events stay (an external file, whole in
    /// memory), and nothing waits for the demuxer.
    Reset {
        epoch: u64,
        generation: u64,
        at_us: i64,
        keep: bool,
    },
    /// No text stream shows.
    Off,
}

/// Messages that found the queue full, in the order sent; read after the queue.
#[derive(Default)]
struct Held {
    msgs: VecDeque<TextMsg>,
    /// A stream's events dropped (more than [`MAX_HELD`] messages held).
    dropped: u64,
}

impl Held {
    /// Holds `m` behind the others, making moot ones go: a `Track` or `Off` replaces all
    /// (they were for the track before); a `Reset` replaces the `Reset`s, and the events too
    /// when it forgets them (`keep` false). A stream's events past [`MAX_HELD`] are dropped.
    fn hold(&mut self, m: TextMsg) {
        match &m {
            TextMsg::Track { .. } | TextMsg::Off => self.msgs.clear(),
            TextMsg::Reset { keep, .. } => {
                let keep = *keep;
                self.msgs.retain(|x| match x {
                    TextMsg::Reset { .. } => false,
                    TextMsg::Events(_) => keep,
                    _ => true,
                });
            }
            TextMsg::Events(v) => {
                if self.msgs.len() >= MAX_HELD {
                    if self.dropped == 0 {
                        log!("text subtitles: the renderer is behind; events dropped (counted)");
                    }
                    self.dropped += v.len() as u64;
                    return;
                }
            }
        }
        self.msgs.push_back(m);
    }
}

fn lock(h: &Mutex<Held>) -> MutexGuard<'_, Held> {
    // a panic aborts the binary (panic = "abort"); in tests the list is whole after each call
    h.lock().unwrap_or_else(|e| e.into_inner())
}

/// The demux thread's end of the text thread's queue.
#[derive(Clone)]
pub struct TextFeed {
    q: Arc<Queue<TextMsg>>,
    held: Arc<Mutex<Held>>,
}

impl TextFeed {
    /// Queues a message for the text thread. One that finds the queue full waits 20 ms for
    /// room, then is held ([`Held::hold`]); once something is held, the next ones are held
    /// behind it without waiting, so the order stays. Nothing is kept once the queue is
    /// closed (the file is ending).
    pub fn send(&self, m: TextMsg) {
        if self.q.is_closed() {
            return;
        }
        let m = if lock(&self.held).msgs.is_empty() {
            match self.q.push(m, ROOM_WAIT) {
                Ok(()) => return,
                Err(_) if self.q.is_closed() => return,
                Err(m) => m,
            }
        } else {
            m
        };
        lock(&self.held).hold(m);
    }
}

/// What [`TextRx::recv`] gives.
#[derive(Debug)]
pub enum Recv {
    Msg(TextMsg),
    /// Nothing within the wait.
    Empty,
    /// The file is ending.
    Closed,
}

/// The text thread's end: the queue, then what was held behind it.
#[derive(Clone)]
pub struct TextRx {
    q: Arc<Queue<TextMsg>>,
    held: Arc<Mutex<Held>>,
}

impl TextRx {
    /// The next message, waiting up to `wait` when none is queued or held.
    pub fn recv(&self, wait: Duration) -> Recv {
        let held = !lock(&self.held).msgs.is_empty();
        match self.q.pop(if held { Duration::ZERO } else { wait }) {
            Pop::Item(m) => Recv::Msg(m),
            Pop::Closed => Recv::Closed,
            Pop::Empty => lock(&self.held)
                .msgs
                .pop_front()
                .map_or(Recv::Empty, Recv::Msg),
        }
    }

    /// Ends the thread (it returns at its next wait).
    pub fn close(&self) {
        self.q.close();
    }

    /// A stream's events dropped because the thread was behind.
    pub fn dropped(&self) -> u64 {
        lock(&self.held).dropped
    }
}

/// The queue between the demux thread and the text thread.
pub fn channel() -> (TextFeed, TextRx) {
    let q = Arc::new(Queue::new(MAX_MESSAGES));
    let held = Arc::new(Mutex::new(Held::default()));
    (
        TextFeed {
            q: q.clone(),
            held: held.clone(),
        },
        TextRx { q, held },
    )
}

/// What the text thread knows of the file.
pub struct TextSetup {
    pub display: Arc<Display>,
    pub cues: Arc<Cues>,
    /// The video's pixels and sample aspect.
    pub video: (u32, u32),
    pub sar: (u32, u32),
    /// The video's frame period: moving text renders at most this often.
    pub frame_us: i64,
}

/// What the text thread did, for the log at the end of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextStats {
    pub renders: u64,
    pub pictures: u64,
    pub skipped: u64,
    pub dropped_events: u64,
    pub total_us: u64,
    pub worst_us: u64,
}

impl TextStats {
    pub fn describe(&self) -> String {
        format!(
            "{} renders ({} pictures), {} ms average, {} ms at worst, {} skipped to keep up{}",
            self.renders,
            self.pictures,
            self.total_us / self.renders.max(1) / 1000,
            self.worst_us / 1000,
            self.skipped,
            if self.dropped_events > 0 {
                format!(
                    ", {} events left out (over the cap, or the renderer behind)",
                    self.dropped_events
                )
            } else {
                String::new()
            }
        )
    }
}

/// The thread (module comment); returns when the queue is closed.
pub fn text_thread(rx: TextRx, mut renderer: Box<dyn TextRenderer>, setup: TextSetup) -> TextStats {
    let mut t = Text {
        sched: TextSchedule::new(setup.frame_us),
        on: false,
        keep: false,
        epoch: 0,
        generation: 0,
        force: true,
        layout: None,
        stats: TextStats::default(),
        avg_us: 0,
        said_budget: false,
        said_large: false,
    };
    loop {
        let due = t.on && setup.cues.ready() && t.sched.next().is_some();
        match rx.recv(if due { Duration::ZERO } else { IDLE }) {
            Recv::Msg(m) => {
                t.message(m, &mut *renderer);
                continue;
            }
            Recv::Closed => break,
            Recv::Empty => {}
        }
        if !t.on || !setup.cues.ready() {
            continue;
        }
        if !t.step(&mut *renderer, &setup) {
            // nothing due yet: wait for the picture or the demuxer
            std::thread::sleep(IDLE);
        }
    }
    t.stats.skipped = t.sched.skipped;
    t.stats.dropped_events += rx.dropped();
    t.stats
}

struct Text {
    sched: TextSchedule,
    on: bool,
    keep: bool,
    epoch: u64,
    generation: u64,
    force: bool,
    layout: Option<TextLayout>,
    stats: TextStats,
    /// A render's time, averaged (µs).
    avg_us: i64,
    said_budget: bool,
    said_large: bool,
}

impl Text {
    fn message(&mut self, m: TextMsg, r: &mut dyn TextRenderer) {
        match m {
            TextMsg::Track {
                header,
                styled,
                fonts,
            } => {
                r.track(&header, styled, &fonts);
                self.sched.reset(i64::MIN, false);
                self.on = true;
                self.force = true;
            }
            TextMsg::Events(v) => {
                for e in &v {
                    if self.sched.add(e) {
                        r.add(e);
                    } else {
                        self.stats.dropped_events += 1;
                        if self.stats.dropped_events == 1 {
                            log!(
                                "text subtitles: more than {} events, the rest left out",
                                tern_core::subtitle::MAX_TEXT_EVENTS
                            );
                        }
                    }
                }
            }
            TextMsg::Reset {
                epoch,
                generation,
                at_us,
                keep,
            } => {
                self.epoch = epoch;
                self.generation = generation;
                self.keep = keep;
                if !keep {
                    r.forget(None);
                }
                self.sched.reset(at_us, keep);
                self.force = true;
            }
            TextMsg::Off => self.on = false,
        }
    }

    /// One render, when one is due; false when none is.
    fn step(&mut self, r: &mut dyn TextRenderer, s: &TextSetup) -> bool {
        let out = s.display.output();
        let screen = (u32::from(out.mode.hdisplay), u32::from(out.mode.vdisplay));
        let layout = TextLayout::new(s.video, s.sar, screen);
        let pos = s.cues.position(self.generation);
        if self.layout != Some(layout) {
            r.layout(&layout);
            if self.layout.is_some() {
                // a new mode: everything again from the picture, the pictures made ahead
                // for the old one dropped
                if let Some(p) = pos {
                    s.cues.truncate_from(self.epoch, p);
                    self.sched.reset(p, true);
                }
            }
            self.layout = Some(layout);
            self.force = true;
        }
        let horizon = if self.keep {
            i64::MAX
        } else {
            s.cues.horizon()
        };
        let lead = (self.avg_us * 2).max(s.frame_us);
        let Some(at) = self.sched.due(pos, horizon, lead) else {
            if !self.keep
                && let Some(p) = pos
            {
                let before = p.saturating_sub(KEEP_US);
                self.sched.forget(before);
                r.forget(Some(before));
            }
            return false;
        };
        // the presenter frees pictures as it passes them: wait for room rather than drop
        if s.cues.bytes() > MAX_CUE_BYTES / 2 {
            if !self.said_budget {
                self.said_budget = true;
                log!("text subtitles: the pictures ahead hold half the budget; waiting");
            }
            return false;
        }
        if self.sched.rewinds(at) {
            s.cues.truncate_from(self.epoch, at);
            self.force = true;
        }
        let map = ColourMap::new(PaletteSource::Sdr, out.dynamic);
        let t0 = Instant::now();
        let got = r.render(at, self.force, &map);
        self.force = false;
        let made = match got {
            Rendered::Same => true,
            Rendered::Picture(image) => {
                let bytes = image.as_ref().map_or(0, |i| i.pixels.len() * 4);
                let buf = match image.as_ref().map(|i| s.display.subtitle_buffer(i)) {
                    Some(Ok(b)) => b,
                    Some(Err(e)) => {
                        if !self.said_large {
                            self.said_large = true;
                            log!("text subtitles: no buffer for a picture: {e} (said once)");
                        }
                        None
                    }
                    None => None,
                };
                if buf.is_some() {
                    self.stats.pictures += 1;
                }
                let bytes = if buf.is_some() { bytes } else { 0 };
                s.cues.push(self.epoch, at, None, buf, bytes, true)
            }
        };
        let took = t0.elapsed().as_micros().min(u128::from(u32::MAX)) as i64;
        self.avg_us = if self.stats.renders == 0 {
            took
        } else {
            (self.avg_us * 7 + took) / 8
        };
        self.stats.renders += 1;
        self.stats.total_us += took as u64;
        self.stats.worst_us = self.stats.worst_us.max(took as u64);
        if !made {
            // a seek emptied the list for a generation not told yet: its reset is coming
            return false;
        }
        self.sched.rendered(at);
        true
    }
}
