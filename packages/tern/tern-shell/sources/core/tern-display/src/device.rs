// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the display logic needs from a DRM device, as a trait: the real one (libdrm, built for
//! the Pi only) and a fake for tests implement it. Plain data and safe calls only.

use std::io;
use std::os::fd::{OwnedFd, RawFd};

use tern_core::mode::ModeTiming;

use crate::formats::FormatModifiers;

/// `DRM_MODE_PROP_*` flags and types (used by the libdrm device).
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_RANGE: u32 = 1 << 1;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_IMMUTABLE: u32 = 1 << 2;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_ENUM: u32 = 1 << 3;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_BLOB: u32 = 1 << 4;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_BITMASK: u32 = 1 << 5;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_EXTENDED_TYPE: u32 = 0x0000_ffc0;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_OBJECT: u32 = 1 << 6;
#[cfg_attr(not(tern_hw), allow(dead_code))]
pub const PROP_SIGNED_RANGE: u32 = 2 << 6;

/// Atomic commit flags.
pub const PAGE_FLIP_EVENT: u32 = 0x01;
pub const ATOMIC_TEST_ONLY: u32 = 0x0100;
pub const ATOMIC_NONBLOCK: u32 = 0x0200;
pub const ATOMIC_ALLOW_MODESET: u32 = 0x0400;

/// A property's kind, with what the kernel says about its values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropKind {
    Range { min: u64, max: u64 },
    SignedRange { min: i64, max: i64 },
    Enum(Vec<(String, u64)>),
    Bitmask(Vec<(String, u64)>),
    Blob,
    Object,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prop {
    pub id: u32,
    pub name: String,
    pub kind: PropKind,
    pub immutable: bool,
    /// The value when the topology was read.
    pub value: u64,
}

impl Prop {
    /// The value of an enum entry by name.
    pub fn enum_value(&self, name: &str) -> Option<u64> {
        match &self.kind {
            PropKind::Enum(e) | PropKind::Bitmask(e) => {
                e.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
            }
            _ => None,
        }
    }

    /// The name of an enum value.
    pub fn enum_name(&self, value: u64) -> Option<&str> {
        match &self.kind {
            PropKind::Enum(e) => e.iter().find(|(_, v)| *v == value).map(|(n, _)| n.as_str()),
            _ => None,
        }
    }

    /// A range value clamped to the property's range.
    pub fn clamp(&self, value: u64) -> u64 {
        match self.kind {
            PropKind::Range { min, max } => value.clamp(min, max),
            _ => value,
        }
    }

    pub fn describe(&self) -> String {
        let kind = match &self.kind {
            PropKind::Range { min, max } => format!("range {min}..{max}"),
            PropKind::SignedRange { min, max } => format!("signed range {min}..{max}"),
            PropKind::Enum(e) => format!(
                "enum [{}]",
                e.iter()
                    .map(|(n, v)| format!("{n}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            PropKind::Bitmask(e) => format!(
                "bitmask [{}]",
                e.iter()
                    .map(|(n, v)| format!("{n}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            PropKind::Blob => "blob".into(),
            PropKind::Object => "object".into(),
            PropKind::Unknown => "unknown".into(),
        };
        let current = match self.enum_name(self.value) {
            Some(n) => n.to_string(),
            None => self.value.to_string(),
        };
        format!(
            "{} (id {}, {}{}) = {}",
            self.name,
            self.id,
            kind,
            if self.immutable { ", immutable" } else { "" },
            current
        )
    }
}

/// The properties of one object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Props(pub Vec<Prop>);

impl Props {
    pub fn get(&self, name: &str) -> Option<&Prop> {
        self.0.iter().find(|p| p.name == name)
    }

    pub fn by_id(&self, id: u32) -> Option<&Prop> {
        self.0.iter().find(|p| p.id == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connected,
    Disconnected,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectorInfo {
    pub id: u32,
    /// "HDMI-A-1": the type's kernel name and the type id.
    pub name: String,
    pub connection: Connection,
    pub modes: Vec<ModeTiming>,
    pub props: Props,
    /// The EDID blob's bytes, when the sink gave one.
    pub edid: Option<Vec<u8>>,
    /// Bitmask of CRTC indices the connector's encoders can drive.
    pub possible_crtcs: u32,
    /// The CRTC driving it now (from its current encoder), if any.
    pub current_crtc: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrtcInfo {
    pub id: u32,
    /// Its index in the resources, the bit in `possible_crtcs`.
    pub index: u32,
    /// The mode it scans out now, if active.
    pub mode: Option<ModeTiming>,
    pub props: Props,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaneType {
    Overlay,
    Primary,
    Cursor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaneInfo {
    pub id: u32,
    pub kind: PlaneType,
    pub possible_crtcs: u32,
    /// From `IN_FORMATS` where the plane has it, else the plain format list (LINEAR).
    pub formats: Vec<FormatModifiers>,
    pub props: Props,
    /// The CRTC it is on now (0: off).
    pub crtc_id: u32,
}

/// Everything read from the device at start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topology {
    pub driver: String,
    pub connectors: Vec<ConnectorInfo>,
    pub crtcs: Vec<CrtcInfo>,
    pub planes: Vec<PlaneInfo>,
    /// `DRM_CAP_TIMESTAMP_MONOTONIC`.
    pub monotonic_timestamps: bool,
    /// `DRM_CAP_ADDFB2_MODIFIERS`.
    pub fb_modifiers: bool,
}

/// One buffer object of a DRM PRIME frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimeObject {
    /// The dma-buf; it stays owned by the frame.
    pub fd: RawFd,
    pub size: u64,
    pub modifier: u64,
}

/// One plane of the frame's first layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimePlane {
    pub object: usize,
    pub offset: u32,
    pub pitch: u32,
}

/// How the frame's YCbCr turns into RGB (the plane's `COLOR_ENCODING`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorEncoding {
    Bt601,
    #[default]
    Bt709,
    Bt2020,
}

impl ColorEncoding {
    pub fn prop_name(&self) -> &'static str {
        match self {
            ColorEncoding::Bt601 => "ITU-R BT.601 YCbCr",
            ColorEncoding::Bt709 => "ITU-R BT.709 YCbCr",
            ColorEncoding::Bt2020 => "ITU-R BT.2020 YCbCr",
        }
    }
}

/// The frame's code range (the plane's `COLOR_RANGE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorRange {
    #[default]
    Limited,
    Full,
}

impl ColorRange {
    pub fn prop_name(&self) -> &'static str {
        match self {
            ColorRange::Limited => "YCbCr limited range",
            ColorRange::Full => "YCbCr full range",
        }
    }
}

/// A decoded frame as the display takes it: the dma-bufs and their layout, as FFmpeg's
/// `AVDRMFrameDescriptor` gives them (layer 0), and the visible part.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrimeDesc {
    pub objects: Vec<PrimeObject>,
    pub format: u32,
    pub planes: Vec<PrimePlane>,
    /// The visible size (right and bottom crop applied).
    pub width: u32,
    pub height: u32,
    pub crop_left: u32,
    pub crop_top: u32,
    /// Sample aspect ratio; (0, 0) or (1, 1) for square pixels.
    pub sar: (u32, u32),
    pub encoding: ColorEncoding,
    pub range: ColorRange,
}

/// Whether a frame may be held past its time on screen for the video tap, and why not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holdable {
    /// Its decoder has buffers to spare for it ([`crate::TAP_HOLD`] more).
    Yes,
    /// A software frame: its buffer is from the scanout pool, which the decoder waits on.
    Software,
    /// Its decoder has no buffer to spare (opened before the tap was asked for).
    NoRoom,
}

/// A frame the display can show. It owns the decoder's buffer: dropping it gives the buffer
/// back. The display keeps it until the flip that replaces it on screen has completed (and,
/// for the video tap, while a UI holds it).
pub trait PrimeFrame: Send {
    fn desc(&self) -> &PrimeDesc;
    /// Whether it may be held for the video tap; no, unless its maker says so.
    fn holdable(&self) -> Holdable {
        Holdable::NoRoom
    }
}

/// A CPU-drawable buffer with its framebuffer, for the UI plane (ARGB8888, linear).
pub trait DumbBuffer: Send {
    fn fb_id(&self) -> u32;
    fn width(&self) -> u32;
    fn height(&self) -> u32;
    /// Bytes per row.
    fn stride(&self) -> u32;
    fn pixels(&mut self) -> &mut [u8];
    /// A dma-buf of the buffer (PRIME), the caller's own: what a GPU front end renders into
    /// (ADR-0012). Each call makes a new one onto the same memory.
    fn export(&self) -> io::Result<OwnedFd>;
}

/// Makes dumb buffers on a device from any thread, apart from the [`Device`] (whose owner
/// holds a lock the presenter waits on): the subtitles' buffers.
pub trait DumbMaker: Send + Sync {
    /// As [`Device::create_dumb`].
    fn create_dumb(&self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>>;
}

/// What a vblank or flip event says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrmEvent {
    /// A page flip completed (a commit with `PAGE_FLIP_EVENT`), or else a vblank came that
    /// was asked for with `CRTC_QUEUE_SEQUENCE`.
    pub flip: bool,
    /// The vblank count (32 bits in flip events; the sequence event's 64 bits truncated).
    pub sequence: u32,
    /// When that vblank was, on `CLOCK_MONOTONIC`, in microseconds.
    pub time_us: i64,
    pub crtc_id: u32,
    /// The request's tag (the kernel's `user_data`), to tell its event from a stale one.
    pub tag: u64,
}

/// `DRM_EVENT_VBLANK`, `DRM_EVENT_FLIP_COMPLETE`, `DRM_EVENT_CRTC_SEQUENCE`.
const EVENT_VBLANK: u32 = 0x01;
const EVENT_FLIP_COMPLETE: u32 = 0x02;
const EVENT_CRTC_SEQUENCE: u32 = 0x03;

/// Parses what `read(2)` returned from the DRM fd: `struct drm_event { u32 type, length }`
/// headers, each followed by its body. Flip and vblank events are `struct drm_event_vblank`
/// (u64 user_data, u32 tv_sec, u32 tv_usec, u32 sequence, u32 crtc_id); sequence events
/// `struct drm_event_crtc_sequence` (u64 user_data, s64 time_ns, u64 sequence). Other events
/// and a cut-short tail are skipped.
pub fn parse_events(buf: &[u8]) -> Vec<DrmEvent> {
    let u32_at = |at: usize| -> Option<u32> {
        buf.get(at..at + 4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
    };
    let u64_at = |at: usize| -> Option<u64> {
        let b = buf.get(at..at + 8)?;
        Some(u64::from_ne_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    };
    let mut out = Vec::new();
    let mut at = 0;
    while let (Some(kind), Some(len)) = (u32_at(at), u32_at(at + 4)) {
        let len = len as usize;
        if len < 8 || at + len > buf.len() {
            break;
        }
        match kind {
            EVENT_VBLANK | EVENT_FLIP_COMPLETE if len >= 32 => {
                if let (Some(tag), Some(sec), Some(usec), Some(seq), Some(crtc)) = (
                    u64_at(at + 8),
                    u32_at(at + 16),
                    u32_at(at + 20),
                    u32_at(at + 24),
                    u32_at(at + 28),
                ) {
                    out.push(DrmEvent {
                        flip: kind == EVENT_FLIP_COMPLETE,
                        sequence: seq,
                        time_us: i64::from(sec) * 1_000_000 + i64::from(usec),
                        crtc_id: crtc,
                        tag,
                    });
                }
            }
            EVENT_CRTC_SEQUENCE if len >= 32 => {
                if let (Some(tag), Some(ns), Some(seq)) =
                    (u64_at(at + 8), u64_at(at + 16), u64_at(at + 24))
                {
                    out.push(DrmEvent {
                        flip: false,
                        sequence: seq as u32,
                        time_us: (ns as i64) / 1000,
                        crtc_id: 0,
                        tag,
                    });
                }
            }
            _ => {}
        }
        at += len;
    }
    out
}

/// Reads one connector again after a hot-plug: the kernel probes it (as DRM master, a forced
/// probe: it reads the sink's EDID over DDC, which takes tens of milliseconds, and lists its
/// modes anew). A handle of its own, used without the display's lock, so a probe during
/// playback doesn't hold up the presenter.
pub trait ConnectorProbe: Send {
    fn probe_connector(&mut self, id: u32) -> io::Result<ConnectorInfo>;
    /// Whether the sink's EDID answers on connector `name`'s DDC bus, asked without the
    /// kernel's probe ([`crate::ddc`]); `None` when the bus can't be asked (probe instead).
    fn edid_answers(&mut self, name: &str) -> Option<bool>;
}

/// A DRM device as the display logic uses it.
pub trait Device: Send {
    /// The device path and driver, for the log.
    fn name(&self) -> String;
    /// Connectors, CRTCs, planes, their properties and the connector modes.
    fn topology(&mut self) -> io::Result<Topology>;
    /// A [`ConnectorProbe`] on the same device (the same open file: it is DRM master too).
    fn connector_probe(&self) -> Box<dyn ConnectorProbe>;
    /// An atomic commit of `(object, property, value)` triples; its event (with
    /// `PAGE_FLIP_EVENT`) carries `tag`.
    fn commit(&mut self, props: &[(u32, u32, u64)], flags: u32, tag: u64) -> io::Result<()>;
    fn create_blob(&mut self, data: &[u8]) -> io::Result<u32>;
    fn destroy_blob(&mut self, id: u32) -> io::Result<()>;
    /// Imports a frame's dma-bufs and makes a framebuffer of them.
    fn add_prime_fb(&mut self, desc: &PrimeDesc) -> io::Result<u32>;
    /// Removes a framebuffer that is not on screen.
    fn remove_fb(&mut self, fb: u32) -> io::Result<()>;
    /// A key that tells one dma-buf from every other for its lifetime (its inode).
    fn buffer_key(&mut self, fd: RawFd) -> io::Result<u64>;
    /// A CPU-drawable ARGB8888 buffer with a framebuffer.
    fn create_dumb(&mut self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>>;
    /// A [`DumbMaker`] on the same device (the same open file).
    fn dumb_maker(&self) -> Box<dyn DumbMaker>;
    /// Asks for an event, carrying `tag`, at the next vblank of `crtc`.
    fn queue_vblank(&mut self, crtc: u32, tag: u64) -> io::Result<()>;
    /// Reads the events that are there, without waiting.
    fn read_events(&mut self) -> io::Result<Vec<DrmEvent>>;
    /// The fd to poll for events (the real device's DRM fd); `None` for the fake, whose events
    /// are there as soon as a commit is made.
    fn raw_fd(&self) -> Option<RawFd>;
    /// Without an fd (the fake): lets up to `timeout` pass, so the next event comes due.
    /// Returns how long the caller must still sleep, without holding the display, for that
    /// time to pass (zero when the fake's clock jumped).
    fn idle_wait(&mut self, _timeout: std::time::Duration) -> std::time::Duration {
        std::time::Duration::ZERO
    }
    /// The current time on the clock events are stamped with, in microseconds.
    fn now_us(&self) -> i64;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vblank_event(kind: u32, sec: u32, usec: u32, seq: u32, crtc: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [kind, 32] {
            b.extend_from_slice(&v.to_ne_bytes());
        }
        b.extend_from_slice(&0xdead_beefu64.to_ne_bytes());
        for v in [sec, usec, seq, crtc] {
            b.extend_from_slice(&v.to_ne_bytes());
        }
        b
    }

    #[test]
    fn parses_flip_and_sequence_events() {
        let mut buf = vblank_event(EVENT_FLIP_COMPLETE, 12, 345_678, 1000, 99);
        // a sequence event
        for v in [EVENT_CRTC_SEQUENCE, 32] {
            buf.extend_from_slice(&v.to_ne_bytes());
        }
        buf.extend_from_slice(&7u64.to_ne_bytes());
        buf.extend_from_slice(&12_387_386_000i64.to_ne_bytes());
        buf.extend_from_slice(&1001u64.to_ne_bytes());
        // an unknown event type is skipped
        for v in [0x8000_0000u32, 16, 0, 0] {
            buf.extend_from_slice(&v.to_ne_bytes());
        }
        buf.extend(vblank_event(EVENT_VBLANK, 12, 429_094, 1002, 99));
        let ev = parse_events(&buf);
        assert_eq!(
            ev,
            vec![
                DrmEvent {
                    flip: true,
                    sequence: 1000,
                    time_us: 12_345_678,
                    crtc_id: 99,
                    tag: 0xdead_beef
                },
                DrmEvent {
                    flip: false,
                    sequence: 1001,
                    time_us: 12_387_386,
                    crtc_id: 0,
                    tag: 7
                },
                DrmEvent {
                    flip: false,
                    sequence: 1002,
                    time_us: 12_429_094,
                    crtc_id: 99,
                    tag: 0xdead_beef
                },
            ]
        );
    }

    #[test]
    fn a_cut_short_read_is_ignored() {
        let buf = vblank_event(EVENT_FLIP_COMPLETE, 1, 2, 3, 4);
        assert!(parse_events(&buf[..20]).is_empty());
        assert!(parse_events(&[]).is_empty());
        // a zero length would loop forever if it were not refused
        assert!(parse_events(&[2, 0, 0, 0, 0, 0, 0, 0]).is_empty());
    }

    #[test]
    fn props_by_name() {
        let p = Prop {
            id: 5,
            name: "Colorspace".into(),
            kind: PropKind::Enum(vec![("Default".into(), 0), ("BT2020_RGB".into(), 9)]),
            immutable: false,
            value: 9,
        };
        assert_eq!(p.enum_value("BT2020_RGB"), Some(9));
        assert_eq!(p.enum_value("nope"), None);
        assert!(p.describe().ends_with("= BT2020_RGB"));
        let r = Prop {
            id: 6,
            name: "max bpc".into(),
            kind: PropKind::Range { min: 8, max: 12 },
            immutable: false,
            value: 8,
        };
        assert_eq!(r.clamp(16), 12);
        assert_eq!(r.clamp(6), 8);
    }
}
