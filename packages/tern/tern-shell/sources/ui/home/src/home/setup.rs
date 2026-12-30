// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home and the setup (docs/decisions/0017-phone-setup-first-boot-and-ssh.md): the wizard
//! opened, its keys, its parts on the TV shown as Settings' rows, the core's setup news handed
//! to the wizard and to Settings' SSH and WireGuard rows, and the requests' ids minted.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::settings::{Snapshot, Value};
use tern_api::setup::{
    SETUP_DONE, Section, SetupEvent, SetupId, SetupRequest, WireGuardError, WireGuardStatus,
};

use super::{Action, Cmd, Home, Item, Overlay};
use crate::keyboard::Press;
use crate::ssh::{Change, SshAsk};
use crate::wireguard;
use crate::wizard::{Out, Step, Wizard};

/// Whether the core says the box isn't set up yet (`setup.done` off). A core without the
/// setting has no setup: no wizard.
pub fn wants_wizard(settings: &Snapshot) -> bool {
    settings
        .settings
        .iter()
        .find(|s| s.key.as_str() == SETUP_DONE)
        .is_some_and(|s| s.value == Value::Switch(false))
}

impl Home {
    /// The wizard over everything, on Welcome; `from_settings`: Settings' button opened it
    /// (Back from Welcome returns there).
    pub fn open_wizard(&mut self, from_settings: bool) {
        self.wizard = Some(Wizard::new(from_settings));
        self.sync_wizard();
    }

    /// Whether the wizard's pane shows: on its own steps always, on a part on the TV while
    /// Settings' rows are there (a folder browsed from them covers the wizard until it closes).
    pub fn wizard_shows(&self) -> bool {
        self.wizard
            .as_ref()
            .is_some_and(|w| !w.on_tv() || self.overlay == Some(Overlay::Settings))
    }

    /// Settings' "Setup wizard": `setup.done` off (the wizard shows again until finished, a
    /// restart too), and the wizard now.
    pub(super) fn wizard_again(&mut self) -> Vec<Action> {
        let id = self.setup_ids.next();
        self.open_wizard(true);
        vec![Action::Setup(SetupRequest::Again { id })]
    }

    /// An SSH request of Settings': its id minted, Settings told what is on its way.
    pub(super) fn ssh_ask(&mut self, ask: SshAsk) -> Action {
        let id = self.setup_ids.next();
        Action::Setup(match ask {
            SshAsk::Status => SetupRequest::SshStatus { id },
            SshAsk::Switch(on) => {
                self.settings.ssh.pending = Some((id, Change::Switch(on)));
                SetupRequest::SshSwitch { id, on }
            }
            SshAsk::Password(password) => {
                self.settings.ssh.pending = Some((id, Change::Password));
                SetupRequest::SshPassword { id, password }
            }
        })
    }

    /// What a WireGuard row asked: a request, its id minted, or the phone's screen alone for
    /// a config (Settings' rows as they are, behind it).
    pub(super) fn wireguard_ask(&mut self, ask: wireguard::Ask) -> Vec<Action> {
        let ids = &mut self.setup_ids;
        let v = &mut self.settings.wireguard;
        let request = match ask {
            wireguard::Ask::Phone => {
                let (w, out) = Wizard::alone(Section::WireGuard, ids);
                self.wizard = Some(w);
                return self.wizard_out(out, Duration::ZERO);
            }
            wireguard::Ask::Switch(on) => {
                let id = ids.next();
                v.asked(id, Some(wireguard::Change::Switch(on)));
                SetupRequest::WireGuardSwitch { id, on }
            }
            wireguard::Ask::Remove => {
                let id = ids.next();
                v.asked(id, Some(wireguard::Change::Remove));
                SetupRequest::WireGuardRemove { id }
            }
        };
        vec![Action::Setup(request)]
    }

    /// The core's answer to a WireGuard request: whether what shows changed (the state asked
    /// again and again says the same most times, and nothing is drawn then).
    pub fn on_wireguard(
        &mut self,
        id: SetupId,
        status: &Result<WireGuardStatus, WireGuardError>,
        now: Duration,
    ) -> bool {
        let live = self.frost_now();
        let (changed, said) = self.settings.wireguard_answered(id, status, now, live);
        if let Some(said) = said {
            self.toast(&said, now);
        }
        changed
    }

    /// Whether WireGuard's rows show, and nothing over them: its state is asked only then.
    pub(super) fn wireguard_shows(&self) -> bool {
        self.overlay == Some(Overlay::Settings)
            && self.settings.on_wireguard()
            && self.settings.ssh_entry.is_none()
    }

    /// Settings shows what the wizard's step needs: its part's rows on the TV, else nothing
    /// (the wizard draws itself over Home).
    fn sync_wizard(&mut self) {
        let live = self.frost_now();
        match self.wizard.as_ref().map(|w| w.step) {
            Some(Step::Tv(part)) => {
                if self.settings.scope.map(|s| s.part) != Some(part) {
                    self.settings.enter_scope(part, live);
                }
                self.overlay = Some(Overlay::Settings);
            }
            Some(_) => {
                self.settings.leave_scope();
                self.overlay = None;
            }
            None => self.settings.leave_scope(),
        }
    }

    /// What the wizard asked, carried out.
    fn wizard_out(&mut self, out: Out, now: Duration) -> Vec<Action> {
        let actions: Vec<Action> = out.setup.into_iter().map(Action::Setup).collect();
        if out.close || out.done {
            let from_settings = self.wizard.as_ref().is_some_and(|w| w.from_settings);
            let alone = self.wizard.as_ref().is_some_and(|w| w.only.is_some());
            self.wizard = None;
            self.sync_wizard();
            if alone {
                // the rows it was opened from, the focus where it was
                self.overlay = Some(Overlay::Settings);
            } else if from_settings {
                self.settings.open();
                self.overlay = Some(Overlay::Settings);
            } else {
                self.overlay = None;
                self.focus = super::Focus::Bar(Item::Movies);
            }
            if out.done {
                self.toast("Tern is set up", now);
            }
            return actions;
        }
        self.sync_wizard();
        actions
    }

    /// A wizard's part on the TV ended: Back (`next` false) or Skip and Next.
    pub(super) fn wizard_moved(&mut self, next: bool) -> Vec<Action> {
        let ids = &mut self.setup_ids;
        let Some(w) = self.wizard.as_mut() else {
            return Vec::new();
        };
        let out = if next { w.next(ids) } else { w.back(ids) };
        self.wizard_out(out, Duration::ZERO)
    }

    /// A key on one of the wizard's own steps.
    pub(super) fn key_wizard(&mut self, key: Key, repeat: bool, now: Duration) -> Vec<Action> {
        let press = match (Cmd::of(key), key) {
            (_, Key::Number(d)) => Press::Char(char::from(b'0' + d.get())),
            (Cmd::Up, _) => Press::Up,
            (Cmd::Down, _) => Press::Down,
            (Cmd::Left, _) => Press::Left,
            (Cmd::Right, _) => Press::Right,
            (Cmd::Ok, _) => Press::Ok,
            (Cmd::Back, _) => Press::Back,
            (
                Cmd::PlayPause
                | Cmd::Play
                | Cmd::Pause
                | Cmd::Stop
                | Cmd::Forward
                | Cmd::Rewind
                | Cmd::Other,
                _,
            ) => return Vec::new(),
        };
        if repeat && !matches!(press, Press::Up | Press::Down | Press::Left | Press::Right) {
            return Vec::new();
        }
        let ids = &mut self.setup_ids;
        let Some(w) = self.wizard.as_mut() else {
            return Vec::new();
        };
        let out = w.key(press, now, ids);
        self.wizard_out(out, now)
    }

    /// The core's news of the setup: the wizard's and Settings' SSH rows'.
    pub fn on_setup(&mut self, e: &SetupEvent, now: Duration) -> Vec<Action> {
        let live = self.frost_now();
        if let SetupEvent::Ssh { id, status } = e
            && let Some(said) = self.settings.ssh_answered(*id, status, live)
        {
            self.toast(&said, now);
        }
        let ids = &mut self.setup_ids;
        let Some(w) = self.wizard.as_mut() else {
            // a page that opened after its screen went (the phone's screen alone) is ended
            return match e {
                SetupEvent::Started { .. } => {
                    vec![Action::Setup(SetupRequest::End { id: ids.next() })]
                }
                SetupEvent::Ended { .. }
                | SetupEvent::Section { .. }
                | SetupEvent::Done { .. }
                | SetupEvent::Ssh { .. }
                | SetupEvent::WireGuard { .. }
                | SetupEvent::Refused { .. } => Vec::new(),
            };
        };
        let out = w.on_event(e, now, ids);
        self.wizard_out(out, now)
    }

    /// The time moved on: the phone's time left (whether it changed what shows), SSH's
    /// status asked as its section comes into view, WireGuard's then and again while its
    /// section shows (`crate::wireguard`).
    pub(super) fn setup_tick(&mut self, now: Duration, changed: &mut bool) -> Vec<Action> {
        if let Some(w) = self.wizard.as_mut() {
            *changed |= w.tick(now);
        }
        let mut out = Vec::new();
        let shows = self.wireguard_shows();
        if self.settings.wireguard.due(shows, now) {
            let id = self.setup_ids.next();
            self.settings.wireguard.asked(id, None);
            out.push(Action::Setup(SetupRequest::WireGuardStatus { id }));
        }
        let shown = self.overlay == Some(Overlay::Settings) && self.settings.on_ssh();
        if !shown {
            self.settings.ssh.asked = false;
            return out;
        }
        if !self.settings.ssh.asked {
            self.settings.ssh.asked = true;
            out.push(self.ssh_ask(SshAsk::Status));
        }
        out
    }
}
