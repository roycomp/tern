// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The wizard's decisions as data: its steps, buttons and Back, the session's life, the
//! core's answers and refusals.

use std::time::Duration;

use tern_api::setup::fake::fake_qr;
use tern_api::setup::{
    CheckFailure, EndReason, Section, SectionResult, SetupError, SetupEvent, SetupId, SetupRequest,
    SetupSession, SshError, SshPassword, SshSharing, SshStatus,
};

use super::*;

const NOW: Duration = Duration::from_secs(50);

fn session() -> SetupSession {
    SetupSession {
        url: tern_api::setup::fake::FAKE_URL.to_string(),
        code: tern_api::setup::fake::FAKE_CODE.to_string(),
        qr: fake_qr(),
        expires_in: Duration::from_secs(600),
    }
}

fn started(w: &Wizard) -> SetupId {
    let Session::Starting(id) = w.session else {
        panic!("starting: {:?}", w.session);
    };
    id
}

/// Welcome, OK, OK: the phone's screen, its session asked.
fn on_phone(ids: &mut SetupIds) -> (Wizard, Out) {
    let mut w = Wizard::new(false);
    w.key(Press::Ok, NOW, ids);
    let out = w.key(Press::Ok, NOW, ids);
    (w, out)
}

#[test]
fn every_step_is_left_by_back_and_welcome_only_from_settings() {
    let mut ids = SetupIds::default();
    let mut w = Wizard::new(false);
    assert_eq!(w.key(Press::Back, NOW, &mut ids), Out::default());
    assert_eq!(w.step, Step::Welcome);
    let mut s = Wizard::new(true);
    assert!(s.key(Press::Back, NOW, &mut ids).close);
    w.key(Press::Ok, NOW, &mut ids);
    w.key(Press::Down, NOW, &mut ids);
    w.key(Press::Ok, NOW, &mut ids);
    assert_eq!(w.step, Step::Tv(TvPart::Sources));
    w.next(&mut ids);
    w.next(&mut ids);
    w.next(&mut ids);
    assert_eq!(w.step, Step::Ssh);
    for back in [
        Step::Tv(TvPart::Arr),
        Step::Tv(TvPart::Keys),
        Step::Tv(TvPart::Sources),
        Step::Choice,
        Step::Welcome,
    ] {
        w.back(&mut ids);
        assert_eq!(w.step, back);
    }
    assert_eq!(w.focus, 0);
}

#[test]
fn the_choice_returns_with_its_focus_where_it_was() {
    let mut ids = SetupIds::default();
    let mut w = Wizard::new(false);
    w.key(Press::Ok, NOW, &mut ids);
    w.key(Press::Down, NOW, &mut ids);
    w.key(Press::Down, NOW, &mut ids);
    assert_eq!(w.focus, 1, "two buttons: no further");
    w.key(Press::Ok, NOW, &mut ids);
    w.back(&mut ids);
    assert_eq!((w.step, w.focus), (Step::Choice, 1));
}

#[test]
fn the_session_is_asked_on_the_phone_and_ended_on_every_way_off_it() {
    let mut ids = SetupIds::default();
    let (mut w, out) = on_phone(&mut ids);
    assert!(matches!(out.setup.as_slice(), [SetupRequest::Start { .. }]));
    let id = started(&w);
    w.on_event(
        &SetupEvent::Started {
            id,
            session: session(),
        },
        NOW,
        &mut ids,
    );
    assert_eq!(w.left(NOW), Some(Duration::from_secs(600)));
    assert_eq!(w.buttons(), vec![Button::Done, Button::Tv]);
    // each way off the screen ends it: Back, Done, Continue on the TV
    for keys in [
        vec![Press::Back],
        vec![Press::Ok],
        vec![Press::Right, Press::Ok],
    ] {
        let mut v = w.clone();
        let mut out = Out::default();
        for k in keys {
            out = v.key(k, NOW, &mut ids);
        }
        assert!(
            out.setup
                .iter()
                .any(|r| matches!(r, SetupRequest::End { .. })),
            "{out:?}"
        );
        assert_ne!(v.step, Step::Phone);
        assert_eq!(v.session, Session::None);
    }
}

#[test]
fn a_session_opened_after_its_screen_was_left_is_ended() {
    let mut ids = SetupIds::default();
    let (mut w, _) = on_phone(&mut ids);
    let id = started(&w);
    let out = w.key(Press::Back, NOW, &mut ids);
    assert!(matches!(out.setup.as_slice(), [SetupRequest::End { .. }]));
    let out = w.on_event(
        &SetupEvent::Started {
            id,
            session: session(),
        },
        NOW,
        &mut ids,
    );
    assert!(matches!(out.setup.as_slice(), [SetupRequest::End { .. }]));
    assert_eq!(w.session, Session::None);
}

#[test]
fn a_busy_start_is_ended_and_asked_once_more_then_said() {
    let mut ids = SetupIds::default();
    let (mut w, _) = on_phone(&mut ids);
    let id = started(&w);
    let busy = |id| SetupEvent::Refused {
        id,
        error: SetupError::Busy,
    };
    let out = w.on_event(&busy(id), NOW, &mut ids);
    assert!(matches!(
        out.setup.as_slice(),
        [SetupRequest::End { .. }, SetupRequest::Start { .. }]
    ));
    let again = started(&w);
    w.on_event(&busy(again), NOW, &mut ids);
    assert_eq!(
        w.session,
        Session::Closed("Another setup page is open: try again in a moment".to_string())
    );
    assert_eq!(w.buttons(), vec![Button::Again, Button::Tv, Button::Done]);
    let mut v = Wizard::new(false);
    v.key(Press::Ok, NOW, &mut ids);
    v.key(Press::Ok, NOW, &mut ids);
    let id = started(&v);
    v.on_event(
        &SetupEvent::Refused {
            id,
            error: SetupError::NoAddress,
        },
        NOW,
        &mut ids,
    );
    assert!(matches!(&v.session, Session::Closed(w) if w.contains("continue on the TV")));
}

#[test]
fn the_phone_s_saves_show_in_order_and_its_ssh_skips_the_tv_s() {
    let mut ids = SetupIds::default();
    let (mut w, _) = on_phone(&mut ids);
    let id = started(&w);
    // a save before the session is open is no one's
    w.on_event(
        &SetupEvent::Section {
            section: Section::Tmdb,
            result: SectionResult::Saved,
        },
        NOW,
        &mut ids,
    );
    assert!(w.phone.is_empty());
    w.on_event(
        &SetupEvent::Started {
            id,
            session: session(),
        },
        NOW,
        &mut ids,
    );
    for (section, result) in [
        (Section::Ssh, SectionResult::SavedUnchecked),
        (
            Section::Tmdb,
            SectionResult::CheckFailed(CheckFailure::KeyRefused),
        ),
        (Section::Tmdb, SectionResult::Saved),
    ] {
        w.on_event(&SetupEvent::Section { section, result }, NOW, &mut ids);
    }
    assert_eq!(
        w.phone,
        vec![
            (Section::Tmdb, SectionResult::Saved),
            (Section::Ssh, SectionResult::SavedUnchecked)
        ]
    );
    assert!(w.ssh_on_phone);
    w.key(Press::Ok, NOW, &mut ids);
    assert_eq!(w.step, Step::Summary, "SSH done on the phone");
    assert_eq!(
        section_words(
            Section::Radarr,
            Some(&SectionResult::CheckFailed(CheckFailure::NotTheApp))
        ),
        (Mark::Warn, "Saved, but that isn't Radarr".to_string())
    );
    assert_eq!(
        section_words(
            Section::Ssh,
            Some(&SectionResult::Refused(SectionRefusal::Ssh(
                SshError::Unavailable
            )))
        )
        .0,
        Mark::Failed
    );
}

#[test]
fn the_time_left_redraws_once_a_second_and_its_end_is_said() {
    let mut ids = SetupIds::default();
    let (mut w, _) = on_phone(&mut ids);
    let id = started(&w);
    w.on_event(
        &SetupEvent::Started {
            id,
            session: session(),
        },
        NOW,
        &mut ids,
    );
    assert!(w.tick(NOW));
    assert!(!w.tick(NOW + Duration::from_millis(400)));
    assert_eq!(
        w.deadline(NOW + Duration::from_millis(400)),
        Some(NOW + Duration::from_secs(1))
    );
    assert!(w.tick(NOW + Duration::from_millis(1000)));
    assert_eq!(left_words(Duration::from_secs(581)), "9:41 left");
    w.on_event(
        &SetupEvent::Ended {
            by: None,
            reason: EndReason::Expired,
        },
        NOW,
        &mut ids,
    );
    assert_eq!(w.left(NOW), None);
    assert_eq!(w.deadline(NOW), None);
    assert_eq!(w.buttons()[0], Button::Again);
}

fn answer(w: &mut Wizard, out: &Out, status: Result<SshStatus, SshError>, ids: &mut SetupIds) {
    let id = match out.setup.last() {
        Some(SetupRequest::SshSwitch { id, .. } | SetupRequest::SshPassword { id, .. }) => *id,
        other => panic!("an SSH request: {other:?}"),
    };
    w.on_event(&SetupEvent::Ssh { id, status }, NOW, ids);
}

#[test]
fn the_password_is_asked_about_unless_changed_or_nothing_opens_with_it() {
    let mut ids = SetupIds::default();
    let ssh = |on, password, sharing| SshStatus {
        on,
        password,
        sharing,
    };
    let on = |password| ssh(true, password, SshSharing::None);
    for (press, status, then) in [
        (
            vec![Press::Down, Press::Ok],
            on(SshPassword::Default),
            Step::SshChange,
        ),
        (
            vec![Press::Down, Press::Ok],
            on(SshPassword::Unknown),
            Step::SshChange,
        ),
        (
            vec![Press::Down, Press::Ok],
            on(SshPassword::Changed),
            Step::Summary,
        ),
        (
            vec![Press::Ok],
            ssh(false, SshPassword::Default, SshSharing::None),
            Step::Summary,
        ),
        // the shared folders open with the same password, SSH off or not
        (
            vec![Press::Ok],
            ssh(false, SshPassword::Default, SshSharing::Ready),
            Step::SshChange,
        ),
        (
            vec![Press::Ok],
            ssh(false, SshPassword::Changed, SshSharing::Ready),
            Step::Summary,
        ),
    ] {
        let mut w = Wizard::new(false);
        w.step = Step::Ssh;
        let mut out = Out::default();
        for p in press {
            out = w.key(p, NOW, &mut ids);
        }
        assert!(w.waiting());
        // OK while waiting does nothing
        assert!(w.key(Press::Ok, NOW, &mut ids).setup.is_empty());
        answer(&mut w, &out, Ok(status), &mut ids);
        assert_eq!(w.step, then);
    }
    // a failure is said and the step stays
    let mut w = Wizard::new(false);
    w.step = Step::Ssh;
    let out = w.key(Press::Ok, NOW, &mut ids);
    answer(&mut w, &out, Err(SshError::Unavailable), &mut ids);
    assert_eq!(w.step, Step::Ssh);
    assert_eq!(
        w.message.as_deref(),
        Some("SSH can't be changed on this system")
    );
    assert!(!w.waiting());
}

#[test]
fn keep_the_default_is_allowed_and_remembered_finish_waits_for_the_core() {
    let mut ids = SetupIds::default();
    let mut w = Wizard::new(false);
    w.step = Step::SshChange;
    assert_eq!(w.buttons()[w.focus], Button::Change);
    w.key(Press::Down, NOW, &mut ids);
    let out = w.key(Press::Ok, NOW, &mut ids);
    assert!(w.kept_default);
    assert_eq!(w.step, Step::Summary);
    assert!(
        out.setup
            .iter()
            .any(|r| matches!(r, SetupRequest::SshStatus { .. })),
        "the summary says SSH as it is"
    );
    let out = w.key(Press::Ok, NOW, &mut ids);
    let Some(SetupRequest::Finish { id }) = out.setup.first().cloned() else {
        panic!("finish: {out:?}");
    };
    assert!(
        !w.on_event(
            &SetupEvent::Done {
                id: SetupId(999),
                done: true
            },
            NOW,
            &mut ids
        )
        .done
    );
    assert!(
        w.on_event(&SetupEvent::Done { id, done: true }, NOW, &mut ids)
            .done
    );
}

#[test]
fn a_refused_password_types_it_again() {
    let mut ids = SetupIds::default();
    let mut w = Wizard::new(false);
    w.step = Step::SshChange;
    w.key(Press::Ok, NOW, &mut ids);
    assert_eq!(w.step, Step::Password);
    let mut out = Out::default();
    for _ in 0..2 {
        for c in "abcdefgh".chars() {
            w.key(Press::Char(c), NOW, &mut ids);
        }
        let e = w.entry.as_mut().expect("the entry");
        e.kb.row = e.kb.layout.rows.len() - 1;
        e.kb.at = e.kb.layout.rows[e.kb.row].len() - 1;
        out = w.key(Press::Ok, NOW, &mut ids);
    }
    assert!(w.waiting());
    answer(&mut w, &out, Err(SshError::Failed), &mut ids);
    assert_eq!(w.step, Step::Password);
    assert!(w.entry.as_ref().is_some_and(|e| !e.again()), "afresh");
    assert_eq!(w.message.as_deref(), Some("SSH's change failed: try again"));
    // Back from the keyboard: the question again
    w.key(Press::Back, NOW, &mut ids);
    assert_eq!(w.step, Step::SshChange);
}
