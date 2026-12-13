// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The TV, as the core learns it over CEC on HDMI0. The box follows the TV (ADR-0007): these
//! say what the TV did; the core never turns the TV on or takes its input by itself.

/// What the TV did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TvEvent {
    /// The TV went to standby (its Standby message, or it reported its power as standby).
    Standby,
    /// The TV showed it is on again: it reported its power as on or turning on, asked for
    /// the active source, or routed its input to the box.
    On,
    /// The box became the TV's source: the TV selected its input, or sent the first remote
    /// key that isn't a power key.
    SourceSelected,
    /// Another device became the TV's source, or the TV went to standby while the box was it.
    SourceLost,
}
