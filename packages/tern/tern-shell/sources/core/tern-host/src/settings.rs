// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The settings' lifecycle in the core (docs/decisions/0011-core-and-ui-apart.md, step 6): the
//! keeper holds the settings as loaded (`tern_core::prefs::Prefs`), takes a UI's requests and
//! the TV's detection, and says what follows from each: the store's new text to save (once a
//! change, and only when the store changed), the UI mode to give the display (when the one the
//! settings ask for changed), and the event a UI gets (`tern_api::settings::SettingsEvent`:
//! the changes against the snapshot it was last sent, or the request's answer). It keeps the
//! settings the player was last given, so a file's settings reach the player before its open
//! only when they changed ([`Keeper::for_open`]).
//!
//! No thread, no device, no file: the loop (shell.rs) carries out what it says, the saver
//! writes, the screen thread gives the display its mode. The one change carried out before
//! it is made is the time zone's ([`Keeper::request_with`]): the loop's applier (timezone.rs)
//! may refuse it, and the setting then stays as it was.

use tern_api::settings::{SettingsEvent, SettingsId, SettingsRequest, Snapshot, changes};
use tern_core::mode::{ModeKey, UiModeOutcome};
use tern_core::prefs::{Detected, INTERFACE_TIME_ZONE, Prefs, Refusal};
use tern_core::settings::Settings;

use crate::api;

/// What follows from a change, for the loop to carry out in this order.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    /// The store changed: its new text, to save.
    pub(crate) save: Option<String>,
    /// The UI mode the settings ask for changed (none: the TV's preferred), for the display.
    pub(crate) ui_mode: Option<Option<ModeKey>>,
    /// What a UI is told.
    pub(crate) event: Option<SettingsEvent>,
}

pub(crate) struct Keeper {
    prefs: Prefs,
    /// The settings the player was last given (it is made with the first); none: it didn't
    /// take the last ones, so the next file's open gives them again.
    configured: Option<Settings>,
    /// The UI mode last asked of the display (at start, the settings' as loaded).
    ui_mode_given: Option<ModeKey>,
    /// The settings as a UI was last told them.
    sent: Snapshot,
}

impl Keeper {
    pub(crate) fn new(prefs: Prefs) -> Keeper {
        Keeper {
            configured: Some(prefs.settings()),
            ui_mode_given: prefs.ui_mode(),
            sent: api::snapshot(&prefs),
            prefs,
        }
    }

    pub(crate) fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    /// The settings as a UI sees them now (a UI starts with it).
    pub(crate) fn snapshot(&self) -> Snapshot {
        self.sent.clone()
    }

    /// The UI mode last given to the display (at start: the settings' as loaded).
    pub(crate) fn ui_mode(&self) -> Option<ModeKey> {
        self.ui_mode_given
    }

    /// A UI's request: refused with its reason, or carried out (a save if the store changed,
    /// the UI mode if it changed) and answered once, under its id. A change of the time zone
    /// is the store's only ([`Keeper::request_with`] applies it).
    pub(crate) fn request(&mut self, request: &SettingsRequest) -> Outcome {
        self.request_with(request, &mut |_| Ok(()))
    }

    /// [`Keeper::request`], with the time zone applied: a request that would change it
    /// (`interface.time_zone`, set or reset) is tried on a copy of the settings first, and
    /// `apply_zone` given the new zone (empty: automatic); its refusal is the request's, and
    /// nothing changes. Asked only when the zone changes.
    pub(crate) fn request_with(
        &mut self,
        request: &SettingsRequest,
        apply_zone: &mut dyn FnMut(&str) -> Result<(), Refusal>,
    ) -> Outcome {
        let id = request.id();
        let done = match request {
            SettingsRequest::Set { key, .. } | SettingsRequest::Reset { key, .. }
                if key.as_str() == INTERFACE_TIME_ZONE =>
            {
                let mut trial = self.prefs.clone();
                let done = match request {
                    SettingsRequest::Set { value, .. } => {
                        trial.set(key.as_str(), &api::core_value(value))
                    }
                    _ => trial.reset(key.as_str()),
                };
                let zone = trial.time_zone();
                match done {
                    Ok(stored) if zone != self.prefs.time_zone() => apply_zone(&zone).map(|()| {
                        self.prefs = trial;
                        stored
                    }),
                    Ok(stored) => {
                        self.prefs = trial;
                        Ok(stored)
                    }
                    Err(refusal) => Err(refusal),
                }
            }
            SettingsRequest::Set { key, value, .. } => {
                self.prefs.set(key.as_str(), &api::core_value(value))
            }
            SettingsRequest::Auto { group, on, .. } => {
                Ok(self.prefs.set_auto(api::group(*group), *on))
            }
            SettingsRequest::Reset { key, .. } => self.prefs.reset(key.as_str()),
        };
        match done {
            Err(refusal) => Outcome {
                event: Some(SettingsEvent::Refused {
                    id,
                    refusal: api::refusal(refusal),
                }),
                ..Outcome::default()
            },
            Ok(stored) => {
                let ui_mode = self.ui_mode_changed();
                let mut out = self.changed(stored, ui_mode, Some(id));
                out.event.get_or_insert(SettingsEvent::Unchanged { id });
                out
            }
        }
    }

    /// A TV was found (at each connection): the Auto groups follow it, the store's cache of
    /// it is saved when it changed.
    pub(crate) fn sink_detected(&mut self, d: Detected) -> Outcome {
        let stored = self.prefs.sink_detected(d);
        let ui_mode = self.ui_mode_changed();
        self.changed(stored, ui_mode, None)
    }

    /// The TV went: the last detection stands in, marked as such. The display is given no
    /// mode: with no TV there is none to set, and the next TV's detection gives it.
    pub(crate) fn sink_lost(&mut self) -> Outcome {
        self.prefs.sink_lost();
        self.changed(false, None, None)
    }

    /// What the display made of the UI mode (a UI shows a fallback or a refusal). The
    /// display's own answer never gives it a mode again.
    pub(crate) fn ui_mode_applied(&mut self, outcome: UiModeOutcome) -> Outcome {
        self.prefs.ui_mode_applied(outcome);
        self.changed(false, None, None)
    }

    /// The settings for the file about to open, if they changed since the player was last
    /// given them.
    pub(crate) fn for_open(&mut self) -> Option<Settings> {
        let settings = self.prefs.settings();
        (self.configured.as_ref() != Some(&settings)).then(|| {
            self.configured = Some(settings.clone());
            settings
        })
    }

    /// The settings for a new player (it replaced the stand-in): the current ones.
    pub(crate) fn reconfigure(&mut self) -> Settings {
        let settings = self.prefs.settings();
        self.configured = Some(settings.clone());
        settings
    }

    /// The player's queue didn't take the settings last returned: the next open gives them
    /// again.
    pub(crate) fn not_given(&mut self) {
        self.configured = None;
    }

    /// The UI mode the settings ask for, when it differs from the one last given (none: it
    /// doesn't). Asked after a request and a TV's detection only.
    fn ui_mode_changed(&mut self) -> Option<Option<ModeKey>> {
        let wish = self.prefs.ui_mode();
        (wish != self.ui_mode_given).then(|| {
            self.ui_mode_given = wish;
            wish
        })
    }

    /// What follows from a change made: the save, the UI mode (`ui_mode_changed`'s, when
    /// the change asked it), the event (none when a UI would see nothing new).
    fn changed(
        &mut self,
        stored: bool,
        ui_mode: Option<Option<ModeKey>>,
        by: Option<SettingsId>,
    ) -> Outcome {
        let save = stored.then(|| self.prefs.store_text());
        let now = api::snapshot(&self.prefs);
        let changes = changes(&self.sent, &now);
        let event = (!changes.is_empty()).then(|| {
            self.sent = now.clone();
            SettingsEvent::Changed {
                by,
                changes,
                settings: now,
            }
        });
        Outcome {
            save,
            ui_mode,
            event,
        }
    }
}

#[cfg(test)]
mod tests;
