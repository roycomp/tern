// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home and the backups (docs/decisions/0023-weekly-backup.md): what Settings' Backup
//! asks of the core as time goes on, and the core's news handed to it (`crate::backup`).

use std::time::Duration;

use tern_api::backup::BackupEvent;

use super::{Action, Home, Overlay};
use crate::backup::said_for;

impl Home {
    /// The time moved on: the backups' questions to the core that are due. Their days are told
    /// by the box's own.
    pub(super) fn backup_tick(&mut self, now: Duration, changed: &mut bool) -> Vec<Action> {
        let shows = self.overlay == Some(Overlay::Settings) && self.settings.on_backups();
        let backup = &mut self.settings.backup;
        *changed |= backup.set_today(self.today.as_ref()) && shows;
        let asks = backup.due(shows, now);
        asks.into_iter().map(Action::Backup).collect()
    }

    /// The core's news of the backups: whether what shows changed. How a backup asked for, or a
    /// restore, went is said wherever Home is.
    pub fn on_backup(&mut self, e: &BackupEvent, now: Duration) -> bool {
        let live = self.frost_now();
        let (changed, said) = self.settings.backup_answered(e, now, live);
        if let Some(said) = said {
            self.toast_for(&said, said_for(&said), now);
        }
        changed
    }
}
