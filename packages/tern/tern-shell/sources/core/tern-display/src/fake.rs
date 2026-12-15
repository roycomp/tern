// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A fake DRM device shaped like the Pi 5's (vc4: HDMI-A-1, a primary plane with zpos 0, two
//! overlays above it (the Pi has 16), the HDR properties), for tests of the display and the
//! player without a display. It records every commit and blob, and answers each commit that
//! asks for an event with a flip one refresh later. It refuses a plane the way the kernel
//! would: a source outside its dumb buffer (`ENOSPC`, drm_atomic.c's plane check), an empty
//! destination, a zpos out of the plane's range, or a source shrunk 32 times or more
//! (`EINVAL`: vc4 scales up by any factor but its TPZ downscaler takes a ratio below 32,
//! vc4_plane.c's `SCALER_TPZ0_SCALE_MASK` checks); a test can make it refuse one plane
//! outright ([`FakeState::refuse_plane`], as for a scaler memory it lacks).

use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tern_core::mode::ModeTiming;

use crate::device::*;
use crate::formats::{self, FormatModifiers};

/// One commit as the fake saw it: (object, property, value) triples and the flags.
pub type Commit = (Vec<(u32, u32, u64)>, u32);

/// What the TV gives the connector now: what the next probe reads (a test changes it, then
/// sends a hot-plug, as the TV coming on or going to standby would).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeSink {
    pub connection: Connection,
    pub modes: Vec<ModeTiming>,
    pub edid: Option<Vec<u8>>,
}

impl Default for FakeSink {
    fn default() -> Self {
        FakeSink {
            connection: Connection::Connected,
            modes: Vec::new(),
            edid: None,
        }
    }
}

/// What the fake saw; shared with the test through [`FakeDevice::state`].
#[derive(Default, Debug)]
pub struct FakeState {
    /// The sink the next connector probe finds.
    pub sink: FakeSink,
    /// Connector probes made.
    pub probes: u32,
    /// Fail the next probes with EIO.
    pub fail_probes: usize,
    /// The DDC bus can't be asked (the display then looks with probes).
    pub no_ddc: bool,
    /// Looks on the DDC bus for the sink's EDID.
    pub ddc_checks: u32,
    /// What the DDC bus answers, if not what the sink's EDID says (a sink whose bus
    /// answers while the kernel's probe finds no EDID).
    pub ddc_override: Option<bool>,
    /// Every commit: its triples and flags.
    pub commits: Vec<Commit>,
    pub blobs: HashMap<u32, Vec<u8>>,
    /// The dumb buffers' sizes by framebuffer, for the plane checks.
    pub dumb_sizes: HashMap<u32, (u32, u32)>,
    pub destroyed_blobs: Vec<u32>,
    pub fbs: Vec<u32>,
    pub removed_fbs: Vec<u32>,
    pub imports: u64,
    /// Fail this many of the next commits with EINVAL.
    pub fail_commits: usize,
    /// Refuse this many of the next non-blocking commits with EBUSY (a flip still pending
    /// in the kernel).
    pub busy_commits: usize,
    /// Fail every commit that sets HDR_OUTPUT_METADATA to a blob (a TV-less test of the
    /// fallback).
    pub refuse_hdr: bool,
    /// Fail every commit (tested or not) that sets a mode of this width, height and pixel
    /// clock (kHz), as the kernel refuses a mode it can't drive.
    pub refuse_modes: Vec<(u16, u16, u32)>,
    /// Fail every commit that puts a framebuffer on this plane with this errno.
    pub refuse_plane: Option<(u32, i32)>,
    pub sequence: u32,
    /// The vblank count a modeset starts again from (a driver whose count resets when the
    /// CRTC is set again); none: it runs on.
    pub modeset_sequence: Option<u32>,
    /// Refuse vblank requests (`CRTC_QUEUE_SEQUENCE`) with EINVAL.
    pub fail_vblanks: bool,
    /// Reads of the events (a hot loop shows as many).
    pub event_reads: u64,
    /// Each dumb buffer's stand-in dma-buf, by framebuffer: a pipe holding one byte (readable:
    /// idle) or none (a GPU still writing it: [`FakeState::set_busy`]).
    dmabufs: HashMap<u32, FakeDmaBuf>,
    /// The time of the last vblank an event was made for.
    pub time_us: i64,
    /// The fake's "now": events are readable once it reaches their time.
    pub clock_us: i64,
    pub period_us: i64,
    pending: Vec<DrmEvent>,
    next_id: u32,
    /// Set by [`FakeState::follow_real_time`]: the instant and fake time the clock follows
    /// the system's monotonic clock from.
    real: Option<(Instant, i64)>,
}

/// A dumb buffer's stand-in dma-buf (module comment of [`FakeState::set_busy`]).
#[derive(Debug)]
struct FakeDmaBuf {
    read: io::PipeReader,
    write: io::PipeWriter,
    busy: bool,
}

impl FakeState {
    fn make_dumb(&mut self, width: u32, height: u32) -> Box<dyn DumbBuffer> {
        self.next_id += 1;
        let fb = self.next_id;
        self.dumb_sizes.insert(fb, (width, height));
        // idle: one byte in the pipe; a pipe that can't be made exports nothing
        let dmabuf = io::pipe().ok().and_then(|(read, mut write)| {
            use std::io::Write;
            write.write_all(&[1]).ok()?;
            let export = read.try_clone().ok()?;
            self.dmabufs.insert(
                fb,
                FakeDmaBuf {
                    read,
                    write,
                    busy: false,
                },
            );
            Some(export)
        });
        Box::new(FakeDumb {
            fb,
            w: width,
            h: height,
            mem: vec![0; (width * height * 4) as usize],
            dmabuf,
        })
    }

    /// Makes the dumb buffer of framebuffer `fb` look written by a GPU (`busy`: its dma-buf
    /// polls unreadable, as while a write fence on it is unsignalled) or idle again.
    pub fn set_busy(&mut self, fb: u32, busy: bool) {
        use std::io::{Read, Write};
        let Some(b) = self.dmabufs.get_mut(&fb) else {
            return;
        };
        if busy && !b.busy {
            let mut byte = [0u8; 1];
            b.busy = b.read.read_exact(&mut byte).is_ok();
        } else if !busy && b.busy {
            b.busy = b.write.write_all(&[1]).is_err();
        }
    }

    /// The framebuffers of the dumb buffers `width` × `height`, oldest first.
    pub fn dumbs_of(&self, width: u32, height: u32) -> Vec<u32> {
        let mut fbs: Vec<u32> = self
            .dumb_sizes
            .iter()
            .filter(|(_, size)| **size == (width, height))
            .map(|(fb, _)| *fb)
            .collect();
        fbs.sort_unstable();
        fbs
    }

    /// From now on the fake's clock runs with the system's (tests with threads that sleep,
    /// like the audio's) instead of jumping to the next event when the display waits.
    pub fn follow_real_time(&mut self) {
        self.real = Some((Instant::now(), self.clock_us));
    }

    fn tick(&mut self) {
        if let Some((at, base)) = self.real {
            self.clock_us = base + at.elapsed().as_micros().min(i64::MAX as u128) as i64;
        }
    }

    /// The next vblank: the one after the last event's, or with a real-time clock the first
    /// after now.
    fn next_vblank(&mut self) {
        self.tick();
        let mut n = 1;
        if self.real.is_some() && self.clock_us >= self.time_us {
            n = (self.clock_us - self.time_us) / self.period_us.max(1) + 1;
        }
        self.sequence = self.sequence.wrapping_add(n as u32);
        self.time_us += n * self.period_us;
    }

    /// The value set for `prop` on `obj` by the last commit that set it.
    pub fn last_value(&self, obj: u32, prop: u32) -> Option<u64> {
        self.commits.iter().rev().find_map(|(r, _)| {
            r.iter()
                .rev()
                .find(|(o, p, _)| *o == obj && *p == prop)
                .map(|t| t.2)
        })
    }
}

pub struct FakeDevice {
    topology: Topology,
    state: Arc<Mutex<FakeState>>,
}

pub const CONNECTOR: u32 = 30;
pub const CRTC: u32 = 20;
pub const PRIMARY: u32 = 40;
pub const OVERLAY: u32 = 50;
pub const CURSOR: u32 = 60;
/// The second overlay (the subtitle plane's).
pub const OVERLAY2: u32 = 70;
/// A commit's flag for a test only (`DRM_MODE_ATOMIC_TEST_ONLY`), for tests reading commits.
pub const TEST_ONLY: u32 = ATOMIC_TEST_ONLY;

/// Property ids of the fake (unique across objects, so tests can find them).
pub mod prop {
    pub const CONN_CRTC_ID: u32 = 100;
    pub const EDID: u32 = 101;
    pub const COLORSPACE: u32 = 102;
    pub const MAX_BPC: u32 = 103;
    pub const HDR_OUTPUT_METADATA: u32 = 104;
    pub const MODE_ID: u32 = 110;
    pub const ACTIVE: u32 = 111;
    /// Plane properties: base + offset, base 200 for the primary, 300 the overlay, 400 the
    /// cursor.
    pub const FB_ID: u32 = 0;
    pub const CRTC_ID: u32 = 1;
    pub const SRC_X: u32 = 2;
    pub const SRC_Y: u32 = 3;
    pub const SRC_W: u32 = 4;
    pub const SRC_H: u32 = 5;
    pub const CRTC_X: u32 = 6;
    pub const CRTC_Y: u32 = 7;
    pub const CRTC_W: u32 = 8;
    pub const CRTC_H: u32 = 9;
    pub const COLOR_ENCODING: u32 = 10;
    pub const COLOR_RANGE: u32 = 11;
    pub const ZPOS: u32 = 12;
    pub const ALPHA: u32 = 13;
    pub const BLEND: u32 = 14;
    pub const PRIMARY_BASE: u32 = 200;
    pub const OVERLAY_BASE: u32 = 300;
    pub const OVERLAY2_BASE: u32 = 500;
}

fn p(id: u32, name: &str, kind: PropKind, value: u64) -> Prop {
    Prop {
        id,
        name: name.into(),
        kind,
        immutable: false,
        value,
    }
}

fn enums(list: &[(&str, u64)]) -> PropKind {
    PropKind::Enum(list.iter().map(|(n, v)| (n.to_string(), *v)).collect())
}

fn plane_props(base: u32, zpos: (u64, u64, bool), crtc: u64, fb: u64) -> Props {
    use prop::*;
    let range = |max: u64| PropKind::Range { min: 0, max };
    let mut z = p(
        base + ZPOS,
        "zpos",
        PropKind::Range {
            min: zpos.0,
            max: zpos.1,
        },
        zpos.0,
    );
    z.immutable = zpos.2;
    Props(vec![
        p(base + FB_ID, "FB_ID", PropKind::Object, fb),
        p(base + CRTC_ID, "CRTC_ID", PropKind::Object, crtc),
        p(base + SRC_X, "SRC_X", range(u64::from(u32::MAX)), 0),
        p(base + SRC_Y, "SRC_Y", range(u64::from(u32::MAX)), 0),
        p(base + SRC_W, "SRC_W", range(u64::from(u32::MAX)), 0),
        p(base + SRC_H, "SRC_H", range(u64::from(u32::MAX)), 0),
        p(
            base + CRTC_X,
            "CRTC_X",
            PropKind::SignedRange {
                min: i32::MIN.into(),
                max: i32::MAX.into(),
            },
            0,
        ),
        p(
            base + CRTC_Y,
            "CRTC_Y",
            PropKind::SignedRange {
                min: i32::MIN.into(),
                max: i32::MAX.into(),
            },
            0,
        ),
        p(
            base + CRTC_W,
            "CRTC_W",
            range(u64::from(i32::MAX as u32)),
            0,
        ),
        p(
            base + CRTC_H,
            "CRTC_H",
            range(u64::from(i32::MAX as u32)),
            0,
        ),
        p(
            base + COLOR_ENCODING,
            "COLOR_ENCODING",
            enums(&[
                ("ITU-R BT.601 YCbCr", 0),
                ("ITU-R BT.709 YCbCr", 1),
                ("ITU-R BT.2020 YCbCr", 2),
            ]),
            1,
        ),
        p(
            base + COLOR_RANGE,
            "COLOR_RANGE",
            enums(&[("YCbCr limited range", 0), ("YCbCr full range", 1)]),
            0,
        ),
        z,
        p(base + ALPHA, "alpha", range(0xffff), 0xffff),
        p(
            base + BLEND,
            "pixel blend mode",
            enums(&[("None", 0), ("Pre-multiplied", 1), ("Coverage", 2)]),
            1,
        ),
    ])
}

fn vc4_formats() -> Vec<FormatModifiers> {
    vec![
        FormatModifiers {
            format: formats::ARGB8888,
            modifiers: vec![formats::MOD_LINEAR],
        },
        FormatModifiers {
            format: formats::XRGB8888,
            modifiers: vec![formats::MOD_LINEAR],
        },
        FormatModifiers {
            format: formats::NV12,
            modifiers: vec![formats::MOD_LINEAR, formats::MOD_BROADCOM_SAND128],
        },
        FormatModifiers {
            format: formats::P030,
            modifiers: vec![formats::MOD_BROADCOM_SAND128],
        },
    ]
    .into_iter()
    .chain(
        // the linear YCbCr formats software frames use (vc4_plane.c, gen 6)
        [
            formats::YUV420,
            formats::YUV422,
            formats::YUV444,
            formats::NV16,
            formats::P010,
            formats::S010,
            formats::S012,
        ]
        .into_iter()
        .map(|format| FormatModifiers {
            format,
            modifiers: vec![formats::MOD_LINEAR],
        }),
    )
    .collect()
}

/// The kernel's refusal of a plane in `props`, if any (module comment): a dumb framebuffer's
/// source outside it, an empty destination, a zpos out of range.
fn plane_limits(
    planes: &[PlaneInfo],
    dumb: &HashMap<u32, (u32, u32)>,
    props: &[(u32, u32, u64)],
) -> Option<i32> {
    for plane in planes {
        let get = |name: &str| {
            let id = plane.props.get(name)?.id;
            props
                .iter()
                .rev()
                .find(|&&(o, p, _)| o == plane.id && p == id)
                .map(|&(_, _, v)| v)
        };
        if let (Some(z), Some(zp)) = (get("zpos"), plane.props.get("zpos"))
            && let PropKind::Range { min, max } = zp.kind
            && !(min..=max).contains(&z)
        {
            return Some(libc::EINVAL);
        }
        let Some(fb) = get("FB_ID").filter(|&f| f != 0) else {
            continue;
        };
        // vc4's TPZ downscaler: a 16.16 ratio in 21 bits
        let shrinks = |src: Option<u64>, dst: Option<u64>| match (src, dst) {
            (Some(s), Some(d)) => d > 0 && s / d > 0x1f_ffff,
            _ => false,
        };
        if shrinks(get("SRC_W"), get("CRTC_W")) || shrinks(get("SRC_H"), get("CRTC_H")) {
            return Some(libc::EINVAL);
        }
        let Some(&(w, h)) = dumb.get(&(fb as u32)) else {
            continue;
        };
        let (sx, sy) = (get("SRC_X").unwrap_or(0), get("SRC_Y").unwrap_or(0));
        let (sw, sh) = (get("SRC_W").unwrap_or(0), get("SRC_H").unwrap_or(0));
        if sx + sw > u64::from(w) << 16 || sy + sh > u64::from(h) << 16 {
            return Some(libc::ENOSPC);
        }
        if get("CRTC_W") == Some(0) || get("CRTC_H") == Some(0) {
            return Some(libc::EINVAL);
        }
    }
    None
}

impl FakeDevice {
    /// Whether `prop` is `plane`'s FB_ID.
    fn is_fb_prop(&self, plane: u32, prop: u32) -> bool {
        self.topology
            .planes
            .iter()
            .find(|p| p.id == plane)
            .and_then(|p| p.props.get("FB_ID"))
            .is_some_and(|fb| fb.id == prop)
    }

    /// Takes a plane away (a configuration with fewer planes free).
    pub fn remove_plane(&mut self, id: u32) {
        self.topology.planes.retain(|p| p.id != id);
    }

    /// A Pi 5 on a TV with `modes`; the CRTC runs `modes[current]` with the console on the
    /// primary plane, as at boot.
    pub fn pi5(
        modes: Vec<ModeTiming>,
        current: usize,
        edid: Option<Vec<u8>>,
    ) -> (FakeDevice, Arc<Mutex<FakeState>>) {
        use prop::*;
        let conn = ConnectorInfo {
            id: CONNECTOR,
            name: "HDMI-A-1".into(),
            connection: Connection::Connected,
            modes: modes.clone(),
            props: Props(vec![
                p(CONN_CRTC_ID, "CRTC_ID", PropKind::Object, u64::from(CRTC)),
                p(EDID, "EDID", PropKind::Blob, 0),
                p(
                    COLORSPACE,
                    "Colorspace",
                    enums(&[
                        ("Default", 0),
                        ("BT709_YCC", 2),
                        ("BT2020_RGB", 9),
                        ("BT2020_YCC", 10),
                    ]),
                    0,
                ),
                p(MAX_BPC, "max bpc", PropKind::Range { min: 8, max: 12 }, 8),
                p(
                    HDR_OUTPUT_METADATA,
                    "HDR_OUTPUT_METADATA",
                    PropKind::Blob,
                    0,
                ),
            ]),
            edid: edid.clone(),
            possible_crtcs: 1,
            current_crtc: Some(CRTC),
        };
        let crtc = CrtcInfo {
            id: CRTC,
            index: 0,
            mode: modes.get(current).cloned(),
            props: Props(vec![
                p(MODE_ID, "MODE_ID", PropKind::Blob, 1),
                p(ACTIVE, "ACTIVE", PropKind::Range { min: 0, max: 1 }, 1),
            ]),
        };
        let planes = vec![
            PlaneInfo {
                id: PRIMARY,
                kind: PlaneType::Primary,
                possible_crtcs: 1,
                formats: vc4_formats(),
                props: plane_props(PRIMARY_BASE, (0, 0, true), u64::from(CRTC), 7),
                crtc_id: CRTC,
            },
            PlaneInfo {
                id: OVERLAY,
                kind: PlaneType::Overlay,
                possible_crtcs: 0b11,
                formats: vc4_formats(),
                props: plane_props(OVERLAY_BASE, (1, 17, false), 0, 0),
                crtc_id: 0,
            },
            PlaneInfo {
                id: OVERLAY2,
                kind: PlaneType::Overlay,
                possible_crtcs: 0b11,
                formats: vc4_formats(),
                props: plane_props(OVERLAY2_BASE, (1, 17, false), 0, 0),
                crtc_id: 0,
            },
            PlaneInfo {
                id: CURSOR,
                kind: PlaneType::Cursor,
                possible_crtcs: 1,
                formats: vc4_formats(),
                props: plane_props(400, (17, 17, true), 0, 0),
                crtc_id: 0,
            },
        ];
        let state = Arc::new(Mutex::new(FakeState {
            sink: FakeSink {
                connection: Connection::Connected,
                modes: modes.clone(),
                edid,
            },
            sequence: 1000,
            time_us: 1_000_000,
            clock_us: 1_000_000,
            period_us: modes.get(current).map_or(16_667, |m| m.period_us()),
            next_id: 1000,
            ..Default::default()
        }));
        (
            FakeDevice {
                topology: Topology {
                    driver: "vc4".into(),
                    connectors: vec![conn],
                    crtcs: vec![crtc],
                    planes,
                    monotonic_timestamps: true,
                    fb_modifiers: true,
                },
                state: state.clone(),
            },
            state,
        )
    }

    fn st(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The fake's [`DumbMaker`]: buffers from the shared state.
struct FakeDumbMaker {
    state: Arc<Mutex<FakeState>>,
}

impl DumbMaker for FakeDumbMaker {
    fn create_dumb(&self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        Ok(s.make_dumb(width, height))
    }
}

struct FakeDumb {
    fb: u32,
    w: u32,
    h: u32,
    mem: Vec<u8>,
    /// Its stand-in dma-buf's read end (the pipe is the state's).
    dmabuf: Option<io::PipeReader>,
}

impl DumbBuffer for FakeDumb {
    fn fb_id(&self) -> u32 {
        self.fb
    }
    fn width(&self) -> u32 {
        self.w
    }
    fn height(&self) -> u32 {
        self.h
    }
    fn stride(&self) -> u32 {
        self.w * 4
    }
    fn pixels(&mut self) -> &mut [u8] {
        &mut self.mem
    }
    /// A pipe's read end stands in for the dma-buf: a real descriptor of its own, no memory,
    /// readable while idle ([`FakeState::set_busy`]).
    fn export(&self) -> io::Result<std::os::fd::OwnedFd> {
        match &self.dmabuf {
            Some(read) => Ok(read.try_clone()?.into()),
            None => Err(io::Error::other("no stand-in dma-buf")),
        }
    }
}

/// The fake's [`ConnectorProbe`]: the connector as at start, with the sink of the shared
/// state.
struct FakeProbe {
    base: Vec<ConnectorInfo>,
    state: Arc<Mutex<FakeState>>,
}

impl ConnectorProbe for FakeProbe {
    fn probe_connector(&mut self, id: u32) -> io::Result<ConnectorInfo> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.probes += 1;
        if s.fail_probes > 0 {
            s.fail_probes -= 1;
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        let mut c = self
            .base
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| io::Error::from_raw_os_error(libc::ENOENT))?;
        c.connection = s.sink.connection;
        c.modes = s.sink.modes.clone();
        c.edid = s.sink.edid.clone();
        Ok(c)
    }

    fn edid_answers(&mut self, _name: &str) -> Option<bool> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if s.no_ddc {
            return None;
        }
        s.ddc_checks += 1;
        Some(
            s.ddc_override
                .unwrap_or_else(|| s.sink.edid.as_ref().is_some_and(|e| !e.is_empty())),
        )
    }
}

impl Device for FakeDevice {
    fn name(&self) -> String {
        "fake".into()
    }

    fn topology(&mut self) -> io::Result<Topology> {
        Ok(self.topology.clone())
    }

    fn connector_probe(&self) -> Box<dyn ConnectorProbe> {
        Box::new(FakeProbe {
            base: self.topology.connectors.clone(),
            state: self.state.clone(),
        })
    }

    fn commit(&mut self, props: &[(u32, u32, u64)], flags: u32, tag: u64) -> io::Result<()> {
        let mut s = self.st();
        if s.busy_commits > 0 && flags & ATOMIC_NONBLOCK != 0 {
            s.busy_commits -= 1;
            s.commits.push((props.to_vec(), flags | 0x8000_0000));
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        if s.fail_commits > 0 {
            s.fail_commits -= 1;
            s.commits.push((props.to_vec(), flags | 0x8000_0000));
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if s.refuse_hdr
            && props
                .iter()
                .any(|&(_, p, v)| p == prop::HDR_OUTPUT_METADATA && v != 0)
        {
            s.commits.push((props.to_vec(), flags | 0x8000_0000));
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        if let Some(&(_, _, blob)) = props.iter().find(|(_, p, _)| *p == prop::MODE_ID)
            && let Some(m) = s.blobs.get(&(blob as u32))
            && m.len() >= 16
        {
            let clock = u32::from_ne_bytes([m[0], m[1], m[2], m[3]]);
            let width = u16::from_ne_bytes([m[4], m[5]]);
            let height = u16::from_ne_bytes([m[14], m[15]]);
            if s.refuse_modes.contains(&(width, height, clock)) {
                s.commits.push((props.to_vec(), flags | 0x8000_0000));
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
        }
        if flags & ATOMIC_NONBLOCK != 0 && !s.pending.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        let refused = s.refuse_plane.and_then(|(plane, errno)| {
            props
                .iter()
                .any(|&(o, p, v)| o == plane && v != 0 && self.is_fb_prop(plane, p))
                .then_some(errno)
        });
        if let Some(errno) =
            refused.or_else(|| plane_limits(&self.topology.planes, &s.dumb_sizes, props))
        {
            s.commits.push((props.to_vec(), flags | 0x8000_0000));
            return Err(io::Error::from_raw_os_error(errno));
        }
        s.commits.push((props.to_vec(), flags));
        if flags & ATOMIC_TEST_ONLY != 0 {
            return Ok(());
        }
        // a modeset changes the refresh
        if let Some(&(_, _, blob)) = props.iter().find(|(_, p, _)| *p == prop::MODE_ID)
            && let Some(m) = s.blobs.get(&(blob as u32))
        {
            let clock = u32::from_ne_bytes([m[0], m[1], m[2], m[3]]);
            let htotal = u16::from_ne_bytes([m[10], m[11]]);
            let vtotal = u16::from_ne_bytes([m[20], m[21]]);
            let mode = ModeTiming {
                clock_khz: clock,
                htotal,
                vtotal,
                ..Default::default()
            };
            s.period_us = mode.period_us().max(1);
            if let Some(seq) = s.modeset_sequence {
                s.sequence = seq;
            }
        }
        if flags & PAGE_FLIP_EVENT != 0 {
            s.next_vblank();
            let ev = DrmEvent {
                flip: true,
                sequence: s.sequence,
                time_us: s.time_us,
                crtc_id: CRTC,
                tag,
            };
            s.pending.push(ev);
            if flags & ATOMIC_NONBLOCK == 0 && s.real.is_none() {
                // a blocking commit returns after its flip
                s.clock_us = s.clock_us.max(ev.time_us);
            }
        }
        Ok(())
    }

    fn create_blob(&mut self, data: &[u8]) -> io::Result<u32> {
        let mut s = self.st();
        s.next_id += 1;
        let id = s.next_id;
        s.blobs.insert(id, data.to_vec());
        Ok(id)
    }

    fn destroy_blob(&mut self, id: u32) -> io::Result<()> {
        let mut s = self.st();
        s.destroyed_blobs.push(id);
        Ok(())
    }

    fn add_prime_fb(&mut self, desc: &PrimeDesc) -> io::Result<u32> {
        let mut s = self.st();
        if desc.objects.is_empty() || desc.planes.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        s.next_id += 1;
        s.imports += 1;
        let id = s.next_id;
        s.fbs.push(id);
        Ok(id)
    }

    fn remove_fb(&mut self, fb: u32) -> io::Result<()> {
        self.st().removed_fbs.push(fb);
        Ok(())
    }

    fn buffer_key(&mut self, fd: RawFd) -> io::Result<u64> {
        Ok(fd as u64)
    }

    fn create_dumb(&mut self, width: u32, height: u32) -> io::Result<Box<dyn DumbBuffer>> {
        Ok(self.st().make_dumb(width, height))
    }

    fn dumb_maker(&self) -> Box<dyn DumbMaker> {
        Box::new(FakeDumbMaker {
            state: self.state.clone(),
        })
    }

    fn queue_vblank(&mut self, _crtc: u32, tag: u64) -> io::Result<()> {
        let mut s = self.st();
        if s.fail_vblanks {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        s.next_vblank();
        let ev = DrmEvent {
            flip: false,
            sequence: s.sequence,
            time_us: s.time_us,
            crtc_id: CRTC,
            tag,
        };
        s.pending.push(ev);
        Ok(())
    }

    fn read_events(&mut self) -> io::Result<Vec<DrmEvent>> {
        let mut s = self.st();
        s.event_reads += 1;
        s.tick();
        let now = s.clock_us;
        let (due, later): (Vec<DrmEvent>, Vec<DrmEvent>) =
            s.pending.iter().partition(|e| e.time_us <= now);
        s.pending = later;
        Ok(due)
    }

    fn idle_wait(&mut self, timeout: Duration) -> Duration {
        let mut s = self.st();
        s.tick();
        let limit = s.clock_us + timeout.as_micros().min(i64::MAX as u128) as i64;
        let next = s.pending.iter().map(|e| e.time_us).min();
        let until = match next {
            Some(t) if t <= limit => t,
            _ => limit,
        };
        if s.real.is_some() {
            // the caller sleeps, without holding the display
            return Duration::from_micros((until - s.clock_us).max(0) as u64);
        }
        s.clock_us = until;
        Duration::ZERO
    }

    fn raw_fd(&self) -> Option<RawFd> {
        None
    }

    fn now_us(&self) -> i64 {
        let mut s = self.st();
        s.tick();
        s.clock_us
    }
}
