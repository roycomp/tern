// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Plain data and pure logic shared by tern-shell's crates, and the read-only media opener
//! (`readonly`); no C libraries.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.

pub mod audio;
pub mod chapters;
pub mod edid;
pub mod event;
pub mod hdr;
pub mod iec61937;
pub mod key;
pub mod language;
pub mod mode;
pub mod readonly;
pub mod settings;
pub mod status;
pub mod sync;
pub mod tag;
