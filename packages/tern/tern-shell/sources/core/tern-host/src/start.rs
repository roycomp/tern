// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the box is set to, put in order at the program's start and kept apart from the image
//! (docs/decisions/0010-settings-store-and-auto.md, "Kept through updates"): whether the box is
//! set up is decided (`Prefs::first_start`), the store tidied (`Prefs::tidy`: the image's values
//! it has none for kept, lines no version uses any more removed), written once if it changed,
//! and readable by its owner alone; then a box that still goes by the image's media sources gets
//! them as a list of its own ([`SourcesConfig::adopt`]).
//!
//! **In this order:** a fresh box is one with nothing in its store and no list of sources
//! (ADR-0017, point 3). So neither has anything of the image's before `setup.done` is on the
//! card. A card that doesn't take the store leaves the old one: the settings apply until the
//! program stops, and the next start tries again.
//!
//! A store that is there and can't be read is left alone: it may be read at the next start.

use std::path::Path;

use tern_core::prefs::Prefs;
use tern_core::store::{self, Store};

use crate::sources::SourcesConfig;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// The box's store as it was read.
pub(crate) struct Own {
    pub(crate) store: Store,
    /// There is a file, and nothing of it could be read.
    unread: bool,
}

impl Own {
    pub(crate) fn load(path: &Path) -> Own {
        let (store, warning) = store::load(path);
        let unread = warning.is_some() && store == Store::new();
        if let Some(w) = warning {
            log!("{w}");
        }
        Own { store, unread }
    }
}

/// `prefs` are the settings as loaded, `own` the store among them, read from `path`.
pub(crate) fn put_in_order(prefs: &mut Prefs, own: &Own, path: &Path, sources: &SourcesConfig) {
    let first = prefs.first_start(sources.conf.exists());
    if own.unread {
        log!("settings: the box's own can't be read: the file is left as it is");
        return;
    }
    for line in prefs.tidy().said() {
        log!("{line}");
    }
    match store::keep_private(path) {
        Ok(false) => {}
        Ok(true) => log!("settings: the file is its owner's alone now"),
        Err(e) => log!("settings: the file's mode can't be set: {e}"),
    }
    if *prefs.store() != own.store
        && let Err(e) = store::save_store(path, &prefs.store_text())
    {
        log!("saving the settings failed: {e}; they apply until the program stops");
        return;
    }
    if first {
        log!(
            "first start of setup.done: the box is {}",
            match prefs.setup_done() {
                true => "set up already",
                false => "new: setup to do",
            }
        );
    }
    sources.adopt();
}

#[cfg(test)]
mod tests;
