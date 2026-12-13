// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Input: keys by what they mean, whatever sent them (a USB keyboard or the TV's remote over
//! CEC). The core maps both onto these named actions; what a key does is the UI's.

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
    /// Next (skip forward), a remote's ⏭ key.
    SkipForward,
    /// Previous (skip back), a remote's ⏮ key.
    SkipBackward,
    /// A digit key, 0 to 9 ([`Digit`] holds no other); [`Key::number`] makes one from a
    /// number.
    Number(Digit),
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
    /// The subtitle key (a remote's, or a keyboard's).
    Subtitle,
    /// The audio-track key.
    Audio,
    /// Exit, where a remote or keyboard has one apart from Back.
    Exit,
    /// A power key the TV forwarded (power, power toggle, on or off).
    Power,
}

impl Key {
    /// Every key the core sends, each digit on its own.
    pub const ALL: [Key; 38] = [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Select,
        Key::Back,
        Key::Play,
        Key::Pause,
        Key::PlayPause,
        Key::Stop,
        Key::FastForward,
        Key::Rewind,
        Key::SkipForward,
        Key::SkipBackward,
        Key::Number(Digit(0)),
        Key::Number(Digit(1)),
        Key::Number(Digit(2)),
        Key::Number(Digit(3)),
        Key::Number(Digit(4)),
        Key::Number(Digit(5)),
        Key::Number(Digit(6)),
        Key::Number(Digit(7)),
        Key::Number(Digit(8)),
        Key::Number(Digit(9)),
        Key::Red,
        Key::Green,
        Key::Yellow,
        Key::Blue,
        Key::ChannelUp,
        Key::ChannelDown,
        Key::PageUp,
        Key::PageDown,
        Key::Menu,
        Key::Info,
        Key::Subtitle,
        Key::Audio,
        Key::Exit,
        Key::Power,
    ];

    /// The digit key `n`, for 0 to 9; `None` for anything else.
    pub fn number(n: u8) -> Option<Key> {
        Digit::new(n).map(Key::Number)
    }

    /// The key's identifier: lowercase, words joined by `-` ("play-pause", "channel-up"), a
    /// digit as itself ("7"); stable, for key maps and logs, not words for a screen.
    /// [`Key::from_name`] reads it back.
    pub fn name(self) -> &'static str {
        match self {
            Key::Up => "up",
            Key::Down => "down",
            Key::Left => "left",
            Key::Right => "right",
            Key::Select => "select",
            Key::Back => "back",
            Key::Play => "play",
            Key::Pause => "pause",
            Key::PlayPause => "play-pause",
            Key::Stop => "stop",
            Key::FastForward => "fast-forward",
            Key::Rewind => "rewind",
            Key::SkipForward => "skip-forward",
            Key::SkipBackward => "skip-backward",
            Key::Number(d) => DIGIT_NAMES[usize::from(d.get())],
            Key::Red => "red",
            Key::Green => "green",
            Key::Yellow => "yellow",
            Key::Blue => "blue",
            Key::ChannelUp => "channel-up",
            Key::ChannelDown => "channel-down",
            Key::PageUp => "page-up",
            Key::PageDown => "page-down",
            Key::Menu => "menu",
            Key::Info => "info",
            Key::Subtitle => "subtitle",
            Key::Audio => "audio",
            Key::Exit => "exit",
            Key::Power => "power",
        }
    }

    /// The key named `name` ([`Key::name`]), exactly as written there.
    pub fn from_name(name: &str) -> Option<Key> {
        Key::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// The digits' names, by value ([`Key::name`]).
const DIGIT_NAMES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// A digit key's number: 0 to 9, checked when made, so a [`Key::Number`] is always a key the
/// core can send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digit(u8);

impl Digit {
    /// `n` as a digit, for 0 to 9; `None` for anything else.
    pub const fn new(n: u8) -> Option<Digit> {
        if n <= 9 { Some(Digit(n)) } else { None }
    }

    /// Its value, 0 to 9.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// What happened to a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyState {
    Pressed,
    /// Held: a keyboard's autorepeat, or the TV repeating a held remote key.
    Repeated,
    Released,
}

impl KeyState {
    pub const ALL: [KeyState; 3] = [KeyState::Pressed, KeyState::Repeated, KeyState::Released];

    /// A press or its repeats: the states a UI acts on.
    pub fn is_down(self) -> bool {
        matches!(self, KeyState::Pressed | KeyState::Repeated)
    }

    /// Its identifier ("pressed", "repeated", "released"), as [`Key::name`].
    pub fn name(self) -> &'static str {
        match self {
            KeyState::Pressed => "pressed",
            KeyState::Repeated => "repeated",
            KeyState::Released => "released",
        }
    }

    pub fn from_name(name: &str) -> Option<KeyState> {
        KeyState::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// A key's event. A struct, so what a later step adds (the key's source, its raw code, the
/// time) comes as fields: a UI reads the fields it uses by name and is untouched by the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyEvent {
    pub key: Key,
    pub state: KeyState,
}

impl KeyEvent {
    pub fn new(key: Key, state: KeyState) -> KeyEvent {
        KeyEvent { key, state }
    }
}

/// What the input devices tell a UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InputEvent {
    /// A key from a keyboard or from the TV's remote.
    Key(KeyEvent),
}

impl InputEvent {
    /// A key's event.
    pub fn key(key: Key, state: KeyState) -> InputEvent {
        InputEvent::Key(KeyEvent::new(key, state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_key_s_name_reads_back_as_the_key() {
        for key in Key::ALL {
            assert_eq!(Key::from_name(key.name()), Some(key), "{key:?}");
        }
        let names: HashSet<&str> = Key::ALL.iter().map(|k| k.name()).collect();
        assert_eq!(names.len(), Key::ALL.len(), "no two keys share a name");
        let keys: HashSet<Key> = Key::ALL.into_iter().collect();
        assert_eq!(keys.len(), Key::ALL.len(), "each key once");
        for state in KeyState::ALL {
            assert_eq!(KeyState::from_name(state.name()), Some(state));
        }
    }

    #[test]
    fn names_are_identifiers_not_words() {
        for key in Key::ALL {
            let name = key.name();
            assert!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && !name.starts_with('-')
                    && !name.ends_with('-'),
                "{name:?}"
            );
        }
        assert_eq!(Key::PlayPause.name(), "play-pause");
        assert_eq!(Key::number(7).map(Key::name), Some("7"));
        // only the identifier, exactly
        for unknown in [
            "",
            "Play/Pause",
            "PLAY",
            "Play",
            " play",
            "number",
            "10",
            "pressed",
        ] {
            assert_eq!(Key::from_name(unknown), None, "{unknown:?}");
        }
        assert_eq!(KeyState::from_name("Pressed"), None);
    }

    #[test]
    fn digits_only_from_0_to_9() {
        for n in 0..=9 {
            let digit = Digit::new(n).map(Digit::get);
            assert_eq!(digit, Some(n));
            let key = Key::number(n);
            assert_eq!(key.map(Key::name), Some(DIGIT_NAMES[usize::from(n)]));
            assert!(key.is_some_and(|k| Key::ALL.contains(&k)), "{n}");
        }
        // nothing above 9 can be made, so no key the core can't send
        for n in [10, 42, u8::MAX] {
            assert_eq!(Digit::new(n), None);
            assert_eq!(Key::number(n), None);
        }
        let digits = Key::ALL
            .iter()
            .filter(|k| matches!(k, Key::Number(_)))
            .count();
        assert_eq!(digits, 10);
    }

    #[test]
    fn down_is_a_press_or_its_repeat() {
        assert!(KeyState::Pressed.is_down() && KeyState::Repeated.is_down());
        assert!(!KeyState::Released.is_down());
        assert_eq!(
            InputEvent::key(Key::Select, KeyState::Pressed),
            InputEvent::Key(KeyEvent {
                key: Key::Select,
                state: KeyState::Pressed
            })
        );
    }
}
