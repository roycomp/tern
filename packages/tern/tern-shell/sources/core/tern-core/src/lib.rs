// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Plain data and pure logic shared by tern-shell's crates, the read-only media opener
//! (`readonly`), browsing media through it (`browse`), and the settings files (`store`, the
//! one writer, for the box's own storage); no C libraries.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.

pub mod audio;
pub mod browse;
pub mod chapters;
pub mod colour;
pub mod cuetimes;
pub mod edid;
pub mod event;
pub mod hdr;
pub mod iec61937;
pub mod json;
pub mod kept;
pub mod key;
pub mod language;
pub mod marks;
pub mod mode;
pub mod noise;
pub mod pcm;
pub mod prefs;
pub mod qr;
pub mod readonly;
pub mod settings;
pub mod status;
pub mod store;
pub mod subfile;
pub mod subtitle;
pub mod sync;
pub mod tag;
pub mod vobsub;
