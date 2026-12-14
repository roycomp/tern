// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The display path, as the core will run it for a GPU UI (ADR-0012, point 2): the KMS card
//! (vc4), whatever mode the TV is in at boot, an overlay plane like tern-shell's UI plane,
//! linear ARGB8888 dumb buffers shown by atomic commits with a flip event each. The program
//! takes the display only for its run: master by opening the card first (it runs before
//! tern-shell), its plane off and its framebuffers removed when dropped; closing the card
//! then gives the console back (the kernel's fbdev restore), and tern-shell sets its own
//! mode after. Phase 2a also sets 4K modes for a few runs ([`Kms::switch_mode`]) and the
//! mode it found again after them.

use std::io;
use std::thread;
use std::time::Duration;

use crate::clock::{self, Clock, Deadline, NS_PER_S};
use crate::scene;
use crate::sys::drm::{self, AtomicArrays, Card, ModeInfo};
use crate::sys::os;

/// DRM_FORMAT_ARGB8888 ('AR24', drm_fourcc.h).
pub const AR24: u32 = fourcc(*b"AR24");

pub const fn fourcc(c: [u8; 4]) -> u32 {
    u32::from_le_bytes(c)
}

/// A flip: the vblank's sequence number and its time (CLOCK_MONOTONIC, ns).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flip {
    pub seq: u32,
    pub time_ns: u64,
    pub crtc: u32,
}

/// The flip-complete events in what a read of the card returned (`struct drm_event_vblank`,
/// drm.h); other events are skipped, a cut one ends the list.
pub fn parse_events(buf: &[u8]) -> Vec<Flip> {
    let u32_at = |o: usize| -> Option<u32> {
        let b = buf.get(o..o + 4)?;
        Some(u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
    };
    let mut out = Vec::new();
    let mut off = 0;
    while let (Some(kind), Some(len)) = (u32_at(off), u32_at(off + 4)) {
        let len = len as usize;
        if len < 8 || off + len > buf.len() {
            break;
        }
        if kind == drm::EVENT_FLIP_COMPLETE
            && len >= 32
            && let (Some(sec), Some(usec), Some(seq), Some(crtc)) = (
                u32_at(off + 16),
                u32_at(off + 20),
                u32_at(off + 24),
                u32_at(off + 28),
            )
        {
            out.push(Flip {
                seq,
                time_ns: u64::from(sec) * NS_PER_S + u64::from(usec) * 1000,
                crtc,
            });
        }
        off += len;
    }
    out
}

/// A mode's refresh period in ns (htotal x vtotal / pixel clock); None for a mode with no
/// clock or size.
pub fn period_ns(m: &ModeInfo) -> Option<u64> {
    let pixels = u64::from(m.htotal) * u64::from(m.vtotal);
    if m.clock == 0 || pixels == 0 {
        return None;
    }
    // clock in kHz: pixels / (clock * 1000) s
    Some((pixels * 1_000_000).div_ceil(u64::from(m.clock)))
}

pub fn refresh_hz(m: &ModeInfo) -> f64 {
    period_ns(m).map_or(0.0, |p| NS_PER_S as f64 / p as f64)
}

/// `3840x2160@60.00` (`i` for interlaced).
pub fn mode_text(m: &ModeInfo) -> String {
    let i = if m.flags & drm::MODE_FLAG_INTERLACE != 0 {
        "i"
    } else {
        ""
    };
    format!("{}x{}{i}@{:.3}", m.hdisplay, m.vdisplay, refresh_hz(m))
}

/// Whether two modes have the same timing (their names and types aside).
pub fn same_timing(a: &ModeInfo, b: &ModeInfo) -> bool {
    let t = |m: &ModeInfo| {
        (
            m.clock,
            [m.hdisplay, m.hsync_start, m.hsync_end, m.htotal, m.hskew],
            [m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal, m.vscan],
            m.flags,
        )
    };
    t(a) == t(b)
}

/// The progressive `size` mode whose refresh is nearest `hz`, if one is within `within` Hz.
pub fn find_mode(modes: &[ModeInfo], size: (u16, u16), hz: f64, within: f64) -> Option<ModeInfo> {
    modes
        .iter()
        .filter(|m| (m.hdisplay, m.vdisplay) == size && m.flags & drm::MODE_FLAG_INTERLACE == 0)
        .map(|m| (m, (refresh_hz(m) - hz).abs()))
        .filter(|(_, d)| *d <= within)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(m, _)| *m)
}

/// The modes, each once, in the connector's order: `3840x2160@60.000, 1920x1080@60.000`.
pub fn modes_text(modes: &[ModeInfo]) -> String {
    let mut seen: Vec<String> = Vec::new();
    for m in modes {
        let t = mode_text(m);
        if !seen.contains(&t) {
            seen.push(t);
        }
    }
    if seen.is_empty() {
        "none".to_string()
    } else {
        seen.join(", ")
    }
}

/// The connector's preferred mode, else its first.
pub fn preferred(modes: &[ModeInfo]) -> Option<usize> {
    modes
        .iter()
        .position(|m| m.type_ & drm::MODE_TYPE_PREFERRED != 0)
        .or((!modes.is_empty()).then_some(0))
}

/// `HDMI-A-1` and the like (drm_connector.c's names for the types the Pi has).
pub fn connector_name(kind: u32, kind_id: u32) -> String {
    let name = match kind {
        drm::CONNECTOR_HDMIA => "HDMI-A",
        drm::CONNECTOR_HDMIB => "HDMI-B",
        14 => "DSI",
        16 => "DPI",
        18 => "Writeback",
        _ => "Unknown",
    };
    format!("{name}-{kind_id}")
}

/// Where a `src` frame goes on a `dst` mode: as large as fits, aspect kept, centred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub fn fit(src: (u32, u32), dst: (u32, u32)) -> Rect {
    let (sw, sh) = (u64::from(src.0.max(1)), u64::from(src.1.max(1)));
    let (dw, dh) = (u64::from(dst.0), u64::from(dst.1));
    // the larger scale that fits: dw/sw or dh/sh
    let (w, h) = if dw * sh <= dh * sw {
        (dw, dw * sh / sw)
    } else {
        (dh * sw / sh, dh)
    };
    Rect {
        x: ((dw - w) / 2) as u32,
        y: ((dh - h) / 2) as u32,
        w: w as u32,
        h: h as u32,
    }
}

/// A plane as the choice needs it.
#[derive(Clone, Debug)]
pub struct PlaneDesc {
    pub id: u32,
    pub kind: u64,
    pub crtc_id: u32,
    pub possible_crtcs: u32,
    pub formats: Vec<u32>,
}

/// The plane for the frames: an overlay on the CRTC that takes ARGB8888 and no other CRTC
/// uses (as tern-shell's UI plane), else the CRTC's primary.
pub fn choose_plane(planes: &[PlaneDesc], crtc_index: usize, crtc_id: u32) -> Option<usize> {
    let ok = |p: &PlaneDesc| {
        crtc_index < 32
            && p.possible_crtcs & (1 << crtc_index) != 0
            && p.formats.contains(&AR24)
            && (p.crtc_id == 0 || p.crtc_id == crtc_id)
    };
    planes
        .iter()
        .position(|p| ok(p) && p.kind == drm::PLANE_TYPE_OVERLAY)
        .or_else(|| {
            planes
                .iter()
                .position(|p| ok(p) && p.kind == drm::PLANE_TYPE_PRIMARY)
        })
}

/// Groups (object, property, value) in the order objects first appear.
pub fn atomic_arrays(req: &[(u32, u32, u64)]) -> AtomicArrays {
    let mut a = AtomicArrays::default();
    for &(obj, _, _) in req {
        if a.objs.contains(&obj) {
            continue;
        }
        a.objs.push(obj);
        let mut n = 0;
        for &(o, p, v) in req {
            if o == obj {
                a.props.push(p);
                a.values.push(v);
                n += 1;
            }
        }
        a.counts.push(n);
    }
    a
}

/// An object's properties by name.
type Props = Vec<(String, u32)>;
/// An atomic request: (object, property, value).
type Request = Vec<(u32, u32, u64)>;

fn prop(props: &Props, name: &str) -> Result<u32, String> {
    props
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, id)| *id)
        .ok_or_else(|| format!("no property {name}"))
}

/// The connector, CRTC, mode and plane the frames go to.
pub struct Output {
    pub connector: String,
    connector_id: u32,
    pub crtc_id: u32,
    pub mode: ModeInfo,
    /// The connector's modes (what the TV offers).
    pub modes: Vec<ModeInfo>,
    /// The mode was on at boot (else the program set the connector's preferred one).
    pub from_boot: bool,
    pub plane_id: u32,
    pub plane_is_overlay: bool,
    pub period_ns: u64,
    /// Where the 1080p frame goes on the mode (scaled by the plane when the mode is larger).
    pub dst: Rect,
    plane_props: Props,
    crtc_props: Props,
    connector_props: Props,
    /// Other planes on the CRTC at boot (the console's), turned off by the first commit.
    others: Vec<(u32, Props)>,
    /// The blob of the preferred mode the program set (none at boot).
    blob: Option<u32>,
    /// The mode blob the next commit sets (with ALLOW_MODESET); cleared once shown.
    modeset: Option<u32>,
    first: bool,
}

impl Output {
    /// The commit that puts `fb` (`size`) on the plane; the first one also turns the
    /// CRTC's other planes off; with a mode to set (none at boot, or a mode change), it sets
    /// it.
    fn request(&self, fb: u32, size: (u32, u32)) -> Result<(Request, u32), String> {
        let p = &self.plane_props;
        let id = self.plane_id;
        let mut req = vec![
            (id, prop(p, "FB_ID")?, u64::from(fb)),
            (id, prop(p, "CRTC_ID")?, u64::from(self.crtc_id)),
            (id, prop(p, "SRC_X")?, 0),
            (id, prop(p, "SRC_Y")?, 0),
            (id, prop(p, "SRC_W")?, u64::from(size.0) << 16),
            (id, prop(p, "SRC_H")?, u64::from(size.1) << 16),
            (id, prop(p, "CRTC_X")?, u64::from(self.dst.x)),
            (id, prop(p, "CRTC_Y")?, u64::from(self.dst.y)),
            (id, prop(p, "CRTC_W")?, u64::from(self.dst.w)),
            (id, prop(p, "CRTC_H")?, u64::from(self.dst.h)),
        ];
        let mut flags = 0;
        if self.first {
            for (other, op) in &self.others {
                req.push((*other, prop(op, "FB_ID")?, 0));
                req.push((*other, prop(op, "CRTC_ID")?, 0));
            }
        }
        if let Some(blob) = self.modeset {
            req.push((
                self.crtc_id,
                prop(&self.crtc_props, "MODE_ID")?,
                u64::from(blob),
            ));
            req.push((self.crtc_id, prop(&self.crtc_props, "ACTIVE")?, 1));
            req.push((
                self.connector_id,
                prop(&self.connector_props, "CRTC_ID")?,
                u64::from(self.crtc_id),
            ));
            flags |= drm::ATOMIC_ALLOW_MODESET;
        }
        Ok((req, flags))
    }

    /// The next commits put the frame on `mode` (fitted to it, scaled by the plane when it
    /// is larger); the next one also sets the mode, given its `blob`.
    fn aim_at(&mut self, mode: ModeInfo, period_ns: u64, blob: Option<u32>, size: (u32, u32)) {
        self.mode = mode;
        self.period_ns = period_ns;
        self.dst = fit(size, (u32::from(mode.hdisplay), u32::from(mode.vdisplay)));
        if blob.is_some() {
            self.modeset = blob;
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "{}, crtc {}, {} ({}), period {:.3} ms, plane {} ({}), {}x{} frame -> {}x{} at {},{}{}",
            self.connector,
            self.crtc_id,
            mode_text(&self.mode),
            if self.from_boot {
                "the mode at boot"
            } else {
                "none at boot: the TV's preferred, set by the spike"
            },
            self.period_ns as f64 / 1e6,
            self.plane_id,
            if self.plane_is_overlay {
                "overlay"
            } else {
                "primary"
            },
            scene::WIDTH,
            scene::HEIGHT,
            self.dst.w,
            self.dst.h,
            self.dst.x,
            self.dst.y,
            if (self.dst.w, self.dst.h) != (scene::WIDTH, scene::HEIGHT) {
                ", scaled by the plane"
            } else {
                ""
            },
        )
    }
}

/// The KMS card, open, with what the program made on it (removed on drop).
pub struct Kms {
    card: Card,
    pub path: String,
    pub output: Option<Output>,
    fbs: Vec<u32>,
    dumbs: Vec<u32>,
    /// Mode blobs made for [`Kms::switch_mode`].
    blobs: Vec<u32>,
    shown: bool,
}

/// Why a mode change didn't happen.
#[derive(Debug, PartialEq, Eq)]
pub enum Switch {
    /// Not done: the TEST_ONLY commit (or something before it) refused; the output is as it
    /// was.
    Refused(String),
    /// Committed, or tried to, and it went wrong: the display's state is unknown.
    Failed(String),
}

/// How long a mode change may take to flip (the HDMI link is set up again).
const MODESET_WAIT_MS: u64 = 3000;

impl Kms {
    /// The vc4 card, master (nobody else has the display before tern-shell starts), with
    /// universal planes and atomic. Waits for it up to `deadline` (udev may still be making
    /// the nodes).
    pub fn open(clock: &dyn Clock, deadline: Deadline) -> Result<Kms, String> {
        loop {
            let mut seen = Vec::new();
            for n in 0..8 {
                let path = format!("/dev/dri/card{n}");
                let Ok(card) = Card::open(&path) else {
                    continue;
                };
                let driver = card.driver().unwrap_or_default();
                seen.push(format!("card{n} {driver}"));
                if driver != "vc4" {
                    continue;
                }
                card.set_client_cap(drm::CLIENT_CAP_UNIVERSAL_PLANES, 1)
                    .map_err(|e| format!("{path}: universal planes: {e}"))?;
                card.set_client_cap(drm::CLIENT_CAP_ATOMIC, 1)
                    .map_err(|e| format!("{path}: atomic: {e}"))?;
                return Ok(Kms {
                    card,
                    path,
                    output: None,
                    fbs: Vec::new(),
                    dumbs: Vec::new(),
                    blobs: Vec::new(),
                    shown: false,
                });
            }
            if deadline.passed(clock) {
                let seen = if seen.is_empty() {
                    "no /dev/dri/card*".to_string()
                } else {
                    seen.join(", ")
                };
                return Err(format!("no vc4 card ({seen})"));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn card(&self) -> &Card {
        &self.card
    }

    fn props(&self, obj: u32, kind: u32) -> Result<(Props, Vec<(u32, u64)>), String> {
        let values = self
            .card
            .properties(obj, kind)
            .map_err(|e| format!("properties of {obj}: {e}"))?;
        let mut names = Vec::with_capacity(values.len());
        for &(id, _) in &values {
            let name = self
                .card
                .property_name(id)
                .map_err(|e| format!("property {id}: {e}"))?;
            names.push((name, id));
        }
        Ok((names, values))
    }

    /// Finds the connected connector (HDMI first), its CRTC and mode (the one on at boot, or
    /// the preferred one to set), and the plane.
    pub fn setup_output(&mut self) -> Result<(), String> {
        let res = self
            .card
            .resources()
            .map_err(|e| format!("resources: {e}"))?;
        let mut chosen: Option<drm::Connector> = None;
        for &id in &res.connectors {
            let c = self
                .card
                .connector(id)
                .map_err(|e| format!("connector {id}: {e}"))?;
            let hdmi = |k: u32| k == drm::CONNECTOR_HDMIA || k == drm::CONNECTOR_HDMIB;
            let better = match &chosen {
                None => true,
                Some(old) => hdmi(c.kind) && !hdmi(old.kind),
            };
            if c.connected && better {
                chosen = Some(c);
            }
        }
        let conn = chosen.ok_or("no connected connector (TV off or unplugged?)")?;
        let (connector_props, conn_values) = self.props(conn.id, drm::OBJECT_CONNECTOR)?;
        let crtc_prop = prop(&connector_props, "CRTC_ID")?;
        let current = conn_values
            .iter()
            .find(|(id, _)| *id == crtc_prop)
            .map_or(0, |(_, v)| *v as u32);
        let boot = match res.crtcs.iter().position(|&c| c == current && c != 0) {
            Some(index) => self
                .card
                .crtc_mode(current)
                .map_err(|e| format!("crtc {current}: {e}"))?
                .map(|m| (current, index, m)),
            None => None,
        };
        let (crtc_id, crtc_index, mode, from_boot) = match boot {
            Some((id, index, mode)) => (id, index, mode, true),
            None => {
                let mut possible = 0;
                for &e in conn.encoders.iter().chain([conn.encoder_id].iter()) {
                    if e != 0 {
                        possible |= self.card.encoder_crtcs(e).unwrap_or(0);
                    }
                }
                let index = (0..res.crtcs.len().min(32))
                    .find(|i| possible & (1 << i) != 0)
                    .ok_or("no CRTC for the connector")?;
                let m = preferred(&conn.modes)
                    .and_then(|i| conn.modes.get(i).copied())
                    .ok_or("the connector has no modes")?;
                (res.crtcs[index], index, m, false)
            }
        };
        let period_ns = period_ns(&mode).ok_or("the mode has no timing")?;
        let ids = self.card.plane_ids().map_err(|e| format!("planes: {e}"))?;
        let mut descs = Vec::new();
        let mut props = Vec::new();
        for id in ids {
            let p = self
                .card
                .plane(id)
                .map_err(|e| format!("plane {id}: {e}"))?;
            let (names, values) = self.props(id, drm::OBJECT_PLANE)?;
            let kind = prop(&names, "type")
                .ok()
                .and_then(|t| values.iter().find(|(i, _)| *i == t))
                .map_or(u64::MAX, |(_, v)| *v);
            descs.push(PlaneDesc {
                id,
                kind,
                crtc_id: p.crtc_id,
                possible_crtcs: p.possible_crtcs,
                formats: p.formats,
            });
            props.push(names);
        }
        let pick = choose_plane(&descs, crtc_index, crtc_id)
            .ok_or("no plane on the CRTC takes ARGB8888")?;
        let others = descs
            .iter()
            .zip(&props)
            .filter(|(d, _)| d.crtc_id == crtc_id && d.id != descs[pick].id)
            .map(|(d, p)| (d.id, p.clone()))
            .collect();
        let (crtc_props, _) = self.props(crtc_id, drm::OBJECT_CRTC)?;
        let blob = if from_boot {
            None
        } else {
            Some(
                self.card
                    .mode_blob(&mode)
                    .map_err(|e| format!("mode blob: {e}"))?,
            )
        };
        self.output = Some(Output {
            connector: connector_name(conn.kind, conn.kind_id),
            connector_id: conn.id,
            crtc_id,
            mode,
            modes: conn.modes.clone(),
            from_boot,
            plane_id: descs[pick].id,
            plane_is_overlay: descs[pick].kind == drm::PLANE_TYPE_OVERLAY,
            period_ns,
            dst: fit(
                (scene::WIDTH, scene::HEIGHT),
                (u32::from(mode.hdisplay), u32::from(mode.vdisplay)),
            ),
            plane_props: props[pick].clone(),
            crtc_props,
            connector_props,
            others,
            blob,
            modeset: blob,
            first: true,
        });
        Ok(())
    }

    /// A linear dumb buffer for ARGB8888 frames, its pitch, and a dma-buf of it.
    pub fn dumb(&mut self, size: (u32, u32)) -> Result<(drm::Dumb, std::os::fd::OwnedFd), String> {
        let d = self
            .card
            .create_dumb(size.0, size.1, 32)
            .map_err(|e| format!("dumb buffer: {e}"))?;
        self.dumbs.push(d.handle);
        let fd = self
            .card
            .export(d.handle)
            .map_err(|e| format!("dma-buf of the dumb buffer: {e}"))?;
        Ok((d, fd))
    }

    pub fn add_fb(&mut self, size: (u32, u32), handle: u32, pitch: u32) -> Result<u32, String> {
        let fb = self
            .card
            .add_fb2(size, AR24, handle, pitch)
            .map_err(|e| format!("addfb: {e}"))?;
        self.fbs.push(fb);
        Ok(fb)
    }

    /// The output's next commit ([`Output::request`]).
    fn request(&self, fb: u32, size: (u32, u32)) -> Result<(Request, u32), String> {
        self.output.as_ref().ok_or("no output")?.request(fb, size)
    }

    /// Whether the kernel would take `fb` on the plane at `dst` (a TEST_ONLY commit).
    pub fn test(&self, fb: u32, size: (u32, u32)) -> Result<(), String> {
        let (req, flags) = self.request(fb, size)?;
        self.card
            .atomic(&atomic_arrays(&req), flags | drm::ATOMIC_TEST_ONLY)
            .map_err(|e| e.to_string())
    }

    /// Where the frame goes on the mode (after a refused scaled test, unscaled).
    pub fn set_dst(&mut self, dst: Rect) {
        if let Some(out) = self.output.as_mut() {
            out.dst = dst;
        }
    }

    /// Shows `fb` at the next vblank (nonblocking, with a flip event). Busy (the last flip
    /// not done) is retried for up to 50 ms.
    pub fn show(&mut self, fb: u32, size: (u32, u32), clock: &dyn Clock) -> Result<(), String> {
        let (req, flags) = self.request(fb, size)?;
        let arrays = atomic_arrays(&req);
        let flags = flags | drm::ATOMIC_NONBLOCK | drm::PAGE_FLIP_EVENT;
        let deadline = Deadline::after_ms(clock, 50);
        loop {
            match self.card.atomic(&arrays, flags) {
                Ok(()) => break,
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) && !deadline.passed(clock) => {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(format!("commit: {e}")),
            }
        }
        if let Some(out) = self.output.as_mut() {
            out.first = false;
            out.modeset = None;
        }
        self.shown = true;
        Ok(())
    }

    /// Sets `mode` with `fb` (`size`) on the plane, the frame fitted to the mode (scaled by
    /// the plane): a TEST_ONLY commit first, then the commit, its flip awaited up to 3 s.
    /// The mode now on: only the plane's commit. Returns the time from the commit to the
    /// flip in ms.
    pub fn switch_mode(
        &mut self,
        mode: ModeInfo,
        fb: u32,
        size: (u32, u32),
        clock: &dyn Clock,
    ) -> Result<f64, Switch> {
        let period = period_ns(&mode).ok_or(Switch::Refused("the mode has no timing".into()))?;
        let current = self
            .output
            .as_ref()
            .map(|o| o.mode)
            .ok_or(Switch::Refused("no output".into()))?;
        let blob = if same_timing(&current, &mode) {
            None
        } else {
            let b = self
                .card
                .mode_blob(&mode)
                .map_err(|e| Switch::Refused(format!("mode blob: {e}")))?;
            self.blobs.push(b);
            Some(b)
        };
        let Some(out) = self.output.as_mut() else {
            return Err(Switch::Refused("no output".into()));
        };
        let saved = (out.mode, out.period_ns, out.dst, out.modeset);
        out.aim_at(mode, period, blob, size);
        let back = |k: &mut Kms| {
            if let Some(o) = k.output.as_mut() {
                (o.mode, o.period_ns, o.dst, o.modeset) = saved;
            }
        };
        if let Err(e) = self.test(fb, size) {
            back(self);
            return Err(Switch::Refused(format!("commit test refused: {e}")));
        }
        let t = clock.now_ns();
        if let Err(e) = self.show(fb, size, clock) {
            back(self);
            return Err(Switch::Failed(e));
        }
        let flip = self
            .wait_flip(clock, Deadline::after_ms(clock, MODESET_WAIT_MS))
            .map_err(|e| Switch::Failed(format!("after the commit: {e}")))?;
        Ok(clock::ms(flip.time_ns.saturating_sub(t)))
    }

    /// Waits for the next flip of the output's CRTC, up to `deadline`.
    pub fn wait_flip(&self, clock: &dyn Clock, deadline: Deadline) -> Result<Flip, String> {
        let crtc = self.output.as_ref().map_or(0, |o| o.crtc_id);
        let mut buf = [0u8; 1024];
        loop {
            let ms = deadline.poll_ms(clock);
            let ready = os::poll_readable(self.card.fd(), ms).map_err(|e| format!("poll: {e}"))?;
            if ready {
                let n = match self.card.read_events(&mut buf) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => 0,
                    Err(e) => return Err(format!("read events: {e}")),
                };
                let flips = parse_events(&buf[..n]);
                // crtc 0: a kernel that doesn't say
                if let Some(f) = flips.iter().rev().find(|f| f.crtc == crtc || f.crtc == 0) {
                    return Ok(*f);
                }
            }
            if deadline.passed(clock) {
                return Err("no flip event before the deadline".to_string());
            }
        }
    }

    /// Turns the plane off (one commit, its flip awaited up to 200 ms), if it was on.
    pub fn plane_off(&mut self, clock: &dyn Clock) {
        if !self.shown {
            return;
        }
        self.shown = false;
        let Some(out) = self.output.as_ref() else {
            return;
        };
        let p = &out.plane_props;
        let (Ok(fb), Ok(crtc)) = (prop(p, "FB_ID"), prop(p, "CRTC_ID")) else {
            return;
        };
        let req = [(out.plane_id, fb, 0), (out.plane_id, crtc, 0)];
        let flags = drm::ATOMIC_NONBLOCK | drm::PAGE_FLIP_EVENT;
        let deadline = Deadline::after_ms(clock, 200);
        loop {
            match self.card.atomic(&atomic_arrays(&req), flags) {
                Ok(()) => {
                    let _ = self.wait_flip(clock, deadline);
                    return;
                }
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) && !deadline.passed(clock) => {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(_) => return,
            }
        }
    }

    /// The pending flip of the last commit, if any, so nothing is left in flight.
    pub fn settle(&self, clock: &dyn Clock) {
        let _ = self.wait_flip(clock, Deadline::after_ms(clock, 100));
    }
}

impl Drop for Kms {
    fn drop(&mut self) {
        self.plane_off(&crate::clock::Monotonic);
        for fb in self.fbs.drain(..) {
            let _ = self.card.rm_fb(fb);
        }
        for h in self.dumbs.drain(..) {
            let _ = self.card.destroy_dumb(h);
        }
        if let Some(blob) = self.output.as_ref().and_then(|o| o.blob) {
            let _ = self.card.destroy_blob(blob);
        }
        for blob in self.blobs.drain(..) {
            let _ = self.card.destroy_blob(blob);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(h: u16, v: u16, htotal: u16, vtotal: u16, clock: u32) -> ModeInfo {
        ModeInfo {
            clock,
            hdisplay: h,
            vdisplay: v,
            htotal,
            vtotal,
            ..ModeInfo::default()
        }
    }

    #[test]
    fn periods_from_mode_timings() {
        // CEA 1080p60, 2160p60, 2160p23.976
        let m60 = mode(1920, 1080, 2200, 1125, 148_500);
        assert_eq!(period_ns(&m60), Some(16_666_667));
        assert!((refresh_hz(&m60) - 60.0).abs() < 1e-3);
        let m4k = mode(3840, 2160, 4400, 2250, 594_000);
        assert_eq!(period_ns(&m4k), Some(16_666_667));
        let film = mode(3840, 2160, 5500, 2250, 296_703);
        let p = period_ns(&film).unwrap_or(0);
        assert!((41_708_000..41_709_000).contains(&p), "{p}");
        assert_eq!(mode_text(&film), "3840x2160@23.976");
        assert_eq!(period_ns(&mode(1, 1, 0, 0, 1)), None);
        assert_eq!(period_ns(&ModeInfo::default()), None);
    }

    #[test]
    fn the_preferred_mode_or_the_first() {
        let mut a = mode(1920, 1080, 2200, 1125, 148_500);
        let mut b = mode(3840, 2160, 4400, 2250, 594_000);
        assert_eq!(preferred(&[]), None);
        assert_eq!(preferred(&[a, b]), Some(0));
        b.type_ = drm::MODE_TYPE_PREFERRED;
        assert_eq!(preferred(&[a, b]), Some(1));
        a.flags = drm::MODE_FLAG_INTERLACE;
        assert!(mode_text(&a).starts_with("1920x1080i@"));
    }

    #[test]
    fn the_4k_modes_are_found_by_rate() {
        let uhd = (3840, 2160);
        let m60 = mode(3840, 2160, 4400, 2250, 594_000);
        let m5994 = mode(3840, 2160, 4400, 2250, 593_407);
        let m30 = mode(3840, 2160, 4400, 2250, 297_000);
        let m24 = mode(3840, 2160, 5500, 2250, 297_000);
        let m23976 = mode(3840, 2160, 5500, 2250, 296_703);
        let fhd = mode(1920, 1080, 2200, 1125, 148_500);
        let mut i60 = m60;
        i60.flags = drm::MODE_FLAG_INTERLACE;
        let all = [fhd, m5994, m30, m24, m60, m23976];
        // the nearest rate within the window: 60 before 59.94, 23.976 before 24
        assert_eq!(find_mode(&all, uhd, 60.0, 0.1), Some(m60));
        assert_eq!(find_mode(&all, uhd, 23.976, 0.1), Some(m23976));
        assert_eq!(find_mode(&[m5994, m24], uhd, 60.0, 0.1), Some(m5994));
        assert_eq!(find_mode(&[m5994, m24], uhd, 23.976, 0.1), Some(m24));
        // none: the TV in standby offers fallback modes only; interlaced and other sizes
        // don't count
        assert_eq!(find_mode(&[fhd, m30, i60], uhd, 60.0, 0.1), None);
        assert_eq!(find_mode(&[], uhd, 60.0, 0.1), None);
        assert!(same_timing(&m60, &m60) && !same_timing(&m60, &m5994));
        let mut named = m60;
        named.name[0] = b'x';
        named.type_ = drm::MODE_TYPE_PREFERRED;
        assert!(same_timing(&m60, &named));
        assert_eq!(
            modes_text(&[m60, fhd, m60]),
            "3840x2160@60.000, 1920x1080@60.000"
        );
        assert_eq!(modes_text(&[]), "none");
    }

    /// An output whose properties are numbered in the order named.
    fn output(from_boot_blob: Option<u32>) -> Output {
        let props = |names: &[&str], base: u32| -> Props {
            names
                .iter()
                .enumerate()
                .map(|(i, n)| (n.to_string(), base + i as u32))
                .collect()
        };
        let plane = [
            "FB_ID", "CRTC_ID", "SRC_X", "SRC_Y", "SRC_W", "SRC_H", "CRTC_X", "CRTC_Y", "CRTC_W",
            "CRTC_H",
        ];
        let m = mode(1024, 768, 1344, 806, 65_000);
        Output {
            connector: "HDMI-A-1".to_string(),
            connector_id: 35,
            crtc_id: 94,
            mode: m,
            modes: vec![m],
            from_boot: from_boot_blob.is_none(),
            plane_id: 107,
            plane_is_overlay: true,
            period_ns: period_ns(&m).unwrap_or(0),
            dst: fit((1920, 1080), (1024, 768)),
            plane_props: props(&plane, 1),
            crtc_props: props(&["MODE_ID", "ACTIVE"], 20),
            connector_props: props(&["CRTC_ID"], 30),
            others: vec![(48, props(&["FB_ID", "CRTC_ID"], 40))],
            blob: from_boot_blob,
            modeset: from_boot_blob,
            first: true,
        }
    }

    #[test]
    fn a_mode_change_rides_on_the_plane_s_commit() {
        let size = (1920, 1080);
        let mut out = output(None);
        // the first commit: the plane scaled into the boot mode, the console's plane off,
        // no mode set
        let (req, flags) = out.request(600, size).unwrap_or_default();
        assert_eq!(flags, 0);
        assert_eq!(&req[..2], &[(107, 1, 600), (107, 2, 94)]);
        assert_eq!(req[4], (107, 5, 1920 << 16));
        assert_eq!(
            &req[6..10],
            &[(107, 7, 0), (107, 8, 96), (107, 9, 1024), (107, 10, 576)]
        );
        assert_eq!(&req[10..], &[(48, 40, 0), (48, 41, 0)]);
        // later commits: the plane alone
        out.first = false;
        assert_eq!(out.request(600, size).map(|r| r.0.len()), Ok(10));
        // aimed at 4K with a blob: the frame scaled to all of it, and the mode set with it
        let uhd = mode(3840, 2160, 4400, 2250, 594_000);
        out.aim_at(uhd, 16_666_667, Some(77), size);
        assert_eq!(
            out.dst,
            Rect {
                x: 0,
                y: 0,
                w: 3840,
                h: 2160
            }
        );
        let (req, flags) = out.request(601, size).unwrap_or_default();
        assert_eq!(flags, drm::ATOMIC_ALLOW_MODESET);
        assert_eq!(
            &req[6..10],
            &[(107, 7, 0), (107, 8, 0), (107, 9, 3840), (107, 10, 2160)]
        );
        assert_eq!(&req[10..], &[(94, 20, 77), (94, 21, 1), (35, 30, 94)]);
        // the same mode again (no blob): the plane alone; the pending mode is kept until shown
        out.modeset = None;
        out.aim_at(uhd, 16_666_667, None, size);
        assert_eq!(out.request(601, size).map(|r| r.1), Ok(0));
        // no mode at boot: the first commit sets the preferred one
        let boot = output(Some(5));
        let (req, flags) = boot.request(600, size).unwrap_or_default();
        assert_eq!(flags, drm::ATOMIC_ALLOW_MODESET);
        assert!(req.contains(&(94, 20, 5)) && req.contains(&(48, 41, 0)));
    }

    #[test]
    fn the_frame_fits_the_mode() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(fit((1920, 1080), (3840, 2160)), r(0, 0, 3840, 2160));
        assert_eq!(fit((1920, 1080), (1920, 1080)), r(0, 0, 1920, 1080));
        // DCI 4K is wider: the height limits it, pillarboxed
        assert_eq!(fit((1920, 1080), (4096, 2160)), r(128, 0, 3840, 2160));
        // 4:3: letterboxed
        assert_eq!(fit((1920, 1080), (1024, 768)), r(0, 96, 1024, 576));
        assert_eq!(fit((1920, 1080), (0, 0)), r(0, 0, 0, 0));
    }

    #[test]
    fn connector_names() {
        assert_eq!(connector_name(drm::CONNECTOR_HDMIA, 1), "HDMI-A-1");
        assert_eq!(connector_name(drm::CONNECTOR_HDMIA, 2), "HDMI-A-2");
        assert_eq!(connector_name(99, 1), "Unknown-1");
        assert_eq!(AR24, 0x3432_5241);
    }

    #[test]
    fn an_overlay_is_chosen_over_the_primary() {
        let p = |id, kind, crtc_id, possible, formats: &[u32]| PlaneDesc {
            id,
            kind,
            crtc_id,
            possible_crtcs: possible,
            formats: formats.to_vec(),
        };
        let nv12 = fourcc(*b"NV12");
        let planes = [
            p(48, drm::PLANE_TYPE_PRIMARY, 94, 0b100, &[AR24]),
            // another CRTC's overlay in use
            p(100, drm::PLANE_TYPE_OVERLAY, 60, 0b111, &[AR24]),
            // no ARGB8888
            p(101, drm::PLANE_TYPE_OVERLAY, 0, 0b100, &[nv12]),
            // not on CRTC index 2
            p(102, drm::PLANE_TYPE_OVERLAY, 0, 0b011, &[AR24]),
            p(107, drm::PLANE_TYPE_OVERLAY, 0, 0b100, &[nv12, AR24]),
            p(200, 2, 0, 0b100, &[AR24]),
        ];
        assert_eq!(choose_plane(&planes, 2, 94), Some(4));
        // without that overlay: the primary
        assert_eq!(choose_plane(&planes[..4], 2, 94), Some(0));
        assert_eq!(choose_plane(&planes[1..4], 2, 94), None);
        assert_eq!(choose_plane(&planes, 40, 94), None);
    }

    #[test]
    fn an_atomic_request_groups_by_object() {
        let a = atomic_arrays(&[
            (107, 1, 10),
            (107, 2, 20),
            (94, 5, 1),
            (107, 3, 30),
            (35, 9, 94),
        ]);
        assert_eq!(a.objs, vec![107, 94, 35]);
        assert_eq!(a.counts, vec![3, 1, 1]);
        assert_eq!(a.props, vec![1, 2, 3, 5, 9]);
        assert_eq!(a.values, vec![10, 20, 30, 1, 94]);
        assert_eq!(atomic_arrays(&[]), AtomicArrays::default());
    }

    fn event(kind: u32, len: u32, sec: u32, usec: u32, seq: u32, crtc: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for x in [kind, len] {
            v.extend_from_slice(&x.to_ne_bytes());
        }
        v.extend_from_slice(&0xdead_beef_u64.to_ne_bytes());
        for x in [sec, usec, seq, crtc] {
            v.extend_from_slice(&x.to_ne_bytes());
        }
        v.truncate(len as usize);
        v
    }

    #[test]
    fn flip_events_are_read_from_the_card_s_bytes() {
        let mut buf = event(drm::EVENT_FLIP_COMPLETE, 32, 12, 345_678, 1000, 94);
        // a vblank event (type 1) in between is skipped
        buf.extend(event(1, 32, 12, 400_000, 1001, 94));
        buf.extend(event(drm::EVENT_FLIP_COMPLETE, 32, 12, 362_345, 1001, 94));
        let flips = parse_events(&buf);
        assert_eq!(
            flips,
            vec![
                Flip {
                    seq: 1000,
                    time_ns: 12 * NS_PER_S + 345_678_000,
                    crtc: 94
                },
                Flip {
                    seq: 1001,
                    time_ns: 12 * NS_PER_S + 362_345_000,
                    crtc: 94
                },
            ]
        );
        // a cut event ends the list; a length below the header's stops it
        let cut = &buf[..buf.len() - 4];
        assert_eq!(parse_events(cut).len(), 1);
        assert!(parse_events(&event(drm::EVENT_FLIP_COMPLETE, 4, 0, 0, 0, 0)).is_empty());
        assert!(parse_events(&[]).is_empty());
    }
}
