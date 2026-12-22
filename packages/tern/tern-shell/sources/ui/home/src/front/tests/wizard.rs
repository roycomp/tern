// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The first-start wizard and Settings' setup rows, through the front against the API's fake
//! core: every step reached and left by Back, the session ended whenever the phone's screen
//! is left, SSH's choices and the password typed twice, Finish.

use std::time::Duration;

use tern_api::setup::{
    EndReason, SESSION_FOR, Section, SectionResult, SetupRequest, SshPassword, SshStatus,
};

use super::*;
use crate::home::Overlay;
use crate::settings::{RowId, RowKind};
use crate::wizard::{Button, Session, Step, TvPart};

pub(super) fn step(r: &Rig) -> Option<Step> {
    r.front.home.wizard.as_ref().map(|w| w.step)
}

pub(super) fn setup_asked(r: &Rig, f: fn(&SetupRequest) -> bool) -> usize {
    r.core
        .requests()
        .iter()
        .filter(|q| matches!(q, Request::Setup(s) if f(s)))
        .count()
}

/// A key, the requests carried to the fake core and its answers back.
pub(super) fn press(r: &mut Rig, k: Key) {
    r.key(k);
    r.turn();
}

/// Up to the button `b` of the step shown, and OK.
pub(super) fn choose(r: &mut Rig, b: Button) {
    let at = r
        .front
        .home
        .wizard
        .as_ref()
        .and_then(|w| w.buttons().iter().position(|x| *x == b))
        .expect("the button shows");
    for _ in 0..4 {
        press(r, Key::Up);
    }
    for _ in 0..at {
        press(r, Key::Down);
    }
    press(r, Key::Select);
}

/// A password typed on the remote's digits, then Done (the last key of the last row).
pub(super) fn type_password(r: &mut Rig, digits: &str) {
    for d in digits.bytes() {
        if let Some(k) = Key::number(d - b'0') {
            press(r, k);
        }
    }
    for _ in 0..6 {
        press(r, Key::Down);
    }
    press(r, Key::Left);
    press(r, Key::Select);
}

#[test]
fn a_box_not_set_up_starts_on_the_wizard_and_a_set_up_one_does_not() {
    let r = Rig::first_start();
    assert_eq!(step(&r), Some(Step::Welcome));
    let r = Rig::new();
    assert_eq!(step(&r), None);
}

#[test]
fn the_phone_s_screen_opens_a_session_shows_the_saves_and_ends_it_when_left() {
    let mut r = Rig::first_start();
    r.rest();
    // Back on Welcome at the first start: nowhere to go
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Welcome));
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Choice));
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(w.buttons(), vec![Button::Phone, Button::Tv]);
    assert_eq!(w.focus, 0, "the phone, recommended, focused");
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Phone));
    assert!(r.core.setup().open());
    assert!(matches!(
        r.front.home.wizard.as_ref().map(|w| &w.session),
        Some(Session::Open { .. })
    ));
    // the phone saves two sections
    let saved = r.core.phone_saved(Section::Tmdb, SectionResult::Saved);
    r.events(saved);
    let refused = r.core.phone_saved(
        Section::Radarr,
        SectionResult::CheckFailed(tern_api::setup::CheckFailure::Unreachable),
    );
    r.events(refused);
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(w.phone.len(), 2);
    assert_eq!(w.phone[0].0, Section::Tmdb);
    // the time left counts down: a frame each second
    let left = w.left(r.now()).expect("open");
    assert!(left <= SESSION_FOR && left > SESSION_FOR - Duration::from_secs(2));
    // Back: the session ended, the choice again
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Choice));
    assert!(
        !r.core.setup().open(),
        "the server never outlives its screen"
    );
    assert_eq!(
        setup_asked(&r, |s| matches!(s, SetupRequest::End { .. })),
        1
    );
    // again, then on to the TV: ended again
    press(&mut r, Key::Select);
    assert!(r.core.setup().open());
    choose(&mut r, Button::Tv);
    assert!(!r.core.setup().open());
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Sources)));
}

#[test]
fn a_session_that_ends_by_itself_offers_the_page_again() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    press(&mut r, Key::Select);
    let ended = r.core.setup_advance(SESSION_FOR);
    r.events(ended);
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(
        w.session,
        Session::Closed("The setup page closed after 10 minutes".to_string())
    );
    assert_eq!(w.buttons()[0], Button::Again);
    press(&mut r, Key::Select);
    assert!(r.core.setup().open(), "opened again");
    let ended = r.core.setup_wrong_codes();
    r.events(ended);
    assert!(matches!(
        r.front.home.wizard.as_ref().map(|w| &w.session),
        Some(Session::Closed(why)) if why.contains("wrong code")
    ));
    let _ = EndReason::WrongCodes;
}

#[test]
fn done_on_the_phone_goes_to_ssh_keep_the_default_warns_and_finish_sets_it_up() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    press(&mut r, Key::Select);
    choose(&mut r, Button::Done);
    assert_eq!(step(&r), Some(Step::Ssh));
    assert!(!r.core.setup().open());
    choose(&mut r, Button::On);
    assert_eq!(step(&r), Some(Step::SshChange));
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(w.buttons(), vec![Button::Change, Button::Keep]);
    assert_eq!(w.focus, 0, "Change, recommended, focused");
    choose(&mut r, Button::Keep);
    assert_eq!(step(&r), Some(Step::Summary));
    // the summary's SSH line and its warning
    let lines = crate::wizard::summary(&r.front.home.settings, r.front.home.settings.ssh.status);
    let ssh = lines.iter().find(|l| l.label == "SSH").expect("SSH's line");
    assert_eq!(ssh.value, "On, with Tern's default password");
    assert!(r.front.home.settings.ssh.warn());
    // Back goes a step back at a time
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::SshChange));
    choose(&mut r, Button::Keep);
    press(&mut r, Key::Select);
    assert_eq!(step(&r), None, "finished");
    assert_eq!(
        r.core
            .settings()
            .get(tern_api::setup::SETUP_DONE)
            .map(|s| s.value.clone()),
        Some(Value::Switch(true))
    );
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("Tern is set up")
    );
    assert_eq!(r.front.home.overlay, None);
}

#[test]
fn a_new_password_is_typed_twice_and_set_never_logged() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    choose(&mut r, Button::Tv);
    // the TV's parts skipped to SSH
    for part in [TvPart::Sources, TvPart::Keys, TvPart::Arr] {
        assert_eq!(step(&r), Some(Step::Tv(part)));
        for _ in 0..30 {
            press(&mut r, Key::Down);
        }
        press(&mut r, Key::Select);
    }
    assert_eq!(step(&r), Some(Step::Ssh));
    choose(&mut r, Button::On);
    choose(&mut r, Button::Change);
    assert_eq!(step(&r), Some(Step::Password));
    type_password(&mut r, "1234");
    let w = r.front.home.wizard.as_ref().expect("the wizard");
    assert_eq!(
        w.entry.as_ref().and_then(|e| e.problem),
        Some("Too short: at least 8 characters")
    );
    type_password(&mut r, "24681357");
    type_password(&mut r, "24681357");
    assert_eq!(r.core.setup().passwords_set(), 1);
    assert_eq!(step(&r), Some(Step::Summary));
    assert!(!r.front.home.settings.ssh.warn());
    let lines = r.front.take_lines().join("\n");
    assert!(lines.contains("setup: a new SSH password asked"));
    assert!(!lines.contains("24681357"), "{lines}");
}

#[test]
fn the_tv_s_parts_are_settings_rows_with_skip_and_back_is_a_step_back() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    choose(&mut r, Button::Tv);
    assert_eq!(r.front.home.overlay, Some(Overlay::Settings));
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    // the fake's image sources are there: Next (Skip with none)
    assert_eq!(rows.last().map(|x| x.id.clone()), Some(RowId::WizardNext));
    assert_eq!(rows.last().map(|x| x.label.as_str()), Some("Next"));
    assert!(rows.iter().any(|x| x.id == RowId::AddSource));
    assert!(!rows.iter().any(|x| x.label == "Inactive"));
    // on to the keys: only TMDB's and MDBList's
    for _ in 0..12 {
        press(&mut r, Key::Down);
    }
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Keys)));
    let rows = r.front.home.settings.rows(live);
    let keys: Vec<_> = rows
        .iter()
        .filter_map(|x| {
            if let RowId::Setting(k) = &x.id {
                Some(k.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(keys, ["library.tmdb_key", "library.mdblist_key"]);
    // Left goes nowhere; Back to the sources, then to the choice
    press(&mut r, Key::Left);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Keys)));
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Tv(TvPart::Sources)));
    press(&mut r, Key::Back);
    assert_eq!(step(&r), Some(Step::Choice));
    assert_eq!(r.front.home.overlay, None);
    assert!(r.front.home.settings.scope.is_none());
}

/// Settings open on `section`, its rows entered.
pub(super) fn settings_on(r: &mut Rig, section: &str) {
    let h = &mut r.front.home;
    h.overlay = Some(Overlay::Settings);
    h.settings.open();
    h.settings.section = h
        .settings
        .sections()
        .iter()
        .position(|s| s.name == section)
        .expect("the section");
    r.key(Key::Right);
    r.turn();
    r.turn();
}

pub(super) fn focus_row(r: &mut Rig, id: &RowId) {
    let live = r.front.home.frost_now();
    let at = r
        .front
        .home
        .settings
        .rows(live)
        .iter()
        .position(|x| x.id == *id)
        .expect("the row");
    r.front.home.settings.row = at;
}

#[test]
fn settings_runs_the_wizard_again_and_back_from_welcome_returns_there() {
    let mut r = Rig::new();
    settings_on(&mut r, "System");
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    assert_eq!(rows[1].label, "Setup", "first in System");
    focus_row(&mut r, &RowId::SetupWizard);
    press(&mut r, Key::Select);
    assert_eq!(
        setup_asked(&r, |s| matches!(s, SetupRequest::Again { .. })),
        1
    );
    assert_eq!(step(&r), Some(Step::Welcome));
    assert_eq!(
        r.core
            .settings()
            .get(tern_api::setup::SETUP_DONE)
            .map(|s| s.value.clone()),
        Some(Value::Switch(false))
    );
    press(&mut r, Key::Back);
    assert_eq!(step(&r), None);
    assert_eq!(r.front.home.overlay, Some(Overlay::Settings));
}

#[test]
fn settings_ssh_rows_warn_switch_and_change_the_password() {
    let mut r = Rig::new();
    settings_on(&mut r, crate::ssh::SECTION);
    assert_eq!(
        setup_asked(&r, |s| matches!(s, SetupRequest::SshStatus { .. })),
        1,
        "asked as the section shows"
    );
    let live = r.front.home.frost_now();
    let rows = r.front.home.settings.rows(live);
    let warn = rows
        .iter()
        .find(|x| x.kind == RowKind::Warn)
        .expect("warned");
    assert_eq!(warn.label, crate::ssh::WARN);
    assert!(
        !rows.iter().any(|x| x.label == "Enable SSH"),
        "the old row gone"
    );
    // the password changed: no warning
    focus_row(&mut r, &RowId::SshPassword);
    press(&mut r, Key::Select);
    assert!(r.front.home.settings.ssh_entry.is_some());
    type_password(&mut r, "13572468");
    type_password(&mut r, "13572468");
    assert_eq!(r.core.setup().passwords_set(), 1);
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("SSH's password is changed")
    );
    let rows = r.front.home.settings.rows(live);
    assert!(!rows.iter().any(|x| x.kind == RowKind::Warn));
    // the switch: off
    focus_row(&mut r, &RowId::Ssh);
    press(&mut r, Key::Select);
    assert!(!r.core.setup().ssh().on);
    assert_eq!(
        r.front.home.settings.ssh.status,
        Some(SshStatus {
            on: false,
            password: SshPassword::Changed
        })
    );
    // a helper that fails: said, the state kept
    r.core
        .setup_mut()
        .fail_ssh(Some(tern_api::setup::SshError::Failed));
    press(&mut r, Key::Select);
    assert_eq!(
        r.front.home.toast.as_ref().map(|t| t.text.as_str()),
        Some("SSH's change failed: try again")
    );
    assert_eq!(r.front.home.settings.ssh.status.map(|s| s.on), Some(false));
}

#[test]
fn a_session_answered_after_its_screen_was_left_is_ended_at_once() {
    let mut r = Rig::first_start();
    press(&mut r, Key::Select);
    // OK on the phone and Back before the core's answer comes
    r.key(Key::Select);
    r.key(Key::Back);
    r.turn();
    r.turn();
    assert_eq!(step(&r), Some(Step::Choice));
    assert!(!r.core.setup().open());
}
