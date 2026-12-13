// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The keys the program acts on, whatever sent them: a USB keyboard (evdev) or the TV's remote
//! (CEC). `tern-input` maps both onto these; the UI never sees a scan code or a CEC UI command.
//! `shell-dev` owns this module (docs/tern-shell/architecture.md).

use std::fmt;

/// A key, by what it means rather than where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    /// OK on a remote, Enter on a keyboard.
    Select,
    /// Back (Return) on a remote, Escape or Backspace on a keyboard.
    Back,
    Play,
    Pause,
    PlayPause,
    Stop,
    FastForward,
    Rewind,
    /// Next (skip forward), as on a remote's ⏭ key.
    SkipForward,
    /// Previous (skip back), as on a remote's ⏮ key.
    SkipBackward,
    /// A digit key, 0 to 9; built with [`Key::number`].
    Number(u8),
    Red,
    Green,
    Yellow,
    Blue,
    ChannelUp,
    ChannelDown,
    PageUp,
    PageDown,
    /// A menu key (root, setup, contents or top menu on a remote).
    Menu,
    /// Info (display information).
    Info,
    /// Steps through the subtitles: off, forced only, each track (the remote's subtitle key,
    /// or a colour key).
    Subtitle,
    /// Steps through the audio tracks.
    Audio,
    /// Exit, where a remote or keyboard has one apart from Back.
    Exit,
    /// A power key forwarded by the TV (power, power toggle, on or off).
    Power,
}

impl Key {
    /// The digit key `n`, for 0 to 9; `None` for anything else.
    pub fn number(n: u8) -> Option<Key> {
        (n <= 9).then_some(Key::Number(n))
    }

    /// True for the power keys, which don't count as the user using the box (ADR-0007: the
    /// TV's first remote key other than a power key marks the box as the TV's source).
    pub fn is_power(self) -> bool {
        self == Key::Power
    }

    /// The key's name for logs.
    pub fn name(self) -> &'static str {
        match self {
            Key::Up => "Up",
            Key::Down => "Down",
            Key::Left => "Left",
            Key::Right => "Right",
            Key::Select => "Select",
            Key::Back => "Back",
            Key::Play => "Play",
            Key::Pause => "Pause",
            Key::PlayPause => "Play/Pause",
            Key::Stop => "Stop",
            Key::FastForward => "Fast forward",
            Key::Rewind => "Rewind",
            Key::SkipForward => "Skip forward",
            Key::SkipBackward => "Skip backward",
            Key::Number(n) => match n {
                0 => "0",
                1 => "1",
                2 => "2",
                3 => "3",
                4 => "4",
                5 => "5",
                6 => "6",
                7 => "7",
                8 => "8",
                9 => "9",
                _ => "Number",
            },
            Key::Red => "Red",
            Key::Green => "Green",
            Key::Yellow => "Yellow",
            Key::Blue => "Blue",
            Key::ChannelUp => "Channel up",
            Key::ChannelDown => "Channel down",
            Key::PageUp => "Page up",
            Key::PageDown => "Page down",
            Key::Menu => "Menu",
            Key::Info => "Info",
            Key::Subtitle => "Subtitle",
            Key::Audio => "Audio",
            Key::Exit => "Exit",
            Key::Power => "Power",
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What happened to a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyState {
    Pressed,
    /// Held: the kernel's autorepeat on a keyboard, a repeated press from the TV.
    Repeated,
    Released,
}

impl KeyState {
    /// True for a press and its repeats: the states a UI acts on.
    pub fn is_down(self) -> bool {
        matches!(self, KeyState::Pressed | KeyState::Repeated)
    }

    pub fn name(self) -> &'static str {
        match self {
            KeyState::Pressed => "pressed",
            KeyState::Repeated => "repeated",
            KeyState::Released => "released",
        }
    }
}

impl fmt::Display for KeyState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_digits_only() {
        for n in 0..=9 {
            assert_eq!(Key::number(n), Some(Key::Number(n)));
            assert_eq!(Key::Number(n).name(), n.to_string());
        }
        assert_eq!(Key::number(10), None);
        assert_eq!(Key::number(255), None);
    }

    #[test]
    fn only_power_is_power() {
        assert!(Key::Power.is_power());
        for key in [Key::Select, Key::Back, Key::Stop, Key::Exit, Key::Menu] {
            assert!(!key.is_power());
        }
    }

    #[test]
    fn states() {
        assert!(KeyState::Pressed.is_down());
        assert!(KeyState::Repeated.is_down());
        assert!(!KeyState::Released.is_down());
        assert_eq!(
            format!("{} {}", Key::PlayPause, KeyState::Repeated),
            "Play/Pause repeated"
        );
    }
}
