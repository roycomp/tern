// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The display: what it did that a UI has to answer.

/// What the display did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DisplayEvent {
    /// The TV changed (a new EDID after a hot-plug) and no longer takes the mode the playing
    /// file is shown in: the file can't stay. The screen goes back to the new TV's UI mode
    /// once the file stops.
    PlayingModeGone,
}
