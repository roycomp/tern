// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Demuxing, video decoding (HEVC in hardware, the rest in software: `soft`), audio
//! passthrough and decoding, the player and its clock.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.
//!
//! The binding modules (`ff`, `alsa`, `ass`) and the Pi's backend (`hw`) are built for the Pi only
//! (`cfg(tern_hw)`, set by build.rs); the player runs on any machine with the `fake` backend.

pub mod backend;
mod beside;
pub mod choose;
// CMA's figures for the Pi's backend (`hw`), parsed apart from it to be tested on any machine
#[cfg_attr(not(tern_hw), allow(dead_code))]
mod cma;
pub mod fake;
pub mod fflog;
pub mod formats;
mod outbox;
mod player;
pub mod probe;
mod queue;
pub mod soft;
pub mod subs;
pub mod text;

#[cfg(tern_hw)]
mod alsa;
#[cfg(tern_hw)]
mod ass;
#[cfg(tern_hw)]
mod ff;
#[cfg(tern_hw)]
mod hw;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::mpsc::Sender;

use tern_core::settings::Settings;
use tern_core::status::PlayerEvent;
use tern_display::Display;

pub use backend::MediaError;
pub use player::Player;

/// The Pi's player: FFmpeg, the V4L2 request decoder and ALSA, on `display`.
#[cfg(tern_hw)]
pub fn hw_player(
    display: Arc<Display>,
    settings: Settings,
    events: Sender<PlayerEvent>,
) -> Result<Player, MediaError> {
    let backend = Arc::new(hw::HwBackend::new(&settings, display.clone())?);
    Player::new(backend, display, settings, events)
        .map_err(|e| MediaError::new(format!("can't start the player: {e}")))
}

/// Without FFmpeg and ALSA (a build for this machine) there is no player for real files.
#[cfg(not(tern_hw))]
pub fn hw_player(
    _display: Arc<Display>,
    _settings: Settings,
    _events: Sender<PlayerEvent>,
) -> Result<Player, MediaError> {
    Err(MediaError::new(
        "this build has no FFmpeg or ALSA (it is not a build for the Pi)",
    ))
}

/// What `--probe` prints for playback.
pub fn probe_report(settings: &Settings) -> String {
    #[cfg(tern_hw)]
    {
        hw::probe_report(settings)
    }
    #[cfg(not(tern_hw))]
    {
        let _ = settings;
        "media: this build has no FFmpeg or ALSA (it is not a build for the Pi)\n".into()
    }
}
