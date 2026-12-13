// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI: screens, focus, drawing into a pixel buffer.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.
//!
//! Milestone 0's barebones UI, in three layers so all but the pixels is tested on its own:
//! - the model and its update ([`app`], with the settings screen's in [`settings`]): screens,
//!   focus, what keys do; commands come out;
//! - the view ([`view`]): what a frame shows, as data, compared to decide on a redraw;
//! - drawing ([`draw`], [`canvas`], [`font`], [`transfer`]): the view into an ARGB8888
//!   premultiplied buffer the caller hands over (the display's UI plane), grey only, mapped
//!   for an SDR, PQ or HLG output.
//!
//! One frame in the main loop: `app.update(&status, now)`, `View::build(&app, &status, now)`,
//! and only if `renderer.needs_frame(...)`: draw into a [`Shadow`] (`renderer.draw(&view,
//! &mut shadow.canvas(transfer)?, transfer)`), copy it into the display's back buffer
//! (`shadow.copy_to`), submit that. Input events go to `app.handle_event`, whose
//! commands go to the player ([`apply`]) and the core's lister (folders to list, whose
//! listings come back to `app.listed`; the words for them are [`media`]'s).

pub mod app;
pub mod canvas;
pub mod draw;
pub mod fake;
pub mod font;
mod font_data;
pub mod format;
pub mod media;
pub mod samples;
pub mod settings;
pub mod snapshot;
pub mod transfer;
pub mod view;

pub use app::{App, Command, Screen};
pub use canvas::{Canvas, Paint, Rect, SurfaceError};
pub use draw::{Renderer, Shadow};
pub use transfer::Transfer;
pub use view::View;

use tern_core::status::PlayerControl;

/// Carries out the player's commands; returns the directories to list (for the lister).
/// [`Command::SaveSettings`] is the caller's to take out first ([`saves`]), and
/// [`Command::UiMode`] the display's (through the caller); here they are dropped.
pub fn apply(commands: Vec<Command>, player: &mut dyn PlayerControl) -> Vec<std::path::PathBuf> {
    let mut lists = Vec::new();
    for command in commands {
        match command {
            Command::Configure(settings) => player.configure(&settings),
            Command::SaveSettings(_) | Command::UiMode(_) => {}
            Command::Open(path) => player.open(&path),
            Command::Play => player.play(),
            Command::Pause => player.pause(),
            Command::Seek { seconds, relative } => player.seek(seconds, relative),
            Command::Chapter(step) => player.chapter(step),
            Command::CycleSubtitles => player.cycle_subtitles(),
            Command::CycleAudio => player.cycle_audio(),
            Command::Stop => player.stop(),
            Command::List(dir) => lists.push(dir),
        }
    }
    lists
}

/// The store texts to save, in order (the last is the one that counts).
pub fn saves(commands: &[Command]) -> Vec<String> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::SaveSettings(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}
