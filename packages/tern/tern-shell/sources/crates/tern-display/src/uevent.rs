// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The kernel's hot-plug events for the display: a TV coming on, going to standby or being
//! plugged in, a new EDID. DRM sends them as uevents on its card (`ACTION=change`,
//! `SUBSYSTEM=drm`, `HOTPLUG=1`, and `CONNECTOR=<id>` when one connector changed:
//! drm_sysfs.c, `drm_sysfs_connector_hotplug_event`). On the Pi 5, vc4's HDMI hot plug
//! interrupt runs a detect (vc4_hdmi.c, `vc4_hdmi_hpd_irq_thread`), which reads the EDID,
//! sets the CEC physical address from it and sends the event when the connector's status or
//! EDID changed (drm_probe_helper.c, `check_connector_changed`: the epoch counter).
//!
//! The event only says that something changed; the display probes the connector to see what
//! ([`crate::Display::hotplug`]). The socket is the binding module's ([`crate::sys`]).

use std::io;
use std::os::fd::{AsFd, BorrowedFd};

use crate::sys::UeventSocket;

/// A DRM hot-plug event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrmHotplug {
    /// The card's node under /dev (`dri/card1`), when the event names it.
    pub devname: Option<String>,
    /// The connector that changed; `None`: any of the card's (an event for the whole card,
    /// or events lost to an overflow).
    pub connector: Option<u32>,
}

impl DrmHotplug {
    /// Whether this event may concern connector `id`.
    pub fn concerns(&self, id: u32) -> bool {
        self.connector.is_none_or(|c| c == id)
    }
}

impl std::fmt::Display for DrmHotplug {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.devname.as_deref().unwrap_or("a DRM card"))?;
        match self.connector {
            Some(c) => write!(f, ", connector {c}"),
            None => f.write_str(", every connector"),
        }
    }
}

/// A DRM hot-plug event from a kernel uevent (`ACTION@DEVPATH`, then `KEY=VALUE` fields, each
/// ending in a NUL); `None` for any other event. udev's own messages (which start with
/// `libudev`) are not taken.
pub fn parse_uevent(msg: &[u8]) -> Option<DrmHotplug> {
    let mut fields = msg.split(|&b| b == 0).filter(|f| !f.is_empty());
    let head = fields.next()?;
    if head.starts_with(b"libudev") || !head.contains(&b'@') {
        return None;
    }
    let (mut drm, mut hotplug) = (false, false);
    let mut event = DrmHotplug {
        devname: None,
        connector: None,
    };
    for field in fields {
        let Some(eq) = field.iter().position(|&b| b == b'=') else {
            continue;
        };
        let (key, value) = (&field[..eq], &field[eq + 1..]);
        match key {
            b"SUBSYSTEM" => drm = value == b"drm",
            b"HOTPLUG" => hotplug = value == b"1",
            b"DEVNAME" => event.devname = Some(String::from_utf8_lossy(value).into_owned()),
            b"CONNECTOR" => {
                event.connector = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
            }
            _ => {}
        }
    }
    (drm && hotplug).then_some(event)
}

/// At most this many messages are read per call, so a flood can't hold the caller.
const BATCH: usize = 64;

/// Hears the kernel's uevents and keeps the DRM hot-plug ones. Pollable (`AsFd`); reads
/// never block.
pub struct HotplugMonitor {
    socket: UeventSocket,
    buf: Vec<u8>,
}

impl HotplugMonitor {
    pub fn open() -> io::Result<HotplugMonitor> {
        Ok(HotplugMonitor {
            socket: UeventSocket::open()?,
            // the kernel's uevents are at most UEVENT_BUFFER_SIZE (2048) bytes
            buf: vec![0; 8192],
        })
    }

    /// The DRM hot-plug events waiting. When the socket's buffer overflowed (events were
    /// lost), one event for every connector stands for them.
    pub fn read(&mut self) -> io::Result<Vec<DrmHotplug>> {
        let mut out = Vec::new();
        for _ in 0..BATCH {
            match self.socket.recv(&mut self.buf) {
                Ok(Some(n)) => {
                    if let Some(ev) = parse_uevent(&self.buf[..n]) {
                        out.push(ev);
                    }
                }
                Ok(None) => break,
                Err(e) if e.raw_os_error() == Some(libc::ENOBUFS) => out.push(DrmHotplug {
                    devname: None,
                    connector: None,
                }),
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
}

impl AsFd for HotplugMonitor {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kernel uevent as it comes off the socket.
    fn uevent(head: &str, fields: &[&str]) -> Vec<u8> {
        let mut b = head.as_bytes().to_vec();
        b.push(0);
        for f in fields {
            b.extend_from_slice(f.as_bytes());
            b.push(0);
        }
        b
    }

    const CARD1: &str = "change@/devices/platform/axi/1000120000.pcie/1f00000000.gpu/drm/card1";

    #[test]
    fn a_connector_hotplug_from_vc4() {
        // what drm_sysfs_connector_hotplug_event sends, as the kernel lays it out
        let msg = uevent(
            CARD1,
            &[
                "ACTION=change",
                "DEVPATH=/devices/platform/axi/1000120000.pcie/1f00000000.gpu/drm/card1",
                "SUBSYSTEM=drm",
                "HOTPLUG=1",
                "CONNECTOR=35",
                "DEVNAME=dri/card1",
                "DEVTYPE=drm_minor",
                "SEQNUM=4512",
                "MAJOR=226",
                "MINOR=1",
            ],
        );
        let ev = parse_uevent(&msg).expect("a DRM hot-plug");
        assert_eq!(
            ev,
            DrmHotplug {
                devname: Some("dri/card1".into()),
                connector: Some(35),
            }
        );
        assert!(ev.concerns(35));
        assert!(!ev.concerns(45));
        assert_eq!(ev.to_string(), "dri/card1, connector 35");
    }

    #[test]
    fn a_card_wide_hotplug_concerns_every_connector() {
        let msg = uevent(
            CARD1,
            &[
                "ACTION=change",
                "SUBSYSTEM=drm",
                "HOTPLUG=1",
                "DEVNAME=dri/card1",
            ],
        );
        let ev = parse_uevent(&msg).expect("a DRM hot-plug");
        assert_eq!(ev.connector, None);
        assert!(ev.concerns(35));
        assert_eq!(ev.to_string(), "dri/card1, every connector");
    }

    #[test]
    fn other_events_are_not_hotplugs() {
        // a lease event, another subsystem, udev's own message, a cut-short message
        let lease = uevent(CARD1, &["ACTION=change", "SUBSYSTEM=drm", "LEASE=1"]);
        let sound = uevent(
            "change@/devices/platform/soc/sound/card0",
            &["ACTION=change", "SUBSYSTEM=sound", "HOTPLUG=1"],
        );
        let mut udev = b"libudev\0".to_vec();
        udev.extend(uevent(CARD1, &["SUBSYSTEM=drm", "HOTPLUG=1"]));
        for msg in [lease, sound, udev] {
            assert_eq!(parse_uevent(&msg), None);
        }
        assert_eq!(parse_uevent(b""), None);
        assert_eq!(parse_uevent(b"SUBSYSTEM=drm\0HOTPLUG=1\0"), None, "no head");
        // a connector id that isn't a number: the card's event
        let odd = uevent(CARD1, &["SUBSYSTEM=drm", "HOTPLUG=1", "CONNECTOR=x"]);
        assert_eq!(parse_uevent(&odd).and_then(|e| e.connector), None);
    }

    #[test]
    fn the_monitor_opens_and_reads_without_waiting() {
        let mut m = HotplugMonitor::open().expect("a uevent socket");
        let t0 = std::time::Instant::now();
        // whatever this machine sends meanwhile, nothing blocks
        let _ = m.read().expect("read");
        assert!(t0.elapsed() < std::time::Duration::from_secs(1));
    }
}
