// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Tern answers on the CEC bus and what it tells the main loop: a pure state machine
//! that takes received messages (and the time) and returns the frames to send and the
//! events to report. No device; `adapter` feeds it.
//!
//! The policy: the box follows the TV. It never sends Image View On or Text
//! View On and never announces itself unasked: Active Source goes out only as the answer to
//! the TV selecting the box (Set Stream Path to its address) or to Request Active Source
//! while the box is the TV's source. It learns that it is the source from Set Stream Path,
//! Routing Change or Routing Information to its address, or from the first remote key that
//! isn't a power key, and sends nothing then.
//!
//! It reports the source lost (`Event::SourceLost`, on which the core may stop a film) only
//! once it has been the source, and only for a message that puts the TV's picture elsewhere
//! ([`Follower::receive`]'s rules): the TV's own route away from the box (its Set Stream Path
//! or Routing Change), a switch the box is behind routing to another of its inputs, another
//! device's Active Source (the TV switches to it), the TV's own Active Source (0.0.0.0: its
//! tuner or its apps), and the TV's standby. A route to the TV itself or to a switch above the
//! box, a switch on another input of the TV, an Active Source the box can't place, its own
//! messages heard back, and its physical address going or changing (a hot-plug pulse, the EDID
//! read again at a mode change) never lose it. Back at the same address within
//! [`HOTPLUG_PULSE`], the box answers Request Active Source as before if it did before; back
//! later (a TV that drops hot-plug in standby), or at another address, only once selected again.
//!
//! The kernel's CEC core answers Get CEC Version, Give Physical Address, Give OSD Name, Give
//! Device Vendor ID, Give Features and Abort itself in the follower mode Tern uses
//! (`Documentation/userspace-api/media/cec/cec-ioc-g-mode.rst`, `cec_receive_notify` in
//! `drivers/media/cec/core/cec-adap.c`); everything else directed to the box comes here, and
//! with a follower present the core sends no Feature Abort itself, so this module answers
//! what a playback device must (power status, routing, standby, remote keys, menu status,
//! and the Deck Control feature: Give Deck Status, Deck Control, Play) and sends Feature
//! Abort for the rest. Nothing here depends on the device type: a recording device has the
//! playback functions too, and Tern does none of a recorder's own (One Touch Record,
//! timers, a tuner), so those get Feature Abort as anything else unsupported. It never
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

/// The longest the physical address may be gone (a hot-plug pulse: the EDID read again at a
/// mode change, a TV or a receiver re-negotiating) for the box, the TV's confirmed source
/// until then, to answer Request Active Source again as soon as it is back at the same
/// address. Above HDMI's shortest pulse (100 ms) and the 2 s libcec takes as a transient, with
/// room for a receiver; short enough that a TV off, or switched away by dropping hot-plug, and
/// on again later doesn't get its input claimed by the answer. Longer, the box answers once
/// selected again.
pub const HOTPLUG_PULSE: Duration = Duration::from_secs(5);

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
    /// The physical address the box became the TV's source at, while it is. Kept while the
    /// address is gone (a hot-plug pulse, the EDID read again: the kernel gives it back as it
    /// was), dropped without a word when the box comes back at another one.
    source_at: Option<u16>,
    /// The source, selected at the physical address the box has: only then does it answer
    /// Request Active Source. False while the address is gone (no logical address to answer
    /// with); back at the same address within [`HOTPLUG_PULSE`] of `gone_at`, it is as it
    /// was; back later (a TV that drops hot-plug in standby and sent no Standby), it waits to
    /// be selected again rather than claim the TV's input as the TV comes on; a loss is still
    /// heard meanwhile.
    confirmed: bool,
    /// While the address is gone: when the box was last the confirmed source (as the address
    /// went, or selected since by the TV at `source_at`); none if it wasn't.
    gone_at: Option<Duration>,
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
            source_at: None,
            confirmed: false,
            gone_at: None,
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
            active_source: self.active(),
            tv: self.tv,
        }
    }

    /// The adapter's addresses changed (a state change event: hot plug, a new EDID, a claim
    /// finished or lost). The logical address is the lowest one claimed, as tern-cec-wake
    /// reads it; the unregistered address (15) is none.
    ///
    /// Nothing is reported: no message said the TV chose another source. The box stays the
    /// TV's source while its physical address is gone and when it comes back the same (the
    /// kernel drops it at every hot-plug pulse, which a TV or a receiver may give at a mode
    /// change); it answers Request Active Source again at once if it did before and the
    /// address was gone no longer than [`HOTPLUG_PULSE`], else only once selected again. Back
    /// at another address (moved to another input), it isn't the source there.
    pub fn set_addresses(&mut self, pa: u16, la_mask: u16, now: Duration) {
        let la = (0..15u8).find(|la| la_mask & (1 << la) != 0);
        if pa != self.pa || la != self.la {
            self.deck_subscriber = None;
        }
        if pa != self.pa {
            if pa == msg::PHYS_ADDR_INVALID {
                self.gone_at = self.confirmed.then_some(now);
            } else {
                // back the same after a pulse; else (back later, moved, or never confirmed)
                // not until selected again
                self.confirmed = self.pa == msg::PHYS_ADDR_INVALID
                    && self.source_at == Some(pa)
                    && self
                        .gone_at
                        .is_some_and(|t| now.saturating_sub(t) <= HOTPLUG_PULSE);
                self.gone_at = None;
            }
        }
        if pa == msg::PHYS_ADDR_INVALID {
            self.confirmed = false;
        } else if self.source_at.is_some_and(|at| at != pa) {
            self.source_at = None;
        }
        self.pa = pa;
        self.la = la;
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

    /// The box slept. What the TV did meanwhile isn't known: its power is asked anew
    /// ([`Follower::ask_tv_power`]), its next Standby is no repeat of one before the sleep (the
    /// clock stood still), and the box answers Request Active Source only once selected again,
    /// as after a long loss of its address. A key held then is let go.
    pub fn woke(&mut self) -> Output {
        self.tv = TvPower::Unknown;
        self.last_standby = None;
        self.confirmed = false;
        self.gone_at = None;
        Output {
            frames: Vec::new(),
            events: self.keys.release(),
        }
    }

    /// The question to the TV whether it is on; none while the box has no address to ask from.
    /// The answer (Report Power Status) is taken in [`Follower::receive`].
    pub fn ask_tv_power(&self) -> Option<Frame> {
        self.la
            .map(|la| msg::give_device_power_status(la, msg::LA_TV))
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
        if Some(from) == self.la {
            return out; // the box's own message heard back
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
                if let Some(pa) = msg::phys_addr(ops) {
                    self.active_source(pa, from_tv, &mut out);
                }
            }
            // the TV's alone (CEC's Routing Control): another device's, to the box or
            // elsewhere, selects nothing and isn't answered (its Active Source, if the TV
            // follows it, is what counts)
            msg::SET_STREAM_PATH if bcast && from_tv => {
                if let Some(pa) = msg::phys_addr(ops) {
                    if self.is_ours(pa) {
                        self.tv_on(&mut out);
                        if let Some(la) = self.la {
                            out.frames.push(msg::active_source(la, self.pa));
                        }
                        self.select(now, &mut out);
                    } else {
                        self.tv_route(pa, now, &mut out);
                    }
                }
            }
            msg::ROUTING_CHANGE if bcast => {
                if let Some(new) = ops.get(2..).and_then(msg::phys_addr) {
                    if from_tv {
                        self.tv_route(new, now, &mut out);
                    } else {
                        self.switch_route(new, false, now, &mut out);
                    }
                }
            }
            msg::ROUTING_INFORMATION if bcast => {
                if let Some(pa) = msg::phys_addr(ops) {
                    self.switch_route(pa, from_tv, now, &mut out);
                }
            }
            msg::REQUEST_ACTIVE_SOURCE if bcast => {
                if from_tv {
                    self.tv_on(&mut out);
                }
                // an AV receiver asks as the TV goes off: answer others only while the TV
                // isn't known to be in standby
                if self.confirmed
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
                        // an answer that says what is known already is no news (the box may
                        // ask more than once)
                        msg::POWER_STATUS_STANDBY | msg::POWER_STATUS_TO_STANDBY
                            if self.tv != TvPower::Standby =>
                        {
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
                        Some(key) => self.deck_key(key, from_tv, now, &mut out),
                        None => self.abort(frame, msg::ABORT_INVALID_OP, &mut out),
                    }
                }
            }
            msg::DECK_CONTROL if !bcast => match ops.first().copied() {
                Some(msg::DECK_CTL_SKIP_FWD) => {
                    self.deck_key(Key::SkipForward, from_tv, now, &mut out)
                }
                Some(msg::DECK_CTL_SKIP_REV) => {
                    self.deck_key(Key::SkipBackward, from_tv, now, &mut out)
                }
                Some(msg::DECK_CTL_STOP) => self.deck_key(Key::Stop, from_tv, now, &mut out),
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

    /// Where the box sits for the TV's routing: its physical address, or, while it has none,
    /// the one it is the TV's source at (which the kernel gives back unless the box moved).
    fn here(&self) -> Option<u16> {
        if self.pa != msg::PHYS_ADDR_INVALID {
            Some(self.pa)
        } else {
            self.source_at
        }
    }

    /// Whether the box is the TV's source, as far as it knows (`source_at` is always where
    /// the box is, or none: `set_addresses`).
    fn active(&self) -> bool {
        self.source_at.is_some()
    }

    /// Where a route to `to` leaves the box; none when the box has no place yet (no physical
    /// address, never the source) or `to` is no address.
    fn route_to(&self, to: u16) -> Option<Route> {
        let here = self.here()?;
        if to == msg::PHYS_ADDR_INVALID {
            return None;
        }
        Some(if to == here {
            Route::Box
        } else if msg::is_ancestor(to, here) {
            Route::Above
        } else {
            Route::Away
        })
    }

    fn remote_key(&mut self, cmd: u8, now: Duration, out: &mut Output) {
        match keys::ui_command_key(cmd) {
            Some(key) => {
                // the TV sends keys only to its source: the first one marks the box as it,
                // sending nothing; a power key doesn't count
                if !key.is_power() {
                    self.select(now, out);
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
    fn deck_key(&mut self, key: Key, from_tv: bool, now: Duration, out: &mut Output) {
        if from_tv {
            self.select(now, out);
        }
        let released = self.keys.release();
        out.extend_events(released);
        out.events.push(Event::key(key, KeyState::Pressed));
        out.events.push(Event::key(key, KeyState::Released));
    }

    /// The TV's own route (its Set Stream Path, its Routing Change): it shows `to` now.
    fn tv_route(&mut self, to: u16, now: Duration, out: &mut Output) {
        match self.route_to(to) {
            Some(Route::Box) => {
                self.tv_on(out);
                self.select(now, out);
            }
            Some(Route::Away) => self.lose(out),
            // a switch above the box says next which of its inputs it passes (Routing
            // Information); the TV itself: see `Route::Above`
            Some(Route::Above) | None => {}
        }
    }

    /// A switch's route (its Routing Information; its Routing Change, switched by hand):
    /// `to`'s switch passes `to` now. To the box, the box is the source; elsewhere, it isn't
    /// only when that switch is one the box is behind. A switch on another of the TV's inputs
    /// (an audio system announcing its route as it wakes) says nothing of what the TV shows,
    /// and one at the TV's own level (a device on the TV naming itself) neither.
    fn switch_route(&mut self, to: u16, from_tv: bool, now: Duration, out: &mut Output) {
        match self.route_to(to) {
            Some(Route::Box) => {
                if from_tv {
                    self.tv_on(out);
                }
                self.select(now, out);
            }
            Some(Route::Away) => {
                let behind = msg::parent(to)
                    .zip(self.here())
                    .is_some_and(|(switch, here)| switch != 0 && msg::is_ancestor(switch, here));
                if behind {
                    self.lose(out);
                }
            }
            Some(Route::Above) | None => {}
        }
    }

    /// A device's Active Source: the TV switches to the source at `pa` (CEC's One Touch
    /// Play). Not for the box's own address (its own Active Source), nor a switch above the
    /// box naming itself (a receiver as it wakes, which may still pass the box: it can't be
    /// told from the message), nor 0.0.0.0 from anyone but the TV (a device that doesn't know
    /// its address).
    fn active_source(&mut self, pa: u16, from_tv: bool, out: &mut Output) {
        match self.route_to(pa) {
            Some(Route::Away) => self.lose(out),
            // the TV's own: its tuner, its apps
            Some(Route::Above) if pa == 0 && from_tv => self.lose(out),
            Some(Route::Box | Route::Above) | None => {}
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

    fn select(&mut self, now: Duration, out: &mut Output) {
        let Some(here) = self.here() else {
            return;
        };
        if here == self.pa {
            self.confirmed = true;
        } else {
            // selected while the address is gone: confirmed once it's back the same soon
            self.gone_at = Some(now);
        }
        if self.source_at != Some(here) {
            self.source_at = Some(here);
            out.events.push(Event::SourceSelected);
        }
    }

    fn lose(&mut self, out: &mut Output) {
        self.confirmed = false;
        self.gone_at = None;
        if self.source_at.take().is_some() {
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

/// Where a route leaves the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// To the box.
    Box,
    /// To a switch above the box, which says next which of its inputs it passes, or to the
    /// TV itself (0.0.0.0, everyone's ancestor). The box stays as it was. For 0.0.0.0 that is
    /// the cautious reading: what TVs mean by a route to themselves (their own picture, or
    /// nothing yet) isn't known to Tern, so the TV's own picture counts only by its Active
    /// Source at 0.0.0.0.
    Above,
    /// Elsewhere: another input of the TV or of a switch above the box.
    Away,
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

    /// The box as Playback 1, the default type's first address.
    const PLAY1: u8 = 4;
    /// The box at 1.0.0.0 (the TV's first input).
    const PA: u16 = 0x1000;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn configured() -> Follower {
        let mut f = Follower::new();
        f.set_addresses(PA, 1 << PLAY1, ms(0));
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
        f.set_addresses(0x1000, 0x0010, ms(0)); // Playback 1
        assert_eq!(f.state().logical_address, Some(4));
        f.set_addresses(0x1000, 0x0900, ms(0)); // Playback 2 and 3: the lowest
        assert_eq!(f.state().logical_address, Some(8));
        f.set_addresses(0x1000, 0b10, ms(0)); // Recording 1 (TERN_CEC_DEVICE_TYPE=recording)
        assert_eq!(f.state().logical_address, Some(1));
        f.set_addresses(0x1000, 1 << 15, ms(0)); // unregistered only
        assert_eq!(f.state().logical_address, None);
        f.set_addresses(0xffff, 0, ms(0)); // unplugged
        assert_eq!(f.state().physical_address, 0xffff);
        assert_eq!(f.state().logical_address, None);
    }

    #[test]
    fn remote_keys_from_recorded_messages() {
        let mut f = configured();
        // TV presses Down, holds it (a repeat 450 ms later), releases
        let out = rx(&mut f, &[0x04, 0x44, 0x02], ms(0));
        assert_eq!(
            out.events,
            vec![Event::SourceSelected, key(Key::Down, KeyState::Pressed)]
        );
        assert!(out.frames.is_empty());
        let out = rx(&mut f, &[0x04, 0x44, 0x02], ms(450));
        assert_eq!(out.events, vec![key(Key::Down, KeyState::Repeated)]);
        let out = rx(&mut f, &[0x04, 0x45], ms(500));
        assert_eq!(out.events, vec![key(Key::Down, KeyState::Released)]);
        assert!(out.frames.is_empty());
        // OK with no release from the TV: the release is made up after the timeout
        let out = rx(&mut f, &[0x04, 0x44, 0x00], ms(2000));
        assert_eq!(out.events, vec![key(Key::Select, KeyState::Pressed)]);
        assert_eq!(f.deadline(), Some(ms(2550)));
        assert_eq!(
            f.expire(ms(2550)).events,
            vec![key(Key::Select, KeyState::Released)]
        );
        // a key Tern doesn't use (volume up) answers nothing and reports nothing
        let out = rx(&mut f, &[0x04, 0x44, 0x41], ms(3000));
        assert_eq!(out, Output::default());
    }

    #[test]
    fn a_power_key_does_not_select_the_box() {
        let mut f = configured();
        let out = rx(&mut f, &[0x04, 0x44, 0x40], ms(0));
        assert_eq!(out.events, vec![key(Key::Power, KeyState::Pressed)]);
        assert!(!f.state().active_source);
    }

    #[test]
    fn standby_flow() {
        let mut f = configured();
        rx(&mut f, &[0x04, 0x44, 0x00], ms(0)); // the TV's first key: the box is its source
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
        let out = rx(&mut f, &[0x04, 0x36], ms(1200));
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
        let out = rx(&mut f, &[0x04, 0x90, 0x02], ms(100));
        assert_eq!(out.events, vec![Event::TvOn]);
        assert!(out.frames.is_empty());
        // its own Request Active Source: on, but the box isn't the source, so no answer
        rx(&mut f, &[0x0f, 0x36], ms(200));
        let out = rx(&mut f, &[0x0f, 0x85], ms(30_000));
        assert_eq!(out.events, vec![Event::TvOn]);
        assert!(out.frames.is_empty());
        // reporting standby to a query counts as the TV's standby
        let out = rx(&mut f, &[0x04, 0x90, 0x01], ms(31_000));
        assert_eq!(out.events, vec![Event::TvStandby]);
    }

    #[test]
    fn set_stream_path_to_the_box() {
        let mut f = configured();
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        assert_eq!(out.events, vec![Event::TvOn, Event::SourceSelected]);
        // asked again (the TV checks): answers again, no new event
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(10));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        assert!(out.events.is_empty());
        // the TV now answers Request Active Source from anyone with the box's address
        let out = rx(&mut f, &[0x5f, 0x85], ms(20));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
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
        f.set_addresses(0x1200, 1 << PLAY1, ms(0)); // on input 2 of a receiver at 1.0.0.0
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
        // another player (Playback 2) on input 2
        let out = rx(&mut f, &[0x8f, 0x82, 0x20, 0x00], ms(10));
        assert_eq!(out.events, vec![Event::SourceLost]);
        assert!(out.frames.is_empty());
    }

    #[test]
    fn answers_a_playback_device_owes() {
        let mut f = configured();
        let ask = |f: &mut Follower, b: &[u8]| frames(&rx(f, b, ms(0)));
        assert_eq!(ask(&mut f, &[0x04, 0x8f]), vec![vec![0x40, 0x90, 0x00]]);
        assert_eq!(
            ask(&mut f, &[0x04, 0x8d, 0x02]),
            vec![vec![0x40, 0x8e, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x8d, 0x01]),
            vec![vec![0x40, 0x8e, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x1a, 0x03]),
            vec![vec![0x40, 0x1b, 0x1a]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x1a, 0x09]),
            vec![vec![0x40, 0x00, 0x1a, 0x03]]
        );
        // from an AV receiver too
        assert_eq!(ask(&mut f, &[0x54, 0x8f]), vec![vec![0x45, 0x90, 0x00]]);
    }

    #[test]
    fn deck_status_reports_changes_when_asked() {
        let mut f = configured();
        let out = rx(&mut f, &[0x04, 0x1a, 0x01], ms(0));
        assert_eq!(frames(&out), vec![vec![0x40, 0x1b, 0x1a]]);
        assert_eq!(
            frames(&f.set_deck(msg::DECK_INFO_PLAY)),
            vec![vec![0x40, 0x1b, 0x11]]
        );
        assert!(
            f.set_deck(msg::DECK_INFO_PLAY).frames.is_empty(),
            "no change, no report"
        );
        rx(&mut f, &[0x04, 0x1a, 0x02], ms(10));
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
            ask(&mut f, &[0x04, 0x89, 0x01, 0x02]),
            vec![vec![0x40, 0x00, 0x89, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0xa0, 0x00, 0x00, 0xf0, 0x01]),
            vec![vec![0x40, 0x00, 0xa0, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x8a, 0x91]),
            vec![vec![0x40, 0x00, 0x8a, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x09, 0x01]),
            vec![vec![0x40, 0x00, 0x09, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x04]),
            vec![vec![0x40, 0x00, 0x04, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x91]),
            vec![vec![0x40, 0x00, 0x91, 0x00]]
        );
        assert_eq!(
            ask(&mut f, &[0x04, 0x71]),
            vec![vec![0x40, 0x00, 0x71, 0x00]]
        );
        // an unknown opcode
        assert_eq!(
            ask(&mut f, &[0x04, 0xe7]),
            vec![vec![0x40, 0x00, 0xe7, 0x00]]
        );
        // Deck Control eject: refused
        assert_eq!(
            ask(&mut f, &[0x04, 0x42, 0x04]),
            vec![vec![0x40, 0x00, 0x42, 0x04]]
        );
    }

    #[test]
    fn never_answers_what_must_not_be_answered() {
        let mut f = configured();
        let ask = |f: &mut Follower, b: &[u8]| frames(&rx(f, b, ms(0)));
        // a Feature Abort, a broadcast of an unknown or vendor opcode, a directed message from
        // the unregistered address, a reply nobody asked for
        assert!(ask(&mut f, &[0x04, 0x00, 0x8f, 0x00]).is_empty());
        assert!(ask(&mut f, &[0x0f, 0xa0, 0x00, 0x00, 0xf0]).is_empty());
        assert!(ask(&mut f, &[0x0f, 0xe7]).is_empty());
        assert!(ask(&mut f, &[0xf4, 0x8f]).is_empty());
        assert!(ask(&mut f, &[0xf4, 0x89]).is_empty());
        assert!(ask(&mut f, &[0x04, 0x9e, 0x05]).is_empty());
        assert!(ask(&mut f, &[0x04, 0x47, b'T', b'V']).is_empty());
        // what the kernel answers
        for op in [0x9f, 0x83, 0x46, 0x8c, 0xa5, 0xff] {
            assert!(ask(&mut f, &[0x04, op]).is_empty(), "0x{op:02x}");
        }
        // a message for another device: Playback 2, or Recording 1 (the box's address
        // before Playback was the default)
        assert!(ask(&mut f, &[0x08, 0x8f]).is_empty());
        assert!(ask(&mut f, &[0x01, 0x8f]).is_empty());
    }

    #[test]
    fn nothing_is_sent_without_an_address() {
        let mut f = Follower::new();
        f.set_addresses(0x1000, 0, ms(0));
        assert!(frames(&rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0))).is_empty());
        assert!(frames(&rx(&mut f, &[0x04, 0x8f], ms(0))).is_empty());
    }

    #[test]
    fn deck_commands_are_keys() {
        let mut f = configured();
        let out = rx(&mut f, &[0x04, 0x41, 0x24], ms(0));
        assert_eq!(
            out.events,
            vec![
                Event::SourceSelected,
                key(Key::Play, KeyState::Pressed),
                key(Key::Play, KeyState::Released)
            ]
        );
        let out = rx(&mut f, &[0x04, 0x41, 0x25], ms(10));
        assert_eq!(
            out.events,
            vec![
                key(Key::Pause, KeyState::Pressed),
                key(Key::Pause, KeyState::Released)
            ]
        );
        let out = rx(&mut f, &[0x04, 0x42, 0x03], ms(20));
        assert_eq!(
            out.events,
            vec![
                key(Key::Stop, KeyState::Pressed),
                key(Key::Stop, KeyState::Released)
            ]
        );
        let out = rx(&mut f, &[0x04, 0x41, 0x15], ms(30)); // slow forward: not supported
        assert_eq!(frames(&out), vec![vec![0x40, 0x00, 0x41, 0x03]]);
        // skip forward and back, fast forward and reverse at the slowest speed
        for (bytes, k) in [
            (&[0x04, 0x42, 0x01], Key::SkipForward),
            (&[0x04, 0x42, 0x02], Key::SkipBackward),
            (&[0x04, 0x41, 0x05], Key::FastForward),
            (&[0x04, 0x41, 0x09], Key::Rewind),
        ] {
            let out = rx(&mut f, bytes, ms(40));
            assert!(out.frames.is_empty(), "{}", msg::hex(bytes));
            assert_eq!(
                out.events,
                vec![key(k, KeyState::Pressed), key(k, KeyState::Released)]
            );
        }
    }

    /// The Deck Control feature's operands outside the specification: Feature Abort with
    /// "invalid operand", as cec-compliance checks of a playback or recording device
    /// (`deck_ctl_*_invalid` in v4l-utils' `utils/cec-compliance/cec-test.cpp`).
    #[test]
    fn deck_control_invalid_operands() {
        let mut f = configured();
        let ask = |f: &mut Follower, b: &[u8]| frames(&rx(f, b, ms(0)));
        for status_request in [0x00, 0x04] {
            assert_eq!(
                ask(&mut f, &[0x04, 0x1a, status_request]),
                vec![vec![0x40, 0x00, 0x1a, 0x03]]
            );
        }
        for mode in [0x00, 0x05] {
            assert_eq!(
                ask(&mut f, &[0x04, 0x42, mode]),
                vec![vec![0x40, 0x00, 0x42, 0x03]]
            );
        }
        for mode in [0x00, 0x04, 0x26] {
            assert_eq!(
                ask(&mut f, &[0x04, 0x41, mode]),
                vec![vec![0x40, 0x00, 0x41, 0x03]]
            );
        }
        // reports turned off: no Deck Status in answer
        assert!(ask(&mut f, &[0x04, 0x1a, 0x02]).is_empty());
    }

    /// A recorder's messages (One Touch Record, the tuner, timers) are no playback device's:
    /// Feature Abort, "unrecognized opcode".
    #[test]
    fn a_recorders_messages_are_aborted() {
        let mut f = configured();
        for bytes in [
            &[0x04, 0x09, 0x01][..], // Record On, own source
            &[0x04, 0x0b],           // Record Off
            &[0x04, 0x0f],           // Record TV Screen
            &[0x04, 0x08, 0x03],     // Give Tuner Device Status
            &[0x04, 0x05],           // Tuner Step Increment
            // Select Digital Service
            &[0x04, 0x93, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
            &[0x04, 0x67, b'T'], // Set Timer Program Title
        ] {
            let out = rx(&mut f, bytes, ms(0));
            assert_eq!(
                frames(&out),
                vec![vec![0x40, 0x00, bytes[1], 0x00]],
                "{}",
                msg::hex(bytes)
            );
            assert!(out.events.is_empty());
        }
    }

    /// Every key the keymap takes arrives through User Control Pressed at whichever address
    /// the box holds, Playback (the default) or Recording: the follower looks at the
    /// destination only. A key for another address is not the box's.
    #[test]
    fn every_mapped_key_arrives_at_any_address_of_either_type() {
        for la in [4u8, 8, 11, 1, 2, 9] {
            let mut f = Follower::new();
            f.set_addresses(PA, 1 << la, ms(0));
            let mut t = 0;
            for cmd in 0..=0xffu8 {
                let Some(k) = keys::ui_command_key(cmd) else {
                    continue;
                };
                t += 1000;
                let out = rx(&mut f, &[la, 0x44, cmd], ms(t));
                assert!(
                    out.events.contains(&key(k, KeyState::Pressed)),
                    "address {la}, command 0x{cmd:02x}: {:?}",
                    out.events
                );
                assert!(out.frames.is_empty());
                let out = rx(&mut f, &[la, 0x45], ms(t + 100));
                assert_eq!(out.events, vec![key(k, KeyState::Released)]);
            }
            let other = if la == 4 { 1 } else { 4 };
            assert_eq!(
                rx(&mut f, &[other, 0x44, 0x00], ms(t + 1000)),
                Output::default()
            );
        }
    }

    /// The physical address gone and back the same (a hot-plug pulse, the EDID read again
    /// at a mode change; the kernel clears the logical address and claims it again): the box
    /// is still the TV's source, and nothing is reported; back within `HOTPLUG_PULSE`, it
    /// answers Request Active Source at once, as before the pulse. Back at another address
    /// (moved to another input): no longer the source, nothing reported, nothing answered.
    #[test]
    fn the_address_going_and_coming_back_keeps_the_source() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        assert!(f.state().active_source);
        f.set_addresses(0xffff, 0, ms(1000)); // the pulse
        assert!(f.state().active_source, "still, while the address is gone");
        assert!(
            rx(&mut f, &[0x0f, 0x85], ms(1100)).frames.is_empty(),
            "no address"
        );
        f.set_addresses(PA, 0, ms(1500)); // back, the claim under way
        f.set_addresses(PA, 1 << PLAY1, ms(1600));
        assert!(f.state().active_source);
        let out = rx(&mut f, &[0x0f, 0x85], ms(1700));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        assert!(out.events.is_empty());
        // the logical address lost and claimed again at the same physical address
        f.set_addresses(PA, 0, ms(2000));
        f.set_addresses(PA, 1 << PLAY1, ms(2100));
        assert!(f.state().active_source);
        let out = rx(&mut f, &[0x0f, 0x85], ms(2200));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        // a pulse of the longest kept; the TV switching away afterwards is still heard
        f.set_addresses(0xffff, 0, ms(3000));
        f.set_addresses(PA, 1 << PLAY1, ms(3000) + HOTPLUG_PULSE);
        let out = rx(&mut f, &[0x0f, 0x85], ms(9000));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        let out = rx(&mut f, &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00], ms(9100));
        assert_eq!(out.events, vec![Event::SourceLost]);
        assert!(rx(&mut f, &[0x0f, 0x85], ms(9200)).frames.is_empty());
        // moved: unplugged, replugged into input 2 at once
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0xffff, 0, ms(1000));
        f.set_addresses(0x2000, 1 << PLAY1, ms(1100));
        assert!(!f.state().active_source);
        let out = rx(&mut f, &[0x0f, 0x85], ms(1200));
        assert!(out.frames.is_empty(), "not the source at its new address");
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(1300));
        assert!(out.frames.is_empty(), "the old address is not ours");
        assert!(out.events.is_empty(), "nothing to lose");
        // moved without the address going in between: the same
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0x2000, 1 << PLAY1, ms(10));
        assert!(!f.state().active_source);
        assert!(rx(&mut f, &[0x0f, 0x85], ms(20)).frames.is_empty());
    }

    /// The address gone longer than `HOTPLUG_PULSE` (a TV that drops hot-plug in standby and
    /// sent no Standby, then comes on): the box is still the source as far as it knows, but
    /// asked who is, it doesn't answer until the TV selects it again, so a TV coming on to
    /// its own picture doesn't have its input taken; the selection itself reports nothing.
    #[test]
    fn back_after_a_long_gap_the_box_waits_to_be_selected_again() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0xffff, 0, ms(1000));
        f.set_addresses(PA, 1 << PLAY1, ms(1001) + HOTPLUG_PULSE);
        assert!(f.state().active_source);
        let out = rx(&mut f, &[0x0f, 0x85], ms(10_000));
        assert_eq!(out, Output::default());
        let out = rx(&mut f, &[0x0f, 0x80, 0x20, 0x00, 0x10, 0x00], ms(10_100));
        assert!(out.events.is_empty(), "selected again: nothing new");
        let out = rx(&mut f, &[0x0f, 0x85], ms(10_200));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
    }

    /// Only a box that was the confirmed source answers after a pulse: never selected, it
    /// isn't; selected by the TV while its address is gone (the TV routes to where it was),
    /// it is when back the same within `HOTPLUG_PULSE` of that selection, and not when back
    /// at another address.
    #[test]
    fn a_pulse_keeps_only_a_confirmed_source() {
        let mut f = configured();
        f.set_addresses(0xffff, 0, ms(1000));
        f.set_addresses(PA, 1 << PLAY1, ms(1100));
        assert!(!f.state().active_source);
        assert!(
            rx(&mut f, &[0x0f, 0x85], ms(1200)).frames.is_empty(),
            "never selected"
        );
        // selected during a long gap
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0xffff, 0, ms(1000));
        let out = rx(&mut f, &[0x0f, 0x80, 0x20, 0x00, 0x10, 0x00], ms(60_000));
        assert_eq!(out.frames, Vec::<Frame>::new(), "no address to answer with");
        f.set_addresses(PA, 1 << PLAY1, ms(61_000));
        let out = rx(&mut f, &[0x0f, 0x85], ms(61_100));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        // the same, but back at another address
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0xffff, 0, ms(1000));
        rx(&mut f, &[0x0f, 0x80, 0x20, 0x00, 0x10, 0x00], ms(60_000));
        f.set_addresses(0x2000, 1 << PLAY1, ms(61_000));
        assert!(!f.state().active_source);
        assert!(rx(&mut f, &[0x0f, 0x85], ms(61_100)).frames.is_empty());
        // a loss while the address is gone: nothing kept for its return
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0xffff, 0, ms(1000));
        let out = rx(&mut f, &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00], ms(1100));
        assert_eq!(out.events, vec![Event::SourceLost]);
        f.set_addresses(PA, 1 << PLAY1, ms(1200));
        assert!(!f.state().active_source);
        assert!(rx(&mut f, &[0x0f, 0x85], ms(1300)).frames.is_empty());
    }

    /// Set Stream Path is the TV's (CEC's Routing Control): another device's, even to the
    /// box's own address, selects nothing and isn't answered; the TV's is.
    #[test]
    fn only_the_tv_s_set_stream_path_selects_the_box() {
        let mut f = configured();
        for from in [0x5f, 0x8f, 0xff] {
            let out = rx(&mut f, &[from, 0x86, 0x10, 0x00], ms(0));
            assert_eq!(out, Output::default(), "{from:#04x}");
            assert!(!f.state().active_source);
        }
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(10));
        assert_eq!(frames(&out), vec![vec![0x4f, 0x82, 0x10, 0x00]]);
        assert_eq!(out.events, vec![Event::TvOn, Event::SourceSelected]);
        // the source: another device's Set Stream Path to the box isn't answered again
        let out = rx(&mut f, &[0x8f, 0x86, 0x10, 0x00], ms(20));
        assert_eq!(out, Output::default());
        assert!(f.state().active_source);
    }

    /// While the address is gone, the TV's messages are placed by the address the box was
    /// the source at: its route elsewhere loses the box (a TV that drops the hot-plug of an
    /// input it leaves), its route back to it changes nothing.
    #[test]
    fn while_the_address_is_gone_the_source_s_address_places_the_box() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        f.set_addresses(0xffff, 0, ms(0));
        let out = rx(&mut f, &[0x0f, 0x80, 0x20, 0x00, 0x10, 0x00], ms(10));
        assert_eq!(
            out,
            Output::default(),
            "back to the box: nothing new, no answer"
        );
        let out = rx(&mut f, &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00], ms(20));
        assert_eq!(out.events, vec![Event::SourceLost]);
        // never the source: nothing to place, nothing reported
        let mut f = Follower::new();
        f.set_addresses(0xffff, 0, ms(0));
        for bytes in [
            &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00][..],
            &[0x8f, 0x82, 0x20, 0x00],
            &[0x0f, 0x86, 0x10, 0x00],
        ] {
            assert_eq!(rx(&mut f, bytes, ms(30)), Output::default());
        }
    }

    /// The box's own messages heard back (a broadcast it sent) change nothing, whatever they
    /// carry.
    #[test]
    fn the_box_s_own_messages_heard_back_change_nothing() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        for bytes in [
            &[0x4f, 0x82, 0x10, 0x00][..], // its Active Source
            &[0x4f, 0x82, 0x20, 0x00],     // one from before a move
            &[0x4f, 0x80, 0x10, 0x00, 0x20, 0x00],
            &[0x4f, 0x36],
        ] {
            assert_eq!(
                rx(&mut f, bytes, ms(10)),
                Output::default(),
                "{}",
                msg::hex(bytes)
            );
        }
        assert!(f.state().active_source);
    }

    /// The rule for a film started before the TV ever selected the box: until the box has
    /// been the source (the TV's route to it, a switch's, or a remote key that isn't a power
    /// key), nothing loses it, so nothing is reported, whatever the bus says.
    #[test]
    fn never_selected_nothing_is_lost() {
        let mut f = configured();
        for (i, bytes) in [
            &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00][..], // the TV to input 2
            &[0x0f, 0x86, 0x30, 0x00],                 // the TV selects input 3
            &[0x8f, 0x82, 0x20, 0x00],                 // another player's Active Source
            &[0x0f, 0x82, 0x00, 0x00],                 // the TV's own
            &[0x5f, 0x81, 0x11, 0x00],                 // a receiver's route
            &[0x04, 0x44, 0x40],                       // a power key
        ]
        .iter()
        .enumerate()
        {
            let out = rx(&mut f, bytes, ms(i as u64 * 10));
            assert!(
                !out.events.contains(&Event::SourceLost),
                "{}: {:?}",
                msg::hex(bytes),
                out.events
            );
            assert!(!f.state().active_source);
        }
    }

    /// The box selected, the messages that put the TV's picture elsewhere each lose it once.
    #[test]
    fn what_loses_the_source() {
        let cases: &[(&str, &[u8])] = &[
            (
                "the TV's Routing Change to input 2",
                &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00],
            ),
            (
                "the TV's Set Stream Path to input 3",
                &[0x0f, 0x86, 0x30, 0x00],
            ),
            ("another player's Active Source", &[0x8f, 0x82, 0x20, 0x00]),
            (
                "a device behind input 2's Active Source",
                &[0x3f, 0x82, 0x21, 0x00],
            ),
            (
                "the TV's own Active Source: its tuner, its apps",
                &[0x0f, 0x82, 0x00, 0x00],
            ),
            ("an audio system's on input 3", &[0x5f, 0x82, 0x30, 0x00]),
        ];
        for (what, bytes) in cases {
            let mut f = configured();
            rx(&mut f, &[0x04, 0x44, 0x01], ms(0)); // a key: the box is the source
            rx(&mut f, &[0x04, 0x45], ms(10));
            assert!(f.state().active_source, "{what}");
            let out = rx(&mut f, bytes, ms(20));
            assert_eq!(out.events, vec![Event::SourceLost], "{what}");
            assert!(out.frames.is_empty(), "{what}");
            assert!(!f.state().active_source, "{what}");
            let out = rx(&mut f, bytes, ms(30));
            assert!(out.events.is_empty(), "{what}: once");
        }
    }

    /// The box on the TV's input 1, selected: what isn't about the TV's picture leaves it
    /// the source. The TV re-announcing its route to the box (its power-on, a mode change),
    /// a route to the TV itself (left to its Active Source), a switch on another input (an
    /// audio system or a receiver announcing its own route as it wakes), a Set Stream Path
    /// from a device that isn't the TV, an Active Source the box can't place (no address,
    /// 0.0.0.0 from a device that isn't the TV), a Routing Information from the TV.
    #[test]
    fn what_doesn_t_lose_the_source() {
        let cases: &[(&str, &[u8])] = &[
            (
                "the TV's Routing Change to the box",
                &[0x0f, 0x80, 0x00, 0x00, 0x10, 0x00],
            ),
            (
                "the TV's Set Stream Path to the box",
                &[0x0f, 0x86, 0x10, 0x00],
            ),
            (
                "a Routing Information for the box",
                &[0x5f, 0x81, 0x10, 0x00],
            ),
            (
                "the TV's Routing Change to itself",
                &[0x0f, 0x80, 0x10, 0x00, 0x00, 0x00],
            ),
            (
                "the TV's Set Stream Path to itself",
                &[0x0f, 0x86, 0x00, 0x00],
            ),
            (
                "a receiver on input 3: its route",
                &[0x5f, 0x81, 0x31, 0x00],
            ),
            ("a receiver on input 3: itself", &[0x5f, 0x81, 0x30, 0x00]),
            (
                "a receiver on input 3, switched",
                &[0x5f, 0x80, 0x31, 0x00, 0x32, 0x00],
            ),
            (
                "a receiver's Routing Change from nowhere",
                &[0x5f, 0x80, 0x00, 0x00, 0x30, 0x00],
            ),
            (
                "another device's Set Stream Path",
                &[0x8f, 0x86, 0x20, 0x00],
            ),
            (
                "an Active Source with no address",
                &[0x8f, 0x82, 0xff, 0xff],
            ),
            (
                "an Active Source at 0.0.0.0 not from the TV",
                &[0x5f, 0x82, 0x00, 0x00],
            ),
            ("the TV's Routing Information", &[0x0f, 0x81, 0x20, 0x00]),
            ("an Inactive Source", &[0x8f, 0x9d, 0x20, 0x00]),
            ("a Report Physical Address", &[0x5f, 0x84, 0x30, 0x00, 0x05]),
        ];
        for (what, bytes) in cases {
            let mut f = configured();
            rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
            let out = rx(&mut f, bytes, ms(10));
            assert!(
                out.events.iter().all(|e| *e != Event::SourceLost),
                "{what}: {:?}",
                out.events
            );
            assert!(f.state().active_source, "{what}");
        }
    }

    /// The box behind a receiver (on its input 1, the receiver on the TV's input 1): a route
    /// to the receiver leads to the box as long as the receiver passes it, so the TV routing
    /// to the receiver, the receiver re-announcing itself or the box, and the receiver's own
    /// Active Source (which may still pass the box) leave the box the source; the receiver
    /// switched to its input 2, or the TV to its input 2, lose it.
    #[test]
    fn behind_a_receiver() {
        let selected = || {
            let mut f = Follower::new();
            f.set_addresses(0x1100, 1 << PLAY1, ms(0));
            rx(&mut f, &[0x0f, 0x80, 0x20, 0x00, 0x10, 0x00], ms(0));
            rx(&mut f, &[0x5f, 0x81, 0x11, 0x00], ms(10));
            assert!(f.state().active_source);
            f
        };
        for (what, bytes) in [
            (
                "the TV routes to the receiver",
                &[0x0f, 0x80, 0x20, 0x00, 0x10, 0x00][..],
            ),
            ("the TV selects the receiver", &[0x0f, 0x86, 0x10, 0x00]),
            ("the receiver names itself", &[0x5f, 0x81, 0x10, 0x00]),
            ("the receiver names the box", &[0x5f, 0x81, 0x11, 0x00]),
            ("the receiver's Active Source", &[0x5f, 0x82, 0x10, 0x00]),
            (
                "the receiver switched to the box",
                &[0x5f, 0x80, 0x12, 0x00, 0x11, 0x00],
            ),
        ] {
            let mut f = selected();
            let out = rx(&mut f, bytes, ms(20));
            assert!(out.events.is_empty(), "{what}: {:?}", out.events);
            assert!(f.state().active_source, "{what}");
        }
        for (what, bytes) in [
            (
                "the receiver switched by hand",
                &[0x5f, 0x80, 0x11, 0x00, 0x12, 0x00][..],
            ),
            ("the receiver says its input 2", &[0x5f, 0x81, 0x12, 0x00]),
            (
                "the TV to its input 2",
                &[0x0f, 0x80, 0x10, 0x00, 0x20, 0x00],
            ),
            (
                "a player on the receiver's input 2",
                &[0x8f, 0x82, 0x12, 0x00],
            ),
        ] {
            let mut f = selected();
            let out = rx(&mut f, bytes, ms(20));
            assert_eq!(out.events, vec![Event::SourceLost], "{what}");
        }
        // two switches deep (the box at 1.1.1.0): the top one naming the one between
        let mut f = Follower::new();
        f.set_addresses(0x1110, 1 << PLAY1, ms(0));
        rx(&mut f, &[0x0f, 0x86, 0x11, 0x10], ms(0));
        let out = rx(&mut f, &[0x5f, 0x81, 0x11, 0x00], ms(10));
        assert!(out.events.is_empty());
        let out = rx(&mut f, &[0x3f, 0x81, 0x11, 0x20], ms(20));
        assert_eq!(
            out.events,
            vec![Event::SourceLost],
            "the lower switch moved"
        );
    }

    /// The TV's standby loses the source (before the standby itself), and the next
    /// selection is reported again.
    #[test]
    fn the_standby_loses_the_source_before_it_is_told() {
        let mut f = configured();
        rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(0));
        let out = rx(&mut f, &[0x0f, 0x36], ms(10));
        assert_eq!(out.events, vec![Event::SourceLost, Event::TvStandby]);
        let out = rx(&mut f, &[0x0f, 0x86, 0x10, 0x00], ms(60_000));
        assert_eq!(out.events, vec![Event::TvOn, Event::SourceSelected]);
    }

    /// Across every message the tests above use, the box never wakes the TV or takes its
    /// input: no Image View On, no Text View On, and Active Source only as an answer.
    #[test]
    fn never_wakes_the_tv() {
        let inputs: &[&[u8]] = &[
            &[0x0f, 0x36],
            &[0x04, 0x36],
            &[0x04, 0x44, 0x00],
            &[0x04, 0x44, 0x40],
            &[0x04, 0x44, 0x6d],
            &[0x04, 0x45],
            &[0x0f, 0x80, 0x00, 0x00, 0x10, 0x00],
            &[0x5f, 0x81, 0x10, 0x00],
            &[0x04, 0x90, 0x00],
            &[0x04, 0x8f],
            &[0x04, 0x8d, 0x00],
            &[0x0f, 0x87, 0x00, 0x00, 0xf0],
            &[0x0f, 0x84, 0x00, 0x00, 0x00],
            &[0x04, 0x04],
            &[0x04, 0x0d],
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
