// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What `tern-input` reports to the main loop: keys from keyboards and the TV's remote, and
//! what the TV says over CEC. The box follows the TV: these events say what the TV
//! did; the box never turns the TV on or takes its input by itself. `shell-dev` owns this
//! module (docs/tern-shell/architecture.md).

use std::fmt;

use crate::key::{Key, KeyState};

/// One input event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// A key from a keyboard or from the TV's remote.
    Key { key: Key, state: KeyState },
    /// The TV went to standby (its Standby message, or it reported its power as standby).
    TvStandby,
    /// The TV showed it is on again: it reported its power as on or turning on, asked for the
    /// active source, or routed its input to the box.
    TvOn,
    /// The box became the TV's source: the TV selected its input (Set Stream Path, Routing
    /// Change or Routing Information to the box's address), or the TV sent the first remote
    /// key that isn't a power key.
    SourceSelected,
    /// Another device became the TV's source, or the TV went to standby while the box was it.
    SourceLost,
}

impl Event {
    pub fn key(key: Key, state: KeyState) -> Event {
        Event::Key { key, state }
    }

    /// True for anything the user did on purpose (a key that isn't a power key), which keeps
    /// the box awake during the settle delay before a sleep with the TV (the box doesn't sleep
    /// yet: docs/considerations.md, "Sleep with the TV").
    pub fn is_user_activity(&self) -> bool {
        matches!(self, Event::Key { key, state } if state.is_down() && !key.is_power())
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Event::Key { key, state } => write!(f, "key {key} {state}"),
            Event::TvStandby => f.write_str("TV standby"),
            Event::TvOn => f.write_str("TV on"),
            Event::SourceSelected => f.write_str("source selected"),
            Event::SourceLost => f.write_str("source lost"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_for_logs() {
        assert_eq!(
            Event::key(Key::Select, KeyState::Pressed).to_string(),
            "key Select pressed"
        );
        assert_eq!(Event::TvStandby.to_string(), "TV standby");
        assert_eq!(Event::TvOn.to_string(), "TV on");
        assert_eq!(Event::SourceSelected.to_string(), "source selected");
        assert_eq!(Event::SourceLost.to_string(), "source lost");
    }

    #[test]
    fn user_activity_is_a_key_down_but_not_power() {
        assert!(Event::key(Key::Down, KeyState::Pressed).is_user_activity());
        assert!(Event::key(Key::Down, KeyState::Repeated).is_user_activity());
        assert!(!Event::key(Key::Down, KeyState::Released).is_user_activity());
        assert!(!Event::key(Key::Power, KeyState::Pressed).is_user_activity());
        assert!(!Event::TvOn.is_user_activity());
        assert!(!Event::SourceSelected.is_user_activity());
    }
}
