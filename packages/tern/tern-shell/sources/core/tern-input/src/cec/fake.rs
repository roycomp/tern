// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A fake CEC adapter for tests on the build machine. It does what the kernel's CEC
//! framework does where the program depends on it (drivers/media/cec/core/cec-adap.c):
//!
//! - a claim (`CEC_ADAP_S_LOG_ADDRS`) made while the physical address is invalid is kept,
//!   and made once a valid one arrives (`__cec_s_log_addrs`, `__cec_s_phys_addr`): the TV
//!   coming out of standby gives the HDMI port its physical address from the EDID, and the
//!   box its logical address without asking again;
//! - losing the physical address (the EDID gone) unconfigures the adapter: no logical
//!   address until the next one (`cec_adap_unconfigure`); the claim itself is kept;
//! - every change of address is a state change event, and a new descriptor gets the state
//!   as its first event (`CEC_EVENT_FL_INITIAL_STATE`);
//! - an adapter with no logical address transmits nothing (`ENONET`) and hears nothing but
//!   what a monitor would (`cec_received_msg_ts`: `log_addr_mask == 0`);
//! - after a sleep ([`FakeKernel::sleep`]) the driver's hardware has forgotten its address
//!   (`vc4_hdmi_runtime_resume`): the claim looks whole, no event says otherwise, and nothing
//!   sent to the box arrives until it is claimed anew.
//!
//! The test holds the [`FakeKernel`] to change the physical address, put messages on the
//! bus and read what the box sent.

use std::collections::VecDeque;
use std::io;
use std::os::fd::BorrowedFd;
use std::sync::{Arc, Mutex, MutexGuard};

use super::adapter::CecDevice;
use super::msg;
use crate::sys::{CecEvent, CecLogAddrs, CecMsg};

const EVENT_STATE_CHANGE: u32 = 1;
const EVENT_FL_INITIAL_STATE: u32 = 1;
const LOG_ADDR_INVALID: u8 = 0xff;
const RX_STATUS_OK: u8 = 1;

/// The kernel's side of the fake adapter.
#[derive(Debug)]
pub struct FakeKernel {
    /// The physical address (`0xffff`: invalid, no EDID).
    pub pa: u16,
    /// The claim as stored, with the addresses claimed (`log_addr_mask`).
    pub las: CecLogAddrs,
    /// `CEC_S_MODE`'s last value.
    pub mode: u32,
    /// Every message the box transmitted, as bytes (refused ones too).
    pub sent: Vec<Vec<u8>>,
    /// Claims made (each time the adapter was configured).
    pub claims: u32,
    /// Refuses this many claims or clearings, `EBUSY` (the kernel configuring the adapter).
    pub busy: u32,
    /// The hardware has the logical address: messages to it are taken from the bus.
    listening: bool,
    events: VecDeque<CecEvent>,
    received: VecDeque<CecMsg>,
}

impl FakeKernel {
    /// The logical address the box has, if one (the lowest, not the unregistered one).
    pub fn logical_address(&self) -> Option<u8> {
        (0..15u8).find(|la| self.las.log_addr_mask & (1 << la) != 0)
    }

    /// What the kernel does when the HDMI side sets the physical address (a new EDID read,
    /// or none: `0xffff`).
    pub fn set_phys_addr(&mut self, pa: u16) {
        if pa == self.pa {
            return;
        }
        let becomes_invalid = pa == msg::PHYS_ADDR_INVALID;
        let was_valid = self.pa != msg::PHYS_ADDR_INVALID;
        if becomes_invalid || was_valid {
            self.pa = msg::PHYS_ADDR_INVALID;
            self.unconfigure();
            if becomes_invalid {
                return;
            }
        }
        self.pa = pa;
        self.post_state(false);
        if self.las.num_log_addrs > 0 {
            self.claim();
        }
    }

    /// A message on the bus for the box. Dropped as the kernel does when the box has no
    /// logical address, and as the hardware does with one directed to an address it lost.
    pub fn bus(&mut self, bytes: &[u8]) {
        let broadcast = bytes.first().is_some_and(|b| b & 0xf == 0xf);
        if self.las.log_addr_mask == 0 || !(self.listening || broadcast) {
            return;
        }
        let mut m = CecMsg::zeroed();
        let n = bytes.len().min(m.msg.len());
        m.msg[..n].copy_from_slice(&bytes[..n]);
        m.len = n as u32;
        m.rx_status = RX_STATUS_OK;
        self.received.push_back(m);
    }

    /// The box slept and woke.
    pub fn sleep(&mut self) {
        self.listening = false;
    }

    /// Whether the box sent a message with this opcode.
    pub fn sent_opcode(&self, opcode: u8) -> bool {
        self.sent.iter().any(|m| m.get(1) == Some(&opcode))
    }

    fn post_state(&mut self, initial: bool) {
        let mut ev = CecEvent::zeroed();
        ev.event = EVENT_STATE_CHANGE;
        if initial {
            ev.flags = EVENT_FL_INITIAL_STATE;
        }
        ev.payload[0..2].copy_from_slice(&self.pa.to_ne_bytes());
        ev.payload[2..4].copy_from_slice(&self.las.log_addr_mask.to_ne_bytes());
        self.events.push_back(ev);
    }

    /// The first address of the claimed type (no other device on the fake bus has it).
    fn claim(&mut self) {
        let la = match self.las.log_addr_type[0] {
            1 => 1, // recording: 1, 2, 9
            3 => 4, // playback: 4, 8, 11
            _ => 15,
        };
        self.las.log_addr[0] = la;
        self.las.log_addr_mask = 1 << la;
        self.claims += 1;
        self.listening = true;
        self.post_state(false);
    }

    fn unconfigure(&mut self) {
        self.las.log_addr = [LOG_ADDR_INVALID; 4];
        self.las.log_addr_mask = 0;
        self.post_state(false);
    }
}

/// The adapter the port drives: a handle on the shared [`FakeKernel`].
pub struct FakeAdapter(Arc<Mutex<FakeKernel>>);

impl FakeAdapter {
    /// An adapter with physical address `pa` and no claim, as a new descriptor sees it: its
    /// first event is the initial state.
    pub fn new(pa: u16) -> (FakeAdapter, Arc<Mutex<FakeKernel>>) {
        let mut las = CecLogAddrs::zeroed();
        las.log_addr = [LOG_ADDR_INVALID; 4];
        let kernel = Arc::new(Mutex::new(FakeKernel {
            pa,
            las,
            mode: 0,
            sent: Vec::new(),
            claims: 0,
            busy: 0,
            listening: false,
            events: VecDeque::new(),
            received: VecDeque::new(),
        }));
        lock(&kernel).post_state(true);
        (FakeAdapter(kernel.clone()), kernel)
    }

    fn k(&self) -> MutexGuard<'_, FakeKernel> {
        lock(&self.0)
    }
}

fn lock(k: &Mutex<FakeKernel>) -> MutexGuard<'_, FakeKernel> {
    k.lock().unwrap_or_else(|p| p.into_inner())
}

fn would_block() -> io::Error {
    io::Error::from(io::ErrorKind::WouldBlock)
}

impl CecDevice for FakeAdapter {
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        None
    }

    fn set_mode(&self, mode: u32) -> io::Result<()> {
        self.k().mode = mode;
        Ok(())
    }

    fn phys_addr(&self) -> io::Result<u16> {
        Ok(self.k().pa)
    }

    fn log_addrs(&self) -> io::Result<CecLogAddrs> {
        Ok(self.k().las)
    }

    fn set_log_addrs(&self, las: &mut CecLogAddrs) -> io::Result<()> {
        let mut k = self.k();
        if k.busy > 0 {
            k.busy -= 1;
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        // a new claim while one is configured: the kernel refuses it (cec-api.c,
        // `cec_adap_s_log_addrs`); clearing (no addresses) is always taken
        if las.num_log_addrs > 0 && k.las.log_addr_mask != 0 {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        if k.las.log_addr_mask != 0 {
            k.unconfigure();
        }
        if las.num_log_addrs == 0 {
            k.las = CecLogAddrs::zeroed();
            k.las.log_addr = [LOG_ADDR_INVALID; 4];
            return Ok(());
        }
        k.las = *las;
        k.las.log_addr = [LOG_ADDR_INVALID; 4];
        k.las.log_addr_mask = 0;
        if k.pa != msg::PHYS_ADDR_INVALID {
            k.claim();
        }
        Ok(())
    }

    fn dequeue_event(&self) -> io::Result<CecEvent> {
        self.k().events.pop_front().ok_or_else(would_block)
    }

    fn receive(&self) -> io::Result<CecMsg> {
        self.k().received.pop_front().ok_or_else(would_block)
    }

    fn transmit(&self, m: &mut CecMsg) -> io::Result<()> {
        let mut k = self.k();
        let len = (m.len as usize).min(m.msg.len());
        k.sent.push(m.msg[..len].to_vec());
        if k.las.log_addr_mask == 0 {
            return Err(io::Error::from_raw_os_error(libc::ENONET));
        }
        m.sequence = k.sent.len() as u32;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cec::CecConfig;
    use crate::cec::adapter::{CecPort, Readiness};
    use std::path::Path;
    use std::time::Duration;
    use tern_core::event::Event;

    fn pump(port: &mut CecPort, now: Duration) -> Vec<Event> {
        let mut events = VecDeque::new();
        assert_eq!(port.handle_all(now, &mut events), Readiness::Open);
        events.into_iter().collect()
    }

    #[test]
    fn no_address_at_start_then_the_tv_wakes_sleeps_and_wakes_again() {
        // the TV in standby at boot: no EDID, no physical address
        let (adapter, kernel) = FakeAdapter::new(msg::PHYS_ADDR_INVALID);
        let t = Duration::from_secs(1);
        let mut port = CecPort::with_device(
            CecConfig::default(),
            Path::new("/dev/cec0"),
            Box::new(adapter),
            t,
        );
        pump(&mut port, t);
        // the claim is stored, nothing claimed
        {
            let k = lock(&kernel);
            assert_eq!(k.mode, 0x21, "initiator and exclusive follower");
            assert_eq!(k.las.num_log_addrs, 1);
            assert_eq!(k.logical_address(), None);
            assert_eq!(k.claims, 0);
        }
        assert_eq!(port.state().logical_address, None);
        assert_eq!(port.state().physical_address, msg::PHYS_ADDR_INVALID);

        // the TV wakes: its EDID gives HDMI0 1.0.0.0, and the kernel claims by itself
        lock(&kernel).set_phys_addr(0x1000);
        pump(&mut port, t);
        {
            let k = lock(&kernel);
            assert_eq!(k.logical_address(), Some(4));
            assert_eq!(k.las.log_addr_type[0], 3, "CEC_LOG_ADDR_TYPE_PLAYBACK");
            assert_eq!(
                k.las.primary_device_type[0], 4,
                "CEC_OP_PRIM_DEVTYPE_PLAYBACK"
            );
        }
        assert_eq!(port.state().physical_address, 0x1000);
        assert_eq!(port.state().logical_address, Some(4), "Playback 1");
        // the TV can talk to the box now: its remote's keys come through
        lock(&kernel).bus(&[0x04, 0x44, 0x01]);
        let events = pump(&mut port, t);
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Key {
                    key: tern_core::key::Key::Up,
                    ..
                }
            )),
            "{events:?}"
        );

        // standby: the EDID goes, and with it both addresses; nothing fails
        lock(&kernel).set_phys_addr(msg::PHYS_ADDR_INVALID);
        pump(&mut port, t);
        assert_eq!(port.state().logical_address, None);
        assert_eq!(lock(&kernel).las.num_log_addrs, 1, "the claim is kept");
        // awake again: claimed again, without the program asking
        lock(&kernel).set_phys_addr(0x1000);
        pump(&mut port, t);
        assert_eq!(port.state().logical_address, Some(4));
        let k = lock(&kernel);
        assert_eq!(k.claims, 2);
        // the box never asked the TV to come on, nor took the screen
        for op in [msg::IMAGE_VIEW_ON, msg::TEXT_VIEW_ON, msg::ACTIVE_SOURCE] {
            assert!(!k.sent_opcode(op), "sent 0x{op:02x}: {:?}", k.sent);
        }
    }

    /// After a sleep the claim looks whole and nothing directed arrives: the port claims anew,
    /// however often the kernel is busy at first, and asks the TV only once that is done. The
    /// box doesn't announce itself.
    #[test]
    fn a_sleep_loses_the_address_and_the_port_claims_it_anew() {
        for busy in [0u32, 3] {
            let (adapter, kernel) = FakeAdapter::new(0x1000);
            let mut t = Duration::from_secs(1);
            let mut port = CecPort::with_device(
                CecConfig::default(),
                Path::new("/dev/cec0"),
                Box::new(adapter),
                t,
            );
            pump(&mut port, t);
            // the TV's standby, then the sleep
            lock(&kernel).bus(&[0x0f, 0x36]);
            assert_eq!(pump(&mut port, t), [Event::TvStandby]);
            lock(&kernel).sleep();
            lock(&kernel).bus(&[0x04, 0x44, 0x01]);
            assert!(pump(&mut port, t).is_empty(), "a key that doesn't arrive");

            lock(&kernel).busy = busy;
            let mut events = VecDeque::new();
            port.woke(t, &mut events);
            for left in (0..busy).rev() {
                assert!(!port.ask_tv_power(), "not before the claim is made anew");
                assert!(lock(&kernel).sent.is_empty());
                t += Duration::from_secs(1);
                assert_eq!(port.deadline(), Some(t), "{left} more refusals");
                port.on_timer(t, &mut events);
            }
            assert!(events.is_empty());
            pump(&mut port, t);
            assert_eq!(lock(&kernel).claims, 2);
            assert_eq!(port.state().logical_address, Some(4));
            assert_eq!(port.deadline(), None);
            assert!(port.ask_tv_power());
            assert_eq!(lock(&kernel).sent, [vec![0x40, 0x8f]]);
            // its answers: standby (within the time a repeat would be left out in: the clock
            // stood still), the same again (no news), then on
            lock(&kernel).bus(&[0x04, 0x90, 0x01]);
            assert_eq!(pump(&mut port, t), [Event::TvStandby]);
            lock(&kernel).bus(&[0x04, 0x90, 0x01]);
            assert!(pump(&mut port, t).is_empty());
            lock(&kernel).bus(&[0x04, 0x90, 0x00]);
            assert_eq!(pump(&mut port, t), [Event::TvOn]);
            assert_eq!(lock(&kernel).sent.len(), 1);
        }
    }

    /// An adapter that stays busy is given up after some tries.
    #[test]
    fn a_claim_that_can_t_be_made_anew_is_given_up() {
        let (adapter, kernel) = FakeAdapter::new(0x1000);
        let mut t = Duration::from_secs(1);
        let mut port = CecPort::with_device(
            CecConfig::default(),
            Path::new("/dev/cec0"),
            Box::new(adapter),
            t,
        );
        pump(&mut port, t);
        lock(&kernel).busy = u32::MAX;
        let mut events = VecDeque::new();
        port.woke(t, &mut events);
        let mut tries = 1;
        while let Some(at) = port.deadline() {
            t = at;
            port.on_timer(t, &mut events);
            tries += 1;
        }
        assert_eq!(tries, 10);
        assert_eq!(u32::MAX - lock(&kernel).busy, 10);
    }

    #[test]
    fn a_new_claim_while_configured_is_refused_as_the_kernel_does() {
        let (adapter, kernel) = FakeAdapter::new(0x1000);
        let mut las = CecLogAddrs::zeroed();
        las.num_log_addrs = 1;
        las.log_addr_type[0] = 1;
        adapter.set_log_addrs(&mut las.clone()).unwrap();
        assert_eq!(lock(&kernel).logical_address(), Some(1));
        let busy = adapter.set_log_addrs(&mut las.clone()).unwrap_err();
        assert_eq!(busy.raw_os_error(), Some(libc::EBUSY));
        // clearing is taken, and a claim after it
        adapter.set_log_addrs(&mut CecLogAddrs::zeroed()).unwrap();
        assert_eq!(lock(&kernel).logical_address(), None);
        adapter.set_log_addrs(&mut las).unwrap();
        assert_eq!(lock(&kernel).logical_address(), Some(1));
    }
}
