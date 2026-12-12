// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A fake DRM device shaped like the Pi 5's (vc4: HDMI-A-1, a primary plane with zpos 0, an
//! overlay above it, the HDR properties), for tests of the display and the player without a
//! display. It records every commit and blob, and answers each commit that asks for an event
//! with a flip one refresh later.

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

/// What the fake saw; shared with the test through [`FakeDevice::state`].
#[derive(Default, Debug)]
pub struct FakeState {
    /// Every commit: its triples and flags.
    pub commits: Vec<Commit>,
    pub blobs: HashMap<u32, Vec<u8>>,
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
    pub sequence: u32,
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

impl FakeState {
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
}

impl FakeDevice {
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
            edid,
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
                id: CURSOR,
                kind: PlaneType::Cursor,
                possible_crtcs: 1,
                formats: vc4_formats(),
                props: plane_props(400, (17, 17, true), 0, 0),
                crtc_id: 0,
            },
        ];
        let state = Arc::new(Mutex::new(FakeState {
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

struct FakeDumb {
    fb: u32,
    w: u32,
    h: u32,
    mem: Vec<u8>,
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
}

impl Device for FakeDevice {
    fn name(&self) -> String {
        "fake".into()
    }

    fn topology(&mut self) -> io::Result<Topology> {
        Ok(self.topology.clone())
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
        if flags & ATOMIC_NONBLOCK != 0 && !s.pending.is_empty() {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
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
        let mut s = self.st();
        s.next_id += 1;
        Ok(Box::new(FakeDumb {
            fb: s.next_id,
            w: width,
            h: height,
            mem: vec![0; (width * height * 4) as usize],
        }))
    }

    fn queue_vblank(&mut self, _crtc: u32, tag: u64) -> io::Result<()> {
        let mut s = self.st();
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
