// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings' WireGuard rows through the front against the API's fake core: each state in
//! words, the switch, a config from the phone, Remove, what the core refuses; the state asked
//! again only while the rows show, no frame for an answer that says the same, and nothing of
//! it in the journal but its changes.

use std::time::Duration;

use tern_api::setup::fake::FAKE_ENDPOINT;
use tern_api::setup::{
    EndReason, SESSION_FOR, SETUP_DONE, SecretText, Section, SectionRefusal, SectionResult,
    SetupId, SetupRequest, WIREGUARD_ASK_EVERY, WireGuardConfig, WireGuardError, WireGuardProblem,
    WireGuardState, WireGuardStatus, WireGuardTrouble,
};

use super::wizard::{choose, focus_row, press, settings_on, setup_asked, step, type_password};
use super::*;
use crate::home::Overlay;
use crate::settings::{Control, Pane, Row, RowId, RowKind};
use crate::wizard::{Button, Session, Step};

fn asked(r: &Rig) -> usize {
    setup_asked(r, |s| matches!(s, SetupRequest::WireGuardStatus { .. }))
}

fn rows(r: &Rig) -> Vec<Row> {
    r.front.home.settings.rows(r.front.home.frost_now())
}

fn row(r: &Rig, id: &RowId) -> Row {
    rows(r)
        .into_iter()
        .find(|x| x.id == *id)
        .expect("the row shows")
}

/// WireGuard's lines in the warm red (SSH's own warning is another's).
fn warned(r: &Rig) -> Vec<String> {
    let ours = |id: &RowId| matches!(id, RowId::Heading(h) if h.starts_with("wireguard-warn"));
    rows(r)
        .into_iter()
        .filter(|x| x.kind == RowKind::Warn && ours(&x.id))
        .map(|x| x.label)
        .collect()
}

fn focused(r: &Rig) -> RowId {
    rows(r)[r.front.home.settings.row].id.clone()
}

fn toast(r: &Rig) -> Option<&str> {
    r.front.home.toast.as_ref().map(|t| t.text.as_str())
}

/// The next status asked and answered: its time comes.
fn later(r: &mut Rig) {
    r.display.advance(WIREGUARD_ASK_EVERY);
    r.turn();
    r.turn();
}

/// The fake's box with a config, on and connected.
fn connected(r: &mut Rig) {
    r.core.setup_mut().request(&SetupRequest::WireGuardImport {
        id: SetupId(9000),
        config: SecretText::new("[Interface]"),
    });
    r.core
        .setup_mut()
        .wireguard_connects(Duration::from_secs(4));
}

#[test]
fn each_state_shows_in_words_as_the_answers_come() {
    let mut r = Rig::new();
    settings_on(&mut r, crate::wireguard::SECTION);
    assert_eq!(asked(&r), 1, "asked as the section shows");
    // first in the section; nothing set up: the switch and the way to add a config
    assert_eq!(rows(&r)[1].label, "WireGuard");
    let sw = row(&r, &RowId::WireGuard);
    assert_eq!(sw.value, "Not set up");
    assert_eq!(
        sw.control,
        Control::SwitchState {
            on: false,
            warn: false
        }
    );
    assert_eq!(
        row(&r, &RowId::WireGuardAdd).label,
        "Add a config from your phone or computer"
    );
    assert!(
        !rows(&r)
            .iter()
            .any(|x| matches!(x.id, RowId::WireGuardServer | RowId::WireGuardRemove))
    );
    // a config given elsewhere (over SSH): seen at the next answer, connecting, then up
    connected(&mut r);
    let mut s = r.core.setup().wireguard().clone();
    s.state = WireGuardState::Connecting;
    r.core.setup_mut().set_wireguard(s);
    later(&mut r);
    assert_eq!(row(&r, &RowId::WireGuard).value, "On, connecting\u{2026}");
    assert_eq!(
        row(&r, &RowId::WireGuardAdd).label,
        "Replace the config\u{2026}"
    );
    assert_eq!(row(&r, &RowId::WireGuardServer).value, FAKE_ENDPOINT);
    r.core
        .setup_mut()
        .wireguard_connects(Duration::from_secs(1));
    later(&mut r);
    assert_eq!(row(&r, &RowId::WireGuard).value, "On, connected");
    assert_eq!(warned(&r), Vec::<String>::new());
    // no answer: the warm red, and what it means under it; the focus stays on its row
    focus_row(&mut r, &RowId::WireGuardRemove);
    r.core
        .setup_mut()
        .wireguard_fails(WireGuardTrouble::NoHandshake);
    later(&mut r);
    let sw = row(&r, &RowId::WireGuard);
    assert_eq!(sw.value, "On, not connected");
    assert_eq!(
        sw.control,
        Control::SwitchState {
            on: true,
            warn: true
        }
    );
    assert_eq!(
        warned(&r),
        [
            "No answer from the VPN server. The internet is blocked until it connects; your \
             local network works."
        ]
    );
    assert_eq!(focused(&r), RowId::WireGuardRemove);
    // the lines not used, named
    let mut s = r.core.setup().wireguard().clone();
    s.ignored = vec!["PostUp".to_string(), "PostDown".to_string()];
    r.core.setup_mut().set_wireguard(s);
    later(&mut r);
    assert!(rows(&r).iter().any(|x| x.kind == RowKind::Info
        && x.label == "Lines of the config Tern doesn't use: PostUp, PostDown"));
}

#[test]
fn the_switch_keeps_the_config_and_a_refusal_keeps_the_state() {
    let mut r = Rig::new();
    connected(&mut r);
    settings_on(&mut r, crate::wireguard::SECTION);
    focus_row(&mut r, &RowId::WireGuard);
    press(&mut r, Key::Select);
    assert!(!r.core.setup().wireguard().enabled);
    assert_eq!(row(&r, &RowId::WireGuard).value, "Off");
    assert_eq!(
        toast(&r),
        Some("WireGuard is off: the box uses the internet without it")
    );
    assert_eq!(row(&r, &RowId::WireGuardServer).value, FAKE_ENDPOINT);
    // on again; between the key and the answer the row waits, and OK does nothing more
    r.key(Key::Select);
    assert_eq!(row(&r, &RowId::WireGuard).value, "Turning on\u{2026}");
    assert!(row(&r, &RowId::WireGuard).dim);
    r.key(Key::Select);
    r.turn();
    assert_eq!(row(&r, &RowId::WireGuard).value, "On, connecting\u{2026}");
    let switched = |s: &SetupRequest| matches!(s, SetupRequest::WireGuardSwitch { .. });
    assert_eq!(setup_asked(&r, switched), 2);
    // a helper that fails: said, the state kept
    r.core
        .setup_mut()
        .fail_wireguard(Some(WireGuardError::Failed));
    press(&mut r, Key::Select);
    assert_eq!(toast(&r), Some("WireGuard's change failed: try again"));
    assert_eq!(row(&r, &RowId::WireGuard).value, "On, connecting\u{2026}");
    r.core.setup_mut().fail_wireguard(None);
    // a config that can't be used, switched off: refused in words
    let mut s = r.core.setup().wireguard().clone();
    s.config = WireGuardConfig::Invalid(WireGuardProblem::NotAllTraffic);
    s.enabled = false;
    s.state = WireGuardState::Off;
    r.core.setup_mut().set_wireguard(s);
    later(&mut r);
    press(&mut r, Key::Select);
    assert_eq!(
        toast(&r),
        Some("The config can't be used: its AllowedIPs leave traffic out")
    );
}

#[test]
fn a_config_comes_from_the_phone_on_its_screen_alone_and_the_rows_follow() {
    let mut r = Rig::new();
    settings_on(&mut r, crate::wireguard::SECTION);
    let done = |r: &Rig| r.core.settings().get(SETUP_DONE).map(|s| s.value.clone());
    let set_up = done(&r);
    // the switch with nothing to switch on leads there too
    focus_row(&mut r, &RowId::WireGuard);
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Phone));
    assert!(r.core.setup().open());
    let w = r.front.home.wizard.as_ref().expect("the phone's screen");
    assert_eq!(w.only, Some(Section::WireGuard));
    assert_eq!(w.buttons(), vec![Button::Done]);
    // the state isn't asked while the rows are away
    let before = asked(&r);
    for _ in 0..5 {
        later(&mut r);
    }
    assert_eq!(asked(&r), before);
    // refused, then taken: each said as it comes
    let said = |r: &Rig| {
        let w = r.front.home.wizard.as_ref().expect("the phone's screen");
        let result = w.phone.first().map(|(_, x)| x);
        crate::wizard::section_words(Section::WireGuard, result).1
    };
    assert_eq!(said(&r), "Not yet");
    let bad = SectionRefusal::WireGuard(WireGuardError::Refused(WireGuardProblem::NotAConfig));
    let news = r
        .core
        .phone_saved(Section::WireGuard, SectionResult::Refused(bad));
    r.events(news);
    assert_eq!(said(&r), "Not saved: that isn't a WireGuard config");
    connected(&mut r);
    let news = r
        .core
        .phone_saved(Section::WireGuard, SectionResult::SavedUnchecked);
    r.events(news);
    assert_eq!(said(&r), "Saved. Connecting\u{2026}");
    // Done: the page closed, the rows again where they were, the state as it is
    choose(&mut r, Button::Done);
    assert_eq!(step(&r), None);
    assert!(!r.core.setup().open());
    assert_eq!(r.front.home.overlay, Some(Overlay::Settings));
    r.turn();
    assert_eq!(focused(&r), RowId::WireGuard);
    assert_eq!(row(&r, &RowId::WireGuard).value, "On, connected");
    assert_eq!(done(&r), set_up, "the box's setup isn't touched");
    assert_eq!(
        setup_asked(&r, |s| matches!(
            s,
            SetupRequest::Again { .. } | SetupRequest::Finish { .. }
        )),
        0
    );
    // and once there is a config, to replace it
    focus_row(&mut r, &RowId::WireGuardAdd);
    press(&mut r, Key::Select);
    assert_eq!(step(&r), Some(Step::Phone));
    press(&mut r, Key::Back);
    assert_eq!(step(&r), None);
    assert!(!r.core.setup().open(), "Back ends it too");
    assert_eq!(focused(&r), RowId::WireGuardAdd);
}

#[test]
fn the_phone_s_page_ended_or_not_opened_says_why_and_never_outlives_its_screen() {
    let mut r = Rig::new();
    settings_on(&mut r, crate::wireguard::SECTION);
    focus_row(&mut r, &RowId::WireGuardAdd);
    press(&mut r, Key::Select);
    let ended = r.core.setup_advance(SESSION_FOR);
    r.events(ended);
    let w = r.front.home.wizard.as_ref().expect("the phone's screen");
    assert_eq!(
        w.session,
        Session::Closed("The setup page closed after 10 minutes".to_string())
    );
    assert_eq!(w.buttons(), vec![Button::Again, Button::Done]);
    press(&mut r, Key::Select);
    assert!(r.core.setup().open(), "opened again");
    let ended = r.core.setup_wrong_codes();
    r.events(ended);
    choose(&mut r, Button::Done);
    assert_eq!(step(&r), None);
    assert_eq!(r.front.home.overlay, Some(Overlay::Settings));
    // left before the core's answer: ended all the same
    r.key(Key::Select);
    r.key(Key::Back);
    r.turn();
    r.turn();
    assert_eq!(step(&r), None);
    assert!(!r.core.setup().open());
    // and a page that opens with no screen for it at all is ended
    r.core
        .setup_mut()
        .request(&SetupRequest::Start { id: SetupId(77) });
    let session = tern_api::setup::SetupSession {
        url: tern_api::setup::fake::FAKE_URL.to_string(),
        code: tern_api::setup::fake::FAKE_CODE.to_string(),
        qr: tern_api::setup::fake::fake_qr(),
        expires_in: SESSION_FOR,
    };
    r.events(vec![CoreEvent::Setup(SetupEvent::Started {
        id: SetupId(77),
        session,
    })]);
    r.turn();
    assert!(!r.core.setup().open());
    // no address for a phone to reach: no "continue on the TV", there is no such way here
    focus_row(&mut r, &RowId::WireGuardAdd);
    r.key(Key::Select);
    let start = r.front.home.wizard.as_ref().map(|w| w.session.clone());
    let Some(Session::Starting(id)) = start else {
        panic!("starting: {start:?}");
    };
    r.events(vec![CoreEvent::Setup(SetupEvent::Refused {
        id,
        error: tern_api::setup::SetupError::NoAddress,
    })]);
    let w = r.front.home.wizard.as_ref().expect("the phone's screen");
    assert!(
        matches!(&w.session, Session::Closed(why) if why.contains("check its network")),
        "{:?}",
        w.session
    );
    let _ = EndReason::Expired;
}

#[test]
fn remove_asks_for_ok_again_and_leaves_nothing_set_up() {
    let mut r = Rig::new();
    connected(&mut r);
    settings_on(&mut r, crate::wireguard::SECTION);
    focus_row(&mut r, &RowId::WireGuardRemove);
    press(&mut r, Key::Select);
    let sure = row(&r, &RowId::WireGuardRemove);
    assert_eq!(sure.label, "Press OK again to remove");
    assert_eq!(sure.control, Control::Sure);
    // any other key lets it be
    press(&mut r, Key::Up);
    press(&mut r, Key::Down);
    assert_eq!(row(&r, &RowId::WireGuardRemove).label, "Remove");
    press(&mut r, Key::Select);
    let removals = |r: &Rig| setup_asked(r, |s| matches!(s, SetupRequest::WireGuardRemove { .. }));
    assert_eq!(removals(&r), 0);
    press(&mut r, Key::Select);
    assert_eq!(removals(&r), 1);
    assert_eq!(r.core.setup().wireguard(), &WireGuardStatus::none());
    assert_eq!(toast(&r), Some("WireGuard's config is removed"));
    assert_eq!(row(&r, &RowId::WireGuard).value, "Not set up");
    assert_eq!(focused(&r), RowId::WireGuard, "its own row went");
}

#[test]
fn the_state_is_asked_again_while_the_rows_show_and_never_otherwise() {
    let mut r = Rig::new();
    connected(&mut r);
    r.rest();
    assert_eq!(asked(&r), 0, "nothing asked on Home");
    settings_on(&mut r, crate::wireguard::SECTION);
    r.rest();
    let first = asked(&r);
    let frames = r.frames();
    // each answer 2 s after the last; the same answer draws nothing, however often
    for i in 1..=5 {
        assert!(r.front.wait(r.now()) <= WIREGUARD_ASK_EVERY);
        r.core
            .setup_mut()
            .wireguard_connects(Duration::from_secs(4 + i));
        later(&mut r);
        assert_eq!(asked(&r), first + i as usize);
    }
    assert!(!r.front.busy());
    assert_eq!(r.frames(), frames, "no frame for the same state");
    // not sooner
    r.display.advance(WIREGUARD_ASK_EVERY / 2);
    r.turn();
    assert_eq!(asked(&r), first + 5);
    // another section, then Home: nothing more is asked
    press(&mut r, Key::Left);
    press(&mut r, Key::Down);
    let left = asked(&r);
    for _ in 0..5 {
        later(&mut r);
    }
    assert_eq!(asked(&r), left);
    press(&mut r, Key::Up);
    assert_eq!(asked(&r), left + 1, "at once as it shows again");
    // SSH's password typed over the rows: not asked until its keyboard is gone
    press(&mut r, Key::Right);
    focus_row(&mut r, &RowId::SshPassword);
    press(&mut r, Key::Select);
    assert!(r.front.home.settings.ssh_entry.is_some());
    let over = asked(&r);
    for _ in 0..5 {
        later(&mut r);
    }
    assert_eq!(asked(&r), over);
    press(&mut r, Key::Back);
    assert!(r.front.home.settings.ssh_entry.is_none());
    assert_eq!(asked(&r), over + 1);
    press(&mut r, Key::Back);
    press(&mut r, Key::Back);
    assert_eq!(r.front.home.overlay, None);
    r.rest();
    let left = asked(&r);
    for _ in 0..5 {
        later(&mut r);
    }
    assert_eq!(asked(&r), left);
    // a system without WireGuard: said, asked once each time the section is opened
    r.core
        .setup_mut()
        .fail_wireguard(Some(WireGuardError::Unavailable));
    let mut r2 = Rig::new();
    r2.core
        .setup_mut()
        .fail_wireguard(Some(WireGuardError::Unavailable));
    settings_on(&mut r2, crate::wireguard::SECTION);
    for _ in 0..3 {
        later(&mut r2);
    }
    assert_eq!(asked(&r2), 1);
    assert_eq!(row(&r2, &RowId::WireGuard).value, "Not available");
    assert_eq!(
        row(&r2, &RowId::WireGuard).note,
        "WireGuard can't be used on this system"
    );
}

#[test]
fn network_asks_ssh_and_wireguard_and_the_focus_stays_on_its_row_as_they_answer() {
    let mut r = Rig::new();
    connected(&mut r);
    let last = RowId::Setting("network.wait_at_boot".to_string());
    // the rows as they are before any answer, the focus on the last
    let h = &mut r.front.home;
    h.overlay = Some(Overlay::Settings);
    h.settings.open();
    let names = h.settings.section_names();
    h.settings.section = names
        .iter()
        .position(|n| *n == crate::ssh::SECTION)
        .expect("Network");
    assert!(
        h.settings.on_ssh() && h.settings.on_wireguard(),
        "one section"
    );
    h.settings.pane = Pane::Rows;
    focus_row(&mut r, &last);
    let before = rows(&r).len();
    r.turn();
    r.turn();
    let ssh = |s: &SetupRequest| matches!(s, SetupRequest::SshStatus { .. });
    assert_eq!((asked(&r), setup_asked(&r, ssh)), (1, 1), "both, once");
    // WireGuard's three rows and SSH's warning came in above it
    assert_eq!(rows(&r).len(), before + 4);
    assert_eq!(focused(&r), last);
    // the password changed: the warning goes, the focus stays
    focus_row(&mut r, &RowId::SshPassword);
    press(&mut r, Key::Select);
    for _ in 0..2 {
        type_password(&mut r, "13572468");
    }
    assert_eq!(r.core.setup().passwords_set(), 1);
    assert_eq!(rows(&r).len(), before + 3);
    assert_eq!(focused(&r), RowId::SshPassword);
}

#[test]
fn the_journal_has_the_state_s_changes_only_and_never_the_server() {
    let mut r = Rig::new();
    connected(&mut r);
    r.front.take_lines();
    settings_on(&mut r, crate::wireguard::SECTION);
    for _ in 0..4 {
        later(&mut r);
    }
    r.core
        .setup_mut()
        .wireguard_fails(WireGuardTrouble::NoHandshake);
    for _ in 0..4 {
        later(&mut r);
    }
    let lines: Vec<String> = r
        .front
        .take_lines()
        .into_iter()
        .filter(|l| l.contains("WireGuard"))
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("Connected") && lines[1].contains("Failed (NoHandshake)"));
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("example") || l.contains("51820"))
    );
    // a change of the user's is there
    focus_row(&mut r, &RowId::WireGuard);
    press(&mut r, Key::Select);
    let lines = r.front.take_lines().join("\n");
    assert!(lines.contains("setup: WireGuard off asked"), "{lines}");
}
