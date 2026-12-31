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
//! writes, the screen thread gives the display its mode. The changes carried out on the box
//! before they are made are the time zone's and the network wait's ([`Keeper::request_with`]):
//! the loop's appliers (timezone.rs, netwait.rs) may refuse them, and the setting then stays
//! as it was.

use tern_api::settings::{SettingsEvent, SettingsId, SettingsRequest, Snapshot, changes};
use tern_core::mode::{ModeKey, UiModeOutcome};
use tern_core::prefs::{
    Applies, Detected, INTERFACE_TIME_ZONE, NETWORK_WAIT_AT_BOOT, Prefs, Refusal, Tidied,
};
use tern_core::settings::Settings;
use tern_core::store::Store;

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

/// A change carried out on the box before the setting changes ([`Keeper::request_with`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnTheBox<'a> {
    /// `interface.time_zone`: the zone it leaves (empty: automatic).
    TimeZone(&'a str),
    /// `network.wait_at_boot`: whether the box waits for the network at its next start.
    NetworkWait(bool),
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
    /// or of the network wait is the store's only ([`Keeper::request_with`] applies it). The
    /// loop always gives appliers (each a no-op when it has none); the tests use this.
    #[cfg(test)]
    pub(crate) fn request(&mut self, request: &SettingsRequest) -> Outcome {
        self.request_with(request, &mut |_| Ok(()))
    }

    /// A UI's request, refused or carried out and answered once under its id, with what is
    /// kept on the box applied: a request for the time zone (`interface.time_zone`) or the network wait (`network.wait_at_boot`), set or
    /// reset, is tried on a copy of the settings first, and `apply` given what it leaves
    /// ([`OnTheBox`]); its refusal is the request's, and nothing changes. Asked at every such
    /// request, the value shown picked again included: the box's file may have been changed
    /// or lost meanwhile, and picking the value again is how the user puts the box right (a
    /// few bytes written, the time zone's tool run once).
    pub(crate) fn request_with(
        &mut self,
        request: &SettingsRequest,
        apply: &mut dyn FnMut(OnTheBox<'_>) -> Result<(), Refusal>,
    ) -> Outcome {
        let id = request.id();
        let done = match request {
            SettingsRequest::Set { key, .. } | SettingsRequest::Reset { key, .. }
                if key.as_str() == INTERFACE_TIME_ZONE || key.as_str() == NETWORK_WAIT_AT_BOOT =>
            {
                let mut trial = self.prefs.clone();
                let done = match request {
                    SettingsRequest::Set { value, .. } => {
                        trial.set(key.as_str(), &api::core_value(value))
                    }
                    _ => trial.reset(key.as_str()),
                };
                done.and_then(|stored| {
                    let zone = trial.time_zone();
                    apply(if key.as_str() == INTERFACE_TIME_ZONE {
                        OnTheBox::TimeZone(&zone)
                    } else {
                        OnTheBox::NetworkWait(trial.network_wait_at_boot())
                    })?;
                    self.prefs = trial;
                    Ok(stored)
                })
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

    /// A backup's settings in place of today's (docs/decisions/0023-weekly-backup.md;
    /// `Prefs::restored`), all of them or none: `apply` is given the time zone and the network
    /// wait they leave, first, and its refusal is the restore's. Told as a change of the
    /// core's; and whether some of it is taken at the next start only, and what was done to put
    /// it in order, for the journal.
    pub(crate) fn restore(
        &mut self,
        backup: Store,
        apply: &mut dyn FnMut(OnTheBox<'_>) -> Result<(), Refusal>,
    ) -> Result<(Outcome, bool, Tidied), Refusal> {
        let (next, tidied) = self.prefs.restored(backup);
        apply(OnTheBox::TimeZone(&next.time_zone()))?;
        if let Err(refusal) = apply(OnTheBox::NetworkWait(next.network_wait_at_boot())) {
            // as it was; one that can't be put back shows at the next look at the zone
            let _ = apply(OnTheBox::TimeZone(&self.prefs.time_zone()));
            return Err(refusal);
        }
        let later = next
            .all()
            .iter()
            .filter(|s| s.applies == Some(Applies::NextStart))
            .any(|s| {
                self.prefs
                    .setting(s.key)
                    .is_none_or(|was| was.value != s.value)
            });
        let stored = next.store() != self.prefs.store();
        self.prefs = next;
        let ui_mode = self.ui_mode_changed();
        Ok((self.changed(stored, ui_mode, None), later, tidied))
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
