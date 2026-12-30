// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The display: one connector, its CRTC, the video plane, the subtitle plane and the UI
//! plane, and the one path every atomic commit takes (modesets with the HDR properties, video
//! frames, subtitle pictures, UI buffers).
//!
//! Planes, bottom to top, each with its zpos given: the video (the primary, 0; or an overlay,
//! 1), the subtitles (the next), the UI (the top). The Pi 5 has 16 overlays per CRTC
//! (vc4_plane.c `VC4_NUM_OVERLAY_PLANES`), so the subtitle plane is always there on it; with
//! no third plane the subtitles are not shown (said once at open).
//!
//! Threads: the player's presenter calls [`Display::present`], [`Display::idle_refresh`] and
//! [`Display::wait_event`] once per refresh while a file is open ("driven"); the UI calls
//! [`Display::ui_surface`] and [`Display::submit_ui`], whose change goes out with the
//! presenter's next commit while driven, or in a commit of its own otherwise; the player's
//! control thread calls [`Display::set_output`], [`Display::hold_output`] and
//! [`Display::restore_ui`] while the presenter is stopped. A mutex keeps it one path.
//! [`Display::wait_event`] doesn't hold it while it waits; a blocking commit (a modeset, the
//! UI's own commit, the video plane going off) does, for up to a refresh or two, and so does
//! the wait for an outstanding flip before one (at most 200 ms). [`Display::now_us`] reads the
//! clock without it, so the audio thread is never held up by the display.
//!
//! Hot-plug: the screen's thread calls [`Display::hotplug`] when the kernel reports one (a
//! TV coming on or going to standby, a new EDID). The connector is probed on a handle of its
//! own, without the lock; what follows is decided by [`plan_hotplug`].

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::os::fd::{OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use std::sync::Arc;
use tern_core::edid::{self, Edid};
use tern_core::hdr::HdrMetadata;
use tern_core::mode::{
    ModeKey, ModeTiming, Rect, UiModeOutcome, auto_ui_index, fit_rect, ui_mode_for,
};
use tern_core::settings::{IdleVblank, Settings, VideoPlane};
use tern_core::status::{DisplayInfo, Dynamic};
use tern_core::subtitle::{self, Canvas, SubImage};

use crate::device::*;
use crate::formats::{self, fourcc_name, modifier_name};
use crate::sys;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("display: {}", format!($($arg)*)) };
}

pub(crate) mod gpu;
pub(crate) mod tap;

/// What the display needs of the settings.
#[derive(Clone, Debug)]
pub struct DisplayConfig {
    pub connector: String,
    pub video_plane: VideoPlane,
    pub ui_size: (u32, u32),
    /// The UI mode the settings ask for (`Settings::ui_mode`); `None`: Auto's mode (the TV's
    /// best up to 1080p60, `tern_core::mode::auto_ui_index`), at the take-over and at each new
    /// connection. [`Display::set_ui_mode`] changes it.
    pub ui_mode: Option<ModeKey>,
    pub sdr_colorspace: String,
    pub sdr_max_bpc: u8,
    pub idle_vblank: IdleVblank,
    pub trace: bool,
    /// While the connector has no EDID, how often [`Display::recheck`] looks; zero: never.
    pub edid_recheck: Duration,
}

impl DisplayConfig {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            connector: s.connector.clone(),
            video_plane: s.video_plane,
            ui_size: s.ui_size,
            ui_mode: s.ui_mode,
            sdr_colorspace: s.sdr_colorspace.clone(),
            sdr_max_bpc: s.sdr_max_bpc,
            idle_vblank: s.idle_vblank,
            trace: s.trace_frames,
            edid_recheck: s.edid_recheck,
        }
    }
}

#[derive(Debug)]
pub enum DisplayError {
    Io(&'static str, io::Error),
    NoConnector {
        wanted: String,
        found: Vec<String>,
    },
    NoCrtc,
    NoPlane(&'static str),
    /// A commit is still waiting for its flip.
    Busy,
    /// HDR was asked for and the connector has no `HDR_OUTPUT_METADATA`.
    NoHdrProperty,
    /// The kernel refused the commit (`TEST_ONLY` or the real one).
    Rejected(&'static str, io::Error),
    Unsupported(String),
}

impl fmt::Display for DisplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DisplayError::Io(what, e) => write!(f, "{what}: {e}"),
            DisplayError::NoConnector { wanted, found } => {
                write!(f, "no connector {wanted} (found: {})", found.join(", "))
            }
            DisplayError::NoCrtc => f.write_str("no CRTC can drive the connector"),
            DisplayError::NoPlane(what) => write!(f, "no plane for {what}"),
            DisplayError::Busy => f.write_str("a commit is still waiting for its flip"),
            DisplayError::NoHdrProperty => f.write_str("the connector has no HDR_OUTPUT_METADATA"),
            DisplayError::Rejected(what, e) => write!(f, "{what} refused: {e}"),
            DisplayError::Unsupported(what) => f.write_str(what),
        }
    }
}

impl std::error::Error for DisplayError {}

/// What the player asks of the output for one file.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputRequest {
    pub mode: ModeTiming,
    pub dynamic: Dynamic,
    /// `None` for SDR: the property is set to 0, no HDR infoframe.
    pub hdr: Option<HdrMetadata>,
    pub max_bpc: u8,
    /// The connector's `Colorspace` by name ("BT2020_RGB", "Default").
    pub colorspace: String,
}

/// The output as set.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputState {
    pub mode: ModeTiming,
    pub dynamic: Dynamic,
    pub hdr: Option<HdrMetadata>,
    /// `None` when the connector has no such property.
    pub max_bpc: Option<u8>,
    pub colorspace: Option<String>,
}

/// One completed flip or vblank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlipInfo {
    pub sequence: u32,
    pub time_us: i64,
    /// It completed a commit (not only a vblank request).
    pub flip: bool,
    /// That commit put a new video frame on screen.
    pub new_frame: bool,
}

/// The curve the UI must draw its greys through so they look right on the output
/// (docs/tern-shell/architecture.md: an sRGB UI on a PQ output glares).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiTransfer {
    Sdr,
    Pq,
    Hlg,
}

/// What a hot-plug found and what the display did about it ([`Display::hotplug`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Hotplug {
    /// The same sink as before (the same EDID and modes): nothing to do.
    Unchanged,
    /// No EDID (the TV is off, in standby, or unplugged): the mode, the modes and the last
    /// EDID are kept; the screen doesn't fall back to the kernel's no-EDID modes.
    NoSink { connection: Connection },
    /// A new sink, or a new EDID: its modes are the display's now, and `ui` the UI mode (the
    /// settings' choice if it lists it, else Auto's mode). `switched`: the screen went
    /// to it at once (the file list); else a file plays and the UI mode comes with its end.
    NewSink { ui: ModeTiming, switched: bool },
    /// A new sink whose modes lack the mode the playing file is shown in: the file should
    /// stop (its teardown puts the screen in the new UI mode, `ui`).
    PlayingModeGone { playing: ModeTiming, ui: ModeTiming },
}

/// What to do about a probed connector ([`plan_hotplug`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotplugPlan {
    Unchanged,
    NoSink,
    /// Take the new modes, with `ui` (an index into them) as the UI mode; `switch`: go to it
    /// now.
    Adopt {
        ui: usize,
        switch: bool,
    },
    /// Take the new modes; the playing file's mode is not among them.
    PlayingModeGone {
        ui: usize,
    },
}

/// What a hot-plug changes. `known`: the connector as last taken; `found`: as probed now;
/// `output`: the mode on screen; `playing`: a file's output is set (its mode is the file's);
/// `wish`: the UI mode the settings ask for (none: Auto's, the best up to 1080p60).
///
/// - No EDID (or not connected, or no modes): nothing changes. A TV in standby or switched
///   off often keeps hot plug up but answers no EDID, and the kernel then lists its
///   fallback modes (1024x768 and below); taking those would drop the screen to 1024x768
///   each time the TV sleeps.
/// - The same EDID and modes: nothing changes.
/// - A new EDID: its modes are taken, and the UI mode is the settings' choice when the sink
///   lists it, else Auto's mode (`tern_core::mode::ui_mode_for`, `auto_ui_index`). On
///   the file list the screen goes there if it isn't already; while a file plays it stays in
///   the file's mode as long as the new modes have it, and the UI mode comes with the file's
///   end.
pub fn plan_hotplug(
    known: &ConnectorInfo,
    found: &ConnectorInfo,
    output: &ModeTiming,
    playing: bool,
    wish: Option<ModeKey>,
) -> HotplugPlan {
    if !has_edid(found) || found.modes.is_empty() {
        return HotplugPlan::NoSink;
    }
    if found.edid == known.edid && found.modes == known.modes {
        return HotplugPlan::Unchanged;
    }
    let ui = ui_mode_for(&found.modes, wish).map_or(0, |(i, _)| i);
    if playing {
        if found.modes.iter().any(|m| same_timing(m, output)) {
            HotplugPlan::Adopt { ui, switch: false }
        } else {
            HotplugPlan::PlayingModeGone { ui }
        }
    } else {
        HotplugPlan::Adopt {
            ui,
            switch: found.modes.get(ui).is_none_or(|m| !same_timing(m, output)),
        }
    }
}

/// Whether a connector shows a sink: connected, with an EDID.
fn has_edid(c: &ConnectorInfo) -> bool {
    c.connection == Connection::Connected && c.edid.as_ref().is_some_and(|e| !e.is_empty())
}

/// The sink in a line: connection, EDID (maker and name), modes.
fn describe_sink(c: &ConnectorInfo) -> String {
    let edid = match c.edid.as_deref() {
        None | Some([]) => "no EDID".to_string(),
        Some(bytes) => match edid::parse(bytes) {
            Ok(e) => format!(
                "EDID {} bytes ({} {})",
                bytes.len(),
                e.manufacturer,
                e.monitor_name.as_deref().unwrap_or("?")
            ),
            Err(err) => format!("EDID {} bytes ({err})", bytes.len()),
        },
    };
    let preferred = c
        .modes
        .iter()
        .find(|m| m.preferred())
        .map_or("none".to_string(), |m| m.to_string());
    format!(
        "{:?}, {edid}, {} modes, preferred {preferred}",
        c.connection,
        c.modes.len()
    )
}

/// A UI buffer lent to the UI to draw into: ARGB8888, premultiplied alpha, linear. Give it
/// back with [`Display::submit_ui`]; dropped instead, it goes back unshown.
pub struct UiSurface<'a> {
    display: &'a Display,
    slot: usize,
    buf: Option<Box<dyn DumbBuffer>>,
}

impl UiSurface<'_> {
    pub fn width(&self) -> u32 {
        self.buf.as_ref().map_or(0, |b| b.width())
    }

    pub fn height(&self) -> u32 {
        self.buf.as_ref().map_or(0, |b| b.height())
    }

    /// Bytes per row.
    pub fn stride(&self) -> u32 {
        self.buf.as_ref().map_or(0, |b| b.stride())
    }

    pub fn pixels(&mut self) -> &mut [u8] {
        match self.buf.as_mut() {
            Some(b) => b.pixels(),
            None => &mut [],
        }
    }
}

impl Drop for UiSurface<'_> {
    fn drop(&mut self) {
        if let Some(buf) = self.buf.take() {
            let mut g = self.display.lock();
            if let Some(s) = g.ui.get_mut(self.slot) {
                s.buf = Some(buf);
                s.state = UiState::Free;
            }
        }
    }
}

/// A subtitle picture in a buffer of its own (ARGB8888, premultiplied, linear), made ahead of
/// time by [`Display::subtitle_buffer`] and shown with [`Display::show_subtitle`]. The plane
/// scales it from its canvas to the mode (`tern_core::subtitle::place`). Shared: the
/// player's cue list and the display each hold it while they need it; the buffer goes when
/// the last lets go (never while on screen: the display holds it until a flip replaces it).
pub struct SubtitleBuffer {
    /// Held for its framebuffer; behind a lock only so the buffer can be shared.
    #[allow(dead_code)]
    buf: Mutex<Box<dyn DumbBuffer>>,
    fb: u32,
    canvas: Canvas,
    rect: Rect,
}

impl SubtitleBuffer {
    pub fn width(&self) -> u32 {
        self.rect.w
    }

    pub fn height(&self) -> u32 {
        self.rect.h
    }
}

impl fmt::Debug for SubtitleBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "subtitle {}x{}+{}+{} on {:?}, framebuffer {}",
            self.rect.w, self.rect.h, self.rect.x, self.rect.y, self.canvas, self.fb
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiState {
    Free,
    Lent,
    /// Submitted, waiting for a commit.
    Pending,
    /// Committed, waiting for the flip.
    InFlight,
    OnScreen,
    /// Submitted on the GPU path, waiting for its fence or its target flip ([`gpu`]).
    Fenced,
}

struct UiSlot {
    buf: Option<Box<dyn DumbBuffer>>,
    fb: u32,
    width: u32,
    height: u32,
    state: UiState,
    /// The core's own dma-buf of it, made when it is first lent to a GPU front end.
    export: Option<OwnedFd>,
    /// The GPU's fence for it while [`UiState::Fenced`]; closed once it has signalled.
    fence: Option<OwnedFd>,
    /// The flip a GPU submission is meant for (none: a CPU frame).
    target: Option<u64>,
    /// When a GPU submission for the next flip was taken (`CLOCK_MONOTONIC` µs): its lateness
    /// is measured from it.
    next_since: Option<i64>,
}

/// A frame on the video plane with its framebuffer.
struct Shown {
    /// Dropping it gives the buffer back to the decoder (unless a tap holds it too).
    frame: tap::Held,
    fb: u32,
    /// Its number among the frames shown, and the flip it went on screen at (for the tap).
    picture: u64,
    at: Option<gpu::GpuFlip>,
}

impl Shown {
    fn new(frame: Box<dyn PrimeFrame>, fb: u32, picture: u64) -> Shown {
        Shown {
            frame: tap::Held::Own(frame),
            fb,
            picture,
            at: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    flip: bool,
    new_frame: bool,
    since: Instant,
    /// The tag its event must carry: a request given up on may still send its event, which
    /// must not complete the next one (releasing a frame still scanned out).
    tag: u64,
}

/// What makes a decoded picture the same buffer as one imported before: the dma-bufs'
/// inodes (the kernel's identity for a buffer, whatever fd it arrives on) and the layout.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BufferId {
    inodes: [u64; 4],
    format: u32,
    modifier: u64,
    width: u32,
    height: u32,
    offsets: [u32; 4],
    pitches: [u32; 4],
}

/// The framebuffers made from the decoder's buffers, by buffer identity.
///
/// Why Tern keeps them: the V4L2 decoder decodes into a small fixed pool of dma-bufs and
/// hands each picture out as a new fd onto one of them, so the same few buffers come back
/// every few frames under different fds. Importing (`drmPrimeFDToHandle` plus
/// `drmModeAddFB2WithModifiers`) costs ioctls and a GEM handle per frame, and removing a
/// framebuffer the CRTC still scans out stalls or blanks the plane, so each buffer is
/// imported once, the first time it is seen, and its framebuffer reused while the decoder
/// lives. The fd number can't be the key (fds are reused for other buffers), the inode can.
/// A framebuffer pins its buffer's memory, so all of them are retired when the decoder
/// closes, and each is removed only once no commit shows it.
#[derive(Default)]
struct ImportedFrames {
    by_buffer: HashMap<BufferId, (u32, u64)>,
    tick: u64,
    /// Framebuffers out of use, removed once no commit shows them.
    retired: Vec<u32>,
    imports: u64,
    hits: u64,
}

/// More buffers than any decoder pool holds; past it the least recently shown is retired.
const MAX_IMPORTED: usize = 48;

impl ImportedFrames {
    /// The framebuffer for `desc`'s buffer, imported now if it is new.
    fn framebuffer_for(
        &mut self,
        dev: &mut dyn Device,
        desc: &PrimeDesc,
        in_use: &[u32],
    ) -> Result<u32, DisplayError> {
        let mut key = BufferId {
            inodes: [0; 4],
            format: desc.format,
            modifier: desc.objects.first().map_or(0, |o| o.modifier),
            width: desc.width + desc.crop_left,
            height: desc.height + desc.crop_top,
            offsets: [0; 4],
            pitches: [0; 4],
        };
        for (i, o) in desc.objects.iter().take(4).enumerate() {
            key.inodes[i] = dev
                .buffer_key(o.fd)
                .map_err(|e| DisplayError::Io("fstat on a dma-buf", e))?;
        }
        for (i, p) in desc.planes.iter().take(4).enumerate() {
            key.offsets[i] = p.offset;
            key.pitches[i] = p.pitch;
        }
        self.tick += 1;
        if let Some(entry) = self.by_buffer.get_mut(&key) {
            entry.1 = self.tick;
            self.hits += 1;
            return Ok(entry.0);
        }
        let fb = dev
            .add_prime_fb(desc)
            .map_err(|e| DisplayError::Io("importing a frame (AddFB2)", e))?;
        self.imports += 1;
        log!(
            "framebuffer {fb} for a new decoder buffer: {} {} {}x{} ({} imported, {} cached)",
            fourcc_name(desc.format),
            modifier_name(key.modifier),
            key.width,
            key.height,
            self.imports,
            self.by_buffer.len() + 1
        );
        self.by_buffer.insert(key, (fb, self.tick));
        if self.by_buffer.len() > MAX_IMPORTED {
            // the least recently used that nothing shows
            if let Some(old) = self
                .by_buffer
                .iter()
                .filter(|(_, (f, _))| !in_use.contains(f) && *f != fb)
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| k.clone())
                && let Some((f, _)) = self.by_buffer.remove(&old)
            {
                self.retired.push(f);
            }
        }
        Ok(fb)
    }

    /// Retires every framebuffer (the decoder closes); those on screen go once off it.
    fn retire_all(&mut self) {
        for (_, (fb, _)) in self.by_buffer.drain() {
            self.retired.push(fb);
        }
    }

    /// Removes the retired framebuffers that no commit shows any more.
    fn remove_retired(&mut self, dev: &mut dyn Device, in_use: &[u32]) {
        let mut keep = Vec::new();
        for fb in self.retired.drain(..) {
            if in_use.contains(&fb) {
                keep.push(fb);
            } else if let Err(e) = dev.remove_fb(fb) {
                log!("removing framebuffer {fb} failed: {e}");
            }
        }
        self.retired = keep;
    }
}

/// Property ids of the objects the display drives, looked up once.
struct Inner {
    dev: Box<dyn Device>,
    cfg: DisplayConfig,
    driver: String,
    conn: ConnectorInfo,
    crtc: CrtcInfo,
    video_plane: PlaneInfo,
    ui_plane: Option<PlaneInfo>,
    /// The plane between the video and the UI for subtitles; none without a third plane.
    sub_plane: Option<PlaneInfo>,
    /// The subtitle plane's next change: show a picture, or nothing.
    sub_change: Option<Option<Arc<SubtitleBuffer>>>,
    /// What the last commit put on the subtitle plane.
    sub_shown: Option<Arc<SubtitleBuffer>>,
    /// Pictures replaced by the last commit, held until its flip.
    sub_old: Vec<Arc<SubtitleBuffer>>,
    sub_enabled: bool,
    /// A subtitle picture was refused this file (said once).
    sub_refused: bool,
    /// The last video frame's size and sample aspect, for placing bitmap subtitles.
    video_geom: Option<(u32, u32, (u32, u32))>,
    /// Planes that were on our CRTC at start (the console's), kept off.
    other_planes: Vec<PlaneInfo>,
    modes: Vec<ModeTiming>,
    ui_mode: usize,
    /// The UI mode the settings ask for, and what became of it: `None` until it is tried
    /// against a TV's modes (at the take-over, [`Display::set_ui_mode`] or a new sink). It is
    /// tried once each time: a refused choice is not tried again until it changes or a new
    /// sink comes.
    ui_wish: Option<ModeKey>,
    ui_outcome: Option<UiModeOutcome>,
    /// The modes are a sink's (read with an EDID), not the kernel's no-EDID list.
    sink_modes: bool,
    output: OutputState,
    /// A file's output is set (`set_output` until `restore_ui`).
    file_output: bool,
    /// That output is kept with no file playing in it ([`Display::hold_output`]). Changed
    /// under the display's lock only; shared so [`Display::output_held`] needs none.
    held: Arc<AtomicBool>,
    /// The connector had an EDID at its last reading (open, a hot-plug, a re-check).
    has_edid: bool,
    /// The EDID of a sink the switch to whose mode the kernel refused: the next tries
    /// (each look) are made without saying it all again.
    refused: Option<Vec<u8>>,
    mode_blob: Option<u32>,
    hdr_blob: Option<u32>,
    imported: ImportedFrames,
    on_screen: Option<Shown>,
    pending: Option<Shown>,
    plane_color: Option<(ColorEncoding, ColorRange)>,
    flip: Option<Pending>,
    driven: bool,
    ui: Vec<UiSlot>,
    /// The UI plane's next change: show a slot, or hide (`None`).
    ui_change: Option<Option<usize>>,
    ui_enabled: bool,
    commits: u64,
    /// The last tag given to a request that sends an event.
    last_tag: u64,
    failed_commits: u64,
    /// The UI buffers' set, as the GPU path names it: one per display, as the buffers are
    /// made once and kept through every mode (they are the UI's size, which the plane
    /// scales).
    ui_set: u64,
    /// The GPU path while a set is lent ([`gpu`]); none on the CPU path.
    gpu: Option<gpu::Lent>,
    /// The display's flips, counted for the GPU path (kept on both paths).
    flips: gpu::FlipClock,
    gpu_counters: gpu::GpuCounters,
    /// Wakes a GPU front end waiting in [`Display::gpu_next`].
    gpu_wake: Arc<Condvar>,
    /// The video tap while it is on ([`tap`]), its counts on both paths, and the stream's
    /// colour for it.
    tap: Option<tap::Tap>,
    tap_counts: tap::TapCounts,
    video_colour: Option<tap::VideoColour>,
}

pub struct Display {
    inner: Mutex<Inner>,
    /// [`Inner::held`], for reading.
    held: Arc<AtomicBool>,
    /// Makes the subtitles' buffers without `inner`'s lock.
    dumbs: Box<dyn DumbMaker>,
    event_fd: Option<RawFd>,
    conn_id: u32,
    /// Probes the connector after a hot-plug, without `inner`'s lock.
    probe: Mutex<Box<dyn ConnectorProbe>>,
    /// When a look found the DDC bus answering but the probe no EDID (hot plug down, an
    /// EDID the kernel doesn't take), and the wait before the next probe: twice the look's
    /// interval, doubling to [`FUTILE_PROBE_MAX_GAP`] (each probe costs a kernel log line).
    futile_probe: Mutex<Option<(Instant, Duration)>>,
}

/// See [`Display::recheck`].
const FUTILE_PROBE_MAX_GAP: Duration = Duration::from_secs(60);

fn same_timing(a: &ModeTiming, b: &ModeTiming) -> bool {
    a.clock_khz == b.clock_khz
        && a.hdisplay == b.hdisplay
        && a.hsync_start == b.hsync_start
        && a.hsync_end == b.hsync_end
        && a.htotal == b.htotal
        && a.vdisplay == b.vdisplay
        && a.vsync_start == b.vsync_start
        && a.vsync_end == b.vsync_end
        && a.vtotal == b.vtotal
        && a.flags == b.flags
}

/// The bytes of `struct drm_mode_modeinfo` for a `MODE_ID` blob (68 bytes).
pub fn modeinfo_bytes(m: &ModeTiming) -> [u8; 68] {
    let mut b = [0u8; 68];
    b[0..4].copy_from_slice(&m.clock_khz.to_ne_bytes());
    let shorts = [
        m.hdisplay,
        m.hsync_start,
        m.hsync_end,
        m.htotal,
        m.hskew,
        m.vdisplay,
        m.vsync_start,
        m.vsync_end,
        m.vtotal,
        m.vscan,
    ];
    for (i, v) in shorts.iter().enumerate() {
        b[4 + 2 * i..6 + 2 * i].copy_from_slice(&v.to_ne_bytes());
    }
    b[24..28].copy_from_slice(&m.vrefresh.to_ne_bytes());
    b[28..32].copy_from_slice(&m.flags.to_ne_bytes());
    b[32..36].copy_from_slice(&m.type_.to_ne_bytes());
    let name = m.name.as_bytes();
    let n = name.len().min(31);
    b[36..36 + n].copy_from_slice(&name[..n]);
    b
}

/// Adds `name` = `value` on `obj` to `req` if the object has the property.
fn put(req: &mut Vec<(u32, u32, u64)>, obj: u32, props: &Props, name: &str, value: u64) -> bool {
    match props.get(name) {
        Some(p) if !p.immutable => {
            req.push((obj, p.id, value));
            true
        }
        _ => false,
    }
}

impl Display {
    /// Opens the Pi's display: `settings.drm_device`, or the first `/dev/dri/card*` whose driver
    /// is vc4 and that has the connector; becomes DRM master and returns the output to SDR in
    /// the mode it found, with the console's planes off.
    pub fn open(settings: &Settings) -> Result<Display, DisplayError> {
        let cfg = DisplayConfig::from_settings(settings);
        let dev = crate::open_device(settings, true)?;
        let d = Display::with_device(dev, cfg)?;
        d.take_over()?;
        Ok(d)
    }

    /// The display on any device (the fake one in tests), without changing what it shows.
    pub fn with_device(
        mut dev: Box<dyn Device>,
        cfg: DisplayConfig,
    ) -> Result<Display, DisplayError> {
        let topo = dev
            .topology()
            .map_err(|e| DisplayError::Io("reading the DRM topology", e))?;
        let event_fd = dev.raw_fd();
        let probe = dev.connector_probe();
        let dumbs = dev.dumb_maker();
        let Some(conn) = topo
            .connectors
            .iter()
            .find(|c| c.name == cfg.connector)
            .cloned()
        else {
            return Err(DisplayError::NoConnector {
                wanted: cfg.connector.clone(),
                found: topo.connectors.iter().map(|c| c.name.clone()).collect(),
            });
        };
        let crtc = conn
            .current_crtc
            .and_then(|id| topo.crtcs.iter().find(|c| c.id == id))
            .or_else(|| {
                topo.crtcs
                    .iter()
                    .find(|c| conn.possible_crtcs & (1 << c.index) != 0)
            })
            .cloned()
            .ok_or(DisplayError::NoCrtc)?;
        let on_crtc = |p: &&PlaneInfo| p.possible_crtcs & (1 << crtc.index) != 0;
        let primary = topo
            .planes
            .iter()
            .filter(on_crtc)
            .find(|p| p.kind == PlaneType::Primary)
            .cloned();
        let overlays: Vec<PlaneInfo> = topo
            .planes
            .iter()
            .filter(on_crtc)
            .filter(|p| p.kind == PlaneType::Overlay)
            .cloned()
            .collect();
        let video_plane = match cfg.video_plane {
            VideoPlane::Primary => primary
                .clone()
                .ok_or(DisplayError::NoPlane("video (primary)"))?,
            VideoPlane::Overlay => overlays
                .iter()
                .find(|p| {
                    formats::supports(&p.formats, formats::P030, formats::MOD_BROADCOM_SAND128)
                })
                .or_else(|| overlays.first())
                .cloned()
                .ok_or(DisplayError::NoPlane("video (overlay)"))?,
        };
        let ui_plane = overlays
            .iter()
            .filter(|p| p.id != video_plane.id)
            .find(|p| formats::supports(&p.formats, formats::ARGB8888, formats::MOD_LINEAR))
            .cloned();
        let sub_plane = overlays
            .iter()
            .filter(|p| p.id != video_plane.id && Some(p.id) != ui_plane.as_ref().map(|u| u.id))
            .find(|p| formats::supports(&p.formats, formats::ARGB8888, formats::MOD_LINEAR))
            .cloned();
        if sub_plane.is_none() {
            log!("no third plane on the CRTC: subtitles are not shown");
        }
        let other_planes: Vec<PlaneInfo> = topo
            .planes
            .iter()
            .filter(|p| {
                p.crtc_id == crtc.id
                    && p.id != video_plane.id
                    && Some(p.id) != ui_plane.as_ref().map(|u| u.id)
                    && Some(p.id) != sub_plane.as_ref().map(|u| u.id)
            })
            .cloned()
            .collect();

        let mut modes = conn.modes.clone();
        let current = crtc.mode.clone();
        let ui_mode = match current
            .as_ref()
            .and_then(|c| modes.iter().position(|m| same_timing(m, c)))
        {
            Some(i) => i,
            None => match current {
                Some(c) => {
                    modes.push(c);
                    modes.len() - 1
                }
                None => modes.iter().position(|m| m.preferred()).unwrap_or(0),
            },
        };
        let Some(mode) = modes.get(ui_mode).cloned() else {
            return Err(DisplayError::Unsupported(format!(
                "connector {} lists no modes ({:?}): is the TV on and plugged into HDMI0?",
                conn.name, conn.connection
            )));
        };
        let colorspace = conn
            .props
            .get("Colorspace")
            .map(|p| p.enum_name(p.value).unwrap_or("?").to_string());
        let max_bpc = conn.props.get("max bpc").map(|p| p.value.min(255) as u8);
        let hdr_on = conn
            .props
            .get("HDR_OUTPUT_METADATA")
            .is_some_and(|p| p.value != 0);
        let output = OutputState {
            mode,
            dynamic: if hdr_on { Dynamic::Hdr10 } else { Dynamic::Sdr },
            hdr: None,
            max_bpc,
            colorspace,
        };

        log!(
            "{} ({}): connector {} id {} {:?}, CRTC {} (index {}), video plane {} ({:?}), UI plane {}, subtitle plane {}, {} other plane(s) on the CRTC kept off",
            dev.name(),
            topo.driver,
            conn.name,
            conn.id,
            conn.connection,
            crtc.id,
            crtc.index,
            video_plane.id,
            video_plane.kind,
            ui_plane
                .as_ref()
                .map_or("none".to_string(), |p| p.id.to_string()),
            sub_plane
                .as_ref()
                .map_or("none".to_string(), |p| p.id.to_string()),
            other_planes.len()
        );
        log!(
            "UI mode at start: {} (index {ui_mode} of {})",
            output.mode,
            modes.len()
        );
        log!(
            "output at start: Colorspace {}, max bpc {}, HDR_OUTPUT_METADATA {}",
            output.colorspace.as_deref().unwrap_or("(no property)"),
            output
                .max_bpc
                .map_or("(no property)".to_string(), |b| b.to_string()),
            if hdr_on { "set" } else { "0" }
        );
        if !topo.monotonic_timestamps {
            log!(
                "warning: the driver's event timestamps are not CLOCK_MONOTONIC; A/V sync will be off"
            );
        }
        if !formats::supports(
            &video_plane.formats,
            formats::P030,
            formats::MOD_BROADCOM_SAND128,
        ) {
            log!("warning: the video plane doesn't list P030 SAND128 (10-bit HEVC frames)");
        }
        let conn_id = conn.id;
        let mode_now = output.mode.clone();
        let has_edid = has_edid(&conn);
        let ui_wish = cfg.ui_mode;
        if let Some(k) = ui_wish {
            log!("UI mode chosen in the settings: {}", k.label());
        }
        let held = Arc::new(AtomicBool::new(false));
        Ok(Display {
            dumbs,
            held: held.clone(),
            inner: Mutex::new(Inner {
                dev,
                cfg,
                driver: topo.driver,
                conn,
                crtc,
                video_plane,
                ui_plane,
                sub_plane,
                sub_change: None,
                sub_shown: None,
                sub_old: Vec::new(),
                sub_enabled: false,
                sub_refused: false,
                video_geom: None,
                other_planes,
                modes,
                ui_mode,
                ui_wish,
                // resolved at the take-over (Auto's mode too: the mode the screen was left
                // in may be above Auto's cap)
                ui_outcome: None,
                sink_modes: has_edid,
                output,
                file_output: false,
                held,
                has_edid,
                refused: None,
                mode_blob: None,
                hdr_blob: None,
                imported: ImportedFrames::default(),
                on_screen: None,
                pending: None,
                plane_color: None,
                flip: None,
                driven: false,
                ui: Vec::new(),
                ui_change: None,
                ui_enabled: false,
                commits: 0,
                last_tag: 0,
                failed_commits: 0,
                ui_set: 1,
                gpu: None,
                flips: gpu::FlipClock::new(gpu::period_ns(&mode_now)),
                gpu_counters: gpu::GpuCounters::default(),
                gpu_wake: Arc::new(Condvar::new()),
                tap: None,
                tap_counts: tap::TapCounts::default(),
                video_colour: None,
            }),
            event_fd,
            conn_id,
            probe: Mutex::new(probe),
            futile_probe: Mutex::new(None),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // a panic aborts the process (panic = "abort"), so the lock can't be poisoned in the
        // release build; in tests take it anyway
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Takes the screen over at start, in one modeset: the output back to SDR (a crash may
    /// have left HDR on), the console's planes off, and the UI mode the settings ask for
    /// (with Auto on, Auto's mode: the TV's best up to 1080p60). A mode the kernel refuses
    /// leaves the mode the screen was in, and the outcome says so.
    pub(crate) fn take_over(&self) -> Result<(), DisplayError> {
        let mut g = self.lock();
        let start = g.ui_mode;
        if g.ui_outcome.is_none() && g.sink_modes {
            let (index, outcome) = g.resolve_ui();
            g.ui_mode = index;
            g.ui_outcome = Some(outcome);
            log!("UI mode at start: {outcome}");
        }
        let needs = g.differs_from_ui() || !g.other_planes.is_empty() || g.video_plane.crtc_id != 0;
        if !needs {
            return Ok(());
        }
        log!(
            "taking over the screen: SDR in the UI mode {}, console planes off",
            g.ui_timing()
        );
        match g.force_ui(self.event_fd) {
            Ok(()) => Ok(()),
            Err(e) if g.ui_mode != start => {
                let chosen = g.ui_timing();
                g.ui_mode = start;
                g.ui_outcome = Some(g.refused_outcome(start));
                log!(
                    "the UI mode {chosen} was refused ({e}); taking over in {} instead",
                    g.ui_timing()
                );
                g.force_ui(self.event_fd)
            }
            Err(e) => Err(e),
        }
    }

    /// The UI mode the settings ask for (`tern_core::prefs::Prefs::ui_mode`; `None`: Auto's
    /// mode, the TV's best up to 1080p60), taken at once: the screen switches to it now when no file plays
    /// (one SDR modeset, the UI plane refitted), else at the file's end. A mode the TV
    /// doesn't list gives Auto's mode; a switch the kernel refuses keeps the mode on
    /// screen, and is not tried again until the choice changes or another TV comes. With no
    /// TV's modes yet (a start with the TV off), it is kept for the first TV. An output held
    /// for a next file ([`Display::hold_output`]) is given up for the switch. Returns what
    /// became of it, as [`Display::ui_mode_outcome`] does.
    pub fn set_ui_mode(&self, wish: Option<ModeKey>) -> Option<UiModeOutcome> {
        let mut g = self.lock();
        if g.ui_wish == wish && g.ui_outcome.is_some() {
            return g.ui_outcome;
        }
        g.ui_wish = wish;
        g.ui_outcome = None;
        if !g.sink_modes {
            log!(
                "UI mode {}: kept for when a TV is there",
                wish.map_or("Auto's".to_string(), |k| k.label())
            );
            return None;
        }
        let previous = g.ui_mode;
        let (index, outcome) = g.resolve_ui();
        g.ui_mode = index;
        if g.playing() {
            g.ui_outcome = Some(outcome);
            log!("UI mode: {outcome}; the screen goes there when the file ends");
            return g.ui_outcome;
        }
        if !g.differs_from_ui() {
            g.ui_outcome = Some(outcome);
            log!("UI mode: {outcome}, already on screen");
            return g.ui_outcome;
        }
        log!(
            "UI mode: {outcome}; switching from {} to {}",
            g.output.mode,
            g.ui_timing()
        );
        g.settle_pending(self.event_fd);
        let req = g.ui_request();
        match g.modeset(&req, None) {
            Ok(_) => {
                g.settle_pending(self.event_fd);
                g.ui_outcome = Some(outcome);
                g.end_hold("the UI mode changed");
            }
            Err(e) => {
                g.ui_mode = previous;
                g.ui_outcome = Some(g.refused_outcome(previous));
                log!(
                    "UI mode: the switch was refused ({e}); the screen stays in {} (not tried again until the choice changes or another TV comes)",
                    g.output.mode
                );
            }
        }
        g.ui_outcome
    }

    /// What became of the settings' UI mode; `None` while it waits for a TV's modes.
    pub fn ui_mode_outcome(&self) -> Option<UiModeOutcome> {
        self.lock().ui_outcome
    }

    /// The connector's modes (with the UI mode added if the CRTC ran one not in the list).
    pub fn modes(&self) -> Vec<ModeTiming> {
        self.lock().modes.clone()
    }

    /// The index in [`Display::modes`] of the mode the UI uses (the one found at start, or
    /// Auto's mode of a sink a hot-plug brought).
    pub fn ui_mode_index(&self) -> usize {
        self.lock().ui_mode
    }

    /// [`Display::modes`] and [`Display::ui_mode_index`] together, as one hot-plug left
    /// them.
    pub fn mode_list(&self) -> (Vec<ModeTiming>, usize) {
        let g = self.lock();
        (g.modes.clone(), g.ui_mode)
    }

    /// The connector's object id (a hot-plug event names the connector it is for).
    pub fn connector_id(&self) -> u32 {
        self.conn_id
    }

    /// After a hot-plug on the connector: probes it (the kernel reads the EDID again) and
    /// acts on what it finds, as [`plan_hotplug`] says. Each finding and decision is logged.
    /// A probe that fails, or a switch the kernel refuses, changes nothing.
    pub fn hotplug(&self) -> Result<Hotplug, DisplayError> {
        let started = Instant::now();
        let found = self.probe().probe_connector(self.conn_id);
        let found = match found {
            Ok(c) => c,
            Err(e) => {
                log!("hot-plug: probing the connector failed: {e}; nothing changed");
                return Err(DisplayError::Io("probing the connector", e));
            }
        };
        self.follow(found, started.elapsed().as_millis())
    }

    fn probe(&self) -> MutexGuard<'_, Box<dyn ConnectorProbe>> {
        self.probe.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// How often to look for the TV now: while the connector has no EDID (the TV off or in
    /// standby: it may wake without a hot-plug event) and no file plays, and the setting
    /// isn't zero.
    pub fn edid_recheck(&self) -> Option<Duration> {
        let g = self.lock();
        let every = g.cfg.edid_recheck;
        (!g.has_edid && !every.is_zero() && !g.playing()).then_some(every)
    }

    /// One look for the TV while [`Display::edid_recheck`] says so: the EDID asked on the
    /// DDC bus (silent), and only when it answers (or the bus can't be asked) a probe of
    /// the connector; an EDID found is followed as a hot-plug's would be. `Ok(None)`: no
    /// TV yet, nothing logged (a look is made every few seconds). When the bus answers but
    /// the probe finds no EDID, the next probes wait longer each time, up to
    /// [`FUTILE_PROBE_MAX_GAP`] (until the bus goes quiet again).
    pub fn recheck(&self) -> Result<Option<Hotplug>, DisplayError> {
        let Some(every) = self.edid_recheck() else {
            return Ok(None);
        };
        let name = self.lock().conn.name.clone();
        let started = Instant::now();
        let mut futile = self.futile_probe.lock().unwrap_or_else(|p| p.into_inner());
        let found = {
            let mut probe = self.probe();
            let answers = probe.edid_answers(&name);
            match answers {
                Some(false) => {
                    *futile = None;
                    return Ok(None);
                }
                Some(true) if futile.is_some_and(|(t, gap)| t.elapsed() < gap) => {
                    return Ok(None);
                }
                _ => {}
            }
            let found = probe
                .probe_connector(self.conn_id)
                .map_err(|e| DisplayError::Io("probing the connector", e))?;
            if answers == Some(true) && !has_edid(&found) {
                let gap = futile.map_or(every * 2, |(_, gap)| gap * 2);
                *futile = Some((Instant::now(), gap.min(FUTILE_PROBE_MAX_GAP)));
            } else {
                *futile = None;
            }
            found
        };
        drop(futile);
        if !has_edid(&found) {
            return Ok(None);
        }
        if self.lock().refused != found.edid {
            log!("re-check: an EDID on {name}: the TV is there");
        }
        self.follow(found, started.elapsed().as_millis()).map(Some)
    }

    /// Acts on a probed connector, as [`plan_hotplug`] says. A sink whose switch was
    /// refused before is tried again without the lines said then. An output held for a next
    /// file is no file playing: a new sink gets its UI mode at once.
    fn follow(&self, found: ConnectorInfo, probe_ms: u128) -> Result<Hotplug, DisplayError> {
        let mut g = self.lock();
        let before = (
            g.conn.clone(),
            g.modes.clone(),
            g.ui_mode,
            g.has_edid,
            g.ui_outcome,
            g.sink_modes,
        );
        let again = has_edid(&found) && g.refused.is_some() && g.refused == found.edid;
        let edid = found.edid.clone();
        g.has_edid = has_edid(&found);
        let playing = g.playing();
        let plan = plan_hotplug(&g.conn, &found, &g.output.mode, playing, g.ui_wish);
        if !again {
            log!(
                "hot-plug on {}: {} (probed in {probe_ms} ms); on screen {}{}",
                g.conn.name,
                describe_sink(&found),
                g.output.mode,
                if playing { ", a file playing" } else { "" }
            );
        }
        match plan {
            HotplugPlan::Unchanged => {
                log!("hot-plug: the same sink as before; nothing to do");
                Ok(Hotplug::Unchanged)
            }
            HotplugPlan::NoSink => {
                log!(
                    "hot-plug: no EDID (the TV is off, in standby or unplugged): keeping {} and the last sink's {} modes",
                    g.output.mode,
                    g.modes.len()
                );
                Ok(Hotplug::NoSink {
                    connection: found.connection,
                })
            }
            HotplugPlan::Adopt { ui, switch } => {
                g.take_sink(found, ui);
                // the plan goes by the timing; an output held for a next file may be the UI
                // mode's in HDR
                let switch = switch || (g.held() && g.differs_from_ui());
                let ui_mode = g.ui_timing();
                if g.ui_wish.is_some() {
                    log!("hot-plug: UI mode: {}", g.outcome_for(ui));
                }
                if !switch {
                    if playing {
                        log!(
                            "hot-plug: a new sink; the file stays in {} (the new sink has it), the UI mode becomes {ui_mode} at its end",
                            g.output.mode
                        );
                    } else {
                        log!("hot-plug: a new sink; already in its UI mode {ui_mode}");
                    }
                    return Ok(Hotplug::NewSink {
                        ui: ui_mode,
                        switched: false,
                    });
                }
                if !again {
                    log!(
                        "hot-plug: a new sink; the UI mode becomes {ui_mode} (was {})",
                        g.output.mode
                    );
                }
                g.settle_pending(self.event_fd);
                let req = g.ui_request();
                if let Err(e) = g.modeset(&req, None) {
                    // a chosen mode refused: Auto's mode at once instead
                    let preferred = auto_ui_index(&g.modes);
                    if g.ui_wish.is_some() && preferred != ui {
                        g.ui_mode = preferred;
                        let req = g.ui_request();
                        if g.modeset(&req, None).is_ok() {
                            g.ui_outcome = Some(g.refused_outcome(preferred));
                            log!(
                                "hot-plug: switching to the chosen UI mode {ui_mode} failed ({e}); Auto's mode {} instead",
                                g.ui_timing()
                            );
                            g.refused = None;
                            g.settle_pending(self.event_fd);
                            g.end_hold("a new sink");
                            return Ok(Hotplug::NewSink {
                                ui: g.ui_timing(),
                                switched: true,
                            });
                        }
                    }
                    if !again {
                        log!(
                            "hot-plug: switching to {ui_mode} failed ({e}); keeping the screen as it was (tried again at the next hot-plug or look, without these lines)"
                        );
                    }
                    // everything as it was, the EDID unread included: the looking goes on
                    (
                        g.conn,
                        g.modes,
                        g.ui_mode,
                        g.has_edid,
                        g.ui_outcome,
                        g.sink_modes,
                    ) = before;
                    g.refused = edid;
                    return Err(e);
                }
                if again {
                    log!("hot-plug: switching to {ui_mode} worked this time");
                }
                g.refused = None;
                g.settle_pending(self.event_fd);
                g.end_hold("a new sink");
                Ok(Hotplug::NewSink {
                    ui: ui_mode,
                    switched: true,
                })
            }
            HotplugPlan::PlayingModeGone { ui } => {
                let playing_mode = g.output.mode.clone();
                g.take_sink(found, ui);
                let ui_mode = g.ui_timing();
                if g.ui_wish.is_some() {
                    log!("hot-plug: UI mode: {}", g.outcome_for(ui));
                }
                log!(
                    "hot-plug: a new sink without {playing_mode}, the mode the file plays in: the file should stop (the UI mode becomes {ui_mode})"
                );
                Ok(Hotplug::PlayingModeGone {
                    playing: playing_mode,
                    ui: ui_mode,
                })
            }
        }
    }

    pub fn output(&self) -> OutputState {
        self.lock().output.clone()
    }

    /// The sink's EDID, parsed; `None` when there is none.
    pub fn sink_edid(&self) -> Option<Edid> {
        let g = self.lock();
        let bytes = g.conn.edid.as_ref()?;
        match edid::parse(bytes) {
            Ok(e) => Some(e),
            Err(err) => {
                log!("the sink's EDID doesn't parse: {err}");
                None
            }
        }
    }

    /// Whether the connector can signal HDR at all.
    pub fn has_hdr_property(&self) -> bool {
        self.lock().conn.props.get("HDR_OUTPUT_METADATA").is_some()
    }

    /// The display as set, for the status.
    pub fn info(&self) -> DisplayInfo {
        let g = self.lock();
        DisplayInfo {
            width: u32::from(g.output.mode.hdisplay),
            height: u32::from(g.output.mode.vdisplay),
            refresh_millihertz: g.output.mode.refresh_millihertz(),
            dynamic: g.output.dynamic,
            max_bpc: g.output.max_bpc.unwrap_or(0),
            colorspace: g.output.colorspace.clone().unwrap_or_default(),
            output_format: String::new(),
            mode_match: String::new(),
        }
    }

    /// The frame-buffer cache's imports and hits, and the commits made and failed.
    pub fn stats(&self) -> (u64, u64, u64, u64) {
        let g = self.lock();
        (
            g.imported.imports,
            g.imported.hits,
            g.commits,
            g.failed_commits,
        )
    }

    /// Whether a presenter drives the commits (once per refresh). While it does, UI changes
    /// wait for its next commit.
    pub fn set_driven(&self, driven: bool) {
        let mut g = self.lock();
        g.driven = driven;
        // a GPU front end waiting makes its own commits again, or leaves them to the presenter
        g.gpu_wake.notify_all();
    }

    /// The current time on the clock flip events use (`CLOCK_MONOTONIC`), in microseconds.
    pub fn now_us(&self) -> i64 {
        // a real device stamps its events with CLOCK_MONOTONIC: read it without the lock, so
        // a modeset or a wait for a flip doesn't hold up the audio thread
        if self.event_fd.is_some() {
            return sys::monotonic_us();
        }
        self.lock().dev.now_us()
    }

    /// Sets the output for a file in one modeset commit, tested first: connector `CRTC_ID`,
    /// `Colorspace`, `max bpc` and `HDR_OUTPUT_METADATA`; CRTC `MODE_ID` and `ACTIVE`; the video
    /// plane with `first` (or off); the UI plane as it is; the console's planes off. Blocking,
    /// with a flip event that [`Display::wait_event`] reads. On failure nothing changed.
    ///
    /// When the last file's output is held ([`Display::hold_output`]) and is the one asked
    /// for, there is no modeset: `first` goes up in a plain commit (blocking, with its flip
    /// event), its plane set up afresh for its own size, crop and colours.
    pub fn set_output(
        &self,
        req: &OutputRequest,
        first: Option<Box<dyn PrimeFrame>>,
    ) -> Result<OutputState, DisplayError> {
        let mut g = self.lock();
        g.settle_pending(self.event_fd);
        let out = if g.held() && g.output_is(req) {
            log!(
                "the last file's output is the one asked for ({} {:?}): no modeset",
                g.output.mode,
                g.output.dynamic
            );
            let back = match first {
                Some(frame) => g.show(frame, PAGE_FLIP_EVENT)?,
                None => None,
            };
            match back {
                // not taken (the kernel busy): with a modeset, which waits
                Some(frame) => g.modeset(req, Some(frame))?,
                None => g.output.clone(),
            }
        } else {
            g.modeset(req, first)?
        };
        if !g.file_output || g.held() {
            g.sub_refused = false;
        }
        g.file_output = true;
        g.held.store(false, Ordering::Release);
        Ok(out)
    }

    /// Between two files: the video plane off and every frame and framebuffer released, as
    /// [`Display::restore_ui`] does, but the output (mode, HDR, colorspace, depth) stays as
    /// the last file had it, so the next one's [`Display::set_output`] needs no modeset when
    /// it asks for the same. The UI plane stays, drawn for this output
    /// ([`Display::ui_transfer`]).
    ///
    /// Held until that `set_output`, a [`Display::restore_ui`], or a switch of the UI's own
    /// that comes first (a chosen UI mode, a new sink: no file plays, so they are made at
    /// once); [`Display::output_held`] says whether it still is. The caller sees to it that
    /// it isn't held for long. Fails, with nothing held, without a file's output, or when
    /// the plane can't be taken off: the caller then restores the UI.
    pub fn hold_output(&self) -> Result<(), DisplayError> {
        let mut g = self.lock();
        if !g.file_output {
            return Err(DisplayError::Unsupported("no file's output is set".into()));
        }
        g.settle_pending(self.event_fd);
        g.video_off()?;
        g.release_video();
        g.held.store(true, Ordering::Release);
        Ok(())
    }

    /// Whether the last file's output is still held ([`Display::hold_output`]); read without
    /// the display's lock.
    pub fn output_held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    /// Back to the UI mode in SDR with the video plane off, the way the screen was before the
    /// file (one modeset when anything differs). Frames and their framebuffers are released.
    ///
    /// A UI mode the kernel refuses here (the settings' choice, taken during the file for a
    /// TV that came meanwhile) gives way to Auto's mode.
    pub fn restore_ui(&self) -> Result<(), DisplayError> {
        let mut g = self.lock();
        g.settle_pending(self.event_fd);
        if g.differs_from_ui() {
            let req = g.ui_request();
            if let Err(e) = g.modeset(&req, None) {
                let (chosen, preferred) = (g.ui_mode, auto_ui_index(&g.modes));
                if preferred == chosen || g.modes.get(preferred).is_none() {
                    return Err(e);
                }
                let refused = g.ui_timing();
                g.ui_mode = preferred;
                let req = g.ui_request();
                if let Err(e) = g.modeset(&req, None) {
                    g.ui_mode = chosen;
                    return Err(e);
                }
                g.ui_outcome = Some(g.refused_outcome(preferred));
                log!(
                    "the UI mode {refused} was refused ({e}); Auto's mode {} instead",
                    g.ui_timing()
                );
            }
            g.settle_pending(self.event_fd);
        } else if !g.held() {
            // (a held output's plane is off already)
            g.video_off()?;
        }
        g.file_output = false;
        g.held.store(false, Ordering::Release);
        g.release_video();
        Ok(())
    }

    /// Shows `frame` on the video plane at the next refresh: a non-blocking commit with a
    /// flip event, carrying the UI change if one waits. The frame stays referenced until the
    /// flip after next completes.
    ///
    /// `Ok(Some(frame))` gives the frame back when this refresh can't take it: the previous
    /// commit's event hasn't come yet, or the kernel said `EBUSY`. The caller keeps it for
    /// the next refresh. An event missing for over a second is given up on first.
    pub fn present(
        &self,
        frame: Box<dyn PrimeFrame>,
    ) -> Result<Option<Box<dyn PrimeFrame>>, DisplayError> {
        let mut g = self.lock();
        g.drain(self.event_fd.is_some());
        g.give_up_stale();
        g.tap_collect();
        if g.flip.is_some() {
            return Ok(Some(frame));
        }
        g.show(frame, ATOMIC_NONBLOCK | PAGE_FLIP_EVENT)
    }

    /// A refresh without a new frame: commits a waiting UI change, or asks for a vblank event
    /// (or recommits the frame on screen, `TERN_IDLE_VBLANK=recommit`), so the presenter's
    /// clock keeps ticking. Nothing to do while a commit waits.
    pub fn idle_refresh(&self) -> Result<(), DisplayError> {
        let mut g = self.lock();
        g.drain(self.event_fd.is_some());
        g.give_up_stale();
        g.tap_collect();
        if g.flip.is_some() {
            return Ok(());
        }
        let recommit = g.cfg.idle_vblank == IdleVblank::Recommit && g.on_screen.is_some();
        let req = g.refresh_request(recommit);
        if req.is_empty() {
            return g.idle_vblank();
        }
        let tag = g.new_tag();
        let flags = ATOMIC_NONBLOCK | PAGE_FLIP_EVENT;
        let mut result = g.commit(&req, flags, "refresh", tag);
        if let Some(left_out) = g.leave_out_gpu_frame(&result) {
            let req = g.refresh_request(recommit);
            if req.is_empty() {
                // the UI's frame was all the commit carried: it was to blame
                g.blame_gpu_frame(left_out, &Ok(()));
                return g.idle_vblank();
            }
            result = g.commit(&req, flags, "refresh", tag);
            g.blame_gpu_frame(left_out, &result);
        }
        if let Some(refused) = g.drop_refused_subtitle(&result) {
            let req = g.refresh_request(recommit);
            result = g.commit(&req, flags, "refresh", tag);
            g.blame_subtitle(&refused, &result);
        }
        match result {
            Ok(()) => {}
            // not this refresh; the next one tries again
            Err(DisplayError::Rejected(_, e)) if e.raw_os_error() == Some(libc::EBUSY) => {
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        g.flip = Some(Pending {
            flip: true,
            new_frame: false,
            since: Instant::now(),
            tag,
        });
        g.ui_committed();
        g.sub_committed();
        Ok(())
    }

    /// Waits up to `timeout` for the flip or vblank event of the last request and returns it;
    /// `None` on timeout, or at once when nothing waits for one.
    pub fn wait_event(&self, timeout: Duration) -> Result<Option<FlipInfo>, DisplayError> {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let mut g = self.lock();
                let events = g
                    .dev
                    .read_events()
                    .map_err(|e| DisplayError::Io("reading DRM events", e))?;
                if let Some(info) = g.process(&events) {
                    return Ok(Some(info));
                }
                if g.flip.is_none() {
                    return Ok(None);
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let Some(fd) = self.event_fd else {
                let mut g = self.lock();
                let sleep = g.dev.idle_wait(left);
                if !sleep.is_zero() {
                    drop(g);
                    std::thread::sleep(sleep);
                    continue;
                }
                let events = g
                    .dev
                    .read_events()
                    .map_err(|e| DisplayError::Io("reading DRM events", e))?;
                return Ok(g.process(&events));
            };
            sys::poll_readable(fd, left).map_err(|e| DisplayError::Io("polling the DRM fd", e))?;
        }
    }

    /// Takes the video plane off and releases every frame (the decoder is closing).
    pub fn clear_video(&self) -> Result<(), DisplayError> {
        let mut g = self.lock();
        g.settle_pending(self.event_fd);
        g.video_off()?;
        g.release_video();
        Ok(())
    }

    /// Forgets the framebuffers of the decoder's buffers (call when the decoder is reopened,
    /// so their memory can go); the one on screen goes once it is replaced.
    pub fn forget_buffers(&self) {
        let mut g = self.lock();
        g.tap_revoke_all("the decoder reopens");
        g.imported.retire_all();
        let in_use = g.framebuffers_shown();
        let Inner { dev, imported, .. } = &mut *g;
        imported.remove_retired(dev.as_mut(), &in_use);
    }

    /// Whether the device imports `desc`'s buffers as a framebuffer: one is made and removed
    /// at once (a scanout buffer's heap, tried before frames are copied into its buffers).
    pub fn check_import(&self, desc: &PrimeDesc) -> Result<(), DisplayError> {
        let mut g = self.lock();
        let fb = g
            .dev
            .add_prime_fb(desc)
            .map_err(|e| DisplayError::Io("importing a frame (AddFB2)", e))?;
        if let Err(e) = g.dev.remove_fb(fb) {
            log!("removing framebuffer {fb} after an import check failed: {e}");
        }
        Ok(())
    }

    /// The video plane's formats and modifiers (`IN_FORMATS`).
    pub fn video_plane_formats(&self) -> Vec<formats::FormatModifiers> {
        self.lock().video_plane.formats.clone()
    }

    /// Whether the video plane takes `format` with `modifier`.
    pub fn video_plane_supports(&self, format: u32, modifier: u64) -> bool {
        let g = self.lock();
        formats::supports(&g.video_plane.formats, format, modifier)
    }

    /// Whether subtitles have a plane (module comment).
    pub fn has_subtitle_plane(&self) -> bool {
        self.lock().sub_plane.is_some()
    }

    /// Puts a subtitle picture into a buffer of its own for [`Display::show_subtitle`]: a
    /// dumb buffer the picture's size (a few hundred kB for a line of text), its pixels
    /// copied in. Made ahead, on the caller's thread and without the display's lock (a
    /// large allocation doesn't hold the presenter's commit up), so showing it costs the
    /// presenter nothing. `Ok(None)` without a subtitle plane or for an empty picture.
    pub fn subtitle_buffer(
        &self,
        image: &SubImage,
    ) -> Result<Option<Arc<SubtitleBuffer>>, DisplayError> {
        let (w, h) = (image.rect.w, image.rect.h);
        if w == 0 || h == 0 || image.pixels.len() < (w as usize) * (h as usize) {
            return Ok(None);
        }
        if self.lock().sub_plane.is_none() {
            return Ok(None);
        }
        let mut buf = self
            .dumbs
            .create_dumb(w, h)
            .map_err(|e| DisplayError::Io("creating a subtitle buffer", e))?;
        let stride = buf.stride() as usize;
        let px = buf.pixels();
        for (y, row) in image
            .pixels
            .chunks_exact(w as usize)
            .take(h as usize)
            .enumerate()
        {
            let Some(dst) = px.get_mut(y * stride..y * stride + row.len() * 4) else {
                break;
            };
            for (d, p) in dst.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                d.copy_from_slice(&p.to_ne_bytes());
            }
        }
        let fb = buf.fb_id();
        Ok(Some(Arc::new(SubtitleBuffer {
            buf: Mutex::new(buf),
            fb,
            canvas: image.canvas,
            rect: image.rect,
        })))
    }

    /// Shows a subtitle picture (or none) on the subtitle plane: with the presenter's next
    /// commit while one drives the display, else in a commit of its own now.
    pub fn show_subtitle(&self, sub: Option<Arc<SubtitleBuffer>>) -> Result<(), DisplayError> {
        let mut g = self.lock();
        if g.sub_plane.is_none() {
            return Ok(());
        }
        g.sub_change = Some(sub);
        if g.driven {
            return Ok(());
        }
        g.settle_pending(self.event_fd);
        let mut req = Vec::new();
        g.sub_props_if_changed(&mut req);
        if req.is_empty() {
            return Ok(());
        }
        let mut result = g.commit(&req, 0, "subtitles", 0);
        if let Some(refused) = g.drop_refused_subtitle(&result) {
            req.clear();
            g.sub_props_if_changed(&mut req);
            result = g.commit(&req, 0, "subtitles", 0);
            g.blame_subtitle(&refused, &result);
        }
        result?;
        g.sub_committed();
        g.sub_flipped();
        Ok(())
    }

    /// The subtitle picture on the plane now (or about to be), for tests and the log.
    pub fn subtitle_shown(&self) -> Option<Arc<SubtitleBuffer>> {
        let g = self.lock();
        match &g.sub_change {
            Some(next) => next.clone(),
            None => g.sub_shown.clone(),
        }
    }

    /// The UI's drawing curve for the output as it is now.
    pub fn ui_transfer(&self) -> UiTransfer {
        match self.lock().output.dynamic {
            Dynamic::Sdr => UiTransfer::Sdr,
            Dynamic::Hdr10 => UiTransfer::Pq,
            Dynamic::Hlg => UiTransfer::Hlg,
        }
    }

    /// Lends a UI buffer to draw into, `None` when all are busy (draw on the next round) or
    /// there is no UI plane. The buffers are the configured UI size; the plane scales them to
    /// the mode.
    ///
    /// None while a GPU front end has the buffers lent ([`Display::gpu_lend`]): the two paths
    /// share them, and one front end draws at a time.
    pub fn ui_surface(&self) -> Option<UiSurface<'_>> {
        let mut g = self.lock();
        g.ui_plane.as_ref()?;
        if g.gpu.is_some() {
            return None;
        }
        g.ensure_ui_buffers();
        let slot =
            g.ui.iter()
                .position(|s| s.state == UiState::Free && s.buf.is_some())?;
        let buf = g.ui[slot].buf.take();
        g.ui[slot].state = UiState::Lent;
        drop(g);
        Some(UiSurface {
            display: self,
            slot,
            buf,
        })
    }

    /// Shows a drawn UI buffer on the UI plane: with the presenter's next commit while one
    /// drives the display, else in a commit of its own now (blocking, one refresh at most).
    pub fn submit_ui(&self, mut surface: UiSurface<'_>) -> Result<(), DisplayError> {
        let slot = surface.slot;
        let buf = surface.buf.take();
        drop(surface);
        let mut g = self.lock();
        let Some(s) = g.ui.get_mut(slot) else {
            return Err(DisplayError::Unsupported(
                "not a UI buffer of this display".into(),
            ));
        };
        s.buf = buf;
        // an older submission not yet committed goes back
        for (i, other) in g.ui.iter_mut().enumerate() {
            if i != slot && other.state == UiState::Pending {
                other.state = UiState::Free;
            }
        }
        g.ui[slot].state = UiState::Pending;
        g.ui_change = Some(Some(slot));
        self.flush_ui(g)
    }

    /// Takes the UI plane off (with the next commit, as for [`Display::submit_ui`]).
    pub fn hide_ui(&self) -> Result<(), DisplayError> {
        let mut g = self.lock();
        for i in 0..g.ui.len() {
            if matches!(g.ui[i].state, UiState::Pending | UiState::Fenced) {
                g.ui[i].state = UiState::Free;
                // a GPU frame waiting is given back unshown
                g.gpu_release(i, gpu::GpuRelease::Hidden);
            }
        }
        g.ui_change = Some(None);
        self.flush_ui(g)
    }

    fn flush_ui(&self, mut g: MutexGuard<'_, Inner>) -> Result<(), DisplayError> {
        if g.driven {
            return Ok(());
        }
        g.settle_pending(self.event_fd);
        let mut req = Vec::new();
        g.ui_props_if_changed(&mut req);
        if req.is_empty() {
            return Ok(());
        }
        g.commit(&req, 0, "UI", 0)?;
        g.ui_committed();
        g.ui_flipped();
        Ok(())
    }
}

impl Inner {
    /// Makes the UI buffers the first time they are needed: three of the configured UI size
    /// (fewer when the device runs out), kept for the display's life.
    fn ensure_ui_buffers(&mut self) {
        if !self.ui.is_empty() {
            return;
        }
        let (w, h) = self.cfg.ui_size;
        for i in 0..3 {
            match self.dev.create_dumb(w, h) {
                Ok(buf) => {
                    log!(
                        "UI buffer {i}: {w}x{h} ARGB8888, stride {}, framebuffer {}",
                        buf.stride(),
                        buf.fb_id()
                    );
                    let fb = buf.fb_id();
                    self.ui.push(UiSlot {
                        buf: Some(buf),
                        fb,
                        width: w,
                        height: h,
                        state: UiState::Free,
                        export: None,
                        fence: None,
                        target: None,
                        next_since: None,
                    });
                }
                Err(e) => {
                    log!("can't create UI buffer {i} ({w}x{h}): {e}");
                    break;
                }
            }
        }
    }

    /// The last file's output is kept with no file playing in it.
    fn held(&self) -> bool {
        self.held.load(Ordering::Acquire)
    }

    /// A file plays: its output is set, or a presenter drives the commits. An output held
    /// for the next file is not one playing.
    fn playing(&self) -> bool {
        (self.file_output && !self.held()) || self.driven
    }

    /// The screen went to the UI mode while the last file's output was held for the next one:
    /// it is held no more.
    fn end_hold(&mut self, why: &str) {
        if self.held.swap(false, Ordering::AcqRel) {
            log!("the last file's output is not kept any longer: {why}");
            self.file_output = false;
        }
    }

    /// Whether `req` asks for the output as it is, all of it.
    fn output_is(&self, req: &OutputRequest) -> bool {
        same_timing(&self.output.mode, &req.mode)
            && self.output.dynamic == req.dynamic
            && self.output.hdr == req.hdr
            && self.output.max_bpc == self.max_bpc_for(req).map(|(_, bpc)| bpc)
            && self.output.colorspace == self.colorspace_for(req).map(|(_, name)| name)
    }

    /// The connector's `Colorspace` value for `req` and its name, `Default` when it has no
    /// value of the name asked for; `None` without the property.
    fn colorspace_for(&self, req: &OutputRequest) -> Option<(u64, String)> {
        let p = self.conn.props.get("Colorspace")?;
        let v = p
            .enum_value(&req.colorspace)
            .or_else(|| p.enum_value("Default"))?;
        Some((v, p.enum_name(v)?.to_string()))
    }

    /// The connector's `max bpc` value for `req` and the depth it means; `None` without the
    /// property.
    fn max_bpc_for(&self, req: &OutputRequest) -> Option<(u64, u8)> {
        let p = self.conn.props.get("max bpc")?;
        let v = p.clamp(u64::from(req.max_bpc));
        Some((v, v.min(255) as u8))
    }

    /// The UI mode (the mode on screen, should the index ever be out of the list).
    fn ui_timing(&self) -> ModeTiming {
        self.modes
            .get(self.ui_mode)
            .cloned()
            .unwrap_or_else(|| self.output.mode.clone())
    }

    /// Takes a probed sink's EDID and modes, with `ui` (an index into them) as the UI mode.
    fn take_sink(&mut self, found: ConnectorInfo, ui: usize) {
        self.conn.connection = found.connection;
        self.conn.edid = found.edid;
        self.conn.modes = found.modes.clone();
        self.modes = found.modes;
        self.ui_mode = ui.min(self.modes.len().saturating_sub(1));
        self.sink_modes = true;
        self.ui_outcome = Some(self.outcome_for(self.ui_mode));
    }

    /// Whether the screen is anything but the UI mode in SDR.
    fn differs_from_ui(&self) -> bool {
        let ui = self.ui_timing();
        !same_timing(&self.output.mode, &ui)
            || self.output.dynamic != Dynamic::Sdr
            || self
                .output
                .colorspace
                .as_deref()
                .is_some_and(|c| c != self.cfg.sdr_colorspace)
            || self
                .output
                .max_bpc
                .is_some_and(|b| b != self.cfg.sdr_max_bpc)
    }

    /// One modeset to the UI mode in SDR with the video plane off, whatever is on screen.
    fn force_ui(&mut self, fd: Option<RawFd>) -> Result<(), DisplayError> {
        let req = self.ui_request();
        self.modeset(&req, None)?;
        self.settle_pending(fd);
        self.file_output = false;
        self.release_video();
        Ok(())
    }

    /// The UI mode for the settings' choice among the modes as they are, and the outcome
    /// once it is shown.
    fn resolve_ui(&self) -> (usize, UiModeOutcome) {
        let (index, _) = ui_mode_for(&self.modes, self.ui_wish).unwrap_or((self.ui_mode, false));
        (index, self.outcome_for(index))
    }

    /// The outcome with the mode at `index` as the UI mode.
    fn outcome_for(&self, index: usize) -> UiModeOutcome {
        let key = self.modes.get(index).and_then(ModeKey::of);
        match self.ui_wish {
            None => UiModeOutcome::Auto,
            Some(w) if key == Some(w) => UiModeOutcome::Applied(w),
            Some(w) => UiModeOutcome::NotOffered {
                wanted: w,
                used: key,
            },
        }
    }

    /// The outcome when the switch to the choice was refused and the mode at `kept` stays.
    fn refused_outcome(&self, kept: usize) -> UiModeOutcome {
        let kept = self.modes.get(kept).and_then(ModeKey::of);
        match self.ui_wish {
            Some(w) => UiModeOutcome::Refused { wanted: w, kept },
            None => UiModeOutcome::Auto,
        }
    }

    fn ui_request(&self) -> OutputRequest {
        OutputRequest {
            mode: self.ui_timing(),
            dynamic: Dynamic::Sdr,
            hdr: None,
            max_bpc: self.cfg.sdr_max_bpc,
            colorspace: self.cfg.sdr_colorspace.clone(),
        }
    }

    fn framebuffers_shown(&self) -> Vec<u32> {
        self.on_screen
            .iter()
            .chain(self.pending.iter())
            .map(|s| s.fb)
            .collect()
    }

    fn describe(&self, req: &[(u32, u32, u64)]) -> String {
        let mut out = Vec::new();
        for &(obj, prop, value) in req {
            let (who, props) = if obj == self.conn.id {
                (self.conn.name.clone(), &self.conn.props)
            } else if obj == self.crtc.id {
                (format!("CRTC {obj}"), &self.crtc.props)
            } else if obj == self.video_plane.id {
                (format!("video plane {obj}"), &self.video_plane.props)
            } else if let Some(p) = self.ui_plane.as_ref().filter(|p| p.id == obj) {
                (format!("UI plane {obj}"), &p.props)
            } else if let Some(p) = self.sub_plane.as_ref().filter(|p| p.id == obj) {
                (format!("subtitle plane {obj}"), &p.props)
            } else if let Some(p) = self.other_planes.iter().find(|p| p.id == obj) {
                (format!("plane {obj}"), &p.props)
            } else {
                (format!("object {obj}"), &self.conn.props)
            };
            let (name, shown) = match props.by_id(prop) {
                Some(p) => (
                    p.name.clone(),
                    p.enum_name(value)
                        .map_or(value.to_string(), |n| format!("{n} ({value})")),
                ),
                None => (format!("prop {prop}"), value.to_string()),
            };
            out.push(format!("{who}.{name}={shown}"));
        }
        out.join(" ")
    }

    /// A tag for the next request with an event (never 0, which untagged commits carry).
    fn new_tag(&mut self) -> u64 {
        self.last_tag += 1;
        self.last_tag
    }

    fn commit(
        &mut self,
        req: &[(u32, u32, u64)],
        flags: u32,
        what: &'static str,
        tag: u64,
    ) -> Result<(), DisplayError> {
        self.commits += 1;
        if self.cfg.trace {
            log!("commit ({what}, flags 0x{flags:x}): {}", self.describe(req));
        }
        match self.dev.commit(req, flags, tag) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.failed_commits += 1;
                log!(
                    "commit ({what}, flags 0x{flags:x}) failed: {e}: {}",
                    self.describe(req)
                );
                Err(DisplayError::Rejected(what, e))
            }
        }
    }

    /// Reads and handles events already there, without waiting.
    fn drain(&mut self, real_fd: bool) {
        match self.dev.read_events() {
            Ok(events) => {
                self.process(&events);
            }
            Err(e) if real_fd => log!("reading DRM events failed: {e}"),
            Err(_) => {}
        }
    }

    /// Forgets a request whose event is over a second late (lost, or the CRTC stopped), so
    /// the presenter isn't refused for good. Its frames are released as if it had flipped.
    fn give_up_stale(&mut self) {
        let stale = self
            .flip
            .take_if(|p| p.since.elapsed() > Duration::from_secs(1));
        if let Some(p) = stale {
            log!(
                "gave up waiting for a flip event ({} ms)",
                p.since.elapsed().as_millis()
            );
            self.gave_up(p);
        }
    }

    /// Waits (up to 200 ms) for an outstanding flip, so a blocking commit starts clean.
    fn settle_pending(&mut self, fd: Option<RawFd>) {
        let deadline = Instant::now() + Duration::from_millis(200);
        while self.flip.is_some() {
            self.drain(fd.is_some());
            if self.flip.is_none() {
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match fd {
                Some(fd) if !left.is_zero() => {
                    let _ = sys::poll_readable(fd, left);
                }
                Some(_) => {
                    if let Some(p) = self.flip.take() {
                        log!(
                            "gave up waiting for a flip event ({} ms)",
                            p.since.elapsed().as_millis()
                        );
                        self.gave_up(p);
                    }
                }
                None => {
                    std::thread::sleep(self.dev.idle_wait(left));
                    self.drain(false);
                    if let Some(p) = self.flip.take() {
                        log!(
                            "gave up waiting for a flip event ({} ms)",
                            p.since.elapsed().as_millis()
                        );
                        self.gave_up(p);
                    }
                }
            }
        }
    }

    /// A request whose event never came, completed as if it had flipped now.
    fn gave_up(&mut self, p: Pending) {
        if p.flip {
            let now = self.dev.now_us();
            self.flips.assumed(now);
        }
        self.complete(p);
    }

    fn complete(&mut self, p: Pending) {
        if p.flip {
            if let Some(mut new) = self.pending.take() {
                // the frame replaced on screen goes back to the decoder here (or when the last
                // tap of it lets go)
                new.at = self.flips.last();
                self.on_screen = Some(new);
                self.tap_flipped();
            }
            self.ui_flipped();
            self.sub_flipped();
        }
        let in_use = self.framebuffers_shown();
        let Inner { dev, imported, .. } = self;
        imported.remove_retired(dev.as_mut(), &in_use);
    }

    fn process(&mut self, events: &[DrmEvent]) -> Option<FlipInfo> {
        let mut info = None;
        for e in events {
            if e.crtc_id == self.crtc.id || e.crtc_id == 0 {
                self.flips.saw(e.sequence, e.time_us);
            }
            match self.flip {
                Some(p) if p.flip == e.flip && p.tag == e.tag => {
                    self.flip = None;
                    self.complete(p);
                    info = Some(FlipInfo {
                        sequence: e.sequence,
                        time_us: e.time_us,
                        flip: e.flip,
                        new_frame: p.new_frame,
                    });
                }
                _ => {
                    if self.cfg.trace {
                        log!("event without a request: {e:?}");
                    }
                }
            }
        }
        info
    }

    fn mode(&self) -> &ModeTiming {
        &self.output.mode
    }

    fn video_props(&mut self, req: &mut Vec<(u32, u32, u64)>, fb: u32, desc: &PrimeDesc) {
        let id = self.video_plane.id;
        self.video_geom = Some((desc.width, desc.height, desc.sar));
        let mode = self.mode();
        let dst: Rect = fit_rect(
            desc.width,
            desc.height,
            desc.sar,
            u32::from(mode.hdisplay),
            u32::from(mode.vdisplay),
        );
        let p = &self.video_plane.props;
        put(req, id, p, "FB_ID", u64::from(fb));
        put(req, id, p, "CRTC_ID", u64::from(self.crtc.id));
        put(req, id, p, "SRC_X", u64::from(desc.crop_left) << 16);
        put(req, id, p, "SRC_Y", u64::from(desc.crop_top) << 16);
        put(req, id, p, "SRC_W", u64::from(desc.width) << 16);
        put(req, id, p, "SRC_H", u64::from(desc.height) << 16);
        put(req, id, p, "CRTC_X", u64::from(dst.x));
        put(req, id, p, "CRTC_Y", u64::from(dst.y));
        put(req, id, p, "CRTC_W", u64::from(dst.w));
        put(req, id, p, "CRTC_H", u64::from(dst.h));
        let color = (desc.encoding, desc.range);
        if self.plane_color != Some(color) {
            let enc = p
                .get("COLOR_ENCODING")
                .and_then(|e| e.enum_value(desc.encoding.prop_name()));
            let rng = p
                .get("COLOR_RANGE")
                .and_then(|e| e.enum_value(desc.range.prop_name()));
            if let Some(v) = enc {
                put(req, id, p, "COLOR_ENCODING", v);
            }
            if let Some(v) = rng {
                put(req, id, p, "COLOR_RANGE", v);
            }
            if self.video_plane.kind == PlaneType::Overlay {
                put(req, id, p, "zpos", 1);
            }
            log!(
                "video plane {id}: {} {} {}x{}+{}+{} -> {}x{}+{}+{} on {}, {} ({}), {} ({}), framebuffer {fb}",
                fourcc_name(desc.format),
                modifier_name(desc.objects.first().map_or(0, |o| o.modifier)),
                desc.width,
                desc.height,
                desc.crop_left,
                desc.crop_top,
                dst.w,
                dst.h,
                dst.x,
                dst.y,
                mode,
                desc.encoding.prop_name(),
                if enc.is_some() {
                    "set"
                } else {
                    "no such property or value"
                },
                desc.range.prop_name(),
                if rng.is_some() {
                    "set"
                } else {
                    "no such property or value"
                },
            );
            self.plane_color = Some(color);
        }
    }

    fn ui_props(&self, req: &mut Vec<(u32, u32, u64)>, slot: Option<usize>) {
        let Some(plane) = self.ui_plane.as_ref() else {
            return;
        };
        let p = &plane.props;
        let id = plane.id;
        match slot.and_then(|i| self.ui.get(i)) {
            Some(s) => {
                let mode = self.mode();
                let dst = fit_rect(
                    s.width,
                    s.height,
                    (1, 1),
                    u32::from(mode.hdisplay),
                    u32::from(mode.vdisplay),
                );
                put(req, id, p, "FB_ID", u64::from(s.fb));
                put(req, id, p, "CRTC_ID", u64::from(self.crtc.id));
                put(req, id, p, "SRC_X", 0);
                put(req, id, p, "SRC_Y", 0);
                put(req, id, p, "SRC_W", u64::from(s.width) << 16);
                put(req, id, p, "SRC_H", u64::from(s.height) << 16);
                put(req, id, p, "CRTC_X", u64::from(dst.x));
                put(req, id, p, "CRTC_Y", u64::from(dst.y));
                put(req, id, p, "CRTC_W", u64::from(dst.w));
                put(req, id, p, "CRTC_H", u64::from(dst.h));
                if !self.ui_enabled {
                    if let Some(v) = p
                        .get("pixel blend mode")
                        .and_then(|b| b.enum_value("Pre-multiplied"))
                    {
                        put(req, id, p, "pixel blend mode", v);
                    }
                    put(req, id, p, "alpha", 0xffff);
                    // above the video and the subtitles
                    let z = self.sub_zpos() + u64::from(self.sub_plane.is_some());
                    put(req, id, p, "zpos", z);
                }
            }
            None => {
                put(req, id, p, "FB_ID", 0);
                put(req, id, p, "CRTC_ID", 0);
            }
        }
    }

    /// The subtitle plane's zpos: just above the video's.
    fn sub_zpos(&self) -> u64 {
        if self.video_plane.kind == PlaneType::Overlay {
            2
        } else {
            1
        }
    }

    /// The subtitle plane showing `sub` (placed for the mode and the video on screen), or off.
    fn sub_props(&self, req: &mut Vec<(u32, u32, u64)>, sub: Option<&SubtitleBuffer>) {
        let Some(plane) = self.sub_plane.as_ref() else {
            return;
        };
        let (p, id) = (&plane.props, plane.id);
        let mode = self.mode();
        let screen = (u32::from(mode.hdisplay), u32::from(mode.vdisplay));
        let (vw, vh, sar) = self.video_geom.unwrap_or((screen.0, screen.1, (1, 1)));
        let placed = sub
            .and_then(|s| subtitle::place(s.canvas, s.rect, (vw, vh), sar, screen).map(|d| (s, d)));
        match placed {
            Some((s, dst)) => {
                put(req, id, p, "FB_ID", u64::from(s.fb));
                put(req, id, p, "CRTC_ID", u64::from(self.crtc.id));
                put(req, id, p, "SRC_X", 0);
                put(req, id, p, "SRC_Y", 0);
                put(req, id, p, "SRC_W", u64::from(s.rect.w) << 16);
                put(req, id, p, "SRC_H", u64::from(s.rect.h) << 16);
                put(req, id, p, "CRTC_X", u64::from(dst.x));
                put(req, id, p, "CRTC_Y", u64::from(dst.y));
                put(req, id, p, "CRTC_W", u64::from(dst.w));
                put(req, id, p, "CRTC_H", u64::from(dst.h));
                if !self.sub_enabled {
                    if let Some(v) = p
                        .get("pixel blend mode")
                        .and_then(|b| b.enum_value("Pre-multiplied"))
                    {
                        put(req, id, p, "pixel blend mode", v);
                    }
                    put(req, id, p, "alpha", 0xffff);
                    put(req, id, p, "zpos", self.sub_zpos());
                }
            }
            None => {
                put(req, id, p, "FB_ID", 0);
                put(req, id, p, "CRTC_ID", 0);
            }
        }
    }

    fn sub_props_if_changed(&mut self, req: &mut Vec<(u32, u32, u64)>) {
        if let Some(change) = self.sub_change.clone() {
            self.sub_props(req, change.as_deref());
        }
    }

    /// The subtitle change went out in a commit: what it replaced waits for the flip.
    fn sub_committed(&mut self) {
        if let Some(change) = self.sub_change.take() {
            if let Some(old) = std::mem::replace(&mut self.sub_shown, change) {
                self.sub_old.push(old);
            }
            self.sub_enabled = self.sub_shown.is_some();
        }
    }

    /// The commit carrying a subtitle change flipped: the pictures it replaced can go.
    fn sub_flipped(&mut self) {
        self.sub_old.clear();
    }

    /// `result` is the kernel refusing (not `EBUSY`) a commit that carried a subtitle
    /// picture: the picture is left out (the plane off) for the commit to be made again
    /// without it, and the next cue is tried as usual. The refusal, when to retry (then
    /// [`Inner::blame_subtitle`] with the retry's result).
    fn drop_refused_subtitle(&mut self, result: &Result<(), DisplayError>) -> Option<io::Error> {
        let Err(DisplayError::Rejected(_, e)) = result else {
            return None;
        };
        if e.raw_os_error() == Some(libc::EBUSY) || !matches!(self.sub_change, Some(Some(_))) {
            return None;
        }
        self.sub_change = Some(None);
        self.plane_color = None;
        Some(copy_error(e))
    }

    /// Says the picture was refused (once a file) when the commit went through without it:
    /// otherwise the kernel refused something else, and that error is reported as it is.
    fn blame_subtitle(&mut self, refused: &io::Error, retry: &Result<(), DisplayError>) {
        if retry.is_ok() {
            self.say_sub_refused(refused);
        }
    }

    fn say_sub_refused(&mut self, e: &io::Error) {
        if !self.sub_refused {
            self.sub_refused = true;
            log!(
                "the kernel refused a subtitle picture ({e}): left out, the frame shown without it (said once a file)"
            );
        }
    }

    /// A frame's request: the video plane, and the subtitle and UI changes waiting.
    fn frame_request(&mut self, fb: u32, desc: &PrimeDesc) -> Vec<(u32, u32, u64)> {
        let mut req = Vec::new();
        self.video_props(&mut req, fb, desc);
        self.sub_props_if_changed(&mut req);
        self.ui_props_if_changed(&mut req);
        req
    }

    /// Commits `frame` on the video plane with `flags` (which ask for a flip event), the UI
    /// and subtitle changes that wait with it. Gives the frame back when the kernel said
    /// `EBUSY`.
    fn show(
        &mut self,
        frame: Box<dyn PrimeFrame>,
        flags: u32,
    ) -> Result<Option<Box<dyn PrimeFrame>>, DisplayError> {
        let in_use = self.framebuffers_shown();
        let fb = {
            let Inner { dev, imported, .. } = self;
            imported.framebuffer_for(dev.as_mut(), frame.desc(), &in_use)?
        };
        let tag = self.new_tag();
        let req = self.frame_request(fb, frame.desc());
        let mut result = self.commit(&req, flags, "frame", tag);
        // again without a GPU front end's frame when the kernel refused the commit: a UI frame
        // never costs the video one, nor the subtitle; it is to blame only when the commit
        // goes through without it
        if let Some(left_out) = self.leave_out_gpu_frame(&result) {
            let req = self.frame_request(fb, frame.desc());
            result = self.commit(&req, flags, "frame", tag);
            self.blame_gpu_frame(left_out, &result);
        }
        // again without the subtitle picture when the kernel refused it: a subtitle never
        // costs the video a frame
        if let Some(refused) = self.drop_refused_subtitle(&result) {
            let req = self.frame_request(fb, frame.desc());
            result = self.commit(&req, flags, "frame", tag);
            self.blame_subtitle(&refused, &result);
        }
        match result {
            Ok(()) => {
                let picture = self.tap_counts.next_picture();
                self.pending = Some(Shown::new(frame, fb, picture));
                self.flip = Some(Pending {
                    flip: true,
                    new_frame: true,
                    since: Instant::now(),
                    tag,
                });
                self.ui_committed();
                self.sub_committed();
                Ok(None)
            }
            Err(DisplayError::Rejected(_, e)) if e.raw_os_error() == Some(libc::EBUSY) => {
                self.plane_color = None;
                Ok(Some(frame))
            }
            Err(e) => {
                self.plane_color = None;
                Err(e)
            }
        }
    }

    /// An idle refresh's request: the subtitle and UI changes waiting, and the frame on
    /// screen again with `recommit`. Empty when there is nothing to commit.
    fn refresh_request(&mut self, recommit: bool) -> Vec<(u32, u32, u64)> {
        let mut req = Vec::new();
        self.sub_props_if_changed(&mut req);
        self.ui_props_if_changed(&mut req);
        if recommit
            && let Some(fb) = self.on_screen.as_ref().map(|s| s.fb)
            && let Some(pid) = self.video_plane.props.get("FB_ID").map(|p| p.id)
        {
            req.push((self.video_plane.id, pid, u64::from(fb)));
        }
        req
    }

    /// A refresh with nothing to commit: a vblank event keeps the clock ticking.
    fn idle_vblank(&mut self) -> Result<(), DisplayError> {
        let crtc = self.crtc.id;
        let tag = self.new_tag();
        self.dev
            .queue_vblank(crtc, tag)
            .map_err(|e| DisplayError::Io("asking for a vblank event (CRTC_QUEUE_SEQUENCE)", e))?;
        self.flip = Some(Pending {
            flip: false,
            new_frame: false,
            since: Instant::now(),
            tag,
        });
        Ok(())
    }

    fn ui_props_if_changed(&mut self, req: &mut Vec<(u32, u32, u64)>) {
        // a GPU frame whose fence has signalled joins this commit; nothing while none is lent
        self.gpu_promote();
        if let Some(change) = self.ui_change {
            self.ui_props(req, change);
        }
    }

    /// The UI change went out in a commit.
    fn ui_committed(&mut self) {
        if let Some(change) = self.ui_change.take() {
            for (i, s) in self.ui.iter_mut().enumerate() {
                if Some(i) == change && s.state == UiState::Pending {
                    s.state = UiState::InFlight;
                }
            }
            self.ui_enabled = change.is_some();
            if change.is_none() {
                // hidden: what was on screen is free once this flips
                for s in self.ui.iter_mut() {
                    if s.state == UiState::OnScreen {
                        s.state = UiState::InFlight;
                    }
                }
            }
        }
    }

    /// The commit carrying a UI change flipped.
    fn ui_flipped(&mut self) {
        let any_new = self
            .ui
            .iter()
            .any(|s| s.state == UiState::InFlight && s.buf.is_some());
        if !any_new {
            return;
        }
        let hidden = !self.ui_enabled;
        let mut shown = Vec::new();
        let mut off = Vec::new();
        for (i, s) in self.ui.iter_mut().enumerate() {
            match s.state {
                UiState::OnScreen => {
                    s.state = UiState::Free;
                    off.push(i);
                }
                UiState::InFlight => {
                    if hidden {
                        s.state = UiState::Free;
                        off.push(i);
                    } else {
                        s.state = UiState::OnScreen;
                        shown.push(i);
                    }
                }
                _ => {}
            }
        }
        // the GPU path's news: the new frame first, then the one it replaced
        for i in shown {
            self.gpu_shown(i);
        }
        for i in off {
            self.gpu_release(i, gpu::GpuRelease::OffScreen);
        }
    }

    fn video_off(&mut self) -> Result<(), DisplayError> {
        let mut req = Vec::new();
        let p = &self.video_plane.props;
        put(&mut req, self.video_plane.id, p, "FB_ID", 0);
        put(&mut req, self.video_plane.id, p, "CRTC_ID", 0);
        if self.sub_enabled || self.sub_change.is_some() {
            self.sub_change = Some(None);
            self.sub_props_if_changed(&mut req);
        }
        self.commit(&req, 0, "video plane off", 0)?;
        self.plane_color = None;
        self.sub_committed();
        self.sub_flipped();
        Ok(())
    }

    /// Drops every frame and framebuffer of the decoder. Only after the plane is off or shows
    /// something else.
    fn release_video(&mut self) {
        self.tap_revoke_all("the decoder's frames are let go");
        if self.pending.is_some() || self.on_screen.is_some() {
            self.tap_stopped();
        }
        self.video_colour = None;
        self.pending = None;
        self.on_screen = None;
        self.imported.retire_all();
        let Inner { dev, imported, .. } = self;
        imported.remove_retired(dev.as_mut(), &[]);
    }

    /// Turns the CRTC off, for a modeset right after it to light it again (`modeset`'s
    /// `relight`). Refused, that modeset goes on without it, and says so.
    fn crtc_off(&mut self) {
        let mut req = Vec::new();
        put(&mut req, self.crtc.id, &self.crtc.props, "ACTIVE", 0);
        log!("the output off and on again: only its HDR metadata changes");
        if let Err(e) = self.commit(&req, ATOMIC_ALLOW_MODESET, "CRTC off", 0) {
            log!("the TV may keep the last file's HDR metadata: {e}");
        }
    }

    fn modeset(
        &mut self,
        req: &OutputRequest,
        first: Option<Box<dyn PrimeFrame>>,
    ) -> Result<OutputState, DisplayError> {
        let conn_props = self.conn.props.clone();
        if req.hdr.is_some() && conn_props.get("HDR_OUTPUT_METADATA").is_none() {
            return Err(DisplayError::NoHdrProperty);
        }
        let mode_blob = self
            .dev
            .create_blob(&modeinfo_bytes(&req.mode))
            .map_err(|e| DisplayError::Io("creating the MODE_ID blob", e))?;
        let hdr_blob = match &req.hdr {
            Some(md) => match self.dev.create_blob(&md.to_blob()) {
                Ok(id) => Some(id),
                Err(e) => {
                    let _ = self.dev.destroy_blob(mode_blob);
                    return Err(DisplayError::Io("creating the HDR_OUTPUT_METADATA blob", e));
                }
            },
            None => None,
        };
        let fb = match &first {
            Some(f) => {
                let in_use = self.framebuffers_shown();
                let Inner { dev, imported, .. } = self;
                match imported.framebuffer_for(dev.as_mut(), f.desc(), &in_use) {
                    Ok(fb) => Some(fb),
                    Err(e) => {
                        let _ = self.dev.destroy_blob(mode_blob);
                        if let Some(b) = hdr_blob {
                            let _ = self.dev.destroy_blob(b);
                        }
                        return Err(e);
                    }
                }
            }
            None => None,
        };
        let previous_output = self.output.clone();
        // the plane positions follow the new mode
        self.output.mode = req.mode.clone();
        let mut r: Vec<(u32, u32, u64)> = Vec::new();
        let cid = self.conn.id;
        put(&mut r, cid, &conn_props, "CRTC_ID", u64::from(self.crtc.id));
        if conn_props
            .get("Colorspace")
            .is_some_and(|p| p.enum_value(&req.colorspace).is_none())
        {
            log!(
                "Colorspace has no value {:?}; using Default",
                req.colorspace
            );
        }
        let colorspace = self.colorspace_for(req).map(|(v, name)| {
            put(&mut r, cid, &conn_props, "Colorspace", v);
            name
        });
        let max_bpc = self.max_bpc_for(req).map(|(v, bpc)| {
            put(&mut r, cid, &conn_props, "max bpc", v);
            bpc
        });
        // from one HDR file's output straight to another's: the kernel (6.18) takes new
        // metadata alone for no mode change (drm_atomic_helper_connector_hdmi_check,
        // vc4_hdmi_connector_atomic_check) and vc4 writes the HDR infoframe only as it lights
        // the output (vc4_hdmi_encoder_post_crtc_enable), so the TV would go on with the last
        // file's: the CRTC goes off and on again for it
        let relight = self.held()
            && previous_output.hdr != req.hdr
            && same_timing(&previous_output.mode, &req.mode)
            && previous_output.colorspace == colorspace;
        put(
            &mut r,
            cid,
            &conn_props,
            "HDR_OUTPUT_METADATA",
            u64::from(hdr_blob.unwrap_or(0)),
        );
        let crtc_props = self.crtc.props.clone();
        put(
            &mut r,
            self.crtc.id,
            &crtc_props,
            "MODE_ID",
            u64::from(mode_blob),
        );
        put(&mut r, self.crtc.id, &crtc_props, "ACTIVE", 1);
        self.plane_color = None;
        match (&first, fb) {
            (Some(f), Some(fb)) => self.video_props(&mut r, fb, f.desc()),
            _ => {
                let p = &self.video_plane.props;
                put(&mut r, self.video_plane.id, p, "FB_ID", 0);
                put(&mut r, self.video_plane.id, p, "CRTC_ID", 0);
            }
        }
        // the UI plane as it is (rescaled to the new mode), or as it is about to be
        let ui_slot = match self.ui_change {
            Some(change) => change,
            None => self.ui.iter().position(|s| s.state == UiState::OnScreen),
        };
        let had_ui_enabled = self.ui_enabled;
        self.ui_enabled = false;
        self.ui_props(&mut r, ui_slot);
        // the subtitle picture placed again for the new mode; off with no video
        let sub_next = if first.is_some() {
            self.sub_change
                .clone()
                .unwrap_or_else(|| self.sub_shown.clone())
        } else {
            None
        };
        let had_sub_enabled = self.sub_enabled;
        self.sub_enabled = false;
        for p in &self.other_planes {
            put(&mut r, p.id, &p.props, "FB_ID", 0);
            put(&mut r, p.id, &p.props, "CRTC_ID", 0);
        }
        let without_sub = r.len();
        self.sub_props(&mut r, sub_next.as_deref());
        let label = format!(
            "{} {:?}{}, max bpc {}, Colorspace {}",
            req.mode,
            req.dynamic,
            req.hdr
                .as_ref()
                .map_or(String::new(), |m| format!(" ({m})")),
            max_bpc.map_or("-".to_string(), |b| b.to_string()),
            colorspace.as_deref().unwrap_or("-")
        );
        log!("modeset: {label}: {}", self.describe(&r));
        let started = Instant::now();
        let mut test = self
            .dev
            .commit(&r, ATOMIC_TEST_ONLY | ATOMIC_ALLOW_MODESET, 0);
        // the subtitle picture never costs the mode: tried again without it
        let mut sub_next = sub_next;
        if let Err(e) = &test
            && sub_next.is_some()
        {
            let refused = copy_error(e);
            sub_next = None;
            r.truncate(without_sub);
            self.sub_props(&mut r, None);
            test = self
                .dev
                .commit(&r, ATOMIC_TEST_ONLY | ATOMIC_ALLOW_MODESET, 0);
            // the picture was to blame only when the mode goes through without it
            if test.is_ok() {
                self.say_sub_refused(&refused);
            }
        }
        if relight && test.is_ok() {
            self.crtc_off();
        }
        let tag = self.new_tag();
        let result = match test {
            Ok(()) => self
                .dev
                .commit(&r, ATOMIC_ALLOW_MODESET | PAGE_FLIP_EVENT, tag)
                .map_err(|e| ("modeset", e)),
            Err(e) => Err(("modeset (TEST_ONLY)", e)),
        };
        self.commits += 2;
        if relight && matches!(result, Err(("modeset", _))) {
            // the output went dark for it: the next one has to be a modeset
            self.held.store(false, Ordering::Release);
        }
        if let Err((what, e)) = result {
            self.failed_commits += 1;
            log!("{what} refused: {e}");
            self.output = previous_output;
            self.ui_enabled = had_ui_enabled;
            self.sub_enabled = had_sub_enabled;
            self.plane_color = None;
            let _ = self.dev.destroy_blob(mode_blob);
            if let Some(b) = hdr_blob {
                let _ = self.dev.destroy_blob(b);
            }
            return Err(DisplayError::Rejected(what, e));
        }
        log!("modeset done in {} ms", started.elapsed().as_millis());
        // the vblank count may start again with the CRTC: the flips go on by their times
        self.flips.modeset(gpu::period_ns(&req.mode));
        if let Some(old) = self.mode_blob.replace(mode_blob) {
            let _ = self.dev.destroy_blob(old);
        }
        if let Some(old) = std::mem::replace(&mut self.hdr_blob, hdr_blob) {
            let _ = self.dev.destroy_blob(old);
        }
        if self.ui_change.is_some() {
            self.ui_committed();
        } else {
            self.ui_enabled = ui_slot.is_some();
        }
        self.sub_change = Some(sub_next);
        self.sub_committed();
        self.sub_flipped();
        // the console's planes are off now and stay so
        self.other_planes.iter_mut().for_each(|p| p.crtc_id = 0);
        self.output = OutputState {
            mode: req.mode.clone(),
            dynamic: req.dynamic,
            hdr: req.hdr,
            max_bpc,
            colorspace,
        };
        if !same_timing(&previous_output.mode, &req.mode) || previous_output.dynamic != req.dynamic
        {
            // a GPU front end keeps its buffers (the plane scales them to the new mode) and
            // hears of the new output
            self.gpu_output_changed();
        }
        match (first, fb) {
            (Some(frame), Some(fb)) => {
                let picture = self.tap_counts.next_picture();
                self.pending = Some(Shown::new(frame, fb, picture));
            }
            _ => {
                // the plane is off: what it showed can go at the flip
                if let Some(old) = self.on_screen.take() {
                    self.pending = None;
                    drop(old);
                    self.tap_revoke_all("the video plane is off");
                    self.tap_stopped();
                }
            }
        }
        self.flip = Some(Pending {
            flip: true,
            new_frame: self.pending.is_some(),
            since: Instant::now(),
            tag,
        });
        Ok(self.output.clone())
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let fd = self.event_fd;
        let mut g = self.lock();
        g.settle_pending(fd);
        // never leave the TV in HDR (the console doesn't reset these properties)
        if g.differs_from_ui() {
            log!("closing: back to the UI mode in SDR");
            let req = g.ui_request();
            if let Err(e) = g.modeset(&req, None) {
                log!("closing: restoring SDR failed: {e}");
            }
            g.settle_pending(fd);
        }
        g.release_video();
        if let Some(b) = g.mode_blob.take() {
            let _ = g.dev.destroy_blob(b);
        }
        if let Some(b) = g.hdr_blob.take() {
            let _ = g.dev.destroy_blob(b);
        }
        let (imports, hits, commits, failed) = (
            g.imported.imports,
            g.imported.hits,
            g.commits,
            g.failed_commits,
        );
        log!(
            "closed: {commits} commits ({failed} failed), {imports} framebuffers imported, {hits} cache hits, driver {}",
            g.driver
        );
    }
}

/// The same error again (`io::Error` isn't `Clone`): the OS code when there is one.
fn copy_error(e: &io::Error) -> io::Error {
    e.raw_os_error().map_or_else(
        || io::Error::new(e.kind(), e.to_string()),
        io::Error::from_raw_os_error,
    )
}
