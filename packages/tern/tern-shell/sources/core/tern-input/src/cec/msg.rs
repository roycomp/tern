// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! CEC messages as bytes: a frame type, the opcodes and operands Tern uses (values from the
//! kernel's `include/uapi/linux/cec.h`, which follows the HDMI CEC 1.4b and 2.0
//! specifications), builders for what Tern sends, and a describer for the logs. Pure: no
//! device, tested with recorded bytes.

use std::fmt;

pub const MAX_LEN: usize = 16;
pub const BROADCAST: u8 = 0xf;
pub const UNREGISTERED: u8 = 0xf;
pub const LA_TV: u8 = 0;
pub const PHYS_ADDR_INVALID: u16 = 0xffff;

// Opcodes (cec.h "Messages").
pub const FEATURE_ABORT: u8 = 0x00;
pub const IMAGE_VIEW_ON: u8 = 0x04;
pub const TUNER_STEP_INCREMENT: u8 = 0x05;
pub const TUNER_STEP_DECREMENT: u8 = 0x06;
pub const TUNER_DEVICE_STATUS: u8 = 0x07;
pub const GIVE_TUNER_DEVICE_STATUS: u8 = 0x08;
pub const RECORD_ON: u8 = 0x09;
pub const RECORD_STATUS: u8 = 0x0a;
pub const RECORD_OFF: u8 = 0x0b;
pub const TEXT_VIEW_ON: u8 = 0x0d;
pub const RECORD_TV_SCREEN: u8 = 0x0f;
pub const GIVE_DECK_STATUS: u8 = 0x1a;
pub const DECK_STATUS: u8 = 0x1b;
pub const SET_MENU_LANGUAGE: u8 = 0x32;
pub const CLEAR_ANALOGUE_TIMER: u8 = 0x33;
pub const SET_ANALOGUE_TIMER: u8 = 0x34;
pub const TIMER_STATUS: u8 = 0x35;
pub const STANDBY: u8 = 0x36;
pub const PLAY: u8 = 0x41;
pub const DECK_CONTROL: u8 = 0x42;
pub const TIMER_CLEARED_STATUS: u8 = 0x43;
pub const USER_CONTROL_PRESSED: u8 = 0x44;
pub const USER_CONTROL_RELEASED: u8 = 0x45;
pub const GIVE_OSD_NAME: u8 = 0x46;
pub const SET_OSD_NAME: u8 = 0x47;
pub const SET_OSD_STRING: u8 = 0x64;
pub const SET_TIMER_PROGRAM_TITLE: u8 = 0x67;
pub const SYSTEM_AUDIO_MODE_REQUEST: u8 = 0x70;
pub const GIVE_AUDIO_STATUS: u8 = 0x71;
pub const SET_SYSTEM_AUDIO_MODE: u8 = 0x72;
pub const SET_AUDIO_VOLUME_LEVEL: u8 = 0x73;
pub const REPORT_AUDIO_STATUS: u8 = 0x7a;
pub const GIVE_SYSTEM_AUDIO_MODE_STATUS: u8 = 0x7d;
pub const SYSTEM_AUDIO_MODE_STATUS: u8 = 0x7e;
pub const ROUTING_CHANGE: u8 = 0x80;
pub const ROUTING_INFORMATION: u8 = 0x81;
pub const ACTIVE_SOURCE: u8 = 0x82;
pub const GIVE_PHYSICAL_ADDR: u8 = 0x83;
pub const REPORT_PHYSICAL_ADDR: u8 = 0x84;
pub const REQUEST_ACTIVE_SOURCE: u8 = 0x85;
pub const SET_STREAM_PATH: u8 = 0x86;
pub const DEVICE_VENDOR_ID: u8 = 0x87;
pub const VENDOR_COMMAND: u8 = 0x89;
pub const VENDOR_REMOTE_BUTTON_DOWN: u8 = 0x8a;
pub const VENDOR_REMOTE_BUTTON_UP: u8 = 0x8b;
pub const GIVE_DEVICE_VENDOR_ID: u8 = 0x8c;
pub const MENU_REQUEST: u8 = 0x8d;
pub const MENU_STATUS: u8 = 0x8e;
pub const GIVE_DEVICE_POWER_STATUS: u8 = 0x8f;
pub const REPORT_POWER_STATUS: u8 = 0x90;
pub const GET_MENU_LANGUAGE: u8 = 0x91;
pub const SELECT_ANALOGUE_SERVICE: u8 = 0x92;
pub const SELECT_DIGITAL_SERVICE: u8 = 0x93;
pub const SET_DIGITAL_TIMER: u8 = 0x97;
pub const CLEAR_DIGITAL_TIMER: u8 = 0x99;
pub const SET_AUDIO_RATE: u8 = 0x9a;
pub const INACTIVE_SOURCE: u8 = 0x9d;
pub const CEC_VERSION: u8 = 0x9e;
pub const GET_CEC_VERSION: u8 = 0x9f;
pub const VENDOR_COMMAND_WITH_ID: u8 = 0xa0;
pub const CLEAR_EXT_TIMER: u8 = 0xa1;
pub const SET_EXT_TIMER: u8 = 0xa2;
pub const REPORT_SHORT_AUDIO_DESCRIPTOR: u8 = 0xa3;
pub const REQUEST_SHORT_AUDIO_DESCRIPTOR: u8 = 0xa4;
pub const GIVE_FEATURES: u8 = 0xa5;
pub const REPORT_FEATURES: u8 = 0xa6;
pub const REQUEST_CURRENT_LATENCY: u8 = 0xa7;
pub const REPORT_CURRENT_LATENCY: u8 = 0xa8;
pub const INITIATE_ARC: u8 = 0xc0;
pub const REPORT_ARC_INITIATED: u8 = 0xc1;
pub const REPORT_ARC_TERMINATED: u8 = 0xc2;
pub const REQUEST_ARC_INITIATION: u8 = 0xc3;
pub const REQUEST_ARC_TERMINATION: u8 = 0xc4;
pub const TERMINATE_ARC: u8 = 0xc5;
pub const CDC_MESSAGE: u8 = 0xf8;
pub const ABORT: u8 = 0xff;

// Operands.
pub const ABORT_UNRECOGNIZED_OP: u8 = 0;
pub const ABORT_INCORRECT_MODE: u8 = 1;
pub const ABORT_NO_SOURCE: u8 = 2;
pub const ABORT_INVALID_OP: u8 = 3;
pub const ABORT_REFUSED: u8 = 4;
pub const ABORT_UNDETERMINED: u8 = 5;

pub const POWER_STATUS_ON: u8 = 0;
pub const POWER_STATUS_STANDBY: u8 = 1;
pub const POWER_STATUS_TO_ON: u8 = 2;
pub const POWER_STATUS_TO_STANDBY: u8 = 3;

pub const MENU_REQUEST_ACTIVATE: u8 = 0;
pub const MENU_REQUEST_DEACTIVATE: u8 = 1;
pub const MENU_REQUEST_QUERY: u8 = 2;
pub const MENU_STATE_ACTIVATED: u8 = 0;

pub const STATUS_REQ_ON: u8 = 1;
pub const STATUS_REQ_OFF: u8 = 2;
pub const STATUS_REQ_ONCE: u8 = 3;

pub const DECK_INFO_PLAY: u8 = 0x11;
pub const DECK_INFO_STILL: u8 = 0x14;
pub const DECK_INFO_NO_MEDIA: u8 = 0x19;
pub const DECK_INFO_STOP: u8 = 0x1a;
pub const DECK_INFO_OTHER: u8 = 0x1f;

pub const DECK_CTL_SKIP_FWD: u8 = 1;
pub const DECK_CTL_SKIP_REV: u8 = 2;
pub const DECK_CTL_STOP: u8 = 3;
pub const DECK_CTL_EJECT: u8 = 4;

pub const PLAY_MODE_FWD: u8 = 0x24;
pub const PLAY_MODE_REV: u8 = 0x20;
pub const PLAY_MODE_STILL: u8 = 0x25;

/// One CEC message: the header byte (initiator, destination), the opcode and up to 14
/// operand bytes. A frame of one byte is a poll.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    len: u8,
    bytes: [u8; MAX_LEN],
}

impl Frame {
    /// A message from `initiator` to `destination`; operands beyond 14 bytes are dropped.
    pub fn new(initiator: u8, destination: u8, opcode: u8, operands: &[u8]) -> Frame {
        let mut bytes = [0u8; MAX_LEN];
        bytes[0] = ((initiator & 0xf) << 4) | (destination & 0xf);
        bytes[1] = opcode;
        let n = operands.len().min(MAX_LEN - 2);
        bytes[2..2 + n].copy_from_slice(&operands[..n]);
        Frame {
            len: (2 + n) as u8,
            bytes,
        }
    }

    /// A frame from received bytes: 1 to 16 of them, else None.
    pub fn from_bytes(data: &[u8]) -> Option<Frame> {
        if data.is_empty() || data.len() > MAX_LEN {
            return None;
        }
        let mut bytes = [0u8; MAX_LEN];
        bytes[..data.len()].copy_from_slice(data);
        Some(Frame {
            len: data.len() as u8,
            bytes,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    pub fn initiator(&self) -> u8 {
        self.bytes[0] >> 4
    }

    pub fn destination(&self) -> u8 {
        self.bytes[0] & 0xf
    }

    pub fn is_broadcast(&self) -> bool {
        self.destination() == BROADCAST
    }

    /// None for a poll.
    pub fn opcode(&self) -> Option<u8> {
        (self.len > 1).then_some(self.bytes[1])
    }

    pub fn operands(&self) -> &[u8] {
        if self.len > 2 {
            &self.bytes[2..self.len as usize]
        } else {
            &[]
        }
    }
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame({})", hex(self.as_bytes()))
    }
}

/// Bytes as `01:44:00`, as cec-ctl prints them.
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(':');
        }
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// A physical address from two operand bytes.
pub fn phys_addr(ops: &[u8]) -> Option<u16> {
    match ops {
        [hi, lo, ..] => Some(u16::from_be_bytes([*hi, *lo])),
        _ => None,
    }
}

/// A physical address as `1.0.0.0`; "invalid" for f.f.f.f.
pub fn pa_text(pa: u16) -> String {
    if pa == PHYS_ADDR_INVALID {
        return "invalid".to_string();
    }
    format!(
        "{}.{}.{}.{}",
        pa >> 12,
        (pa >> 8) & 0xf,
        (pa >> 4) & 0xf,
        pa & 0xf
    )
}

/// How deep `pa` sits in the HDMI tree: its leading non-zero digits (0 for the TV, 0.0.0.0;
/// 2 for 1.2.0.0).
fn depth(pa: u16) -> usize {
    (0..4)
        .take_while(|i| (pa >> (12 - 4 * i)) & 0xf != 0)
        .count()
}

/// True when `upper` is a proper ancestor of `pa` in the HDMI tree: a switch (or the TV)
/// between the box and the root routes to it. 0.0.0.0 is everyone's ancestor.
pub fn is_ancestor(upper: u16, pa: u16) -> bool {
    if upper == PHYS_ADDR_INVALID || pa == PHYS_ADDR_INVALID {
        return false;
    }
    let (du, dp) = (depth(upper), depth(pa));
    if du >= dp {
        return false;
    }
    let shift = 16 - 4 * du as u32;
    if du == 0 {
        return true;
    }
    (upper >> shift) == (pa >> shift)
}

/// The address one level up from `pa`: the switch, or the TV, whose input it is (`pa` with
/// its last non-zero digit cleared: 1.2.0.0 for 1.2.3.0, 0.0.0.0 for 2.0.0.0). None for the
/// TV itself (0.0.0.0) and f.f.f.f.
pub fn parent(pa: u16) -> Option<u16> {
    if pa == PHYS_ADDR_INVALID {
        return None;
    }
    // the digits kept, from the top: all but the last non-zero one (at most 12 bits)
    let kept = 4 * depth(pa).checked_sub(1)?;
    Some(pa & !(0xffff_u16 >> kept))
}

// --- what Tern sends ---

pub fn active_source(from: u8, pa: u16) -> Frame {
    Frame::new(from, BROADCAST, ACTIVE_SOURCE, &pa.to_be_bytes())
}

pub fn report_power_status(from: u8, to: u8, status: u8) -> Frame {
    Frame::new(from, to, REPORT_POWER_STATUS, &[status])
}

pub fn give_device_power_status(from: u8, to: u8) -> Frame {
    Frame::new(from, to, GIVE_DEVICE_POWER_STATUS, &[])
}

pub fn feature_abort(from: u8, to: u8, opcode: u8, reason: u8) -> Frame {
    Frame::new(from, to, FEATURE_ABORT, &[opcode, reason])
}

pub fn menu_status(from: u8, to: u8, state: u8) -> Frame {
    Frame::new(from, to, MENU_STATUS, &[state])
}

pub fn deck_status(from: u8, to: u8, info: u8) -> Frame {
    Frame::new(from, to, DECK_STATUS, &[info])
}

// --- names for the logs ---

pub fn la_name(la: u8) -> &'static str {
    match la {
        0 => "TV",
        1 => "Recording 1",
        2 => "Recording 2",
        3 => "Tuner 1",
        4 => "Playback 1",
        5 => "Audio system",
        6 => "Tuner 2",
        7 => "Tuner 3",
        8 => "Playback 2",
        9 => "Recording 3",
        10 => "Tuner 4",
        11 => "Playback 3",
        12 => "Backup 1",
        13 => "Backup 2",
        14 => "Specific",
        _ => "Unregistered",
    }
}

pub fn opcode_name(op: u8) -> Option<&'static str> {
    Some(match op {
        FEATURE_ABORT => "Feature Abort",
        IMAGE_VIEW_ON => "Image View On",
        TUNER_STEP_INCREMENT => "Tuner Step Increment",
        TUNER_STEP_DECREMENT => "Tuner Step Decrement",
        TUNER_DEVICE_STATUS => "Tuner Device Status",
        GIVE_TUNER_DEVICE_STATUS => "Give Tuner Device Status",
        RECORD_ON => "Record On",
        RECORD_STATUS => "Record Status",
        RECORD_OFF => "Record Off",
        TEXT_VIEW_ON => "Text View On",
        RECORD_TV_SCREEN => "Record TV Screen",
        GIVE_DECK_STATUS => "Give Deck Status",
        DECK_STATUS => "Deck Status",
        SET_MENU_LANGUAGE => "Set Menu Language",
        CLEAR_ANALOGUE_TIMER => "Clear Analogue Timer",
        SET_ANALOGUE_TIMER => "Set Analogue Timer",
        TIMER_STATUS => "Timer Status",
        STANDBY => "Standby",
        PLAY => "Play",
        DECK_CONTROL => "Deck Control",
        TIMER_CLEARED_STATUS => "Timer Cleared Status",
        USER_CONTROL_PRESSED => "User Control Pressed",
        USER_CONTROL_RELEASED => "User Control Released",
        GIVE_OSD_NAME => "Give OSD Name",
        SET_OSD_NAME => "Set OSD Name",
        SET_OSD_STRING => "Set OSD String",
        SET_TIMER_PROGRAM_TITLE => "Set Timer Program Title",
        SYSTEM_AUDIO_MODE_REQUEST => "System Audio Mode Request",
        GIVE_AUDIO_STATUS => "Give Audio Status",
        SET_SYSTEM_AUDIO_MODE => "Set System Audio Mode",
        SET_AUDIO_VOLUME_LEVEL => "Set Audio Volume Level",
        REPORT_AUDIO_STATUS => "Report Audio Status",
        GIVE_SYSTEM_AUDIO_MODE_STATUS => "Give System Audio Mode Status",
        SYSTEM_AUDIO_MODE_STATUS => "System Audio Mode Status",
        ROUTING_CHANGE => "Routing Change",
        ROUTING_INFORMATION => "Routing Information",
        ACTIVE_SOURCE => "Active Source",
        GIVE_PHYSICAL_ADDR => "Give Physical Address",
        REPORT_PHYSICAL_ADDR => "Report Physical Address",
        REQUEST_ACTIVE_SOURCE => "Request Active Source",
        SET_STREAM_PATH => "Set Stream Path",
        DEVICE_VENDOR_ID => "Device Vendor ID",
        VENDOR_COMMAND => "Vendor Command",
        VENDOR_REMOTE_BUTTON_DOWN => "Vendor Remote Button Down",
        VENDOR_REMOTE_BUTTON_UP => "Vendor Remote Button Up",
        GIVE_DEVICE_VENDOR_ID => "Give Device Vendor ID",
        MENU_REQUEST => "Menu Request",
        MENU_STATUS => "Menu Status",
        GIVE_DEVICE_POWER_STATUS => "Give Device Power Status",
        REPORT_POWER_STATUS => "Report Power Status",
        GET_MENU_LANGUAGE => "Get Menu Language",
        SELECT_ANALOGUE_SERVICE => "Select Analogue Service",
        SELECT_DIGITAL_SERVICE => "Select Digital Service",
        SET_DIGITAL_TIMER => "Set Digital Timer",
        CLEAR_DIGITAL_TIMER => "Clear Digital Timer",
        SET_AUDIO_RATE => "Set Audio Rate",
        INACTIVE_SOURCE => "Inactive Source",
        CEC_VERSION => "CEC Version",
        GET_CEC_VERSION => "Get CEC Version",
        VENDOR_COMMAND_WITH_ID => "Vendor Command With ID",
        CLEAR_EXT_TIMER => "Clear External Timer",
        SET_EXT_TIMER => "Set External Timer",
        REPORT_SHORT_AUDIO_DESCRIPTOR => "Report Short Audio Descriptor",
        REQUEST_SHORT_AUDIO_DESCRIPTOR => "Request Short Audio Descriptor",
        GIVE_FEATURES => "Give Features",
        REPORT_FEATURES => "Report Features",
        REQUEST_CURRENT_LATENCY => "Request Current Latency",
        REPORT_CURRENT_LATENCY => "Report Current Latency",
        INITIATE_ARC => "Initiate ARC",
        REPORT_ARC_INITIATED => "Report ARC Initiated",
        REPORT_ARC_TERMINATED => "Report ARC Terminated",
        REQUEST_ARC_INITIATION => "Request ARC Initiation",
        REQUEST_ARC_TERMINATION => "Request ARC Termination",
        TERMINATE_ARC => "Terminate ARC",
        CDC_MESSAGE => "CDC Message",
        ABORT => "Abort",
        _ => return None,
    })
}

fn power_status_name(s: u8) -> &'static str {
    match s {
        POWER_STATUS_ON => "on",
        POWER_STATUS_STANDBY => "standby",
        POWER_STATUS_TO_ON => "turning on",
        POWER_STATUS_TO_STANDBY => "turning to standby",
        _ => "unknown",
    }
}

fn abort_reason_name(r: u8) -> &'static str {
    match r {
        ABORT_UNRECOGNIZED_OP => "unrecognized opcode",
        ABORT_INCORRECT_MODE => "not in correct mode to respond",
        ABORT_NO_SOURCE => "cannot provide source",
        ABORT_INVALID_OP => "invalid operand",
        ABORT_REFUSED => "refused",
        ABORT_UNDETERMINED => "unable to determine",
        _ => "unknown reason",
    }
}

fn deck_info_name(i: u8) -> &'static str {
    match i {
        DECK_INFO_PLAY => "play",
        0x12 => "record",
        0x13 => "play reverse",
        DECK_INFO_STILL => "still",
        0x15 => "slow",
        0x16 => "slow reverse",
        0x17 => "fast forward",
        0x18 => "fast reverse",
        DECK_INFO_NO_MEDIA => "no media",
        DECK_INFO_STOP => "stop",
        0x1b => "skip forward",
        0x1c => "skip reverse",
        0x1d => "index search forward",
        0x1e => "index search reverse",
        DECK_INFO_OTHER => "other",
        _ => "unknown",
    }
}

/// A one-line description of a message for the logs:
/// `TV(0) -> Playback 1(4): User Control Pressed: Select`.
pub fn describe(frame: &Frame) -> String {
    let from = frame.initiator();
    let to = frame.destination();
    let to_name = if to == BROADCAST {
        "all".to_string()
    } else {
        format!("{}({to})", la_name(to))
    };
    let head = format!("{}({from}) -> {to_name}", la_name(from));
    let Some(op) = frame.opcode() else {
        return format!("{head}: poll");
    };
    let name = match opcode_name(op) {
        Some(n) => n.to_string(),
        None => format!("opcode 0x{op:02x}"),
    };
    let ops = frame.operands();
    let detail = match op {
        USER_CONTROL_PRESSED => ops.first().map(|&c| {
            let name = crate::cec::keys::ui_command_name(c);
            format!("{name} (0x{c:02x})")
        }),
        ACTIVE_SOURCE | SET_STREAM_PATH | ROUTING_INFORMATION | INACTIVE_SOURCE => {
            phys_addr(ops).map(pa_text)
        }
        ROUTING_CHANGE => match (phys_addr(ops), ops.get(2..).and_then(phys_addr)) {
            (Some(a), Some(b)) => Some(format!("{} to {}", pa_text(a), pa_text(b))),
            _ => None,
        },
        REPORT_PHYSICAL_ADDR => phys_addr(ops).map(|pa| {
            let ty = ops
                .get(2)
                .map(|t| format!(", device type {t}"))
                .unwrap_or_default();
            format!("{}{ty}", pa_text(pa))
        }),
        REPORT_POWER_STATUS => ops.first().map(|&s| power_status_name(s).to_string()),
        FEATURE_ABORT => match ops {
            [o, r, ..] => {
                let oname = opcode_name(*o).unwrap_or("?");
                Some(format!("{oname} (0x{o:02x}): {}", abort_reason_name(*r)))
            }
            _ => None,
        },
        MENU_REQUEST => ops.first().map(|&r| {
            match r {
                MENU_REQUEST_ACTIVATE => "activate",
                MENU_REQUEST_DEACTIVATE => "deactivate",
                MENU_REQUEST_QUERY => "query",
                _ => "unknown",
            }
            .to_string()
        }),
        MENU_STATUS => ops.first().map(|&s| {
            if s == MENU_STATE_ACTIVATED {
                "activated"
            } else {
                "deactivated"
            }
            .to_string()
        }),
        GIVE_DECK_STATUS => ops.first().map(|&r| {
            match r {
                STATUS_REQ_ON => "on",
                STATUS_REQ_OFF => "off",
                STATUS_REQ_ONCE => "once",
                _ => "unknown",
            }
            .to_string()
        }),
        DECK_STATUS => ops.first().map(|&i| deck_info_name(i).to_string()),
        DECK_CONTROL => ops.first().map(|&m| {
            match m {
                DECK_CTL_SKIP_FWD => "skip forward",
                DECK_CTL_SKIP_REV => "skip reverse",
                DECK_CTL_STOP => "stop",
                DECK_CTL_EJECT => "eject",
                _ => "unknown",
            }
            .to_string()
        }),
        PLAY => ops.first().map(|&m| format!("mode 0x{m:02x}")),
        SET_OSD_NAME => Some(format!("\"{}\"", String::from_utf8_lossy(ops))),
        DEVICE_VENDOR_ID => match ops {
            [a, b, c, ..] => Some(format!("0x{a:02x}{b:02x}{c:02x}")),
            _ => None,
        },
        CEC_VERSION => ops.first().map(|&v| match v {
            4 => "1.3a".to_string(),
            5 => "1.4".to_string(),
            6 => "2.0".to_string(),
            _ => format!("0x{v:02x}"),
        }),
        SET_MENU_LANGUAGE => Some(format!("\"{}\"", String::from_utf8_lossy(ops))),
        _ => None,
    };
    match detail {
        Some(d) => format!("{head}: {name}: {d}"),
        None => format!("{head}: {name}"),
    }
}

/// Whether a message's operands say which key the user pressed: a remote key (User Control
/// Pressed), or a deck key a TV sends for one (Play, Deck Control).
pub fn names_a_key(frame: &Frame) -> bool {
    matches!(
        frame.opcode(),
        Some(USER_CONTROL_PRESSED | PLAY | DECK_CONTROL)
    )
}

/// A message for the log, in hex and described ([`hex`], [`describe`]). With `keys` off, a
/// message that names a key ([`names_a_key`]) keeps its addresses and opcode but not its
/// operands (each `xx`, no detail): the keys pressed, in order, would spell out what was
/// typed on an on-screen keyboard (a secret's too).
pub fn log_text(frame: &Frame, keys: bool) -> (String, String) {
    if keys || !names_a_key(frame) {
        return (hex(frame.as_bytes()), describe(frame));
    }
    let shown = frame.as_bytes().len() - frame.operands().len();
    let mut h = hex(&frame.as_bytes()[..shown]);
    for _ in frame.operands() {
        h.push_str(":xx");
    }
    let bare = Frame::from_bytes(&frame.as_bytes()[..shown]);
    (h, bare.map(|f| describe(&f)).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = Frame::from_bytes(&[0x04, 0x44, 0x00]).expect("3 bytes");
        assert_eq!(f.initiator(), 0);
        assert_eq!(f.destination(), 4);
        assert_eq!(f.opcode(), Some(USER_CONTROL_PRESSED));
        assert_eq!(f.operands(), &[0x00]);
        assert!(!f.is_broadcast());
        assert_eq!(hex(f.as_bytes()), "04:44:00");

        let poll = Frame::from_bytes(&[0x04]).expect("a poll");
        assert_eq!(poll.opcode(), None);
        assert!(poll.operands().is_empty());

        assert!(Frame::from_bytes(&[]).is_none());
        assert!(Frame::from_bytes(&[0; 17]).is_none());
        assert_eq!(Frame::new(4, 0, 0x47, &[b'x'; 20]).as_bytes().len(), 16);
    }

    #[test]
    fn builders_byte_for_byte() {
        // Playback 1 at 1.0.0.0
        assert_eq!(
            active_source(4, 0x1000).as_bytes(),
            &[0x4f, 0x82, 0x10, 0x00]
        );
        assert_eq!(
            report_power_status(4, 0, POWER_STATUS_ON).as_bytes(),
            &[0x40, 0x90, 0x00]
        );
        assert_eq!(
            feature_abort(4, 0, VENDOR_COMMAND, ABORT_UNRECOGNIZED_OP).as_bytes(),
            &[0x40, 0x00, 0x89, 0x00]
        );
        assert_eq!(
            menu_status(4, 0, MENU_STATE_ACTIVATED).as_bytes(),
            &[0x40, 0x8e, 0x00]
        );
        assert_eq!(
            deck_status(4, 0, DECK_INFO_PLAY).as_bytes(),
            &[0x40, 0x1b, 0x11]
        );
        // Playback 3, and Recording 1 (TERN_CEC_DEVICE_TYPE=recording)
        assert_eq!(
            active_source(11, 0x1000).as_bytes(),
            &[0xbf, 0x82, 0x10, 0x00]
        );
        assert_eq!(
            active_source(1, 0x1000).as_bytes(),
            &[0x1f, 0x82, 0x10, 0x00]
        );
    }

    #[test]
    fn physical_addresses() {
        assert_eq!(phys_addr(&[0x12, 0x34]), Some(0x1234));
        assert_eq!(phys_addr(&[0x12]), None);
        assert_eq!(pa_text(0x1200), "1.2.0.0");
        assert_eq!(pa_text(0xffff), "invalid");
        // the TV and a switch at 1.0.0.0 are above a box at 1.2.0.0, not beside it
        assert!(is_ancestor(0x0000, 0x1200));
        assert!(is_ancestor(0x1000, 0x1200));
        assert!(!is_ancestor(0x1200, 0x1200));
        assert!(!is_ancestor(0x2000, 0x1200));
        assert!(!is_ancestor(0x1300, 0x1200));
        assert!(!is_ancestor(0x1210, 0x1200));
        assert!(!is_ancestor(0xffff, 0x1200));
        assert!(!is_ancestor(0x0000, 0x0000));
        // the switch (or the TV) each address is an input of
        assert_eq!(parent(0x1230), Some(0x1200));
        assert_eq!(parent(0x1234), Some(0x1230));
        assert_eq!(parent(0x1200), Some(0x1000));
        assert_eq!(parent(0x2000), Some(0x0000));
        assert_eq!(parent(0x0000), None);
        assert_eq!(parent(0xffff), None);
    }

    #[test]
    fn descriptions_for_the_journal() {
        let d = |b: &[u8]| describe(&Frame::from_bytes(b).expect("frame"));
        assert_eq!(
            d(&[0x04, 0x44, 0x00]),
            "TV(0) -> Playback 1(4): User Control Pressed: Select (0x00)"
        );
        assert_eq!(
            d(&[0x04, 0x45]),
            "TV(0) -> Playback 1(4): User Control Released"
        );
        assert_eq!(
            d(&[0x01, 0x44, 0x00]),
            "TV(0) -> Recording 1(1): User Control Pressed: Select (0x00)"
        );
        assert_eq!(d(&[0x0f, 0x36]), "TV(0) -> all: Standby");
        assert_eq!(
            d(&[0x0f, 0x86, 0x10, 0x00]),
            "TV(0) -> all: Set Stream Path: 1.0.0.0"
        );
        assert_eq!(
            d(&[0x0f, 0x80, 0x00, 0x00, 0x10, 0x00]),
            "TV(0) -> all: Routing Change: 0.0.0.0 to 1.0.0.0"
        );
        assert_eq!(
            d(&[0x40, 0x00, 0x89, 0x00]),
            "Playback 1(4) -> TV(0): Feature Abort: Vendor Command (0x89): unrecognized opcode"
        );
        assert_eq!(
            d(&[0x40, 0x90, 0x00]),
            "Playback 1(4) -> TV(0): Report Power Status: on"
        );
        assert_eq!(
            d(&[0x80, 0x1b, 0x14]),
            "Playback 2(8) -> TV(0): Deck Status: still"
        );
        assert_eq!(d(&[0x04]), "TV(0) -> Playback 1(4): poll");
        assert_eq!(
            d(&[0x0f, 0x87, 0x00, 0x00, 0xf0]),
            "TV(0) -> all: Device Vendor ID: 0x0000f0"
        );
        assert_eq!(
            d(&[0x04, 0x47, b'T', b'V']),
            "TV(0) -> Playback 1(4): Set OSD Name: \"TV\""
        );
        assert_eq!(d(&[0x04, 0xe7]), "TV(0) -> Playback 1(4): opcode 0xe7");
        assert_eq!(
            d(&[0x0f, 0x84, 0x00, 0x00, 0x00]),
            "TV(0) -> all: Report Physical Address: 0.0.0.0, device type 0"
        );
    }
}
