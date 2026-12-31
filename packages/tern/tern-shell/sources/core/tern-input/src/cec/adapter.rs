// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The CEC adapter of HDMI0, through the kernel's CEC API (`linux/cec.h`): found by the
//! name its driver gives it (`CEC_ADAP_G_CAPS`), not by device number; opened non-blocking
//! as initiator and exclusive follower; a logical address claimed with the OSD name; the
//! physical address followed through state change events (`CEC_DQEVENT`); every message
//! passed to the `follower` and its answers sent. Everything sent and received is logged in
//! hex with its meaning, so CEC on the Pi can be debugged from the journal alone.
//!
//! Learned from v4l-utils' cec-follower (`utils/cec-follower/cec-processing.cpp`, its
//! select loop: messages on read, events on the exceptional condition) and cec-ctl, and from
//! the kernel's `drivers/media/cec/core/cec-adap.c` (`__cec_s_log_addrs`: what a claim must
//! hold; `__cec_s_phys_addr`: the core claims again by itself when a valid physical address
//! returns) and `cec-api.c` (`cec_poll`: an unregistered adapter reports an error).

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tern_core::event::Event;

use super::CecConfig;
use super::follower::{Follower, FollowerState, Output};
use super::msg::{self, Frame};
use crate::sys::{self, CecEvent, CecLogAddrs, CecMsg};
use crate::{log, push_event};

const MODE_INITIATOR: u32 = 0x01;
const MODE_EXCL_FOLLOWER: u32 = 0x20;
const CAP_LOG_ADDRS: u32 = 1 << 1;
const CAP_TRANSMIT: u32 = 1 << 2;
const CAP_CONNECTOR_INFO: u32 = 1 << 8;
const EVENT_STATE_CHANGE: u32 = 1;
const EVENT_LOST_MSGS: u32 = 2;
const EVENT_FL_INITIAL_STATE: u32 = 1;
const LOG_ADDRS_FL_ALLOW_UNREG_FALLBACK: u32 = 1;
const VENDOR_ID_NONE: u32 = 0xffff_ffff;
const CONNECTOR_TYPE_DRM: u32 = 1;

/// How long to wait before trying again when the adapter is busy (another exclusive
/// follower, a claim in progress) or a call failed.
const RETRY: Duration = Duration::from_secs(10);
/// After a sleep the claim is made anew ([`CecPort::woke`]): tried again this soon while the
/// adapter is busy (the kernel configuring it as the TV's EDID is read), this many times.
const RECLAIM_RETRY: Duration = Duration::from_secs(1);
const RECLAIM_TRIES: u32 = 10;
/// At most this many messages or events are read per wake-up, so the loop stays responsive.
const BATCH: usize = 64;

/// What the port does with an adapter: the kernel's CEC API (`linux/cec.h`) on its node, or
/// a fake in tests ([`super::fake`]).
pub trait CecDevice: Send {
    /// The descriptor to poll (messages on read, events on the exceptional condition);
    /// `None` for a fake, which the test drives through [`CecPort::handle`].
    fn fd(&self) -> Option<BorrowedFd<'_>>;
    fn set_mode(&self, mode: u32) -> io::Result<()>;
    fn phys_addr(&self) -> io::Result<u16>;
    fn log_addrs(&self) -> io::Result<CecLogAddrs>;
    /// Non-blocking: the claim goes on, and a state change event tells the result.
    fn set_log_addrs(&self, las: &mut CecLogAddrs) -> io::Result<()>;
    fn dequeue_event(&self) -> io::Result<CecEvent>;
    fn receive(&self) -> io::Result<CecMsg>;
    fn transmit(&self, msg: &mut CecMsg) -> io::Result<()>;
}

impl CecDevice for File {
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.as_fd())
    }
    fn set_mode(&self, mode: u32) -> io::Result<()> {
        sys::cec_set_mode(self.as_fd(), mode)
    }
    fn phys_addr(&self) -> io::Result<u16> {
        sys::cec_phys_addr(self.as_fd())
    }
    fn log_addrs(&self) -> io::Result<CecLogAddrs> {
        sys::cec_log_addrs(self.as_fd())
    }
    fn set_log_addrs(&self, las: &mut CecLogAddrs) -> io::Result<()> {
        sys::cec_set_log_addrs(self.as_fd(), las)
    }
    fn dequeue_event(&self) -> io::Result<CecEvent> {
        sys::cec_dequeue_event(self.as_fd())
    }
    fn receive(&self) -> io::Result<CecMsg> {
        sys::cec_receive(self.as_fd())
    }
    fn transmit(&self, msg: &mut CecMsg) -> io::Result<()> {
        sys::cec_transmit(self.as_fd(), msg)
    }
}

struct Device {
    path: PathBuf,
    dev: Box<dyn CecDevice>,
}

/// Whether the adapter is still there after handling its readiness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Open,
    Gone,
}

/// The CEC side of the input: one adapter, when found, and the follower's state.
pub struct CecPort {
    config: CecConfig,
    device: Option<Device>,
    follower: Follower,
    retry_at: Option<Duration>,
    /// The claim still to be made anew after a sleep: the tries left.
    reclaim: Option<u32>,
    /// The keys named in the log ([`CecPort::name_keys`]); off: only their kind.
    key_names: bool,
}

impl CecPort {
    pub fn new(config: CecConfig) -> CecPort {
        CecPort {
            config,
            device: None,
            follower: Follower::new(),
            retry_at: None,
            reclaim: None,
            key_names: false,
        }
    }

    /// Names the keys in the log (the remote's keys received, the events they make): the
    /// debug switch `TERN_TRACE_KEYS` ([`crate::InputConfig::key_names`]). Off by default,
    /// since the keys pressed would spell out what was typed on an on-screen keyboard.
    pub fn name_keys(&mut self, on: bool) {
        self.key_names = on;
    }

    /// An adapter already open (a fake one in tests): set up as [`CecPort::open`] does.
    pub fn with_device(
        config: CecConfig,
        path: &Path,
        dev: Box<dyn CecDevice>,
        now: Duration,
    ) -> CecPort {
        let mut port = CecPort::new(config);
        log!("cec: using {} for HDMI0", path.display());
        port.device = Some(Device {
            path: path.to_path_buf(),
            dev,
        });
        port.configure(now);
        port
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.device.as_ref().and_then(|d| d.dev.fd())
    }

    pub fn path(&self) -> Option<&Path> {
        self.device.as_ref().map(|d| d.path.as_path())
    }

    pub fn state(&self) -> FollowerState {
        self.follower.state()
    }

    /// Looks for the configured adapter among `dev_dir/cec*` and opens and configures it.
    /// Returns true when it was found (whether or not the claim has finished).
    pub fn open(&mut self, dev_dir: &Path, now: Duration) -> bool {
        if self.device.is_some() {
            return true;
        }
        let mut paths: Vec<PathBuf> = match std::fs::read_dir(dev_dir) {
            Ok(dir) => dir
                .filter_map(|e| e.ok())
                .filter(|e| is_cec_node(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect(),
            Err(err) => {
                log!("cec: can't list {}: {err}", dev_dir.display());
                return false;
            }
        };
        paths.sort();
        let mut names = Vec::new();
        for path in paths {
            let file = match sys::open_device(&path, true) {
                Ok(f) => f,
                Err(err) => {
                    log!("cec: {}: can't open: {err}", path.display());
                    continue;
                }
            };
            let caps = match sys::cec_caps(file.as_fd()) {
                Ok(c) => c,
                Err(err) => {
                    log!("cec: {}: not a CEC adapter ({err})", path.display());
                    continue;
                }
            };
            let driver = sys::c_string(&caps.driver);
            let name = sys::c_string(&caps.name);
            let connector = if caps.capabilities & CAP_CONNECTOR_INFO != 0 {
                match sys::cec_connector_info(file.as_fd()) {
                    Ok(info) if info.kind == CONNECTOR_TYPE_DRM => {
                        format!(", DRM card {} connector {}", info.data[0], info.data[1])
                    }
                    Ok(_) => ", no connector".to_string(),
                    Err(err) => format!(", connector info failed ({err})"),
                }
            } else {
                String::new()
            };
            log!(
                "cec: {}: driver {driver}, adapter {name}, capabilities 0x{:x} ({}), {} logical address(es){connector}",
                path.display(),
                caps.capabilities,
                capabilities_text(caps.capabilities),
                caps.available_log_addrs
            );
            if name != self.config.adapter {
                names.push(name);
                continue;
            }
            if caps.capabilities & (CAP_LOG_ADDRS | CAP_TRANSMIT) != (CAP_LOG_ADDRS | CAP_TRANSMIT)
            {
                log!(
                    "cec: {}: can't claim addresses or transmit; not used",
                    path.display()
                );
                continue;
            }
            log!("cec: using {} ({name}) for HDMI0", path.display());
            self.device = Some(Device {
                path,
                dev: Box::new(file),
            });
            self.configure(now);
            return true;
        }
        if names.is_empty() {
            log!(
                "cec: no adapter named {} yet; waiting for one",
                self.config.adapter
            );
        } else {
            log!(
                "cec: no adapter named {} (found: {}); waiting for one",
                self.config.adapter,
                names.join(", ")
            );
        }
        false
    }

    /// Drops the adapter (unplugged driver, unbound HDMI); the follower forgets its addresses
    /// (which reports nothing: `Follower::set_addresses`).
    pub fn close(&mut self, why: &str, now: Duration) {
        if let Some(dev) = self.device.take() {
            log!("cec: {} closed: {why}", dev.path.display());
        }
        self.retry_at = None;
        self.reclaim = None;
        self.follower.set_addresses(msg::PHYS_ADDR_INVALID, 0, now);
    }

    /// The next time `on_timer` has work: a held remote key to release, a retry.
    pub fn deadline(&self) -> Option<Duration> {
        match (self.follower.deadline(), self.retry_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn on_timer(&mut self, now: Duration, events: &mut VecDeque<Event>) {
        let out = self.follower.expire(now);
        self.emit(out, events);
        if self.retry_at.is_some_and(|t| now >= t) {
            self.retry_at = None;
            if self.reclaim.is_some() {
                self.reclaim(now);
            } else if self.device.is_some() {
                log!("cec: trying again");
                self.configure(now);
            }
        }
    }

    /// The box slept: the follower forgets what it knew of the TV ([`Follower::woke`]), and the
    /// logical address is claimed anew, however whole the claim looks. The kernel's CEC core
    /// does nothing at a resume and posts no event, while the driver comes back with
    /// "unregistered" as the hardware's address (`vc4_hdmi_runtime_resume`): nothing sent to
    /// the box would arrive. Clearing the claim switches the hardware off, claiming sets it up
    /// again (`cec_adap_enable`).
    pub fn woke(&mut self, now: Duration, events: &mut VecDeque<Event>) {
        let out = self.follower.woke();
        self.emit(out, events);
        if self.device.is_some() {
            self.retry_at = None;
            self.reclaim = Some(RECLAIM_TRIES);
            self.reclaim(now);
        }
    }

    /// One try at the claim made anew; a state change event says the address claimed.
    fn reclaim(&mut self, now: Duration) {
        let (Some(dev), Some(left)) = (self.device.as_ref(), self.reclaim.take()) else {
            return;
        };
        // refused while the kernel configures the adapter (`EBUSY`)
        let Err(err) = dev.dev.set_log_addrs(&mut CecLogAddrs::zeroed()) else {
            log!("cec: the box slept: its claim is cleared, to be made anew");
            return self.claim(now);
        };
        if left > 1 {
            log!(
                "cec: the box slept: its claim can't be cleared yet ({err}); again in {}s",
                RECLAIM_RETRY.as_secs()
            );
            self.reclaim = Some(left - 1);
            self.retry_at = Some(now + RECLAIM_RETRY);
        } else {
            log!(
                "cec: the box slept: its claim couldn't be cleared ({err}): the TV may not \
                 reach the box until its next hot plug"
            );
        }
    }

    /// Asks the TV whether it is on; false when it couldn't be asked: no adapter, no address
    /// yet, or the claim is still to be made anew (the answer wouldn't arrive).
    pub fn ask_tv_power(&mut self) -> bool {
        self.reclaim.is_none()
            && self
                .follower
                .ask_tv_power()
                .is_some_and(|frame| self.transmit(&frame))
    }

    /// The player's state for Give Deck Status, reported to a TV that asked for changes.
    pub fn set_deck(&mut self, info: u8, events: &mut VecDeque<Event>) {
        let out = self.follower.set_deck(info);
        self.emit(out, events);
    }

    /// Handles whatever the adapter has, events and messages (a fake adapter, which has no
    /// descriptor to poll).
    pub fn handle_all(&mut self, now: Duration, events: &mut VecDeque<Event>) -> Readiness {
        self.handle(sys::EPOLLIN | sys::EPOLLPRI, now, events)
    }

    /// Handles the adapter's readiness: events on the exceptional condition, messages
    /// (and the results of transmits) on read.
    pub fn handle(&mut self, bits: u32, now: Duration, events: &mut VecDeque<Event>) -> Readiness {
        if self.device.is_none() {
            return Readiness::Gone;
        }
        if bits & (sys::EPOLLERR | sys::EPOLLHUP) != 0 {
            return Readiness::Gone;
        }
        if bits & sys::EPOLLPRI != 0 && self.read_events(now) == Readiness::Gone {
            return Readiness::Gone;
        }
        if bits & sys::EPOLLIN != 0 {
            return self.read_messages(now, events);
        }
        Readiness::Open
    }

    fn read_events(&mut self, now: Duration) -> Readiness {
        for _ in 0..BATCH {
            let Some(dev) = self.device.as_ref() else {
                return Readiness::Gone;
            };
            let ev = match dev.dev.dequeue_event() {
                Ok(ev) => ev,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.raw_os_error() == Some(libc::ENODEV) => return Readiness::Gone,
                Err(err) => {
                    log!("cec: reading an event failed: {err}");
                    break;
                }
            };
            match ev.event {
                EVENT_STATE_CHANGE => {
                    let pa = u16::from_ne_bytes([ev.payload[0], ev.payload[1]]);
                    let mask = u16::from_ne_bytes([ev.payload[2], ev.payload[3]]);
                    let initial = if ev.flags & EVENT_FL_INITIAL_STATE != 0 {
                        " (initial)"
                    } else {
                        ""
                    };
                    log!(
                        "cec: state{initial}: physical address {}, logical addresses {}",
                        msg::pa_text(pa),
                        mask_text(mask)
                    );
                    let before = self.follower.state().logical_address;
                    self.follower.set_addresses(pa, mask, now);
                    match (before, self.follower.state().logical_address) {
                        (None, Some(la)) => log!(
                            "cec: logical address {la} ({}) claimed at {}: the TV can send keys",
                            msg::la_name(la),
                            msg::pa_text(pa)
                        ),
                        (Some(la), None) if pa == msg::PHYS_ADDR_INVALID => log!(
                            "cec: logical address {la} lost: no physical address (the TV is off, in standby or unplugged); the kernel claims again when it returns"
                        ),
                        (Some(la), None) => log!("cec: logical address {la} lost"),
                        _ => {}
                    }
                    if pa != msg::PHYS_ADDR_INVALID && mask == 0 {
                        self.check_claim(now);
                    }
                    if mask == 1 << 15 {
                        log!(
                            "cec: only the unregistered address could be claimed: the TV can't send keys to the box"
                        );
                    }
                }
                EVENT_LOST_MSGS => {
                    let lost = u32::from_ne_bytes([
                        ev.payload[0],
                        ev.payload[1],
                        ev.payload[2],
                        ev.payload[3],
                    ]);
                    log!("cec: {lost} message(s) lost: the receive queue overflowed");
                }
                other => log!("cec: event {other} ignored"),
            }
        }
        Readiness::Open
    }

    fn read_messages(&mut self, now: Duration, events: &mut VecDeque<Event>) -> Readiness {
        for _ in 0..BATCH {
            let Some(dev) = self.device.as_ref() else {
                return Readiness::Gone;
            };
            let m = match dev.dev.receive() {
                Ok(m) => m,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.raw_os_error() == Some(libc::ENODEV) => return Readiness::Gone,
                Err(err) => {
                    log!("cec: receiving failed: {err}");
                    break;
                }
            };
            let len = (m.len as usize).min(msg::MAX_LEN);
            if m.sequence != 0 && m.tx_status != 0 && m.rx_status == 0 {
                log!(
                    "cec: tx seq {} {}: {}",
                    m.sequence,
                    msg::hex(&m.msg[..len]),
                    tx_status_text(&m)
                );
                continue;
            }
            let Some(frame) = Frame::from_bytes(&m.msg[..len]) else {
                log!("cec: rx an empty message ignored");
                continue;
            };
            let (hex, meaning) = msg::log_text(&frame, self.key_names);
            log!("cec: rx {hex}  {meaning}");
            let at = if m.rx_ts != 0 {
                Duration::from_nanos(m.rx_ts)
            } else {
                now
            };
            let out = self.follower.receive(&frame, at);
            self.emit(out, events);
        }
        Readiness::Open
    }

    fn emit(&mut self, out: Output, events: &mut VecDeque<Event>) {
        for frame in out.frames {
            self.transmit(&frame);
        }
        for ev in out.events {
            push_event(events, ev, "cec", self.key_names);
        }
    }

    /// Whether the kernel took it (what came of it on the bus comes later).
    fn transmit(&self, frame: &Frame) -> bool {
        let Some(dev) = self.device.as_ref() else {
            return false;
        };
        let bytes = frame.as_bytes();
        if matches!(frame.opcode(), Some(msg::IMAGE_VIEW_ON | msg::TEXT_VIEW_ON)) {
            log!(
                "cec: refused to send {}: Tern never turns the TV on",
                msg::hex(bytes)
            );
            return false;
        }
        let mut m = CecMsg::zeroed();
        m.len = bytes.len() as u32;
        m.msg[..bytes.len()].copy_from_slice(bytes);
        let sent = dev.dev.transmit(&mut m);
        match &sent {
            Ok(()) => log!(
                "cec: tx {}  {} (seq {})",
                msg::hex(bytes),
                msg::describe(frame),
                m.sequence
            ),
            Err(err) => log!(
                "cec: tx {}  {} failed: {err}",
                msg::hex(bytes),
                msg::describe(frame)
            ),
        }
        sent.is_ok()
    }

    /// Sets the mode and claims the logical address, keeping a claim an earlier run left
    /// with the same settings (logical addresses outlive the descriptor).
    fn configure(&mut self, now: Duration) {
        let Some(dev) = self.device.as_ref() else {
            return;
        };
        let cec = dev.dev.as_ref();
        let path = dev.path.display().to_string();
        if let Err(err) = cec.set_mode(MODE_INITIATOR | MODE_EXCL_FOLLOWER) {
            if err.raw_os_error() == Some(libc::EBUSY) {
                log!(
                    "cec: {path}: another program is the exclusive follower ({err}); trying again in {}s",
                    RETRY.as_secs()
                );
            } else {
                log!(
                    "cec: {path}: setting initiator and exclusive follower failed ({err}); trying again in {}s",
                    RETRY.as_secs()
                );
            }
            self.retry_at = Some(now + RETRY);
            return;
        }
        log!("cec: {path}: initiator and exclusive follower; the kernel answers the core messages");
        match cec.phys_addr() {
            Ok(pa) => log!("cec: {path}: physical address {}", msg::pa_text(pa)),
            Err(err) => log!("cec: {path}: reading the physical address failed ({err})"),
        }
        let desired = desired_log_addrs(&self.config);
        let current = match cec.log_addrs() {
            Ok(c) => c,
            Err(err) => {
                log!(
                    "cec: {path}: reading the logical addresses failed ({err}); trying again in {}s",
                    RETRY.as_secs()
                );
                self.retry_at = Some(now + RETRY);
                return;
            }
        };
        if current.num_log_addrs > 0 && same_claim(&current, &desired) {
            log!(
                "cec: {path}: already set up with Tern's settings (logical addresses {}): kept",
                mask_text(current.log_addr_mask)
            );
        } else {
            if current.num_log_addrs > 0 {
                log!(
                    "cec: {path}: clearing an earlier claim ({})",
                    claim_text(&current)
                );
                let mut none = CecLogAddrs::zeroed();
                if let Err(err) = cec.set_log_addrs(&mut none) {
                    log!("cec: {path}: clearing failed ({err})");
                }
            }
            self.claim(now);
        }
    }

    fn claim(&mut self, now: Duration) {
        let Some(dev) = self.device.as_ref() else {
            return;
        };
        let mut las = desired_log_addrs(&self.config);
        log!(
            "cec: {}: claiming a logical address: {}",
            dev.path.display(),
            claim_text(&las)
        );
        match dev.dev.set_log_addrs(&mut las) {
            // non-blocking: the claim goes on, and a state change event tells the result
            Ok(()) => {}
            Err(err) => {
                log!(
                    "cec: {}: claiming failed ({err}); trying again in {}s",
                    dev.path.display(),
                    RETRY.as_secs()
                );
                self.retry_at = Some(now + RETRY);
            }
        }
    }

    /// A valid physical address and no logical address: the kernel claims again by itself
    /// when its stored claim is there; if someone cleared it, claim again.
    fn check_claim(&mut self, now: Duration) {
        let Some(dev) = self.device.as_ref() else {
            return;
        };
        match dev.dev.log_addrs() {
            Ok(las) if las.num_log_addrs == 0 => {
                log!("cec: the claim was cleared (another program?); claiming again");
                self.claim(now);
            }
            Ok(_) => {} // the kernel is claiming
            Err(err) => log!("cec: reading the logical addresses failed: {err}"),
        }
    }
}

/// `cecN`, the CEC device nodes.
pub fn is_cec_node(name: &str) -> bool {
    name.strip_prefix("cec")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What Tern claims: one logical address of the configured type, the OSD name, no vendor ID
/// (`CEC_VENDOR_ID_NONE`: the kernel then answers Give Device Vendor ID with Feature Abort),
/// falling back to the unregistered address if every address of the type is taken. The
/// CEC 2.0 features stay zero: no RC profile, no device features (valid for the kernel's
/// check in `__cec_s_log_addrs`).
pub fn desired_log_addrs(config: &CecConfig) -> CecLogAddrs {
    let mut las = CecLogAddrs::zeroed();
    las.cec_version = config.version.code();
    las.num_log_addrs = 1;
    las.vendor_id = VENDOR_ID_NONE;
    las.flags = LOG_ADDRS_FL_ALLOW_UNREG_FALLBACK;
    las.osd_name = config.osd_name_bytes();
    las.primary_device_type[0] = config.device_type.primary_device_type();
    las.log_addr_type[0] = config.device_type.log_addr_type();
    las.all_device_types[0] = config.device_type.all_device_types();
    las
}

/// True when an adapter's current claim has the settings Tern would claim with.
pub fn same_claim(current: &CecLogAddrs, desired: &CecLogAddrs) -> bool {
    current.num_log_addrs == desired.num_log_addrs
        && current.cec_version == desired.cec_version
        && current.vendor_id == desired.vendor_id
        && current.osd_name == desired.osd_name
        && current.log_addr_type[0] == desired.log_addr_type[0]
        && current.primary_device_type[0] == desired.primary_device_type[0]
        && (current.flags & LOG_ADDRS_FL_ALLOW_UNREG_FALLBACK)
            == (desired.flags & LOG_ADDRS_FL_ALLOW_UNREG_FALLBACK)
}

fn claim_text(las: &CecLogAddrs) -> String {
    let ty = match las.log_addr_type[0] {
        0 => "TV",
        1 => "recording",
        2 => "tuner",
        3 => "playback",
        4 => "audio system",
        5 => "specific",
        6 => "unregistered",
        _ => "unknown",
    };
    let version = match las.cec_version {
        5 => "1.4",
        6 => "2.0",
        _ => "?",
    };
    let vendor = if las.vendor_id == VENDOR_ID_NONE {
        "no vendor ID".to_string()
    } else {
        format!("vendor ID 0x{:06x}", las.vendor_id)
    };
    format!(
        "{} address(es), type {ty}, OSD name \"{}\", CEC {version}, {vendor}",
        las.num_log_addrs,
        sys::c_string(&las.osd_name)
    )
}

/// `0x0010 (4 Playback 1)`.
pub fn mask_text(mask: u16) -> String {
    let names: Vec<String> = (0..16u8)
        .filter(|la| mask & (1 << la) != 0)
        .map(|la| format!("{la} {}", msg::la_name(la)))
        .collect();
    if names.is_empty() {
        format!("0x{mask:04x} (none)")
    } else {
        format!("0x{mask:04x} ({})", names.join(", "))
    }
}

fn capabilities_text(caps: u32) -> String {
    const NAMES: [&str; 10] = [
        "PHYS_ADDR",
        "LOG_ADDRS",
        "TRANSMIT",
        "PASSTHROUGH",
        "RC",
        "MONITOR_ALL",
        "NEEDS_HPD",
        "MONITOR_PIN",
        "CONNECTOR_INFO",
        "REPLY_VENDOR_ID",
    ];
    let set: Vec<&str> = NAMES
        .iter()
        .enumerate()
        .filter(|(i, _)| caps & (1 << i) != 0)
        .map(|(_, n)| *n)
        .collect();
    set.join(" ")
}

fn tx_status_text(m: &CecMsg) -> String {
    const NAMES: [&str; 8] = [
        "OK",
        "arbitration lost",
        "NACK",
        "low drive",
        "error",
        "max retries",
        "aborted",
        "timeout",
    ];
    let set: Vec<&str> = NAMES
        .iter()
        .enumerate()
        .filter(|(i, _)| m.tx_status & (1 << i) != 0)
        .map(|(_, n)| *n)
        .collect();
    let mut text = set.join(", ");
    if m.tx_nack_cnt > 0 || m.tx_arb_lost_cnt > 0 || m.tx_error_cnt > 0 {
        text.push_str(&format!(
            " (nack {}, arbitration lost {}, errors {})",
            m.tx_nack_cnt, m.tx_arb_lost_cnt, m.tx_error_cnt
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cec::{CecVersion, DeviceType};

    #[test]
    fn device_nodes() {
        assert!(is_cec_node("cec0"));
        assert!(is_cec_node("cec12"));
        assert!(!is_cec_node("cec"));
        assert!(!is_cec_node("cec0x"));
        assert!(!is_cec_node("event0"));
    }

    #[test]
    fn the_claim_tern_makes() {
        let las = desired_log_addrs(&CecConfig::default());
        assert_eq!(las.num_log_addrs, 1);
        assert_eq!(las.cec_version, 5); // CEC_OP_CEC_VERSION_1_4
        assert_eq!(las.vendor_id, 0xffff_ffff); // CEC_VENDOR_ID_NONE
        assert_eq!(las.flags, 1); // CEC_LOG_ADDRS_FL_ALLOW_UNREG_FALLBACK
        assert_eq!(&las.osd_name[..5], b"Tern\0");
        assert_eq!(las.log_addr_type[0], 3); // CEC_LOG_ADDR_TYPE_PLAYBACK
        assert_eq!(las.primary_device_type[0], 4); // CEC_OP_PRIM_DEVTYPE_PLAYBACK
        assert_eq!(las.all_device_types[0], 0x10); // CEC_OP_ALL_DEVTYPE_PLAYBACK
        assert_eq!(las.features, [[0; 12]; 4]);
        assert_eq!(
            claim_text(&las),
            "1 address(es), type playback, OSD name \"Tern\", CEC 1.4, no vendor ID"
        );
        // still selectable: what the box claimed under Kodi
        let las = desired_log_addrs(&CecConfig {
            device_type: DeviceType::Recording,
            ..CecConfig::default()
        });
        assert_eq!(las.log_addr_type[0], 1); // CEC_LOG_ADDR_TYPE_RECORD
        assert_eq!(las.primary_device_type[0], 1); // CEC_OP_PRIM_DEVTYPE_RECORD
        assert_eq!(las.all_device_types[0], 0x40); // CEC_OP_ALL_DEVTYPE_RECORD
        assert_eq!(
            claim_text(&las),
            "1 address(es), type recording, OSD name \"Tern\", CEC 1.4, no vendor ID"
        );
    }

    #[test]
    fn an_earlier_claim_is_kept_only_when_it_matches() {
        let desired = desired_log_addrs(&CecConfig::default());
        let mut current = desired;
        current.log_addr[0] = 4;
        current.log_addr_mask = 1 << 4;
        assert!(same_claim(&current, &desired));
        // the Recording claim an earlier Tern left on the adapter is replaced
        let mut recording = desired_log_addrs(&CecConfig {
            device_type: DeviceType::Recording,
            ..CecConfig::default()
        });
        recording.log_addr[0] = 1;
        recording.log_addr_mask = 1 << 1;
        assert!(!same_claim(&recording, &desired));
        let v2 = desired_log_addrs(&CecConfig {
            version: CecVersion::V2_0,
            ..CecConfig::default()
        });
        assert!(!same_claim(&v2, &desired));
        let mut other_name = desired;
        other_name.osd_name = *b"Kodi\0\0\0\0\0\0\0\0\0\0\0";
        assert!(!same_claim(&other_name, &desired));
    }

    #[test]
    fn texts_for_the_journal() {
        assert_eq!(mask_text(0x0010), "0x0010 (4 Playback 1)");
        assert_eq!(mask_text(0x0900), "0x0900 (8 Playback 2, 11 Playback 3)");
        assert_eq!(mask_text(0x0002), "0x0002 (1 Recording 1)");
        assert_eq!(mask_text(0), "0x0000 (none)");
        assert_eq!(mask_text(0x8000), "0x8000 (15 Unregistered)");
        assert_eq!(
            capabilities_text(0x10e),
            "LOG_ADDRS TRANSMIT PASSTHROUGH CONNECTOR_INFO"
        );
        let mut m = CecMsg::zeroed();
        m.tx_status = 0x01;
        assert_eq!(tx_status_text(&m), "OK");
        m.tx_status = 0x24;
        m.tx_nack_cnt = 3;
        assert_eq!(
            tx_status_text(&m),
            "NACK, max retries (nack 3, arbitration lost 0, errors 0)"
        );
    }
}
