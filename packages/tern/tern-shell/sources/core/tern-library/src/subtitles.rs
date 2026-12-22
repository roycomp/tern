// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles found online (docs/decisions/0021-subtitles-found-online.md): a language in, the
//! subtitle that fits the film out, kept on the box. OpenSubtitles.com's REST API is asked
//! (what is known of it: docs/logs/2026-12-22-subtitle-providers.md).
//!
//! - [`hash`]: the film's fingerprint, from 128 KiB of it;
//! - [`lang`]: the languages, by our codes and the provider's;
//! - [`api`]: the requests and their answers, read tolerantly and within limits;
//! - [`release`]: what a release's name says (its group, source and cut), compared on the box;
//! - [`rank`]: which of the answers to take, and in what order;
//! - [`srt`]: a SubRip file read and written;
//! - [`check`]: whether it fits the film, and by how much to correct its times: pure;
//! - [`keep`]: the files kept, and which were tried;
//! - [`find`]: a whole search, the above in their order.
//!
//! **What leaves the box:** the fingerprint (it holds the file's size), a TMDB id with a season
//! and an episode, a language, the kind (forced or not); a title and year only for a file
//! without an id. Never a file's name or path. The key and a login go to the provider's API
//! hosts only (`crate::tmdb::http`).
//!
//! Nothing is asked by this module on its own: `tern-host` runs [`find::Client::find`] on a
//! background thread when the user picks a language.

pub mod api;
pub mod check;
pub mod find;
pub mod hash;
pub mod keep;
pub mod lang;
pub mod rank;
pub mod release;
pub mod srt;
