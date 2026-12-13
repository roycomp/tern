// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Keyboards over evdev, the pure part: which devices are keyboards (by the keys they can
//! send), what their keys mean, and the decoding of the `struct input_event` records read
//! from them. Key codes are the kernel's (`include/uapi/linux/input-event-codes.h`).
//!
//! The map follows Tern's keymap on `master` (docs/ui/design.md, "Playback"): arrows, Enter
//! as OK, Escape and Backspace as Back, Space as play/pause, plus the media keys of
//! keyboards and USB remotes. A few letters stand in for remote keys a keyboard lacks (X
//! stop, F/R fast forward and rewind, I info, M and C menu, F1 to F4 the colour keys, as
//! Kodi's keyboard map has them; T subtitles and A audio tracks, beside the remotes' own
//! subtitle and language keys).

use tern_core::event::Event;
use tern_core::key::{Key, KeyState};

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const SYN_REPORT: u16 = 0;
pub const SYN_DROPPED: u16 = 3;

const KEY_ESC: u16 = 1;
const KEY_1: u16 = 2;
const KEY_0: u16 = 11;
const KEY_BACKSPACE: u16 = 14;
const KEY_R: u16 = 19;
const KEY_T: u16 = 20;
const KEY_I: u16 = 23;
const KEY_ENTER: u16 = 28;
const KEY_A: u16 = 30;
const KEY_F: u16 = 33;
const KEY_X: u16 = 45;
const KEY_C: u16 = 46;
const KEY_M: u16 = 50;
const KEY_SPACE: u16 = 57;
const KEY_F1: u16 = 59;
const KEY_F2: u16 = 60;
const KEY_F3: u16 = 61;
const KEY_F4: u16 = 62;
const KEY_KP7: u16 = 71;
const KEY_KP8: u16 = 72;
const KEY_KP9: u16 = 73;
const KEY_KP4: u16 = 75;
const KEY_KP5: u16 = 76;
const KEY_KP6: u16 = 77;
const KEY_KP1: u16 = 79;
const KEY_KP2: u16 = 80;
const KEY_KP3: u16 = 81;
const KEY_KP0: u16 = 82;
const KEY_KPENTER: u16 = 96;
const KEY_UP: u16 = 103;
const KEY_PAGEUP: u16 = 104;
const KEY_LEFT: u16 = 105;
const KEY_RIGHT: u16 = 106;
const KEY_DOWN: u16 = 108;
const KEY_PAGEDOWN: u16 = 109;
const KEY_PAUSE: u16 = 119;
const KEY_STOP: u16 = 128;
const KEY_MENU: u16 = 139;
const KEY_BACK: u16 = 158;
const KEY_NEXTSONG: u16 = 163;
const KEY_PLAYPAUSE: u16 = 164;
const KEY_PREVIOUSSONG: u16 = 165;
const KEY_STOPCD: u16 = 166;
const KEY_REWIND: u16 = 168;
const KEY_EXIT: u16 = 174;
const KEY_PLAYCD: u16 = 200;
const KEY_PAUSECD: u16 = 201;
const KEY_PLAY: u16 = 207;
const KEY_FASTFORWARD: u16 = 208;
const KEY_OK: u16 = 0x160;
const KEY_SELECT: u16 = 0x161;
const KEY_INFO: u16 = 0x166;
const KEY_RED: u16 = 0x18e;
const KEY_GREEN: u16 = 0x18f;
const KEY_YELLOW: u16 = 0x190;
const KEY_BLUE: u16 = 0x191;
const KEY_LANGUAGE: u16 = 0x170;
const KEY_SUBTITLE: u16 = 0x172;
const KEY_CHANNELUP: u16 = 0x192;
const KEY_CHANNELDOWN: u16 = 0x193;
const KEY_NEXT: u16 = 0x197;
const KEY_PREVIOUS: u16 = 0x19c;
const KEY_CONTEXT_MENU: u16 = 0x1b6;
const KEY_NUMERIC_0: u16 = 0x200;
const KEY_NUMERIC_9: u16 = 0x209;
const KEY_ROOT_MENU: u16 = 0x26a;
const KEY_MEDIA_TOP_MENU: u16 = 0x26b;
const KEY_FASTREVERSE: u16 = 0x275;

/// The key an evdev key code means, if Tern uses it.
pub fn evdev_key(code: u16) -> Option<Key> {
    Some(match code {
        KEY_UP => Key::Up,
        KEY_DOWN => Key::Down,
        KEY_LEFT => Key::Left,
        KEY_RIGHT => Key::Right,
        KEY_ENTER | KEY_KPENTER | KEY_OK | KEY_SELECT => Key::Select,
        KEY_ESC | KEY_BACKSPACE | KEY_BACK => Key::Back,
        KEY_EXIT => Key::Exit,
        KEY_SPACE | KEY_PLAYPAUSE => Key::PlayPause,
        KEY_PLAY | KEY_PLAYCD => Key::Play,
        KEY_PAUSE | KEY_PAUSECD => Key::Pause,
        KEY_STOP | KEY_STOPCD | KEY_X => Key::Stop,
        KEY_FASTFORWARD | KEY_F => Key::FastForward,
        KEY_REWIND | KEY_FASTREVERSE | KEY_R => Key::Rewind,
        KEY_NEXTSONG | KEY_NEXT => Key::SkipForward,
        KEY_PREVIOUSSONG | KEY_PREVIOUS => Key::SkipBackward,
        KEY_PAGEUP => Key::PageUp,
        KEY_PAGEDOWN => Key::PageDown,
        KEY_CHANNELUP => Key::ChannelUp,
        KEY_CHANNELDOWN => Key::ChannelDown,
        KEY_MENU | KEY_CONTEXT_MENU | KEY_ROOT_MENU | KEY_MEDIA_TOP_MENU | KEY_M | KEY_C => {
            Key::Menu
        }
        KEY_INFO | KEY_I => Key::Info,
        KEY_SUBTITLE | KEY_T => Key::Subtitle,
        KEY_LANGUAGE | KEY_A => Key::Audio,
        KEY_RED | KEY_F1 => Key::Red,
        KEY_GREEN | KEY_F2 => Key::Green,
        KEY_YELLOW | KEY_F3 => Key::Yellow,
        KEY_BLUE | KEY_F4 => Key::Blue,
        KEY_1..=KEY_0 => Key::Number(((code - KEY_1 + 1) % 10) as u8),
        KEY_NUMERIC_0..=KEY_NUMERIC_9 => Key::Number((code - KEY_NUMERIC_0) as u8),
        KEY_KP0 => Key::Number(0),
        KEY_KP1 => Key::Number(1),
        KEY_KP2 => Key::Number(2),
        KEY_KP3 => Key::Number(3),
        KEY_KP4 => Key::Number(4),
        KEY_KP5 => Key::Number(5),
        KEY_KP6 => Key::Number(6),
        KEY_KP7 => Key::Number(7),
        KEY_KP8 => Key::Number(8),
        KEY_KP9 => Key::Number(9),
        _ => return None,
    })
}

/// The kernel's key event values: 0 release, 1 press, 2 autorepeat.
pub fn key_state(value: i32) -> Option<KeyState> {
    match value {
        0 => Some(KeyState::Released),
        1 => Some(KeyState::Pressed),
        2 => Some(KeyState::Repeated),
        _ => None,
    }
}

fn has(bits: &[u8], code: u16) -> bool {
    bits.get(code as usize / 8)
        .is_some_and(|b| b & (1 << (code % 8)) != 0)
}

/// Whether a device is one Tern reads, from its `EVIOCGBIT(EV_KEY)` bitmap: a keyboard (it
/// has A and Enter), a remote or keypad with arrows, or the media-key part of a keyboard
/// (USB keyboards often show their media keys as a second device). Mice, joysticks, the
/// Pi's power button and HDMI's own inputs don't qualify.
pub fn is_wanted_device(key_bits: &[u8]) -> bool {
    let keyboard = has(key_bits, KEY_A) && has(key_bits, KEY_ENTER);
    let arrows = has(key_bits, KEY_UP) && has(key_bits, KEY_DOWN);
    let media = [
        KEY_PLAYPAUSE,
        KEY_PLAY,
        KEY_PLAYCD,
        KEY_STOPCD,
        KEY_OK,
        KEY_SELECT,
    ]
    .iter()
    .any(|&k| has(key_bits, k));
    keyboard || arrows || media
}

/// Whether the device's event-type bitmap (`EVIOCGBIT(0)`) has key events.
pub fn has_key_events(type_bits: &[u8]) -> bool {
    has(type_bits, EV_KEY)
}

/// One `struct input_event` record, without its timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawEvent {
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

/// The size of `struct input_event` on 64-bit Linux (a 16-byte timeval, then type, code and
/// value), the layout of x86_64 and aarch64.
pub const INPUT_EVENT_SIZE: usize = 24;

/// Splits bytes read from an evdev device into records; a partial record at the end (which
/// the kernel never produces) is dropped.
pub fn parse_events(bytes: &[u8]) -> impl Iterator<Item = RawEvent> + '_ {
    bytes
        .as_chunks::<INPUT_EVENT_SIZE>()
        .0
        .iter()
        .map(|r| RawEvent {
            kind: u16::from_ne_bytes([r[16], r[17]]),
            code: u16::from_ne_bytes([r[18], r[19]]),
            value: i32::from_ne_bytes([r[20], r[21], r[22], r[23]]),
        })
}

/// Turns one device's records into Tern's key events. After SYN_DROPPED (the kernel's
/// buffer overflowed) it drops records up to the next SYN_REPORT, as the evdev
/// documentation asks.
#[derive(Clone, Debug, Default)]
pub struct Decoder {
    dropping: bool,
}

impl Decoder {
    pub fn feed(&mut self, ev: RawEvent) -> Option<Event> {
        if ev.kind == EV_SYN {
            match ev.code {
                SYN_DROPPED => self.dropping = true,
                SYN_REPORT => self.dropping = false,
                _ => {}
            }
            return None;
        }
        if self.dropping || ev.kind != EV_KEY {
            return None;
        }
        let key = evdev_key(ev.code)?;
        let state = key_state(ev.value)?;
        Some(Event::key(key, state))
    }

    pub fn is_dropping(&self) -> bool {
        self.dropping
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `struct input_event` as the kernel writes it on a 64-bit machine.
    fn record(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut r = vec![0u8; INPUT_EVENT_SIZE];
        r[0..8].copy_from_slice(&1_700_000_000i64.to_ne_bytes());
        r[8..16].copy_from_slice(&123_456i64.to_ne_bytes());
        r[16..18].copy_from_slice(&kind.to_ne_bytes());
        r[18..20].copy_from_slice(&code.to_ne_bytes());
        r[20..24].copy_from_slice(&value.to_ne_bytes());
        r
    }

    fn decode(records: &[(u16, u16, i32)]) -> Vec<Event> {
        let bytes: Vec<u8> = records
            .iter()
            .flat_map(|&(t, c, v)| record(t, c, v))
            .collect();
        let mut d = Decoder::default();
        parse_events(&bytes).filter_map(|e| d.feed(e)).collect()
    }

    const EV_MSC: u16 = 4;
    const MSC_SCAN: u16 = 4;

    #[test]
    fn a_recorded_keyboard_sequence() {
        // what a USB keyboard sends for Down held for two repeats, then Enter: each key a
        // scan code (EV_MSC), the key, and a report
        let events = decode(&[
            (EV_MSC, MSC_SCAN, 0x70051),
            (EV_KEY, KEY_DOWN, 1),
            (EV_SYN, SYN_REPORT, 0),
            (EV_KEY, KEY_DOWN, 2),
            (EV_SYN, SYN_REPORT, 1),
            (EV_KEY, KEY_DOWN, 2),
            (EV_SYN, SYN_REPORT, 1),
            (EV_MSC, MSC_SCAN, 0x70051),
            (EV_KEY, KEY_DOWN, 0),
            (EV_SYN, SYN_REPORT, 0),
            (EV_MSC, MSC_SCAN, 0x70028),
            (EV_KEY, KEY_ENTER, 1),
            (EV_SYN, SYN_REPORT, 0),
            (EV_KEY, KEY_ENTER, 0),
            (EV_SYN, SYN_REPORT, 0),
        ]);
        assert_eq!(
            events,
            vec![
                Event::key(Key::Down, KeyState::Pressed),
                Event::key(Key::Down, KeyState::Repeated),
                Event::key(Key::Down, KeyState::Repeated),
                Event::key(Key::Down, KeyState::Released),
                Event::key(Key::Select, KeyState::Pressed),
                Event::key(Key::Select, KeyState::Released),
            ]
        );
    }

    #[test]
    fn modifiers_and_unknown_keys_are_ignored() {
        const KEY_LEFTSHIFT: u16 = 42;
        const KEY_Q: u16 = 16;
        let events = decode(&[
            (EV_KEY, KEY_LEFTSHIFT, 1),
            (EV_KEY, KEY_Q, 1),
            (EV_SYN, SYN_REPORT, 0),
            (EV_KEY, KEY_Q, 0),
            (EV_KEY, KEY_LEFTSHIFT, 0),
            (EV_SYN, SYN_REPORT, 0),
        ]);
        assert!(events.is_empty());
    }

    #[test]
    fn a_dropped_buffer_is_skipped_to_the_next_report() {
        let events = decode(&[
            (EV_KEY, KEY_UP, 1),
            (EV_SYN, SYN_DROPPED, 0),
            (EV_KEY, KEY_UP, 0),
            (EV_KEY, KEY_DOWN, 1),
            (EV_SYN, SYN_REPORT, 0),
            (EV_KEY, KEY_LEFT, 1),
        ]);
        assert_eq!(
            events,
            vec![
                Event::key(Key::Up, KeyState::Pressed),
                Event::key(Key::Left, KeyState::Pressed)
            ]
        );
    }

    #[test]
    fn the_keyboard_map() {
        let k = |c| evdev_key(c);
        assert_eq!(k(KEY_UP), Some(Key::Up));
        assert_eq!(k(KEY_DOWN), Some(Key::Down));
        assert_eq!(k(KEY_LEFT), Some(Key::Left));
        assert_eq!(k(KEY_RIGHT), Some(Key::Right));
        assert_eq!(k(KEY_ENTER), Some(Key::Select));
        assert_eq!(k(KEY_KPENTER), Some(Key::Select));
        assert_eq!(k(KEY_ESC), Some(Key::Back));
        assert_eq!(k(KEY_BACKSPACE), Some(Key::Back));
        assert_eq!(k(KEY_SPACE), Some(Key::PlayPause));
        assert_eq!(k(KEY_PLAYPAUSE), Some(Key::PlayPause));
        assert_eq!(k(KEY_STOPCD), Some(Key::Stop));
        assert_eq!(k(KEY_X), Some(Key::Stop));
        assert_eq!(k(KEY_NEXTSONG), Some(Key::SkipForward));
        assert_eq!(k(KEY_PREVIOUSSONG), Some(Key::SkipBackward));
        assert_eq!(k(KEY_FASTFORWARD), Some(Key::FastForward));
        assert_eq!(k(KEY_REWIND), Some(Key::Rewind));
        assert_eq!(k(KEY_1), Some(Key::Number(1)));
        assert_eq!(k(KEY_0), Some(Key::Number(0)));
        assert_eq!(k(KEY_KP5), Some(Key::Number(5)));
        assert_eq!(k(KEY_NUMERIC_9), Some(Key::Number(9)));
        assert_eq!(k(KEY_F1), Some(Key::Red));
        assert_eq!(k(KEY_BLUE), Some(Key::Blue));
        assert_eq!(k(KEY_OK), Some(Key::Select));
        assert_eq!(k(KEY_BACK), Some(Key::Back));
        assert_eq!(k(KEY_INFO), Some(Key::Info));
        assert_eq!(k(KEY_SUBTITLE), Some(Key::Subtitle));
        assert_eq!(k(KEY_T), Some(Key::Subtitle));
        assert_eq!(k(KEY_LANGUAGE), Some(Key::Audio));
        assert_eq!(k(KEY_A), Some(Key::Audio));
        assert_eq!(k(116), None, "KEY_POWER: the Pi's power button is logind's");
        assert_eq!(k(113), None, "KEY_MUTE");
        assert_eq!(key_state(3), None);
    }

    fn bits(codes: &[u16]) -> Vec<u8> {
        let mut b = vec![0u8; 96];
        for &c in codes {
            b[c as usize / 8] |= 1 << (c % 8);
        }
        b
    }

    #[test]
    fn which_devices_are_read() {
        // a USB keyboard
        assert!(is_wanted_device(&bits(&[
            KEY_ESC, KEY_A, KEY_ENTER, KEY_UP, KEY_DOWN, KEY_SPACE
        ])));
        // its media-key interface ("Consumer Control")
        assert!(is_wanted_device(&bits(&[
            KEY_PLAYPAUSE,
            KEY_NEXTSONG,
            115,
            114
        ])));
        // a USB remote
        assert!(is_wanted_device(&bits(&[
            KEY_UP, KEY_DOWN, KEY_LEFT, KEY_RIGHT, KEY_OK, KEY_BACK
        ])));
        // a mouse: buttons only
        assert!(!is_wanted_device(&bits(&[0x110, 0x111, 0x112])));
        // the Pi 5's power button (gpio-keys, KEY_POWER)
        assert!(!is_wanted_device(&bits(&[116])));
        // a gamepad: BTN_SOUTH and friends
        assert!(!is_wanted_device(&bits(&[0x130, 0x131, 0x133, 0x134])));
        assert!(has_key_events(&[0b10]));
        assert!(!has_key_events(&[0b01]));
        assert!(!is_wanted_device(&[]));
    }
}
