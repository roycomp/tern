// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The TV remote's keys over CEC: UI command codes (`CEC_OP_UI_CMD_*` in the kernel's
//! `linux/cec.h`) mapped to Tern's keys, and the press, hold and release of one key.
//!
//! The kernel's own CEC remote-control input device is not built (`CONFIG_MEDIA_CEC_RC` is
//! off), so Tern does what it would: a TV resends User Control Pressed about every 400 to
//! 500 ms while a key is held, and some TVs never send User Control Released, so a key is
//! released after `RELEASE_TIMEOUT` without a repeat (libcec uses 500 ms, its
//! `CEC_BUTTON_TIMEOUT`; the CEC specification's follower safety timeout is 550 ms).

use std::time::Duration;

use tern_core::event::Event;
use tern_core::key::{Key, KeyState};

/// How long a key counts as held without a repeated press.
pub const RELEASE_TIMEOUT: Duration = Duration::from_millis(550);

/// The key a UI command means; None for commands Tern doesn't use (volume, which the TV or
/// the sound system handles, tuning, recording, diagonals and the like).
pub fn ui_command_key(cmd: u8) -> Option<Key> {
    Some(match cmd {
        0x00 => Key::Select,
        0x01 => Key::Up,
        0x02 => Key::Down,
        0x03 => Key::Left,
        0x04 => Key::Right,
        // root menu, setup menu, contents menu, favorite menu
        0x09..=0x0c => Key::Menu,
        // "Exit" in CEC 1.4, "Back" in 2.0: the remote's Back or Return key
        0x0d => Key::Back,
        // media top menu, media context-sensitive menu
        0x10 | 0x11 => Key::Menu,
        0x20..=0x29 => Key::Number(cmd - 0x20),
        0x2b => Key::Select, // Enter
        0x30 => Key::ChannelUp,
        0x31 => Key::ChannelDown,
        0x35 => Key::Info, // display information
        0x37 => Key::PageUp,
        0x38 => Key::PageDown,
        0x40 => Key::Power,
        0x44 => Key::Play,
        0x45 => Key::Stop,
        0x46 => Key::Pause,
        0x48 => Key::Rewind,
        0x49 => Key::FastForward,
        0x4b => Key::SkipForward,  // "Forward" in 1.4
        0x4c => Key::SkipBackward, // "Backward" in 1.4
        0x51 => Key::Subtitle,     // sub picture
        0x60 => Key::Play,         // play function
        0x61 => Key::PlayPause,    // pause-play function
        0x64 => Key::Stop,         // stop function
        0x6b..=0x6d => Key::Power, // power toggle, off and on functions
        0x71 => Key::Blue,         // F1
        0x72 => Key::Red,          // F2
        0x73 => Key::Green,        // F3
        0x74 => Key::Yellow,       // F4
        _ => return None,
    })
}

/// The UI command's name in the CEC specification, for the logs.
pub fn ui_command_name(cmd: u8) -> &'static str {
    match cmd {
        0x00 => "Select",
        0x01 => "Up",
        0x02 => "Down",
        0x03 => "Left",
        0x04 => "Right",
        0x05 => "Right-Up",
        0x06 => "Right-Down",
        0x07 => "Left-Up",
        0x08 => "Left-Down",
        0x09 => "Root Menu",
        0x0a => "Setup Menu",
        0x0b => "Contents Menu",
        0x0c => "Favorite Menu",
        0x0d => "Back",
        0x10 => "Media Top Menu",
        0x11 => "Media Context-sensitive Menu",
        0x1d => "Number Entry Mode",
        0x1e => "Number 11",
        0x1f => "Number 12",
        0x20 => "Number 0",
        0x21 => "Number 1",
        0x22 => "Number 2",
        0x23 => "Number 3",
        0x24 => "Number 4",
        0x25 => "Number 5",
        0x26 => "Number 6",
        0x27 => "Number 7",
        0x28 => "Number 8",
        0x29 => "Number 9",
        0x2a => "Dot",
        0x2b => "Enter",
        0x2c => "Clear",
        0x2f => "Next Favorite",
        0x30 => "Channel Up",
        0x31 => "Channel Down",
        0x32 => "Previous Channel",
        0x33 => "Sound Select",
        0x34 => "Input Select",
        0x35 => "Display Information",
        0x36 => "Help",
        0x37 => "Page Up",
        0x38 => "Page Down",
        0x40 => "Power",
        0x41 => "Volume Up",
        0x42 => "Volume Down",
        0x43 => "Mute",
        0x44 => "Play",
        0x45 => "Stop",
        0x46 => "Pause",
        0x47 => "Record",
        0x48 => "Rewind",
        0x49 => "Fast Forward",
        0x4a => "Eject",
        0x4b => "Skip Forward",
        0x4c => "Skip Backward",
        0x4d => "Stop-Record",
        0x4e => "Pause-Record",
        0x50 => "Angle",
        0x51 => "Sub Picture",
        0x52 => "Video on Demand",
        0x53 => "Electronic Program Guide",
        0x54 => "Timer Programming",
        0x55 => "Initial Configuration",
        0x56 => "Select Broadcast Type",
        0x57 => "Select Sound Presentation",
        0x58 => "Audio Description",
        0x59 => "Internet",
        0x5a => "3D Mode",
        0x60 => "Play Function",
        0x61 => "Pause-Play Function",
        0x62 => "Record Function",
        0x63 => "Pause-Record Function",
        0x64 => "Stop Function",
        0x65 => "Mute Function",
        0x66 => "Restore Volume Function",
        0x67 => "Tune Function",
        0x68 => "Select Media Function",
        0x69 => "Select A/V Input Function",
        0x6a => "Select Audio Input Function",
        0x6b => "Power Toggle Function",
        0x6c => "Power Off Function",
        0x6d => "Power On Function",
        0x71 => "F1 (Blue)",
        0x72 => "F2 (Red)",
        0x73 => "F3 (Green)",
        0x74 => "F4 (Yellow)",
        0x75 => "F5",
        0x76 => "Data",
        _ => "unknown",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    cmd: u8,
    key: Key,
    until: Duration,
}

/// The one remote key held at a time: presses, repeats and releases, with the release a TV
/// may never send made up after `RELEASE_TIMEOUT`.
#[derive(Clone, Debug, Default)]
pub struct KeyTracker {
    held: Option<Held>,
}

impl KeyTracker {
    /// A User Control Pressed with `cmd` (mapped to `key`) at `now`.
    pub fn press(&mut self, cmd: u8, key: Key, now: Duration) -> Vec<Event> {
        let mut out = self.expire(now);
        let until = now + RELEASE_TIMEOUT;
        match self.held {
            Some(held) if held.cmd == cmd => {
                out.push(Event::key(key, KeyState::Repeated));
            }
            Some(held) => {
                // another key without a release between: the first one is let go
                out.push(Event::key(held.key, KeyState::Released));
                out.push(Event::key(key, KeyState::Pressed));
            }
            None => out.push(Event::key(key, KeyState::Pressed)),
        }
        self.held = Some(Held { cmd, key, until });
        out
    }

    /// A User Control Released, or a press of a key Tern doesn't map, which also ends a hold.
    pub fn release(&mut self) -> Vec<Event> {
        match self.held.take() {
            Some(held) => vec![Event::key(held.key, KeyState::Released)],
            None => Vec::new(),
        }
    }

    /// Releases a key whose repeats stopped coming.
    pub fn expire(&mut self, now: Duration) -> Vec<Event> {
        match self.held {
            Some(held) if now >= held.until => self.release(),
            _ => Vec::new(),
        }
    }

    pub fn deadline(&self) -> Option<Duration> {
        self.held.map(|h| h.until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn remote_keys_map_onto_tern_keys() {
        assert_eq!(ui_command_key(0x00), Some(Key::Select));
        assert_eq!(ui_command_key(0x01), Some(Key::Up));
        assert_eq!(ui_command_key(0x02), Some(Key::Down));
        assert_eq!(ui_command_key(0x03), Some(Key::Left));
        assert_eq!(ui_command_key(0x04), Some(Key::Right));
        assert_eq!(ui_command_key(0x0d), Some(Key::Back));
        assert_eq!(ui_command_key(0x09), Some(Key::Menu));
        assert_eq!(ui_command_key(0x44), Some(Key::Play));
        assert_eq!(ui_command_key(0x45), Some(Key::Stop));
        assert_eq!(ui_command_key(0x46), Some(Key::Pause));
        assert_eq!(ui_command_key(0x48), Some(Key::Rewind));
        assert_eq!(ui_command_key(0x49), Some(Key::FastForward));
        assert_eq!(ui_command_key(0x61), Some(Key::PlayPause));
        assert_eq!(ui_command_key(0x20), Some(Key::Number(0)));
        assert_eq!(ui_command_key(0x29), Some(Key::Number(9)));
        assert_eq!(ui_command_key(0x71), Some(Key::Blue));
        assert_eq!(ui_command_key(0x72), Some(Key::Red));
        assert_eq!(ui_command_key(0x73), Some(Key::Green));
        assert_eq!(ui_command_key(0x74), Some(Key::Yellow));
        assert_eq!(ui_command_key(0x30), Some(Key::ChannelUp));
        assert_eq!(ui_command_key(0x35), Some(Key::Info));
        assert_eq!(ui_command_key(0x51), Some(Key::Subtitle));
        for power in [0x40, 0x6b, 0x6c, 0x6d] {
            assert_eq!(ui_command_key(power), Some(Key::Power));
        }
        // volume is the TV's or the sound system's
        for unused in [0x41, 0x42, 0x43, 0x05, 0x47, 0x67] {
            assert_eq!(ui_command_key(unused), None, "0x{unused:02x}");
        }
    }

    #[test]
    fn press_then_release() {
        let mut t = KeyTracker::default();
        assert_eq!(
            t.press(0x02, Key::Down, ms(1000)),
            vec![Event::key(Key::Down, KeyState::Pressed)]
        );
        assert_eq!(t.deadline(), Some(ms(1550)));
        assert_eq!(t.release(), vec![Event::key(Key::Down, KeyState::Released)]);
        assert_eq!(t.deadline(), None);
        assert!(t.release().is_empty());
    }

    #[test]
    fn a_held_key_repeats_and_times_out() {
        let mut t = KeyTracker::default();
        t.press(0x02, Key::Down, ms(0));
        // the TV resends the press while the key is held
        assert_eq!(
            t.press(0x02, Key::Down, ms(450)),
            vec![Event::key(Key::Down, KeyState::Repeated)]
        );
        assert_eq!(
            t.press(0x02, Key::Down, ms(900)),
            vec![Event::key(Key::Down, KeyState::Repeated)]
        );
        assert!(t.expire(ms(1400)).is_empty());
        // and never sends a release
        assert_eq!(
            t.expire(ms(1450)),
            vec![Event::key(Key::Down, KeyState::Released)]
        );
        assert!(t.expire(ms(5000)).is_empty());
    }

    #[test]
    fn a_late_repeat_is_a_new_press() {
        let mut t = KeyTracker::default();
        t.press(0x00, Key::Select, ms(0));
        assert_eq!(
            t.press(0x00, Key::Select, ms(700)),
            vec![
                Event::key(Key::Select, KeyState::Released),
                Event::key(Key::Select, KeyState::Pressed)
            ]
        );
    }

    #[test]
    fn another_key_releases_the_first() {
        let mut t = KeyTracker::default();
        t.press(0x01, Key::Up, ms(0));
        assert_eq!(
            t.press(0x00, Key::Select, ms(100)),
            vec![
                Event::key(Key::Up, KeyState::Released),
                Event::key(Key::Select, KeyState::Pressed)
            ]
        );
    }
}
