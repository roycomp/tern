// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A backend without devices, for tests: a synthetic video stream of numbered frames (a key
//! frame every `gop`), a decoder that hands each packet back as a frame (a hardware one's
//! DRM PRIME frame, or a software one's copied into scanout buffers of
//! `tern_display::scanout`, with catch-up levers, a cost per frame and a deinterlacer that
//! doubles the frames), and optionally an
//! audio stream with a sink that plays into a virtual PCM ([`FakePcm`]) on the clock the test
//! gives it: passed through (a packet's bytes per packet), or decoded (a packet's samples, in
//! the order the channel map read back gives, routed by tern-core's matrix); subtitle streams
//! of timed cues, a `.sup` beside the media, a second audio stream, and a text renderer
//! ([`FakeText`]) that draws each event as a bar as wide as its text, recording what it is
//! given.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tern_core::chapters::Chapter;
use tern_core::hdr::ContentLight;
use tern_core::iec61937::{self, Codec, IdleFill, WireFormat};
use tern_core::mode::FrameRate;
use tern_core::noise::{IdleNoise, PcmIdle};
use tern_core::pcm::Downmix;
use tern_core::pcm::{self, Matrix, Speaker};
use tern_core::readonly::MediaFile;
use tern_core::settings::Settings;
use tern_core::status::Dynamic;
use tern_core::subfile;
use tern_core::subtitle::{
    BitmapRect, Canvas, ColourMap, FontFile, PaletteSource, Rendered, SubImage, TextEvent,
    TextLayout, TextRenderer, compose, premultiply,
};
use tern_display::formats;
use tern_display::scanout::{FrameMeta, MemoryAllocator, Pool};
use tern_display::{ColorEncoding, ColorRange, PrimeDesc, PrimeFrame, PrimeObject, PrimePlane};

use crate::backend::*;
use crate::outbox::{self, Outbox};
use crate::soft::CatchUp;

pub struct FakeBackend {
    pub frames: u32,
    pub rate: FrameRate,
    pub gop: u32,
    pub dynamic: Dynamic,
    /// How many decoders were opened (a seek reopens one).
    pub decoders: Arc<AtomicU32>,
    /// The audio stream, stream 1 (none by default).
    pub audio: Option<FakeAudio>,
    /// The decoder refuses these frames' packets (damaged data).
    pub bad_frames: Vec<u32>,
    /// The decoder fails when drained at the end (a damaged last picture).
    pub bad_end: bool,
    /// The decoder has no frame memory (`ENOMEM`, CMA full) for these frames' packets, or
    /// for every one from `nomem_from` on, in every decoder opened.
    pub nomem_frames: Vec<u32>,
    pub nomem_from: Option<u32>,
    /// The first send of this frame's packet finds the decoder full, and the receive after
    /// it gives `ENOMEM` (a frame thread's error, stored): the packet wasn't taken.
    pub nomem_when_full: Option<u32>,
    /// The file's chapters.
    pub chapters: Vec<Chapter>,
    /// The sink's ELD bytes (none: the fake has no sink, as a TV in standby).
    pub eld: Option<Vec<u8>>,
    /// The video codec's name ("hevc"; anything else has no hardware decoder).
    pub codec: &'static str,
    /// Decoded in software: frames copied into scanout buffers from `scanout`.
    pub software: bool,
    /// An HEVC stream the hardware refuses: its decoder falls back to software at the first
    /// frame, as get_format does.
    pub hw_refuses: bool,
    /// Frames flagged interlaced (deinterlaced to two frames each when the settings say).
    pub interlaced: bool,
    /// What a software frame costs to decode (a slow CPU), unless the catch-up skips it.
    pub decode_cost: Duration,
    /// The catch-up levers skip frames (false: a decoder without them, as libdav1d and vp9).
    pub levers: bool,
    /// Where software frames' buffers come from.
    pub scanout: Arc<MemoryAllocator>,
    /// The catch-up levels the decoders were set to, in order.
    pub levels: Arc<Mutex<Vec<CatchUp>>>,
    /// Subtitle streams (indices 2, 3, ... in this order).
    pub subtitles: Vec<FakeSubs>,
    /// A second audio stream, stream 9, read with the first's timing through the same PCM.
    pub audio2: Option<FakeAudio>,
    /// A text renderer, recording into this (none: the backend has none).
    pub text: Option<Arc<Mutex<FakeTextLog>>>,
    /// What a text render costs (a slow renderer).
    pub text_cost: Duration,
    /// The box's folder of subtitles got online (none there by default).
    pub kept: PathBuf,
    /// The file's fonts (Matroska attachments).
    pub fonts: Vec<FontFile>,
    /// The cues of any `.sup` file opened.
    pub sup: Vec<FakeCue>,
    /// When set, the pts of each hardware frame whose descriptor is read, as often as it is:
    /// the display reads it to commit the frame, the decoder thread to log a generation's
    /// first frame. Sorted and without repeats, the frames that went up, for a file played
    /// from its start without a seek (whose first decoded frame goes up first; after a seek
    /// it may be one before the target, which doesn't): a test tells which frame each commit
    /// carried, frames dropped or not. `plane_changes_by_frame` checks the count.
    pub frames_up: Option<Arc<Mutex<Vec<i64>>>>,
    /// A hold on the control thread while it empties the queues for a seek.
    pub flush_hold: Option<Arc<FlushHold>>,
    /// A decoder that gets stuck, as FFmpeg's did on the Pi once CMA ran out.
    pub hang: Option<Arc<FakeHang>>,
    /// A demuxer whose read of frame `at_open` blocks (a slow share), until released.
    pub demux_hang: Option<Arc<FakeHang>>,
    /// What the files named `other.*` are, when not as the rest: a file that wants another
    /// output than the one before it.
    pub other: Option<FakeOther>,
    /// Hardware frames not released yet (on screen, queued or in a decoder's hands).
    pub frames_alive: Arc<AtomicUsize>,
    /// Called as a file's decoder is opened, on the player's control thread, before it takes
    /// its memory.
    pub at_decoder: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// How a fake file named `other.*` differs from the backend's ([`FakeBackend::other`]).
#[derive(Clone, Copy, Debug)]
pub struct FakeOther {
    pub rate: FrameRate,
    pub dynamic: Dynamic,
    pub light: Option<ContentLight>,
    /// The size the stream says (its frames are the fake's all the same).
    pub size: (u32, u32),
}

/// A decoder stuck for good: the one opened as number `at_open` (the first is 1; each seek
/// opens another) blocks in its first `send` until the test releases it (or a minute
/// passes), as the Pi's HEVC decoder blocked in FFmpeg with its frame threads. As
/// [`FakeBackend::demux_hang`], the demuxer's read of frame `at_open` blocks so.
#[derive(Debug)]
pub struct FakeHang {
    pub at_open: u32,
    /// The decoder blocks as it is closed (dropped) instead, as FFmpeg's close waited.
    pub at_close: bool,
    /// Set once the stuck decoder is blocked.
    pub entered: AtomicBool,
    released: AtomicBool,
}

impl FakeHang {
    pub fn new(at_open: u32) -> Self {
        FakeHang {
            at_open,
            at_close: false,
            entered: AtomicBool::new(false),
            released: AtomicBool::new(false),
        }
    }

    /// [`FakeHang::new`], blocking in the decoder's close.
    pub fn at_close(at_open: u32) -> Self {
        FakeHang {
            at_close: true,
            ..FakeHang::new(at_open)
        }
    }

    /// Lets the stuck decoder go on.
    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }

    fn block(&self) {
        self.entered.store(true, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(60);
        while !self.released.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// A test's hold on the player's control thread (the thread named "player") as it empties
/// the queues for a seek, and what that thread threw away. Armed ([`FlushHold::arm`]), the
/// control thread's first drop of a queued packet or frame waits until the demuxer has
/// sought and then read a packet at or past the time armed with, or [`FlushHold::PATIENCE`]
/// passed. A seek that asks the demuxer before it empties the queues gets the new position's
/// packets and frames queued meanwhile, and throws them away; one that empties them first
/// hasn't asked yet, so the hold just runs out.
#[derive(Debug, Default)]
pub struct FlushHold {
    armed: AtomicBool,
    until_us: AtomicI64,
    sought: AtomicBool,
    reached: AtomicBool,
    /// How often the control thread was held.
    pub holds: AtomicU32,
    /// The times of the packets and frames the control thread dropped, in order.
    pub thrown: Mutex<Vec<i64>>,
}

impl FlushHold {
    pub const PATIENCE: Duration = Duration::from_millis(500);

    /// Holds the control thread's next drop until the demuxer reads past `until_us` after a
    /// seek.
    pub fn arm(&self, until_us: i64) {
        self.until_us.store(until_us, Ordering::SeqCst);
        self.sought.store(false, Ordering::SeqCst);
        self.reached.store(false, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
    }

    /// What the control thread threw away.
    pub fn thrown(&self) -> Vec<i64> {
        self.thrown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn sought(&self) {
        self.sought.store(true, Ordering::SeqCst);
    }

    fn read(&self, pts: i64) {
        if self.sought.load(Ordering::SeqCst) && pts >= self.until_us.load(Ordering::SeqCst) {
            self.reached.store(true, Ordering::SeqCst);
        }
    }

    fn dropped(&self, pts: i64) {
        if std::thread::current().name() != Some("player") {
            return;
        }
        self.thrown
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(pts);
        if !self.armed.swap(false, Ordering::SeqCst) {
            return;
        }
        self.holds.fetch_add(1, Ordering::SeqCst);
        let end = Instant::now() + Self::PATIENCE;
        while !self.reached.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A fake subtitle stream: its description (the index is set from its place) and its cues,
/// read as packets at their start times.
#[derive(Clone, Debug, Default)]
pub struct FakeSubs {
    pub stream: SubtitleStream,
    pub cues: Vec<FakeCue>,
}

/// A cue of a fake subtitle stream: a picture `width` pixels wide (which tells cues apart on
/// the plane), forced or not; a clearing display set; or a text event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FakeCue {
    pub start_us: i64,
    pub end_us: Option<i64>,
    pub width: u32,
    pub forced: bool,
    pub clear: bool,
    /// A text event of `width` letters.
    pub text: bool,
    /// The text event moves (karaoke).
    pub moving: bool,
}

/// Decodes fake cues as FFmpeg's decoders would: pictures through tern-core's palette path.
pub struct FakeSubDecoder;

impl SubtitleDecoder for FakeSubDecoder {
    type Packet = FakePacket;
    fn decode(
        &mut self,
        pkt: &FakePacket,
        _meta: &PacketMeta,
        target: &SubtitleTarget,
    ) -> Result<Vec<SubtitleEvent>, MediaError> {
        let Some(cue) = pkt.cue else {
            return Err(MediaError::new("not a subtitle packet"));
        };
        if cue.text {
            return Ok(vec![SubtitleEvent::Text(TextEvent {
                start_us: cue.start_us,
                end_us: cue.end_us,
                ass: format!(
                    "0,0,Default,,0,0,0,,{}{}",
                    if cue.moving { r"{\k10}" } else { "" },
                    "t".repeat(cue.width.max(1) as usize)
                ),
            })]);
        }
        let image = if cue.clear || cue.width == 0 {
            None
        } else {
            let indices = vec![1u8; cue.width as usize * 10];
            let rect = BitmapRect {
                x: 100,
                y: 1000,
                w: cue.width,
                h: 10,
                indices: &indices,
                linesize: cue.width as usize,
                palette: &[0, 0xffff_ffff],
                forced: cue.forced,
            };
            let map = ColourMap::new(PaletteSource::Sdr, target.output);
            compose(&[rect], (1920, 1080), target.forced_only, &map)
        };
        Ok(vec![SubtitleEvent::Picture {
            start_us: cue.start_us,
            end_us: cue.end_us,
            image,
        }])
    }
    fn flush(&mut self) {}
    fn header(&self) -> String {
        "[Script Info]".into()
    }
}

impl FakeBackend {
    pub fn new(frames: u32, rate: FrameRate) -> Self {
        FakeBackend {
            frames,
            rate,
            gop: 24,
            dynamic: Dynamic::Sdr,
            decoders: Arc::new(AtomicU32::new(0)),
            audio: None,
            bad_frames: Vec::new(),
            bad_end: false,
            nomem_frames: Vec::new(),
            nomem_from: None,
            nomem_when_full: None,
            chapters: Vec::new(),
            eld: None,
            codec: "hevc",
            software: false,
            hw_refuses: false,
            interlaced: false,
            decode_cost: Duration::ZERO,
            levers: true,
            scanout: Arc::new(MemoryAllocator::new()),
            levels: Arc::new(Mutex::new(Vec::new())),
            subtitles: Vec::new(),
            audio2: None,
            text: None,
            text_cost: Duration::ZERO,
            kept: PathBuf::from("/nonexistent/tern-kept"),
            fonts: Vec::new(),
            sup: Vec::new(),
            frames_up: None,
            flush_hold: None,
            hang: None,
            demux_hang: None,
            other: None,
            frames_alive: Arc::new(AtomicUsize::new(0)),
            at_decoder: None,
        }
    }
}

/// What the fake text renderer was given and did.
#[derive(Clone, Debug, Default)]
pub struct FakeTextLog {
    /// Each track: own styles, the fonts' count, the header's first line.
    pub tracks: Vec<(bool, usize, String)>,
    /// Events held now, and added in all.
    pub held: usize,
    pub added: usize,
    pub layouts: Vec<TextLayout>,
    /// The times rendered at.
    pub renders: Vec<i64>,
}

/// A text renderer for tests: each event that shows is a bar 10 pixels wide a letter of its
/// text and 20 high, the bars side by side at the screen's bottom; a moving event's bar
/// changes each 40 ms (its content does: the width stays).
pub struct FakeText {
    log: Arc<Mutex<FakeTextLog>>,
    events: Vec<TextEvent>,
    screen: (u32, u32),
    last: Option<String>,
    cost: Duration,
}

impl FakeText {
    pub fn new(log: Arc<Mutex<FakeTextLog>>, cost: Duration) -> FakeText {
        FakeText {
            log,
            events: Vec::new(),
            screen: (1920, 1080),
            last: None,
            cost,
        }
    }

    fn log(&self) -> MutexGuard<'_, FakeTextLog> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn dialogue_text(ass: &str) -> &str {
    ass.splitn(9, ',').nth(8).unwrap_or("")
}

impl TextRenderer for FakeText {
    fn track(&mut self, header: &str, styled: bool, fonts: &[FontFile]) {
        self.events.clear();
        self.last = None;
        let first = header.lines().next().unwrap_or("").to_string();
        let mut l = self.log();
        l.tracks.push((styled, fonts.len(), first));
        l.held = 0;
    }

    fn add(&mut self, ev: &TextEvent) {
        self.events.push(ev.clone());
        let mut l = self.log();
        l.held = self.events.len();
        l.added += 1;
    }

    fn forget(&mut self, before_us: Option<i64>) {
        match before_us {
            Some(t) => self.events.retain(|e| e.end() >= t),
            None => self.events.clear(),
        }
        self.log().held = self.events.len();
    }

    fn layout(&mut self, layout: &TextLayout) {
        self.screen = layout.screen;
        self.log().layouts.push(*layout);
    }

    fn render(&mut self, at_us: i64, force: bool, map: &ColourMap) -> Rendered {
        if !self.cost.is_zero() {
            std::thread::sleep(self.cost);
        }
        self.log().renders.push(at_us);
        let showing: Vec<&TextEvent> = self
            .events
            .iter()
            .filter(|e| e.start_us <= at_us && at_us < e.end())
            .collect();
        let key: String = showing
            .iter()
            .map(|e| {
                let moving = if e.animated() {
                    format!("@{}", (at_us - e.start_us) / 40_000)
                } else {
                    String::new()
                };
                format!("{}{moving}|", dialogue_text(&e.ass))
            })
            .collect();
        if !force && self.last.as_deref() == Some(key.as_str()) {
            return Rendered::Same;
        }
        self.last = Some(key);
        let letters: usize = showing
            .iter()
            .map(|e| {
                let t = dialogue_text(&e.ass);
                // override blocks are not letters
                t.split('{')
                    .map(|p| p.split_once('}').map_or(p, |(_, rest)| rest))
                    .map(|p| p.chars().count())
                    .sum::<usize>()
            })
            .sum();
        if letters == 0 {
            return Rendered::Picture(None);
        }
        let w = (letters as u32 * 10).min(self.screen.0);
        let h = 20u32.min(self.screen.1);
        let white = premultiply(map.map(0xffff_ffff));
        Rendered::Picture(Some(SubImage {
            canvas: Canvas::Screen,
            rect: tern_core::mode::Rect {
                x: (self.screen.0 - w) / 2,
                y: self.screen.1 - h,
                w,
                h,
            },
            pixels: vec![white; (w * h) as usize],
        }))
    }
}

/// An SRT's events as FFmpeg's subrip decoder gives them (the text after the timing line,
/// lines joined by `\N`); enough for tests.
pub fn parse_srt(text: &str) -> Vec<TextEvent> {
    let time = |t: &str| -> Option<i64> {
        let t = t.trim().replace(',', ".");
        let mut parts = t.split(':');
        let h: i64 = parts.next()?.parse().ok()?;
        let m: i64 = parts.next()?.parse().ok()?;
        let s: f64 = parts.next()?.parse().ok()?;
        Some((h * 3600 + m * 60) * 1_000_000 + (s * 1_000_000.0).round() as i64)
    };
    let mut out = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let mut lines = block.lines().skip_while(|l| !l.contains("-->"));
        let Some(timing) = lines.next() else {
            continue;
        };
        let Some((a, b)) = timing.split_once("-->") else {
            continue;
        };
        let (Some(start), Some(end)) = (time(a), time(b)) else {
            continue;
        };
        let body: Vec<&str> = lines.filter(|l| !l.trim().is_empty()).collect();
        out.push(TextEvent {
            start_us: start,
            end_us: Some(end),
            ass: format!("{},0,Default,,0,0,0,,{}", out.len(), body.join("\\N")),
        });
    }
    out
}

/// The fake file's audio stream and the sink it plays through.
#[derive(Clone)]
pub struct FakeAudio {
    pub codec: Codec,
    /// The stream's codec can be passed through (else it is a decode-only format, as AAC:
    /// its name is the codec's, lower case).
    pub bitstream: bool,
    /// FFmpeg would have a decoder for it.
    pub decodable: bool,
    /// The stream's channels (6 for AC3, else 8, by default) and FFmpeg channel mask.
    pub channels: Option<u8>,
    pub mask: u64,
    /// The channel map ALSA reads back after a decoded open (`SND_CHMAP_*`); none: the plan's.
    pub chmap: Option<Vec<u32>>,
    /// The most LPCM channels the PCM opens; more are refused, as the kernel refuses a layout
    /// it can't map (none: any).
    pub max_pcm_channels: Option<u8>,
    /// The stream's sample rate.
    pub rate: u32,
    /// Each packet's duration: 32 ms for AC3, 1/1200 s for TrueHD.
    pub packet_us: i64,
    /// The first packet's time.
    pub start_us: i64,
    /// No packets from here on (default: the video's end).
    pub end_us: Option<i64>,
    /// No packets in this span (a gap in the stream).
    pub gap_us: Option<(i64, i64)>,
    /// The packets from this time on come this much (real time) later than the video around
    /// them (a badly interleaved file, a slow source): the PCM runs dry meanwhile.
    pub late: Option<(i64, Duration)>,
    /// The packer refuses this many packets after each reset (TrueHD before a major sync).
    pub refuse_first: u32,
    /// The sink doesn't open (no HDMI audio device).
    pub open_fails: bool,
    /// The PCM pauses in the hardware (else the player drops and refills).
    pub can_pause: bool,
    /// Whether its PCM can be kept alive (rewinds, idle fill); off, it pauses and seeks as a
    /// sink without them.
    pub keep_alive: bool,
    /// How long the sink takes to open (ALSA's open and hw_params take a while).
    pub open_delay: Duration,
    /// The virtual PCM, shared with the test.
    pub pcm: Arc<Mutex<FakePcm>>,
    /// The time the PCM plays by: the fake display's clock.
    pub clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl FakeAudio {
    /// AC3 at 48 kHz from 0 to the video's end, on `clock`.
    pub fn ac3(clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        FakeAudio {
            codec: Codec::Ac3,
            bitstream: true,
            decodable: true,
            channels: None,
            mask: 0,
            chmap: None,
            max_pcm_channels: None,
            rate: 48000,
            packet_us: 32_000,
            keep_alive: false,
            start_us: 0,
            end_us: None,
            gap_us: None,
            late: None,
            refuse_first: 0,
            open_fails: false,
            can_pause: true,
            open_delay: Duration::ZERO,
            pcm: Arc::new(Mutex::new(FakePcm::default())),
            clock,
        }
    }

    /// TrueHD's small packets (1/1200 s): the queue fills in a fraction of a second.
    pub fn truehd(clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        FakeAudio {
            codec: Codec::TrueHd,
            packet_us: 833,
            ..FakeAudio::ac3(clock)
        }
    }

    /// AAC 5.1(side) at 48 kHz, 1024 samples a packet: never passed through, only decoded.
    pub fn aac(clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        FakeAudio {
            bitstream: false,
            packet_us: 21_333,
            channels: Some(6),
            mask: 0x60f,
            ..FakeAudio::ac3(clock)
        }
    }

    /// The stream's codec as FFmpeg names it ("ac3", "aac").
    pub fn name(&self) -> String {
        if self.bitstream {
            self.codec.name().to_lowercase()
        } else {
            "aac".into()
        }
    }

    /// The virtual PCM's state.
    pub fn pcm(&self) -> MutexGuard<'_, FakePcm> {
        self.pcm.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl fmt::Debug for FakeAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeAudio")
            .field("codec", &self.codec)
            .field("packet_us", &self.packet_us)
            .finish_non_exhaustive()
    }
}

/// What went into the sink, in the order it goes out on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chunk {
    /// Zero frames.
    Silence(u64),
    /// A packet's burst, by the packet's time.
    Packet(i64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FakePcmState {
    #[default]
    Prepared,
    Running,
    Paused,
    Xrun,
}

/// A PCM that plays the frames written to it at the wire rate as the clock runs, and runs
/// dry (an underrun) when they are used up, as ALSA's does with the default stop threshold.
#[derive(Debug, Default)]
pub struct FakePcm {
    /// Makes the PCM run dry once the clock passes this (a stalled writer).
    pub xrun_at_us: Option<i64>,
    /// Makes a running PCM run dry just before the next write of the stream's own audio
    /// (not idle fill): an underrun as the stream goes on after idle fill.
    pub xrun_at_audio_write: bool,
    /// With `xrun_at_audio_write`: this many writes of the stream's audio go out first.
    pub audio_writes_before_xrun: u32,
    /// With `xrun_at_audio_write`: the write that finds the PCM run dry waits until the test
    /// clears this (at most 5 s), so a pause or a seek lands before the player sees it.
    pub hold_at_xrun: bool,
    /// A rewind takes back this many frames fewer than asked (the Pi's may, when the
    /// hardware moves on between the two calls), so it cuts a burst.
    pub rewind_short: u64,
    /// After each rewind the PCM plays this much at once, as if the writer were this late
    /// before its next write (preempted, or held up by a log line): it runs dry when it holds
    /// less.
    pub late_after_rewind_us: i64,
    /// A write of the stream's own audio that follows idle fill (a hand-over: a resume, a
    /// seek's end) reaches the PCM this long (real time) after it began, for the next
    /// `handover_stalls` hand-overs, as on the Pi, where alsa-lib's iec958 plugin converts a
    /// whole write before committing it and the thread may be preempted meanwhile. The PCM
    /// plays on; when it runs dry meanwhile, it stops before the write lands, which then takes
    /// its frames without playing them (the kernel stopped the PCM, the commit came after),
    /// and the next call finds the underrun.
    pub handover_write_us: i64,
    pub handover_stalls: u32,
    /// The status read that follows a hand-over's writes comes this long (real time) after
    /// them: the thread held up once it has written the stream's audio.
    pub handover_status_us: i64,
    /// Fails every call once the clock passes this (the device went away).
    pub fail_at_us: Option<i64>,
    pub opens: u32,
    pub starts: u32,
    /// Starts of an empty PCM (ALSA answers those with -EPIPE).
    pub empty_starts: u32,
    pub underruns: u32,
    pub resets: u32,
    pub recovers: u32,
    pub hw_pauses: u32,
    /// Each open, in order: "pass AC3 48000 Hz 2 ch" or "pcm 48000 Hz 6 ch".
    pub outputs: Vec<String>,
    /// Sinks open now, and the most ever open at once (a new file's open comes after the
    /// last one's close).
    pub open_now: u32,
    pub most_open: u32,
    /// Decoded opens the PCM refused ("pcm 48000 Hz 6 ch").
    pub refused_outputs: Vec<String>,
    /// The options the last decoded open gave its decoder ("drc_scale=0"), as the Pi's sink
    /// passes them to `avcodec_open2`.
    pub decoder_options: Vec<String>,
    /// A decoded open's slot order (as read back, else planned) and the matrix to it.
    pub order: Vec<Option<Speaker>>,
    pub matrix: Option<Matrix>,
    /// The time of each packet packed.
    pub packed: Vec<i64>,
    /// Each open's start in `packed` (how many were packed before it).
    pub packed_at_open: Vec<usize>,
    /// The silences written (lead-ins and gap fills), in frames.
    pub lead_ins: Vec<u64>,
    /// Silences and packets in wire order.
    pub stream: Vec<Chunk>,
    pub written: u64,
    /// The bytes written, as the wire carries them (what a rewind took back is gone).
    pub wire: Vec<u8>,
    pub frame_bytes: usize,
    /// Idle frames written, and rewinds with the frames they took back.
    pub idle_written: u64,
    pub rewinds: u32,
    pub rewound: u64,
    /// Each rewind: the frames it took back and what it left queued.
    pub rewind_log: Vec<(u64, u64)>,
    pub state: FakePcmState,
    pub rate: u32,
    pub buffer_frames: u64,
    queued: u64,
    /// Frames played in all.
    played: u64,
    /// Since when it runs, and `played` then.
    run: Option<(i64, u64)>,
}

impl FakePcm {
    /// Frames played by `now` since the first open (the wire's bytes up to there went out).
    pub fn played_at(&mut self, now: i64) -> u64 {
        self.update(now);
        self.played
    }

    /// Plays what the time since the last look allows; runs dry when nothing is left.
    fn update(&mut self, now: i64) {
        let Some((since, played0)) = self.run else {
            return;
        };
        let mut due = played0 + ((now - since).max(0) as u64) * u64::from(self.rate) / 1_000_000;
        if self.xrun_at_us.is_some_and(|t| now >= t) {
            self.xrun_at_us = None;
            due = u64::MAX;
        }
        let more = due.saturating_sub(self.played);
        if more >= self.queued {
            self.played += self.queued;
            self.queued = 0;
            self.state = FakePcmState::Xrun;
            self.run = None;
            self.underruns += 1;
        } else {
            self.played += more;
            self.queued -= more;
        }
    }
}

pub struct FakeSink {
    audio: FakeAudio,
    rate: u32,
    channels: u8,
    /// Bytes per frame: S16 for passthrough, S32 for decoded.
    frame_bytes: usize,
    downmix: Option<Downmix>,
    name: String,
    /// What waits and what a rewind may take back, as bytes: bursts with the packet's time
    /// after the preamble (passthrough), or frames whose first word is the time (decoded).
    out: Outbox,
    wire: Option<WireFormat>,
    idle: IdleFill,
    /// Decoded audio kept alive with noise: the generator, as the Pi's sink's.
    noise: Option<IdleNoise>,
    /// The next silence packed is a lead-in.
    lead_in: bool,
    refused: u32,
    /// The last write was idle fill.
    after_idle: bool,
    /// The stream's audio was written after idle fill since the last status read.
    handover_written: bool,
}

/// What a fake rewind leaves unplayed (the Pi's sink leaves 4 ms).
const FAKE_REWIND_MARGIN_US: u64 = 2_000;

impl FakeSink {
    /// What writes, silence and rewinds come in multiples of, as the Pi's sink.
    fn align(&self) -> u64 {
        self.wire.map_or(1, |w| w.rewind_align())
    }

    /// Frames between the idle fill's boundaries, as the Pi's sink.
    fn idle_step(&self) -> usize {
        self.wire.map_or(1, |w| w.idle_unit(self.idle))
    }

    /// `frames` of the silence this sink makes up, as the Pi's sink makes it (zeros, noise,
    /// whole empty MAT bursts), and the frames between its boundaries.
    fn silence(&mut self, frames: usize, mat: bool) -> (Vec<u8>, usize) {
        let (align, fb, idle) = (self.align() as usize, self.frame_bytes, self.idle);
        let mut b = Vec::new();
        match (&self.wire, self.noise.as_mut()) {
            (Some(w), _) if mat => {
                iec61937::idle_fill(w, idle, frames, &mut b);
                (b, w.idle_unit(idle))
            }
            (None, Some(n)) => {
                n.extend(&mut b, frames * fb);
                (b, 1)
            }
            _ => {
                b.resize(frames * fb, 0);
                (b, align)
            }
        }
    }

    fn pcm(&self) -> (MutexGuard<'_, FakePcm>, i64) {
        let now = (self.audio.clock)();
        let mut p = self.audio.pcm();
        p.update(now);
        (p, now)
    }

    fn gone(&self) -> Result<(), SinkError> {
        let (p, now) = self.pcm();
        match p.fail_at_us {
            Some(t) if now >= t => Err(SinkError::Fatal("the device is gone".into())),
            _ => Ok(()),
        }
    }
}

impl AudioSink for FakeSink {
    type Packet = FakePacket;
    fn rate(&self) -> u32 {
        self.rate
    }
    fn channels(&self) -> u8 {
        self.channels
    }
    fn downmix(&self) -> Option<Downmix> {
        self.downmix
    }
    fn pack(&mut self, pkt: FakePacket, silence: u64) -> Result<u64, MediaError> {
        if self.refused < self.audio.refuse_first {
            self.refused += 1;
            return Err(MediaError::new("no major sync yet"));
        }
        let fb = self.frame_bytes;
        let align = self.align();
        let mat = self.wire.is_some() && self.idle == IdleFill::EmptyMat;
        let burst = if mat { self.idle_step() as u64 } else { 0 };
        let silence = outbox::silence_frames(silence, align, burst, self.lead_in);
        self.lead_in = false;
        if silence > 0 {
            let (b, step) = self.silence(silence as usize, mat);
            self.out.push(b, true, step);
        }
        let frames = (self.audio.packet_us as u64) * u64::from(self.rate) / 1_000_000;
        let mut b = vec![0u8; frames as usize * fb];
        let at = match &self.wire {
            Some(w) => {
                let head = [
                    iec61937::SYNC_PA,
                    iec61937::SYNC_PB,
                    u16::from(w.codec.burst_types()[0]),
                    64,
                ];
                for (i, v) in head.iter().enumerate() {
                    b[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
                }
                iec61937::BURST_HEADER_BYTES
            }
            None => 0,
        };
        if b.len() >= at + 8 {
            b[at..at + 8].copy_from_slice(&pkt.pts_us.to_le_bytes());
        }
        let step = if self.wire.is_some() { 0 } else { 1 };
        self.out.push(b, true, step);
        let mut p = self.audio.pcm();
        if silence > 0 {
            p.lead_ins.push(silence);
            p.stream.push(Chunk::Silence(silence));
        }
        p.packed.push(pkt.pts_us);
        p.stream.push(Chunk::Packet(pkt.pts_us));
        Ok(silence)
    }
    fn pending_bytes(&self) -> usize {
        self.out.pending_frames() as usize * self.frame_bytes
    }
    fn write(&mut self) -> Result<usize, SinkError> {
        self.gone()?;
        let idle = self.out.idle_first();
        let handover = !idle && self.after_idle;
        let stall = {
            let mut p = self.audio.pcm();
            if handover && p.handover_write_us > 0 && p.handover_stalls > 0 {
                p.handover_stalls -= 1;
                p.handover_write_us
            } else {
                0
            }
        };
        if stall > 0 {
            // the conversion and a preemption, while the PCM plays on
            std::thread::sleep(Duration::from_micros(stall as u64));
        }
        let (mut p, now) = self.pcm();
        if !idle && p.xrun_at_audio_write && p.state == FakePcmState::Running {
            if p.audio_writes_before_xrun > 0 {
                p.audio_writes_before_xrun -= 1;
            } else {
                p.xrun_at_audio_write = false;
                p.xrun_at_us = Some(now);
                p.update(now);
                if p.hold_at_xrun {
                    drop(p);
                    let end = Instant::now() + Duration::from_secs(5);
                    while self.audio.pcm().hold_at_xrun && Instant::now() < end {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    return Err(SinkError::Underrun);
                }
            }
        }
        // run dry during a hand-over's stalled write: it lands after the stop, unplayed
        let landed_late = stall > 0 && p.state == FakePcmState::Xrun;
        if p.state == FakePcmState::Xrun && !landed_late {
            return Err(SinkError::Underrun);
        }
        let fb = self.frame_bytes;
        let front = self.out.front_bytes();
        // at most what the Pi's sink writes at once (`outbox::WRITE_MAX_US`)
        let cap = outbox::write_cap(self.rate, self.align());
        let room = p.buffer_frames - p.queued;
        // as the Pi's sink: a burst whole, never split between two writes
        let n = self.out.write_frames(cap, room, self.align());
        if self.audio.keep_alive && !landed_late {
            p.wire.extend_from_slice(&front[..n as usize * fb]);
        }
        p.frame_bytes = fb;
        p.queued += n;
        p.written += n;
        if idle {
            p.idle_written += n;
        }
        drop(p);
        self.out.written(n);
        self.after_idle = idle;
        self.handover_written |= handover;
        Ok(n as usize)
    }
    fn start(&mut self) -> Result<(), SinkError> {
        self.gone()?;
        let (mut p, now) = self.pcm();
        match p.state {
            FakePcmState::Prepared if p.queued == 0 => {
                p.empty_starts += 1;
                Err(SinkError::Underrun)
            }
            FakePcmState::Prepared => {
                p.starts += 1;
                p.state = FakePcmState::Running;
                p.run = Some((now, p.played));
                Ok(())
            }
            other => Err(SinkError::Fatal(format!("start in state {other:?}"))),
        }
    }
    fn status(&mut self) -> Result<SinkStatus, SinkError> {
        self.gone()?;
        if std::mem::take(&mut self.handover_written) {
            let late = self.audio.pcm().handover_status_us;
            if late > 0 {
                std::thread::sleep(Duration::from_micros(late as u64));
            }
        }
        let (p, now) = self.pcm();
        // run dry, it holds only what was written after it stopped: no delay, as ALSA's
        // status gives a PCM that doesn't run
        let xrun = p.state == FakePcmState::Xrun;
        Ok(SinkStatus {
            running: p.state == FakePcmState::Running,
            xrun,
            delay_frames: if xrun { 0 } else { p.queued as i64 },
            avail_frames: p.buffer_frames - p.queued,
            tstamp_us: now,
        })
    }
    fn pause(&mut self, on: bool) -> Result<bool, MediaError> {
        if !self.audio.can_pause {
            return Ok(false);
        }
        let (mut p, now) = self.pcm();
        match (on, p.state) {
            (true, FakePcmState::Running) => {
                p.state = FakePcmState::Paused;
                p.run = None;
                p.hw_pauses += 1;
            }
            (false, FakePcmState::Paused) => {
                p.state = FakePcmState::Running;
                p.run = Some((now, p.played));
            }
            _ => {}
        }
        Ok(true)
    }
    fn reset(&mut self) -> Result<(), MediaError> {
        let (mut p, _) = self.pcm();
        p.state = FakePcmState::Prepared;
        p.queued = 0;
        p.run = None;
        p.resets += 1;
        let keep = p.buffer_frames * 2;
        drop(p);
        self.out = Outbox::new(self.frame_bytes, keep);
        self.refused = 0;
        self.after_idle = false;
        self.lead_in = true;
        Ok(())
    }
    fn recover(&mut self) -> Result<(), MediaError> {
        let (mut p, _) = self.pcm();
        p.state = FakePcmState::Prepared;
        p.queued = 0;
        p.run = None;
        p.recovers += 1;
        drop(p);
        self.out.forget_written();
        Ok(())
    }
    fn wait(&mut self, timeout: Duration) {
        std::thread::sleep(timeout.min(Duration::from_millis(5)));
    }
    fn period_frames(&self) -> u64 {
        u64::from(self.rate) / 50
    }
    fn buffer_frames(&self) -> u64 {
        self.audio.pcm().buffer_frames
    }
    fn can_keep_alive(&self) -> bool {
        self.audio.keep_alive
    }
    fn idle_name(&self) -> &'static str {
        match self.noise {
            Some(_) => PcmIdle::Noise.name(),
            None => self.idle.name(),
        }
    }
    fn idle(&mut self, frames: u64) -> u64 {
        let (n, b, step) = match &self.wire {
            Some(w) => {
                let mut b = Vec::new();
                let n = iec61937::idle_fill(w, self.idle, frames as usize, &mut b);
                (n, b, w.idle_unit(self.idle))
            }
            None => {
                let (b, step) = self.silence(frames as usize, false);
                (frames as usize, b, step)
            }
        };
        self.out.push_idle_front(b, step);
        n as u64
    }
    fn idle_unit(&self) -> u64 {
        self.idle_step() as u64
    }
    fn idle_first(&self) -> bool {
        self.out.idle_first()
    }
    fn front_started(&self) -> bool {
        self.out.front_started()
    }
    fn real_pending_frames(&self) -> u64 {
        self.out.real_pending_frames()
    }
    fn rewind(&mut self, replay: bool, keep: u64) -> Result<(u64, u64), SinkError> {
        self.gone()?;
        let (mut p, now) = self.pcm();
        let margin = (u64::from(self.rate) * FAKE_REWIND_MARGIN_US / 1_000_000).max(keep);
        let align = self.align();
        let n = self
            .out
            .rewind_to(p.queued.saturating_sub(margin))
            .saturating_sub(p.rewind_short)
            / align
            * align;
        p.queued -= n;
        let left = p.queued;
        p.rewind_log.push((n, left));
        p.written -= n;
        let wire = p.wire.len().saturating_sub(n as usize * self.frame_bytes);
        p.wire.truncate(wire);
        p.rewinds += 1;
        p.rewound += n;
        if p.late_after_rewind_us > 0
            && let Some((since, played)) = p.run
        {
            // the writer comes back this late: the PCM plays on meanwhile, or runs dry
            p.run = Some((since - p.late_after_rewind_us, played));
            p.update(now);
        }
        drop(p);
        let real = self.out.take_back(n, replay);
        self.out.drop_pending_idle();
        Ok((n, real))
    }
    fn stop_idle(&mut self) -> Result<(), MediaError> {
        let (mut p, _) = self.pcm();
        p.state = FakePcmState::Prepared;
        p.queued = 0;
        p.run = None;
        p.resets += 1;
        drop(p);
        self.out.drop_idle();
        self.after_idle = false;
        Ok(())
    }
    fn restart_packer(&mut self) -> Result<(), MediaError> {
        self.out.clear_pending();
        self.refused = 0;
        self.lead_in = true;
        Ok(())
    }
    fn describe(&self) -> String {
        format!(
            "fake PCM, {} at {} Hz x {} ch",
            self.name, self.rate, self.channels
        )
    }
}

impl Drop for FakeSink {
    fn drop(&mut self) {
        let mut p = self.audio.pcm();
        p.open_now = p.open_now.saturating_sub(1);
    }
}

pub struct FakePacket {
    pts_us: i64,
    cue: Option<FakeCue>,
    hold: Option<Arc<FlushHold>>,
}

impl FakePacket {
    /// A subtitle stream's packet carrying `cue`.
    pub fn subtitle(cue: FakeCue) -> FakePacket {
        FakePacket {
            pts_us: cue.start_us,
            cue: Some(cue),
            hold: None,
        }
    }
}

impl Drop for FakePacket {
    fn drop(&mut self) {
        if let Some(h) = &self.hold {
            h.dropped(self.pts_us);
        }
    }
}

pub struct FakeDemuxer {
    info: MediaInfo,
    next: u32,
    frames: u32,
    frame_us: i64,
    gop: u32,
    /// The audio stream's packet duration, first time and end, and the next packet's number.
    audio: Option<(i64, i64, i64)>,
    audio_gap: Option<(i64, i64)>,
    audio_late: Option<(i64, Duration)>,
    /// Until when the late audio is held back (set when the demuxer reaches it).
    late_until: Option<Instant>,
    audio_next: i64,
    audio_on: bool,
    /// The audio stream read (1, or 9 for the second).
    audio_stream: usize,
    fonts: Vec<FontFile>,
    subs: Vec<(usize, Vec<FakeCue>)>,
    sub_on: Option<usize>,
    sub_next: usize,
    hold: Option<Arc<FlushHold>>,
    stall: Option<Arc<FakeHang>>,
}

impl FakeDemuxer {
    /// A packet at `pts_us` handed out (the hold sees how far the demuxer read).
    fn packet(&self, pts_us: i64, cue: Option<FakeCue>) -> FakePacket {
        if let Some(h) = &self.hold {
            h.read(pts_us);
        }
        FakePacket {
            pts_us,
            cue,
            hold: self.hold.clone(),
        }
    }

    fn audio_pts(&mut self) -> Option<i64> {
        let (packet_us, start, end) = self.audio?;
        let mut pts = start + self.audio_next * packet_us;
        if let Some((from, to)) = self.audio_gap
            && (from..to).contains(&pts)
        {
            self.audio_next = (to - start + packet_us - 1) / packet_us;
            pts = start + self.audio_next * packet_us;
        }
        if let Some((from, wait)) = self.audio_late
            && pts >= from
        {
            let until = *self.late_until.get_or_insert_with(|| Instant::now() + wait);
            if Instant::now() < until {
                return None;
            }
        }
        (self.audio_on && pts < end).then_some(pts)
    }
}

impl Demuxer for FakeDemuxer {
    type Packet = FakePacket;
    type Params = ();
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn params(&self, _index: usize) -> Option<()> {
        Some(())
    }
    fn select(&mut self, _video: Option<usize>, audio: Option<usize>) {
        self.audio_on = self.info.audio.iter().any(|a| Some(a.index) == audio);
        self.audio_stream = audio.unwrap_or(1);
    }
    fn select_subtitle(&mut self, index: Option<usize>) {
        self.sub_on = index;
        // from the read position on, as a real demuxer's next packets
        let at = i64::from(self.next) * self.frame_us;
        if let Some((_, cues)) = self.subs.iter().find(|(i, _)| Some(*i) == index) {
            self.sub_next = cues.partition_point(|c| c.start_us < at);
        }
    }
    fn read(&mut self) -> Result<Option<(PacketMeta, FakePacket)>, MediaError> {
        if self.stall.as_ref().is_some_and(|h| h.at_open == self.next)
            && let Some(h) = self.stall.take()
        {
            h.block();
        }
        let video = (self.next < self.frames).then(|| i64::from(self.next) * self.frame_us);
        // the selected subtitle stream's next cue, when it is due before the next frame
        if let Some((index, cues)) = self.subs.iter().find(|(i, _)| Some(*i) == self.sub_on)
            && let Some(cue) = cues.get(self.sub_next).copied()
            && video.is_none_or(|v| cue.start_us <= v)
        {
            let index = *index;
            self.sub_next += 1;
            return Ok(Some((
                PacketMeta {
                    stream: index,
                    pts_us: Some(cue.start_us),
                    duration_us: cue.end_us.map_or(0, |e| e - cue.start_us),
                    key: true,
                    size: 10,
                },
                self.packet(cue.start_us, Some(cue)),
            )));
        }
        if let Some(pts_us) = self.audio_pts()
            && video.is_none_or(|v| pts_us <= v)
        {
            self.audio_next += 1;
            let duration_us = self.audio.map_or(0, |a| a.0);
            return Ok(Some((
                PacketMeta {
                    stream: self.audio_stream,
                    pts_us: Some(pts_us),
                    duration_us,
                    key: true,
                    size: 100,
                },
                self.packet(pts_us, None),
            )));
        }
        let Some(pts_us) = video else {
            // only late audio left: a slow source makes the reader wait for it
            if let Some(until) = self.late_until
                && self.audio_on
                && Instant::now() < until
            {
                std::thread::sleep(until.saturating_duration_since(Instant::now()));
                return self.read();
            }
            return Ok(None);
        };
        let key = self.next.is_multiple_of(self.gop);
        self.next += 1;
        Ok(Some((
            PacketMeta {
                stream: 0,
                pts_us: Some(pts_us),
                duration_us: self.frame_us,
                key,
                size: 1000,
            },
            self.packet(pts_us, None),
        )))
    }
    fn fonts(&mut self) -> Vec<FontFile> {
        self.fonts.clone()
    }
    fn seek(&mut self, ts_us: i64) -> Result<(), MediaError> {
        if let Some(h) = &self.hold {
            h.sought();
        }
        let frame = (ts_us.max(0) / self.frame_us.max(1)) as u32;
        self.next = frame / self.gop * self.gop;
        // the audio from the key frame on, as an interleaved file reads; a file of
        // subtitles alone (a `.sup`) from the target
        let key_us = if self.frames == 0 {
            ts_us
        } else {
            i64::from(self.next) * self.frame_us
        };
        if let Some((packet_us, start, _)) = self.audio {
            self.audio_next = (key_us - start).max(0) / packet_us.max(1);
        }
        // the subtitle packets from the key frame on
        if let Some((_, cues)) = self.subs.iter().find(|(i, _)| Some(*i) == self.sub_on) {
            self.sub_next = if self.frames == 0 {
                // a file of pictures: the one that may still show
                let after = cues.partition_point(|c| c.start_us <= key_us);
                after.saturating_sub(1)
            } else {
                cues.partition_point(|c| c.start_us < key_us)
            };
        }
        Ok(())
    }
}

pub struct FakeDecoder {
    out: VecDeque<i64>,
    eof: bool,
    n: u64,
    bad: Vec<i64>,
    bad_end: bool,
    nomem: Vec<i64>,
    nomem_from: Option<i64>,
    /// [`FakeBackend::nomem_when_full`], and whether its error waits for the next receive.
    nomem_when_full: Option<i64>,
    nomem_stored: bool,
    frame_us: i64,
    gop: i64,
    software: bool,
    /// A hardware decoder that fell back to software at its first frame.
    falls_back: bool,
    interlaced: bool,
    deinterlace: bool,
    /// The second field's frame of a deinterlaced one, out next.
    field: Option<i64>,
    cost: Duration,
    levers: bool,
    level: CatchUp,
    levels: Arc<Mutex<Vec<CatchUp>>>,
    alloc: Arc<MemoryAllocator>,
    capacity: usize,
    pool: Option<Pool>,
    frames_up: Option<Arc<Mutex<Vec<i64>>>>,
    hold: Option<Arc<FlushHold>>,
    /// [`FakeBackend::frames_alive`].
    alive: Arc<AtomicUsize>,
    /// This decoder is the stuck one ([`FakeHang`]), in its first send or in its close.
    hang: Option<Arc<FakeHang>>,
    close_hang: Option<Arc<FakeHang>>,
}

impl Drop for FakeDecoder {
    fn drop(&mut self) {
        if let Some(h) = self.close_hang.take() {
            h.block();
        }
    }
}

struct FakeFrame {
    desc: PrimeDesc,
    pts: i64,
    /// [`FakeBackend::frames_up`].
    up: Option<Arc<Mutex<Vec<i64>>>>,
    hold: Option<Arc<FlushHold>>,
    alive: Arc<AtomicUsize>,
}

impl Drop for FakeFrame {
    fn drop(&mut self) {
        self.alive.fetch_sub(1, Ordering::SeqCst);
        if let Some(h) = &self.hold {
            h.dropped(self.pts);
        }
    }
}

impl PrimeFrame for FakeFrame {
    fn desc(&self) -> &PrimeDesc {
        if let Some(up) = &self.up {
            up.lock().unwrap_or_else(|e| e.into_inner()).push(self.pts);
        }
        &self.desc
    }
}

impl FakeDecoder {
    fn hardware_frame(&self, pts: i64) -> Box<dyn PrimeFrame> {
        let col = formats::sand128_col_height(1088);
        self.alive.fetch_add(1, Ordering::SeqCst);
        Box::new(FakeFrame {
            pts,
            up: self.frames_up.clone(),
            hold: self.hold.clone(),
            alive: self.alive.clone(),
            desc: PrimeDesc {
                objects: vec![PrimeObject {
                    fd: 100 + (self.n % 8) as i32,
                    size: 1920 * 1088 * 3 / 2,
                    modifier: col,
                }],
                format: formats::NV12,
                planes: vec![
                    PrimePlane {
                        object: 0,
                        offset: 0,
                        pitch: 1920,
                    },
                    PrimePlane {
                        object: 0,
                        offset: 1088 * 128,
                        pitch: 1920,
                    },
                ],
                width: 1920,
                height: 1080,
                crop_left: 0,
                crop_top: 0,
                sar: (1, 1),
                encoding: ColorEncoding::Bt709,
                range: ColorRange::Limited,
            },
        })
    }

    /// A frame "copied" into the next free scanout buffer: its number in the first bytes.
    fn software_frame(&mut self) -> Result<Box<dyn PrimeFrame>, MediaError> {
        let pool = match &self.pool {
            Some(p) => p,
            None => {
                let layout = formats::layout(formats::YUV420, 1920, 1080)
                    .ok_or_else(|| MediaError::new("no layout"))?;
                self.pool
                    .insert(Pool::new(self.alloc.clone(), layout, self.capacity))
            }
        };
        let mut w = pool
            .take(Duration::from_secs(2))
            .map_err(|e| MediaError::new(format!("no scanout buffer: {e}")))?
            .ok_or_else(|| MediaError::new("no scanout buffer came back within 2 s"))?;
        w.bytes()[..8].copy_from_slice(&self.n.to_le_bytes());
        let f = w
            .finish(FrameMeta {
                sar: (1, 1),
                encoding: ColorEncoding::Bt709,
                range: ColorRange::Limited,
            })
            .map_err(|e| MediaError::new(e.to_string()))?;
        Ok(Box::new(f))
    }

    /// Whether the catch-up level skips this frame (every other one counts as a
    /// non-reference frame, the gop's first as the key frame).
    fn skipped(&self, pts: i64) -> bool {
        let n = pts / self.frame_us.max(1);
        let key = n % self.gop.max(1) == 0;
        if !self.levers {
            return false;
        }
        match self.level {
            CatchUp::NonRef => !key && n % 2 == 1,
            CatchUp::KeyOnly => !key,
            _ => false,
        }
    }
}

impl VideoDecoder for FakeDecoder {
    type Packet = FakePacket;
    fn send(&mut self, pkt: Option<&FakePacket>) -> Result<bool, MediaError> {
        if let Some(h) = self.hang.take() {
            h.block();
        }
        match pkt {
            None if self.bad_end => {
                return Err(MediaError::of(
                    tern_core::status::FailureKind::NotMedia,
                    None,
                    "invalid data found when processing input",
                ));
            }
            None => self.eof = true,
            Some(_) if self.out.len() >= 2 => return Ok(false),
            Some(p) if self.nomem_when_full == Some(p.pts_us) => {
                self.nomem_when_full = None;
                self.nomem_stored = true;
                return Ok(false);
            }
            Some(p)
                if self.nomem.contains(&p.pts_us)
                    || self.nomem_from.is_some_and(|f| p.pts_us >= f) =>
            {
                return Err(MediaError::of(
                    tern_core::status::FailureKind::Decoder,
                    Some(12),
                    "Cannot allocate memory",
                ));
            }
            Some(p) if self.bad.contains(&p.pts_us) => {
                return Err(MediaError::of(
                    tern_core::status::FailureKind::NotMedia,
                    None,
                    "invalid data found when processing input",
                ));
            }
            Some(p) => self.out.push_back(p.pts_us),
        }
        Ok(true)
    }
    fn receive(&mut self) -> Result<Received, MediaError> {
        if std::mem::take(&mut self.nomem_stored) {
            return Err(MediaError::of(
                tern_core::status::FailureKind::Decoder,
                Some(12),
                "Cannot allocate memory",
            ));
        }
        let (pts, second_field) = match self.field.take() {
            Some(p) => (p, true),
            None => loop {
                let Some(pts) = self.out.pop_front() else {
                    return Ok(if self.eof {
                        Received::Eof
                    } else {
                        Received::Again
                    });
                };
                if !(self.software() && self.skipped(pts)) {
                    break (pts, false);
                }
            },
        };
        self.n += 1;
        if self.n == 1 && self.falls_back {
            self.software = true;
        }
        let deinterlaced = self.software && self.interlaced && self.deinterlace;
        if deinterlaced && !second_field {
            self.field = Some(pts + self.frame_us / 2);
        }
        let frame = if self.software {
            if !second_field && !self.cost.is_zero() {
                std::thread::sleep(self.cost);
            }
            self.software_frame()?
        } else {
            self.hardware_frame(pts)
        };
        Ok(Received::Frame(Decoded {
            frame,
            pts_us: Some(pts),
            corrupt: false,
            mastering: None,
            light: None,
            interlaced: self.interlaced,
            deinterlaced,
        }))
    }
    fn flush(&mut self) {
        self.out.clear();
        self.field = None;
        self.eof = false;
    }
    fn describe(&self) -> String {
        "fake decoder".into()
    }
    fn software(&self) -> bool {
        self.software
    }
    fn label(&self) -> String {
        if self.software {
            format!(
                "software fake, 4 threads{}",
                if self.interlaced && self.deinterlace {
                    ", bwdif"
                } else {
                    ""
                }
            )
        } else {
            "hardware".into()
        }
    }
    fn decoding(&self) -> tern_core::status::Decoding {
        use tern_core::status::{Conversion, Decoding, SoftwareDecoding, Threading};
        if self.software {
            Decoding::Software(SoftwareDecoding {
                decoder: "fake".into(),
                threads: 4,
                threading: Threading::Unknown,
                conversion: Some(Conversion::Copied),
                deinterlacing: self.interlaced && self.deinterlace,
            })
        } else {
            Decoding::Hardware
        }
    }
    fn catch_up(&mut self, level: CatchUp) {
        self.level = level;
        self.levels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(level);
    }
    fn stats(&self) -> String {
        self.pool
            .as_ref()
            .map(|p| {
                let (made, free) = p.counts();
                format!(
                    "{made} of {} scanout buffers made, {free} free",
                    p.capacity()
                )
            })
            .unwrap_or_default()
    }
}

impl FakeBackend {
    /// A subtitle file of pictures beside the media: one subtitle stream, no video.
    fn pictures(&self, format: &str, codec: &str, cues: Vec<FakeCue>) -> FakeDemuxer {
        FakeDemuxer {
            info: MediaInfo {
                format: format.into(),
                subtitles: vec![SubtitleStream {
                    index: 0,
                    name: codec.into(),
                    decodable: true,
                    ..SubtitleStream::default()
                }],
                ..MediaInfo::default()
            },
            next: 0,
            frames: 0,
            frame_us: self.rate.frame_us(),
            gop: 1,
            audio: None,
            audio_gap: None,
            audio_late: None,
            late_until: None,
            audio_next: 0,
            audio_on: false,
            audio_stream: 1,
            fonts: Vec::new(),
            subs: vec![(0, cues)],
            sub_on: None,
            sub_next: 0,
            hold: None,
            stall: None,
        }
    }
}

impl Backend for FakeBackend {
    type Packet = FakePacket;
    type Params = ();
    type Demuxer = FakeDemuxer;
    type Decoder = FakeDecoder;
    type Sink = FakeSink;
    type SubDecoder = FakeSubDecoder;

    fn subtitle_decoder(&self, _params: &()) -> Result<FakeSubDecoder, MediaError> {
        Ok(FakeSubDecoder)
    }

    fn open(&self, path: &Path) -> Result<FakeDemuxer, MediaError> {
        if path.extension().is_some_and(|e| e == "broken") {
            return Err(MediaError::of(
                tern_core::status::FailureKind::NotMedia,
                None,
                "invalid data found when processing input",
            ));
        }
        let file = self
            .other
            .filter(|_| path.file_stem().is_some_and(|n| n == "other"))
            .unwrap_or(FakeOther {
                rate: self.rate,
                dynamic: self.dynamic,
                light: None,
                size: (1920, 1080),
            });
        let frame_us = file.rate.frame_us();
        if path.extension().is_some_and(|e| e == "sup") {
            // a PGS file beside the media
            return Ok(self.pictures("sup", "hdmv_pgs_subtitle", self.sup.clone()));
        }
        Ok(FakeDemuxer {
            info: MediaInfo {
                format: "fake".into(),
                start_us: 0,
                duration_us: i64::from(self.frames) * frame_us,
                video: Some(VideoStream {
                    index: 0,
                    codec: self.codec.into(),
                    hevc: self.codec == "hevc",
                    width: file.size.0,
                    height: file.size.1,
                    rate: file.rate,
                    bit_depth: 8,
                    dynamic: file.dynamic,
                    mastering: None,
                    light: file.light,
                    dovi: None,
                    sar: (1, 1),
                    // untagged but for the transfer its dynamic implies
                    colour: tern_core::colour::ColourTags {
                        transfer: match file.dynamic {
                            Dynamic::Sdr => tern_core::colour::Transfer::Unspecified,
                            Dynamic::Hdr10 => tern_core::colour::Transfer::Pq,
                            Dynamic::Hlg => tern_core::colour::Transfer::Hlg,
                        },
                        ..tern_core::colour::ColourTags::default()
                    },
                }),
                audio: self
                    .audio
                    .iter()
                    .map(|a| AudioStream {
                        index: 1,
                        name: a.name(),
                        codec: a.bitstream.then_some(a.codec),
                        decodable: a.decodable,
                        channel_mask: a.mask,
                        rate: a.rate,
                        channels: a
                            .channels
                            .unwrap_or(if a.codec == Codec::Ac3 { 6 } else { 8 }),
                        atmos: false,
                        default: true,
                        language: "eng".into(),
                        ..AudioStream::default()
                    })
                    .chain(self.audio2.iter().map(|a| AudioStream {
                        index: 9,
                        name: a.name(),
                        codec: a.bitstream.then_some(a.codec),
                        decodable: a.decodable,
                        channel_mask: a.mask,
                        rate: a.rate,
                        channels: a.channels.unwrap_or(6),
                        language: "ger".into(),
                        ..AudioStream::default()
                    }))
                    .collect(),
                subtitles: self
                    .subtitles
                    .iter()
                    .enumerate()
                    .map(|(i, s)| SubtitleStream {
                        index: 2 + i,
                        ..s.stream.clone()
                    })
                    .collect(),
                chapters: self.chapters.clone().into(),
            },
            next: 0,
            frames: self.frames,
            frame_us,
            gop: self.gop.max(1),
            audio: self.audio.as_ref().map(|a| {
                let end = a.end_us.unwrap_or(i64::from(self.frames) * frame_us);
                (a.packet_us.max(1), a.start_us, end)
            }),
            audio_gap: self.audio.as_ref().and_then(|a| a.gap_us),
            audio_late: self.audio.as_ref().and_then(|a| a.late),
            late_until: None,
            audio_next: 0,
            audio_on: false,
            audio_stream: 1,
            fonts: self.fonts.clone(),
            subs: self
                .subtitles
                .iter()
                .enumerate()
                .map(|(i, s)| (2 + i, s.cues.clone()))
                .collect(),
            sub_on: None,
            sub_next: 0,
            hold: self.flush_hold.clone(),
            stall: self.demux_hang.clone(),
        })
    }

    fn decoder(&self, _params: &(), settings: &Settings) -> Result<FakeDecoder, MediaError> {
        // as the Pi's backend for a codec it has no decoder for, and for a decoder that
        // fails to open (the HEVC block busy)
        if let Some(f) = &self.at_decoder {
            f();
        }
        let code = match self.codec {
            "unsupported" => Some(-38),
            "busy" => Some(-16),
            _ => None,
        };
        if let Some(code) = code {
            let (kind, errno) = crate::backend::decoder_failure(code);
            return Err(MediaError::of(kind, errno, "the video decoder didn't open"));
        }
        let n = self.decoders.fetch_add(1, Ordering::Relaxed) + 1;
        let hang = self.hang.clone().filter(|h| h.at_open == n);
        let (hang, close_hang) = match hang {
            Some(h) if h.at_close => (None, Some(h)),
            h => (h, None),
        };
        let frame_us = self.rate.frame_us();
        let hevc = self.codec == "hevc";
        Ok(FakeDecoder {
            out: VecDeque::new(),
            eof: false,
            n: 0,
            bad: self
                .bad_frames
                .iter()
                .map(|&n| i64::from(n) * frame_us)
                .collect(),
            bad_end: self.bad_end,
            nomem: self
                .nomem_frames
                .iter()
                .map(|&n| i64::from(n) * frame_us)
                .collect(),
            nomem_from: self.nomem_from.map(|n| i64::from(n) * frame_us),
            nomem_when_full: self.nomem_when_full.map(|n| i64::from(n) * frame_us),
            nomem_stored: false,
            frame_us,
            gop: i64::from(self.gop.max(1)),
            software: self.software || !hevc,
            falls_back: hevc && self.hw_refuses,
            interlaced: self.interlaced,
            deinterlace: settings.deinterlace,
            field: None,
            cost: self.decode_cost,
            levers: self.levers,
            level: CatchUp::Off,
            levels: self.levels.clone(),
            alloc: self.scanout.clone(),
            capacity: settings.frame_queue + 4,
            pool: None,
            frames_up: self.frames_up.clone(),
            hold: self.flush_hold.clone(),
            alive: self.frames_alive.clone(),
            hang,
            close_hang,
        })
    }

    fn sink(
        &self,
        _params: &(),
        output: &Output,
        settings: &Settings,
    ) -> Result<FakeSink, MediaError> {
        let Some(audio) = self.audio.clone() else {
            return Err(MediaError::new("the fake file has no audio"));
        };
        if audio.open_fails {
            return Err(MediaError::new("no such device"));
        }
        if !audio.open_delay.is_zero() {
            std::thread::sleep(audio.open_delay);
        }
        // a decoded open goes through the same retry as the Pi's
        let opened = match output {
            Output::Pass(w) => Output::Pass(*w),
            Output::Pcm(plan) => {
                let ((), plan) = open_pcm(plan, |p| match audio.max_pcm_channels {
                    Some(max) if p.channels > max => {
                        let what = format!("pcm {} Hz {} ch", p.rate, p.channels);
                        audio.pcm().refused_outputs.push(what);
                        Err(MediaError::new("Not able to map channels to speakers"))
                    }
                    _ => Ok(()),
                })?;
                Output::Pcm(plan)
            }
        };
        let output = &opened;
        let (rate, channels, frame_bytes, name, downmix) = match output {
            Output::Pass(w) => (
                w.rate,
                w.channels,
                usize::from(w.channels) * 2,
                format!("pass {}", w.codec.name()),
                None,
            ),
            Output::Pcm(p) => (
                p.rate,
                p.channels,
                usize::from(p.channels) * 4,
                "pcm".to_string(),
                p.mix,
            ),
        };
        {
            let mut p = audio.pcm();
            p.opens += 1;
            p.open_now += 1;
            let at = p.packed.len();
            p.packed_at_open.push(at);
            p.most_open = p.most_open.max(p.open_now);
            p.outputs.push(format!("{name} {rate} Hz {channels} ch"));
            if let Output::Pcm(plan) = output {
                p.decoder_options = pcm::decoder_options(&audio.name(), settings.audio_drc)
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                let (order, _) = pcm::routing(plan, audio.chmap.as_deref());
                p.matrix = Some(pcm::matrix(&plan.source, &order));
                p.order = order;
            }
            p.rate = rate;
            p.buffer_frames = u64::from(rate) / 2;
            p.state = FakePcmState::Prepared;
            p.queued = 0;
            p.run = None;
        }
        Ok(FakeSink {
            audio,
            rate,
            channels,
            frame_bytes,
            name,
            downmix,
            out: Outbox::new(frame_bytes, u64::from(rate)),
            wire: match output {
                Output::Pass(w) => Some(*w),
                Output::Pcm(_) => None,
            },
            idle: idle_fill_for(settings, output).0,
            // decoded audio is S32 here as on the Pi
            noise: match idle_fill_for(settings, output).1 {
                true => pcm_noise(4, 32).ok(),
                false => None,
            },
            lead_in: true,
            refused: 0,
            after_idle: false,
            handover_written: false,
        })
    }

    fn eld(&self, _settings: &Settings) -> Result<Vec<u8>, MediaError> {
        self.eld
            .clone()
            .ok_or_else(|| MediaError::new("no ELD in the fake"))
    }

    fn text_renderer(&self) -> Option<Box<dyn TextRenderer>> {
        self.text.as_ref().map(|log| {
            Box::new(FakeText::new(log.clone(), self.text_cost)) as Box<dyn TextRenderer>
        })
    }

    fn kept_subtitles(&self) -> &Path {
        &self.kept
    }

    /// The pair read with the reader the Pi's backend has (`tern_core::vobsub`): each
    /// picture a cue without an end, as wide as it has bytes, forced when its last byte is 1.
    fn open_vobsub(&self, idx: &Path, sub: &Path, stream: u8) -> Result<FakeDemuxer, MediaError> {
        let failed = |e: std::io::Error| MediaError::new(e.to_string());
        let (_, mut pictures) = tern_core::vobsub::open(idx, sub, stream).map_err(failed)?;
        let mut cues = Vec::new();
        while let Some((start_us, bytes)) = pictures.read().map_err(failed)? {
            cues.push(FakeCue {
                start_us,
                width: bytes.len() as u32,
                forced: bytes.last() == Some(&1),
                ..FakeCue::default()
            });
        }
        Ok(self.pictures("vobsub", "dvd_subtitle", cues))
    }

    /// Reads the file as the Pi's backend does (read-only, the size capped, the text
    /// decoded), and its events with [`parse_srt`].
    fn external_text(&self, path: &Path, language: &str) -> Result<ExternalText, MediaError> {
        use std::io::Read;
        let mut f = MediaFile::open(path).map_err(|e| MediaError::new(e.to_string()))?;
        let mut bytes = Vec::new();
        f.by_ref()
            .take(subfile::MAX_TEXT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| MediaError::new(e.to_string()))?;
        if bytes.len() as u64 > subfile::MAX_TEXT_BYTES {
            return Err(MediaError::new("larger than a subtitle file is"));
        }
        let (text, charset) = subfile::decode_text(&bytes, language);
        Ok(ExternalText {
            header: String::new(),
            events: parse_srt(&text),
            charset,
        })
    }
}
