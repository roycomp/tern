// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The text UI, the core's own front end (ADR-0011, point 4), on tern-api alone: screens,
//! focus, drawing into a pixel buffer.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.
//!
//! Milestone 0's barebones UI, in three layers so all but the pixels is tested on its own:
//! - the model and its update ([`app`], with the settings screen's in [`settings`]): screens,
//!   focus, what keys do; requests to the core come out;
//! - the view ([`view`]): what a frame shows, as data, compared to decide on a redraw;
//! - drawing ([`draw`], [`canvas`], [`font`], [`transfer`]): the view into an ARGB8888
//!   premultiplied buffer the caller hands over (the display's UI plane), grey only, mapped
//!   for an SDR, PQ or HLG output.
//!
//! It speaks the core's API (`tern_api`): the core's events (keys, the TV, listings, the
//! display, the settings) go to `app.handle_event`, which answers with the requests for the
//! core to carry out (the player, the lister, a setting's change); the listings and the
//! settings' changes come back as events. The words for places and failures are [`media`]'s,
//! the settings' words and the catalogue of Kodi's and LibreELEC's old rows
//! [`settings`]'s (`settings::page`, `settings::catalogue`). A playback session's file comes
//! as data (`tern_api::playback::status` and `tracks`: what it is, how it plays, its progress
//! when asked), which the overlay words itself ([`format`]).
//!
//! It runs as a front end ([`front`], `tern_api::ui::Ui`): the core starts [`TextUi`] on the
//! UI's thread, where its loop reads the core's events, sends the model's requests, keeps the
//! model's timers, and draws: `View::build(&app, now)`, and only if
//! `renderer.needs_frame(...)`: drawn into a [`Shadow`] (`renderer.draw(&view, &mut
//! shadow.canvas(transfer)?, transfer)`), copied into the buffer the UI's plane lends
//! (`shadow.copy_to`), shown with the plane's next commit.

pub mod app;
pub mod canvas;
pub mod draw;
pub mod explore;
pub mod font;
mod font_data;
pub mod format;
pub mod front;
pub mod library;
pub mod media;
pub mod settings;
pub mod snapshot;
pub mod subtitles;
pub mod transfer;
pub mod view;

pub use app::{App, Screen};
pub use canvas::{Canvas, Paint, Rect, SurfaceError};
pub use draw::{Renderer, Shadow};
pub use front::TextUi;
pub use transfer::Transfer;
pub use view::View;
