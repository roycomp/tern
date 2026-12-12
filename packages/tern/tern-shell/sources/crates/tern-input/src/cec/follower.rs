// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Tern answers on the CEC bus and what it tells the main loop: a pure state machine
//! that takes received messages (and the time) and returns the frames to send and the
//! events to report. No device; `adapter` feeds it.
//!
//! The policy is ADR-0007's: the box follows the TV. It never sends Image View On or Text
//! View On and never announces itself unasked: Active Source goes out only as the answer to
//! the TV selecting the box (Set Stream Path to its address) or to Request Active Source
//! while the box is the TV's source. It learns that it is the source from Set Stream Path,
//! Routing Change or Routing Information to its address, or from the first remote key that
//! isn't a power key, and sends nothing then.
//!
//! The kernel's CEC core answers Get CEC Version, Give Physical Address, Give OSD Name, Give
//! Device Vendor ID, Give Features and Abort itself in the follower mode Tern uses
//! (`Documentation/userspace-api/media/cec/cec-ioc-g-mode.rst`, `cec_receive_notify` in
//! `drivers/media/cec/core/cec-adap.c`); everything else directed to the box comes here, and
//! with a follower present the core sends no Feature Abort itself, so this module answers
//! what a recording or playback device must and sends Feature Abort for the rest. It never
//! answers a broadcast with Feature Abort, never answers a Feature Abort, and never sends a
//! directed message to the unregistered address.

use std::time::Duration;

use tern_core::event::Event;
use tern_core::key::{Key, KeyState};

use super::keys::{self, KeyTracker};
use super::msg::{self, Frame};

/// Two Standby messages within this time count as one (TVs often send it both broadcast and
/// directed, or twice as they power down).
pub const STANDBY_REPEAT: Duration = Duration::from_secs(10);

/// What the TV's power is known to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TvPower {
    Unknown,
    On,
    Standby,
}

/// The frames to send and the events to report after one input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub frames: Vec<Frame>,
    pub events: Vec<Event>,
}

impl Output {
    fn extend_events(&mut self, events: Vec<Event>) {
        self.events.extend(events);
    }
}

/// A snapshot of the follower for logs and status screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FollowerState {
    pub physical_address: u16,
    pub logical_address: Option<u8>,
    pub active_source: bool,
    pub tv: TvPower,
}

#[derive(Clone, Debug)]
pub struct Follower {
    la: Option<u8>,
    pa: u16,
    active: bool,
    tv: TvPower,
    last_standby: Option<Duration>,
    keys: KeyTracker,
    deck: u8,
    deck_subscriber: Option<u8>,
}

impl Default for Follower {
    fn default() -> Self {
        Follower::new()
    }
}

impl Follower {
    pub fn new() -> Follower {
        Follower {
            la: None,
            pa: msg::PHYS_ADDR_INVALID,
            active: false,
            tv: TvPower::Unknown,
            last_standby: None,
            keys: KeyTracker::default(),
            deck: msg::DECK_INFO_STOP,
            deck_subscriber: None,
        }
    }

    pub fn state(&self) -> FollowerState {
        FollowerState {
            physical_address: self.pa,
            logical_address: self.la,
            active_source: self.active,
            tv: self.tv,
        }
    }

    /// The adapter's addresses changed (a state change event: hot plug, a new EDID, a claim
    /// finished or lost). The logical address is the lowest one claimed, as tern-cec-wake
    /// reads it; the unregistered address (15) is none.
    pub fn set_addresses(&mut self, pa: u16, la_mask: u16) -> Output {
        let la = (0..15u8).find(|la| la_mask & (1 << la) != 0);
        let mut out = Output::default();
        if pa != self.pa || la != self.la {
            // whatever the TV had selected, it was the old address
            self.lose(&mut out);
            self.deck_subscriber = None;
        }
        self.pa = pa;
        self.la = la;
        out
    }

    /// The deck state for Give Deck Status, from the player; reported to a TV that asked to
    /// hear of changes.
    pub fn set_deck(&mut self, info: u8) -> Output {
        let mut out = Output::default();
        if info != self.deck {
            self.deck = info;
            if let (Some(la), Some(to)) = (self.la, self.deck_subscriber) {
                out.frames.push(msg::deck_status(la, to, info));
            }
        }
        out
    }

    /// When the held remote key times out, if one is held.
    pub fn deadline(&self) -> Option<Duration> {
        self.keys.deadline()
    }

    /// Releases a remote key whose repeats stopped.
    pub fn expire(&mut self, now: Duration) -> Output {
        Output {
            frames: Vec::new(),
            events: self.keys.expire(now),
        }
    }

    /// One received message.
    pub fn receive(&mut self, frame: &Frame, now: Duration) -> Output {
        let mut out = self.expire(now);
        let Some(op) = frame.opcode() else {
            return out; // a poll; the hardware acknowledges it
        };
        let from = frame.initiator();
        let to = frame.destination();
        let bcast = frame.is_broadcast();
        if !bcast && Some(to) != self.la {
            return out; // not for us (the kernel shouldn't pass it on)
        }
        let from_tv = from == msg::LA_TV;
        let ops = frame.operands();

        match op {
            msg::USER_CONTROL_PRESSED if !bcast => {
                if let Some(&cmd) = ops.first() {
                    self.remote_key(cmd, now, &mut out);
                }
            }
            msg::USER_CONTROL_RELEASED if !bcast => {
                let released = self.keys.release();
                out.extend_events(released);
            }
            msg::STANDBY => self.standby(from_tv || bcast, now, &mut out),
            msg::ACTIVE_SOURCE if bcast => {
                if let Some(pa) = msg::phys_addr(ops)
                    && pa != self.pa
                {
                    self.lose(&mut out);
                }
            }
            msg::SET_STREAM_PATH if bcast => {
                if let Some(pa) = msg::phys_addr(ops) {
                    if self.is_ours(pa) {
                        if from_tv {
                            self.tv_on(&mut out);
                        }
                        if let Some(la) = self.la {
                            out.frames.push(msg::active_source(la, self.pa));
                        }
                        self.select(&mut out);
                    } else if !msg::is_ancestor(pa, self.pa) {
                        self.lose(&mut out);
                    }
                }
            }
            msg::ROUTING_CHANGE if bcast => {
                if let Some(new) = ops.get(2..).and_then(msg::phys_addr) {
                    self.route(new, from_tv, &mut out);
                }
            }
            msg::ROUTING_INFORMATION if bcast => {
                if let Some(pa) = msg::phys_addr(ops) {
                    self.route(pa, from_tv, &mut out);
                }
            }
            msg::REQUEST_ACTIVE_SOURCE if bcast => {
                if from_tv {
                    self.tv_on(&mut out);
                }
                // an AV receiver asks as the TV goes off: answer others only while the TV
                // isn't known to be in standby
                if self.active
                    && (from_tv || self.tv != TvPower::Standby)
                    && let Some(la) = self.la
                {
                    out.frames.push(msg::active_source(la, self.pa));
                }
            }
            msg::REPORT_POWER_STATUS => {
                if from_tv && let Some(&status) = ops.first() {
                    match status {
                        msg::POWER_STATUS_ON | msg::POWER_STATUS_TO_ON => self.tv_on(&mut out),
                        msg::POWER_STATUS_STANDBY | msg::POWER_STATUS_TO_STANDBY => {
                            self.standby(true, now, &mut out)
                        }
                        _ => {}
                    }
                }
            }
            msg::GIVE_DEVICE_POWER_STATUS if !bcast => {
                // awake to answer is on; the box suspends rather than idling in standby
                self.reply(from, &mut out, |la| {
                    msg::report_power_status(la, from, msg::POWER_STATUS_ON)
                });
            }
            msg::MENU_REQUEST if !bcast && !ops.is_empty() => {
                // always activated: some TVs forward keys only to a device whose menu is
                self.reply(from, &mut out, |la| {
                    msg::menu_status(la, from, msg::MENU_STATE_ACTIVATED)
                });
            }
            msg::GIVE_DECK_STATUS if !bcast => match ops.first().copied() {
                Some(msg::STATUS_REQ_ONCE) => {
                    let deck = self.deck;
                    self.reply(from, &mut out, |la| msg::deck_status(la, from, deck));
                }
                Some(msg::STATUS_REQ_ON) => {
                    let deck = self.deck;
                    self.reply(from, &mut out, |la| msg::deck_status(la, from, deck));
                    if from != msg::UNREGISTERED {
                        self.deck_subscriber = Some(from);
                    }
                }
                Some(msg::STATUS_REQ_OFF) => self.deck_subscriber = None,
                Some(_) => self.abort(frame, msg::ABORT_INVALID_OP, &mut out),
                None => {}
            },
            msg::PLAY if !bcast => {
                if let Some(mode) = ops.first().copied() {
                    match play_mode_key(mode) {
                        Some(key) => self.deck_key(key, from_tv, &mut out),
                        None => self.abort(frame, msg::ABORT_INVALID_OP, &mut out),
                    }
                }
            }
            msg::DECK_CONTROL if !bcast => match ops.first().copied() {
                Some(msg::DECK_CTL_SKIP_FWD) => self.deck_key(Key::SkipForward, from_tv, &mut out),
                Some(msg::DECK_CTL_SKIP_REV) => self.deck_key(Key::SkipBackward, from_tv, &mut out),
                Some(msg::DECK_CTL_STOP) => self.deck_key(Key::Stop, from_tv, &mut out),
                Some(msg::DECK_CTL_EJECT) => self.abort(frame, msg::ABORT_REFUSED, &mut out),
                Some(_) => self.abort(frame, msg::ABORT_INVALID_OP, &mut out),
                None => {}
            },
            // never answered
            msg::FEATURE_ABORT => {}
            // the kernel answers these itself
            msg::GET_CEC_VERSION
            | msg::GIVE_PHYSICAL_ADDR
            | msg::GIVE_OSD_NAME
            | msg::GIVE_DEVICE_VENDOR_ID
            | msg::GIVE_FEATURES
            | msg::ABORT => {}
            // reports and replies: nothing to answer
            msg::REPORT_PHYSICAL_ADDR
            | msg::DEVICE_VENDOR_ID
            | msg::SET_MENU_LANGUAGE
            | msg::REPORT_FEATURES
            | msg::INACTIVE_SOURCE
            | msg::CEC_VERSION
            | msg::SET_OSD_NAME
            | msg::MENU_STATUS
            | msg::DECK_STATUS
            | msg::REPORT_AUDIO_STATUS
            | msg::SYSTEM_AUDIO_MODE_STATUS
            | msg::SET_SYSTEM_AUDIO_MODE
            | msg::REPORT_SHORT_AUDIO_DESCRIPTOR
            | msg::REPORT_ARC_INITIATED
            | msg::REPORT_ARC_TERMINATED
            | msg::REPORT_CURRENT_LATENCY
            | msg::REQUEST_CURRENT_LATENCY
            | msg::TIMER_STATUS
            | msg::TIMER_CLEARED_STATUS
            | msg::RECORD_STATUS
            | msg::TUNER_DEVICE_STATUS
            | msg::CDC_MESSAGE => {}
            // anything else directed to the box (vendor commands included) is not supported
            _ => {
                if !bcast {
                    self.abort(frame, msg::ABORT_UNRECOGNIZED_OP, &mut out);
                }
            }
        }
        out
    }

    fn is_ours(&self, pa: u16) -> bool {
        self.pa != msg::PHYS_ADDR_INVALID && pa == self.pa
    }

    fn remote_key(&mut self, cmd: u8, now: Duration, out: &mut Output) {
        match keys::ui_command_key(cmd) {
            Some(key) => {
                // the TV sends keys only to its source: the first one marks the box as it
                // (ADR-0007), sending nothing; a power key doesn't count
                if !key.is_power() {
                    self.select(out);
                }
                let events = self.keys.press(cmd, key, now);
                out.extend_events(events);
            }
            None => {
                let released = self.keys.release();
                out.extend_events(released);
            }
        }
    }

    /// Play and Deck Control are one-shot: a press and its release.
    fn deck_key(&mut self, key: Key, from_tv: bool, out: &mut Output) {
        if from_tv {
            self.select(out);
        }
        let released = self.keys.release();
        out.extend_events(released);
        out.events.push(Event::key(key, KeyState::Pressed));
        out.events.push(Event::key(key, KeyState::Released));
    }

    fn route(&mut self, new: u16, from_tv: bool, out: &mut Output) {
        if self.is_ours(new) {
            if from_tv {
                self.tv_on(out);
            }
            self.select(out);
        } else if !msg::is_ancestor(new, self.pa) {
            // a switch above the box would follow with Routing Information: wait for it
            self.lose(out);
        }
    }

    fn standby(&mut self, tv_too: bool, now: Duration, out: &mut Output) {
        let released = self.keys.release();
        out.extend_events(released);
        self.lose(out);
        let repeat = self.tv == TvPower::Standby
            && self
                .last_standby
                .is_some_and(|t| now.saturating_sub(t) < STANDBY_REPEAT);
        if tv_too {
            self.tv = TvPower::Standby;
        }
        if !repeat {
            self.last_standby = Some(now);
            out.events.push(Event::TvStandby);
        }
    }

    fn tv_on(&mut self, out: &mut Output) {
        if self.tv != TvPower::On {
            self.tv = TvPower::On;
            out.events.push(Event::TvOn);
        }
    }

    fn select(&mut self, out: &mut Output) {
        if !self.active {
            self.active = true;
            out.events.push(Event::SourceSelected);
        }
    }

    fn lose(&mut self, out: &mut Output) {
        if self.active {
            self.active = false;
            out.events.push(Event::SourceLost);
        }
    }

    /// A directed reply, if the box has an address and the asker isn't unregistered.
    fn reply(&self, to: u8, out: &mut Output, build: impl FnOnce(u8) -> Frame) {
        if let Some(la) = self.la
            && to != msg::UNREGISTERED
        {
            out.frames.push(build(la));
        }
    }

    fn abort(&self, frame: &Frame, reason: u8, out: &mut Output) {
        let (from, op) = (frame.initiator(), frame.opcode());
        if frame.is_broadcast() || op == Some(msg::FEATURE_ABORT) {
            return;
        }
        if let Some(op) = op {
            self.reply(from, out, |la| msg::feature_abort(la, from, op, reason));
        }
    }
}

fn play_mode_key(mode: u8) -> Option<Key> {
    match mode {
        msg::PLAY_MODE_FWD => Some(Key::Play),
        msg::PLAY_MODE_STILL => Some(Key::Pause),
        // fast forward, minimum to maximum speed
        0x05..=0x07 => Some(Key::FastForward),
        // fast reverse
        0x09..=0x0b => Some(Key::Rewind),
        _ => None,
    }
}

/// The deck state Tern reports for a player state.
pub fn deck_info(state: &tern_core::status::PlayerState) -> u8 {
    use tern_core::status::PlayerState;
    match state {
        PlayerState::Playing => msg::DECK_INFO_PLAY,
        PlayerState::Paused => msg::DECK_INFO_STILL,
        PlayerState::Opening => msg::DECK_INFO_OTHER,
        PlayerState::Idle | PlayerState::Ended | PlayerState::Failed(_) => msg::DECK_INFO_STOP,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REC1: u8 = 1;
    /// The box at 1.0.0.0 (the TV's first input), as Recording 1.
    const PA: u16 = 0x1000;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn configured() -> Follower {
        let mut f = Follower::new();
        let out = f.set_addresses(PA, 1 << REC1);
        assert_eq!(out, Output::default());
        f
    }

    fn rx(f: &mut Follower, bytes: &[u8], now: Duration) -> Output {
        f.receive(&Frame::from_bytes(bytes).expect("frame"), now)
    }

    fn frames(out: &Output) -> Vec<Vec<u8>> {
        out.frames.iter().map(|f| f.as_bytes().to_vec()).collect()
    }

    fn key(k: Key, s: KeyState) -> Event {
        Event::key(k, s)
    }

    #[test]
    fn addresses_from_state_changes() {
        let mut f = Follower::new();
        assert_eq!(f.state().logical_address, None);
        f.set_addresses(0x1000, 0b10); // Recording 1
        assert_eq!(f.state().logical_address, Some(1));
        f.set_addresses(0x1000, 0b10_0000_0100); // Recording 2 and 3: the lowest
        assert_eq!(f.state().logical_address, Some(2));
        f.set_addresses(0x1000, 1 << 15); // unregistered only
        assert_eq!(f.state().logical_address, None);
        f.set_addresses(0xffff, 0); // unplugged
        assert_eq!(f.state().physical_address, 0xffff);
        assert_eq!(f.state().logical_address, None);
    }

    #[test]
    fn remote_keys_from_recorded_messages() {
        let mut f = configured();
        // TV presses Down, holds it (a repeat 450 ms later), releases
        let out = rx(&mut f, &[0x01, 0x44, 0x02], ms(0));
        assert_eq!(
            out.events,
            vec![Event::SourceSelected, key(Key::Down, KeyState::Pressed)]
        );
        assert!(out.frames.is_empty());
        let out = rx(&mut f, &[0x01, 0x44, 0x02], ms(450));
        assert_eq!(out.events, vec![key(Key::Down, KeyState::Repeated)]);
        let out = rx(&mut f, &[0x01, 0x45], ms(500));
        assert_eq!(out.events, vec![key(Key::Down, KeyState::Released)]);
        assert!(out.frames.is_empty());
        // OK with no release from the TV: the release is made up after the timeout
        let out = rx(&mut f, &[0x01, 0x44, 0x00], ms(2000));
        assert_eq!(out.events, vec![key(Key::Select, KeyState::Pressed)]);
        assert_eq!(f.deadline(), Some(ms(2550)));
        assert_eq!(
            f.expire(ms(2550)).events,
            vec![key(Key::Select, KeyState::Released)]
        );
        // a key Tern doesn't use (volume up) answers nothing and reports nothing
        let out = rx(&mut f, &[0x01, 0x44, 0x41], ms(3000));
        assert_eq!(out, Output::default());
    }

    #[test]
    fn a_power_key_does_not_select_the_box() {
        let mut f = configured();
        let out = rx(&mut f, &[0x01, 0x44, 0x40], ms(0));
        assert_eq!(out.events, vec![key(Key::Power, KeyState::Pressed)]);
        assert!(!f.state().active_source);
    }

    #[test]
    fn standby_flow() {
        let mut f = configured();
        rx(&mut f, &[0x01, 0x44, 0x00], ms(0)); // the TV's first key: the box is its source
        assert!(f.state().active_source);
        // the TV goes off: Standby broadcast, then the same directed
        let out = rx(&mut f, &[0x0f, 0x36], ms(1000));
        assert_eq!(
            out.events,
            vec![
                key(Key::Select, KeyState::Released),
                Event::SourceLost,
                Event::TvStandby
            ]
        );
        assert!(out.frames.is_empty());
        let out = rx(&mut f, &[0x01, 0x36], ms(1200));
        assert!(out.events.is_empty(), "a repeated Standby counts once");
        assert_eq!(f.state().tv, TvPower::Standby);
        // an AV receiver's Request Active Source as the TV goes off: no answer, TV still off
        let out = rx(&mut f, &[0x5f, 0x85], ms(1500));
        assert_eq!(out, Output::default());
        // a later Standby (the TV on and off again unnoticed) counts again
        let out = rx(&mut f, &[0x0f, 0x36], ms(20_000));
        assert_eq!(out.events, vec![Event::TvStandby]);
    }

    #[test]
    fn the_tv_coming_back_on() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x36], ms(0));
        // the TV reports its power as turning on (to whoever asked)
        let out = rx(&mut f, &[0x01, 0x90, 0x02], ms(100));
        assert_eq!(out.events, vec![Event::TvOn]);
        assert!(out.frames.is_empty());
        // its own Request Active Source: on, but the box isn't the source, so no answer
        rx(&mut f, &[0x0f, 0x36], ms(200));
        let out = rx(&mut f, &[0x0f, 0x85], ms(30_000));
        assert_eq!(out.events, vec![Event::TvOn]);
        assert!(out.frames.is_empty());
        // reporting standby to a query counts as the TV's standby
        let out = rx(&mut f, &[0x01, 0x90, 0x01], ms(31_000));
        assert_eq!(out.events, vec![Event::TvStandby]);
    }

    #[test]
    fn set_stream_path_to_the_box() {
        let mut f = configured();
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        assert_eq!(frames(&out), vec![vec![0x1f, 0x82, 0x10, 0x00]]);
        assert_eq!(out.events, vec![Event::TvOn, Event::SourceSelected]);
        // asked again (the TV checks): answers again, no new event
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(10));
        assert_eq!(frames(&out), vec![vec![0x1f, 0x82, 0x10, 0x00]]);
        assert!(out.events.is_empty());
        // the TV now answers Request Active Source from anyone with the box's address
        let out = rx(&mut f, &[0x5f, 0x85], ms(20));
        assert_eq!(frames(&out), vec![vec![0x1f, 0x82, 0x10, 0x00]]);
        // another input selected
        let out = rx(&mut f, &[0x0f, 0x86, 0x20, 0x00], ms(30));
        assert!(out.frames.is_empty());
        assert_eq!(out.events, vec![Event::SourceLost]);
        let out = rx(&mut f, &[0x5f, 0x85], ms(40));
        assert!(out.frames.is_empty(), "not the source: no answer");
    }

    #[test]
    fn routing_change_selects_without_a_message() {
        let mut f = configured();
        // TV switches from its tuner to the box's input
        let out = rx(&mut f, &[0x0f, 0x80, 0x00, 0x00, 0x10, 0x00], ms(0));
        assert!(out.frames.is_empty());
        assert_eq!(out.events, vec![Event::TvOn, Event::SourceSelected]);
        // to another input
        let out = rx(&mut f, &[0x0f, 0x80, 0x10, 0x00, 0x30, 0x00], ms(10));
        assert_eq!(out.events, vec![Event::SourceLost]);
    }

    #[test]
    fn behind_a_switch() {
        let mut f = Follower::new();
        f.set_addresses(0x1200, 1 << REC1); // on input 2 of a receiver at 1.0.0.0
        // the TV routes to the receiver: wait for it to say which of its inputs
        let out = rx(&mut f, &[0x0f, 0x80, 0x00, 0x00, 0x10, 0x00], ms(0));
        assert!(out.events.is_empty());
        let out = rx(&mut f, &[0x5f, 0x81, 0x12, 0x00], ms(10));
        assert_eq!(out.events, vec![Event::SourceSelected]);
        let out = rx(&mut f, &[0x5f, 0x81, 0x11, 0x00], ms(20));
        assert_eq!(out.events, vec![Event::SourceLost]);
    }

    #[test]
    fn another_source_takes_over() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        let out = rx(&mut f, &[0x4f, 0x82, 0x20, 0x00], ms(10));
        assert_eq!(out.events, vec![Event::SourceLost]);
        assert!(out.frames.is_empty());
    }

    #[test]
    fn answers_a_recording_device_owes() {
        let mut f = configured();
        let ask = |f: &mut Follower, b: &[u8]| frames(&rx(f, b, ms(0)));
        assert_eq!(ask(&mut f, &[0x01, 0x8f]), vec![vec![0x10, 0x90, 0x00]]);
        assert_eq!(
            ask(&mut f, &[0x01, 0x8d, 0x02]),
            vec![vec![0x10, 0x8e, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x8d, 0x01]),
            vec![vec![0x10, 0x8e, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x1a, 0x03]),
            vec![vec![0x10, 0x1b, 0x1a]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x1a, 0x09]),
            vec![vec![0x10, 0x00, 0x1a, 0x03]]
        );
        // from an AV receiver too
        assert_eq!(ask(&mut f, &[0x51, 0x8f]), vec![vec![0x15, 0x90, 0x00]]);
    }

    #[test]
    fn deck_status_reports_changes_when_asked() {
        let mut f = configured();
        let out = rx(&mut f, &[0x01, 0x1a, 0x01], ms(0));
        assert_eq!(frames(&out), vec![vec![0x10, 0x1b, 0x1a]]);
        assert_eq!(
            frames(&f.set_deck(msg::DECK_INFO_PLAY)),
            vec![vec![0x10, 0x1b, 0x11]]
        );
        assert!(
            f.set_deck(msg::DECK_INFO_PLAY).frames.is_empty(),
            "no change, no report"
        );
        rx(&mut f, &[0x01, 0x1a, 0x02], ms(10));
        assert!(
            f.set_deck(msg::DECK_INFO_STILL).frames.is_empty(),
            "reports turned off"
        );
    }

    #[test]
    fn feature_abort_for_what_the_box_does_not_do() {
        let mut f = configured();
        let ask = |f: &mut Follower, b: &[u8]| frames(&rx(f, b, ms(0)));
        // vendor command, vendor remote button, Record On, Image View On, Get Menu Language,
        // Give Audio Status
        assert_eq!(
            ask(&mut f, &[0x01, 0x89, 0x01, 0x02]),
            vec![vec![0x10, 0x00, 0x89, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0xa0, 0x00, 0x00, 0xf0, 0x01]),
            vec![vec![0x10, 0x00, 0xa0, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x8a, 0x91]),
            vec![vec![0x10, 0x00, 0x8a, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x09, 0x01]),
            vec![vec![0x10, 0x00, 0x09, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x04]),
            vec![vec![0x10, 0x00, 0x04, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x91]),
            vec![vec![0x10, 0x00, 0x91, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x01, 0x71]),
            vec![vec![0x10, 0x00, 0x71, 0x00]]
        );
        // an unknown opcode
        assert_eq!(
            ask(&mut f, &[0x01, 0xe7]),
            vec![vec![0x10, 0x00, 0xe7, 0x00]]
        );
        // Deck Control eject: refused
        assert_eq!(
            ask(&mut f, &[0x01, 0x42, 0x04]),
            vec![vec![0x10, 0x00, 0x42, 0x04]]
        );
    }

    #[test]
    fn never_answers_what_must_not_be_answered() {
        let mut f = configured();
        let ask = |f: &mut Follower, b: &[u8]| frames(&rx(f, b, ms(0)));
        // a Feature Abort, a broadcast of an unknown or vendor opcode, a directed message from
        // the unregistered address, a reply nobody asked for
        assert!(ask(&mut f, &[0x01, 0x00, 0x8f, 0x00]).is_empty());
        assert!(ask(&mut f, &[0x0f, 0xa0, 0x00, 0x00, 0xf0]).is_empty());
        assert!(ask(&mut f, &[0x0f, 0xe7]).is_empty());
        assert!(ask(&mut f, &[0xf1, 0x8f]).is_empty());
        assert!(ask(&mut f, &[0xf1, 0x89]).is_empty());
        assert!(ask(&mut f, &[0x01, 0x9e, 0x05]).is_empty());
        assert!(ask(&mut f, &[0x01, 0x47, b'T', b'V']).is_empty());
        // what the kernel answers
        for op in [0x9f, 0x83, 0x46, 0x8c, 0xa5, 0xff] {
            assert!(ask(&mut f, &[0x01, op]).is_empty(), "0x{op:02x}");
        }
        // a message for another device
        assert!(ask(&mut f, &[0x04, 0x8f]).is_empty());
    }

    #[test]
    fn nothing_is_sent_without_an_address() {
        let mut f = Follower::new();
        f.set_addresses(0x1000, 0);
        assert!(frames(&rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0))).is_empty());
        assert!(frames(&rx(&mut f, &[0x01, 0x8f], ms(0))).is_empty());
    }

    #[test]
    fn deck_commands_are_keys() {
        let mut f = configured();
        let out = rx(&mut f, &[0x01, 0x41, 0x24], ms(0));
        assert_eq!(
            out.events,
            vec![
                Event::SourceSelected,
                key(Key::Play, KeyState::Pressed),
                key(Key::Play, KeyState::Released)
            ]
        );
        let out = rx(&mut f, &[0x01, 0x41, 0x25], ms(10));
        assert_eq!(
            out.events,
            vec![
                key(Key::Pause, KeyState::Pressed),
                key(Key::Pause, KeyState::Released)
            ]
        );
        let out = rx(&mut f, &[0x01, 0x42, 0x03], ms(20));
        assert_eq!(
            out.events,
            vec![
                key(Key::Stop, KeyState::Pressed),
                key(Key::Stop, KeyState::Released)
            ]
        );
        let out = rx(&mut f, &[0x01, 0x41, 0x15], ms(30)); // slow forward: not supported
        assert_eq!(frames(&out), vec![vec![0x10, 0x00, 0x41, 0x03]]);
    }

    #[test]
    fn a_new_address_drops_the_source() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        let out = f.set_addresses(0xffff, 0); // unplugged
        assert_eq!(out.events, vec![Event::SourceLost]);
        let out = f.set_addresses(0x2000, 1 << REC1); // replugged into input 2
        assert!(out.events.is_empty());
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(10));
        assert!(out.frames.is_empty(), "the old address is not ours");
    }

    /// Across every message the tests above use, the box never wakes the TV or takes its
    /// input: no Image View On, no Text View On, and Active Source only as an answer.
    #[test]
    fn never_wakes_the_tv() {
        let inputs: &[&[u8]] = &[
            &[0x0f, 0x36],
            &[0x01, 0x36],
            &[0x01, 0x44, 0x00],
            &[0x01, 0x44, 0x40],
            &[0x01, 0x44, 0x6d],
            &[0x01, 0x45],
            &[0x0f, 0x80, 0x00, 0x00, 0x10, 0x00],
            &[0x5f, 0x81, 0x10, 0x00],
            &[0x01, 0x90, 0x00],
            &[0x01, 0x8f],
            &[0x01, 0x8d, 0x00],
            &[0x0f, 0x87, 0x00, 0x00, 0xf0],
            &[0x0f, 0x84, 0x00, 0x00, 0x00],
            &[0x01, 0x04],
            &[0x01, 0x0d],
        ];
        let mut f = configured();
        for (i, bytes) in inputs.iter().enumerate() {
            let out = rx(&mut f, bytes, ms(i as u64 * 100));
            for frame in &out.frames {
                let op = frame.opcode();
                assert_ne!(op, Some(msg::IMAGE_VIEW_ON));
                assert_ne!(op, Some(msg::TEXT_VIEW_ON));
                assert_ne!(op, Some(msg::ACTIVE_SOURCE), "after {}", msg::hex(bytes));
            }
        }
    }

    #[test]
    fn deck_info_from_the_player() {
        use tern_core::status::PlayerState;
        assert_eq!(deck_info(&PlayerState::Playing), 0x11);
        assert_eq!(deck_info(&PlayerState::Paused), 0x14);
        assert_eq!(deck_info(&PlayerState::Idle), 0x1a);
        assert_eq!(deck_info(&PlayerState::Failed("x".into())), 0x1a);
    }
}
