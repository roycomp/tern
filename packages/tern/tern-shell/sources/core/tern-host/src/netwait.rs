// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Whether the box waits for the network at start (`network.wait_at_boot`,
//! `tern_core::prefs::NETWORK_WAIT_AT_BOOT`), kept where the box's own unit reads it: a
//! marker file on the box's own storage ([`MARKER`]). Absent: the box waits (the default);
//! present (empty): it doesn't. The unit reads it at boot, so a change applies at the box's
//! next start. No helper is run.
//!
//! What the core does here:
//! - at start, makes the setting show what the marker says ([`NetworkWait::follow_marker`]):
//!   the marker is what the unit goes by, so the setting follows it, not the other way round
//!   (a marker made by hand, or a settings store restored without it);
//! - at every set or reset of the setting (the value shown, picked again, included: the
//!   marker may have been changed or lost meanwhile), makes the marker say it
//!   ([`NetworkWait::apply`]): off, an empty file written atomically (`tern_core::store::save`:
//!   a temporary file beside it, flushed, renamed over it); on, the file removed
//!   (`tern_core::store::remove`; already gone is no error). Both refuse a path under the
//!   shares and one reached through a symbolic link.
//!
//! A marker that can't be written or removed is refused (`Failed`, the reason in the journal)
//! before the setting changes. The path is the config's, so tests use a folder of their own.

use std::path::PathBuf;

use tern_core::prefs::{NETWORK_WAIT_AT_BOOT, Prefs, Refusal, Value};
use tern_core::store;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// The marker the box's unit reads at boot: present, the box doesn't wait for the network.
/// On the box's own storage.
pub(crate) const MARKER: &str = "/storage/.config/tern-no-network-wait";

/// Keeps the marker (the module's comment).
#[derive(Clone, Debug)]
pub(crate) struct NetworkWait {
    marker: PathBuf,
}

impl NetworkWait {
    pub(crate) fn new(marker: PathBuf) -> NetworkWait {
        NetworkWait { marker }
    }

    /// The box's: [`MARKER`].
    pub(crate) fn on_the_box() -> NetworkWait {
        NetworkWait::new(MARKER.into())
    }

    /// Whether the box waits at its next start, as the unit sees the marker: it waits unless
    /// something is at the marker's path (a link followed, as `test -e` follows it).
    pub(crate) fn waits(&self) -> bool {
        !self.marker.exists()
    }

    /// Makes the setting show what the marker says ([`NetworkWait::waits`]), when it shows
    /// the other: the marker wins, since it is what the unit goes by. Changes the settings
    /// in memory only; the store keeps it from the next change saved. True when it changed
    /// the setting.
    pub(crate) fn follow_marker(&self, prefs: &mut Prefs) -> bool {
        let waits = self.waits();
        if prefs.network_wait_at_boot() == waits {
            return false;
        }
        match prefs.set(NETWORK_WAIT_AT_BOOT, &Value::Switch(waits)) {
            Ok(_) => {
                log!(
                    "network wait at start: the setting follows {}: {}",
                    self.marker.display(),
                    on_off(waits)
                );
                true
            }
            Err(r) => {
                log!("network wait at start: the setting can't follow the marker ({r:?})");
                false
            }
        }
    }

    /// Makes the marker say `wait`: off, an empty marker written; on, the marker removed.
    /// Refused `Failed` when that can't be done; the marker is as it was then.
    pub(crate) fn apply(&self, wait: bool) -> Result<(), Refusal> {
        let done = if wait {
            store::remove(&self.marker)
        } else {
            store::save(&self.marker, "")
        };
        match done {
            Ok(()) => {
                log!(
                    "network wait at start: {} from the next start",
                    on_off(wait)
                );
                Ok(())
            }
            Err(e) => {
                log!(
                    "network wait at start: {} {} failed: {e}; not set",
                    if wait { "removing" } else { "writing" },
                    self.marker.display()
                );
                Err(Refusal::Failed)
            }
        }
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

#[cfg(test)]
mod tests;
