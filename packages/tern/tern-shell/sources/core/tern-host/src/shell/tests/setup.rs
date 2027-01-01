// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The setup through the loop (docs/decisions/0017-phone-setup-first-boot-and-ssh.md): a
//! session only at a UI's `Start`, one at a time, ended by the UI or its time; the phone's
//! saves on the same paths as a UI's (the settings' store, the sources' list); `setup.done`;
//! SSH's requests through the helper.

use super::*;
use crate::setup::tests::config;
use crate::sources::tests::Files;
use crate::ssh::tests::FakeHelper;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use tern_api::setup::{
    EndReason, PasswordProblem, Section, SectionResult, SetupError, SetupEvent, SetupId,
    SetupRequest, SshError, SshPassword, SshSharing, SshStatus,
};
use tern_api::sources::{SecretText, SourcesEvent};

fn setup_told(r: &Rig) -> Vec<SetupEvent> {
    r.core_events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::Setup(s) => Some(s),
            _ => None,
        })
        .collect()
}

/// The port of the session the UI was told of last.
fn port(r: &Rig) -> u16 {
    setup_told(r)
        .iter()
        .rev()
        .find_map(|e| match e {
            SetupEvent::Started { session, .. } => session
                .url
                .rsplit_once(':')
                .and_then(|(_, rest)| rest.split('/').next()?.parse().ok()),
            _ => None,
        })
        .expect("a session")
}

/// A request on its own thread while the loop turns (the page asks the loop): the status
/// line and the body.
fn exchange(r: &mut Rig, port: u16, request: String) -> (String, String) {
    let client = std::thread::spawn(move || {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(20)))
            .expect("timeout");
        s.write_all(request.as_bytes()).expect("written");
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    });
    let end = Instant::now() + Duration::from_secs(20);
    while !client.is_finished() {
        assert!(Instant::now() < end, "the page answers");
        r.turn();
        std::thread::sleep(Duration::from_millis(5));
    }
    let out = client.join().expect("client");
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    (
        head.lines().next().unwrap_or("").to_string(),
        body.to_string(),
    )
}

fn post(r: &mut Rig, port: u16, body: &str) -> (String, String) {
    exchange(
        r,
        port,
        format!(
            "POST /setup HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
Content-Type: application/x-www-form-urlencoded\r\n\
Content-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

#[test]
fn a_session_opens_only_at_a_ui_s_start_once_at_a_time_and_ends_by_end_or_time() {
    let cfg = config();
    let made = cfg.made.clone();
    let mut r = Rig::new(Options {
        setup: Some(cfg),
        ..Options::default()
    });
    // nothing else opens one: settings, sources, setup.done, SSH, an hour going by
    r.ask(SettingsRequest::Set {
        id: SettingsId(1),
        key: "ui.glass_frost".into(),
        value: Value::Number(40),
    });
    r.ask(tern_api::sources::SourcesRequest::List {
        id: tern_api::sources::SourcesId(1),
    });
    r.ask(SetupRequest::Finish { id: SetupId(1) });
    r.ask(SetupRequest::SshStatus { id: SetupId(2) });
    r.wait(Duration::from_secs(3600));
    assert_eq!(made.load(Ordering::SeqCst), 0);
    assert_eq!(
        setup_told(&r).last(),
        Some(&SetupEvent::Ssh {
            id: SetupId(2),
            status: Err(SshError::Unavailable)
        })
    );
    r.ask(SetupRequest::End { id: SetupId(3) });
    assert_eq!(
        setup_told(&r).last(),
        Some(&SetupEvent::Refused {
            id: SetupId(3),
            error: SetupError::NoSession
        })
    );

    r.ask(SetupRequest::Start { id: SetupId(4) });
    assert_eq!(made.load(Ordering::SeqCst), 1);
    let Some(SetupEvent::Started { id, session }) = setup_told(&r).pop() else {
        panic!("started");
    };
    assert_eq!(id, SetupId(4));
    assert_eq!(session.code.len(), 6);
    assert!(
        session
            .url
            .ends_with(&format!("/setup?code={}", session.code))
    );
    assert_eq!(session.expires_in, Duration::from_secs(600));
    let qr = tern_core::qr::encode(session.url.as_bytes()).expect("qr");
    assert_eq!(usize::from(session.qr.size), qr.size());
    assert_eq!(session.qr.modules, qr.modules());
    let p = port(&r);
    let (status, body) = exchange(
        &mut r,
        p,
        format!("GET /setup?code={} HTTP/1.0\r\n\r\n", session.code),
    );
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(body.contains("Media sources"));
    // one at a time
    r.ask(SetupRequest::Start { id: SetupId(5) });
    assert_eq!(
        setup_told(&r).last(),
        Some(&SetupEvent::Refused {
            id: SetupId(5),
            error: SetupError::Busy
        })
    );
    r.ask(SetupRequest::End { id: SetupId(6) });
    assert_eq!(
        setup_told(&r).last(),
        Some(&SetupEvent::Ended {
            by: Some(SetupId(6)),
            reason: EndReason::Asked
        })
    );
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, p)).is_err(),
        "closed at once"
    );
    r.until("the page's thread joined", |r| {
        r.shell.setup_ending.is_empty()
    });

    r.ask(SetupRequest::Start { id: SetupId(7) });
    let p = port(&r);
    r.wait(Duration::from_secs(599));
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, p)).is_ok());
    r.wait(Duration::from_secs(1));
    assert_eq!(
        setup_told(&r).last(),
        Some(&SetupEvent::Ended {
            by: None,
            reason: EndReason::Expired
        })
    );
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, p)).is_err());
    assert_eq!(made.load(Ordering::SeqCst), 2);
}

#[test]
fn a_box_without_a_setup_page_refuses_a_start() {
    let mut r = Rig::new(Options::default());
    r.ask(SetupRequest::Start { id: SetupId(1) });
    assert_eq!(
        setup_told(&r),
        [SetupEvent::Refused {
            id: SetupId(1),
            error: SetupError::Unavailable
        }]
    );
    let cfg = crate::setup::SetupConfig {
        address: Arc::new(|| None),
        ..config()
    };
    let mut r = Rig::new(Options {
        setup: Some(cfg),
        ..Options::default()
    });
    r.ask(SetupRequest::Start { id: SetupId(1) });
    assert_eq!(
        setup_told(&r),
        [SetupEvent::Refused {
            id: SetupId(1),
            error: SetupError::NoAddress
        }]
    );
}

#[test]
fn the_phone_s_saves_reach_the_settings_store_and_the_sources_list_as_settings_does() {
    const TMDB: &str = "0123456789abcdef0123456789abcdef";
    let (files, keeper) = Files::new(line!(), "", "/media/network");
    let mut r = Rig::new(Options {
        setup: Some(config()),
        sources: Some(keeper),
        ..Options::default()
    });
    r.ask(SetupRequest::Start { id: SetupId(1) });
    let p = port(&r);
    let before = r.core_events().len();
    let (status, body) = post(&mut r, p, &format!("code=482916&section=tmdb&key={TMDB}"));
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(!body.contains(TMDB));
    assert!(body.contains("set (…cdef)"), "the page shows it set");
    post(
        &mut r,
        p,
        "code=482916&section=radarr&url=http%3A%2F%2F10.77.0.9%3A7878&key=",
    );
    post(
        &mut r,
        p,
        "code=482916&section=sources&action=add&name=films&type=nfs&host=nas.example.test&path=%2Fsrv%2Ffilms",
    );
    let (_, body) = post(&mut r, p, "code=482916&section=radarr&url=not+a+url");
    assert!(body.contains("a value isn't valid"));
    r.until("the store saved", |r| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.contains("radarr.url=http://10.77.0.9:7878"))
    });
    let text = r
        .saved
        .lock()
        .expect("saved")
        .last()
        .cloned()
        .unwrap_or_default();
    assert!(
        text.lines()
            .any(|l| l == format!("library.tmdb_key={TMDB}"))
    );
    assert!(
        files
            .conf()
            .is_some_and(|c| c.contains("[films]") && c.contains("nas.example.test"))
    );
    // the UI: the settings changed by the core (never an answer to an id it didn't mint),
    // the sources' list changed, each section's outcome
    let told: Vec<CoreEvent> = r.core_events().split_off(before);
    assert!(told.iter().any(|e| matches!(
        e,
        CoreEvent::Settings(SettingsEvent::Changed { by: None, settings, .. })
            if matches!(settings.get("library.tmdb_key").map(|s| &s.value),
                Some(Value::Secret { set: true, .. }))
    )));
    assert!(told.iter().all(|e| !matches!(
        e,
        CoreEvent::Settings(SettingsEvent::Changed { by: Some(_), .. })
            | CoreEvent::Settings(SettingsEvent::Unchanged { .. })
            | CoreEvent::Settings(SettingsEvent::Refused { .. })
            | CoreEvent::Sources(SourcesEvent::Sources { .. })
    )));
    assert!(told.contains(&CoreEvent::Sources(SourcesEvent::Changed)));
    let sections: Vec<(Section, SectionResult)> = told
        .iter()
        .filter_map(|e| match e {
            CoreEvent::Setup(SetupEvent::Section { section, result }) => {
                Some((*section, result.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        sections,
        [
            (Section::Tmdb, SectionResult::SavedUnchecked),
            (Section::Radarr, SectionResult::SavedUnchecked),
            (Section::Sources, SectionResult::SavedUnchecked),
            (
                Section::Radarr,
                SectionResult::Refused(tern_api::setup::SectionRefusal::Invalid)
            ),
        ]
    );
    assert!(!format!("{told:?}").contains(TMDB));
}

/// The Tern helper's buttons go the way Settings' dialog does, to the requests' thread, and
/// its answer comes back to the page alone: the UI minted no such request.
#[test]
fn the_helper_s_buttons_ask_radarr_and_only_the_page_hears_the_answer() {
    use crate::library::tests::{Fs, Scratch, config_for_shell, no_sqlite};
    // no library in this run: said at once
    let mut r = Rig::new(Options {
        setup: Some(config()),
        ..Options::default()
    });
    r.ask(SetupRequest::Start { id: SetupId(1) });
    let p = port(&r);
    let look = "code=482916&section=radarr&action=preview";
    let (_, body) = post(&mut r, p, look);
    assert!(body.contains("Tern helper: not done: the box is busy"));
    drop(r);
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let mut r = Rig::new(Options {
        setup: Some(config()),
        library: Some(config_for_shell(&scratch, &Fs::with(&[]))),
        ..Options::default()
    });
    r.ready();
    r.ask(SetupRequest::Start { id: SetupId(1) });
    let p = port(&r);
    // no address yet
    let (status, body) = post(&mut r, p, look);
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(body.contains("save Radarr's address and API key first"));
    // one where nothing answers: a port just given back
    let free = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|l| l.local_addr())
        .expect("a port");
    let save = format!(
        "code=482916&section=radarr&url=http%3A%2F%2F127.0.0.1%3A{}&key=0f1e2d3c4b5a69788796a5b4c3d2e1f0",
        free.port()
    );
    post(&mut r, p, &save);
    for action in ["preview", "install", "remove&sure=1"] {
        let (_, body) = post(
            &mut r,
            p,
            &format!("code=482916&section=radarr&action={action}"),
        );
        assert!(body.contains("Radarr isn't answering"), "{action}");
        assert!(body.contains("Install it in Radarr"), "{action}");
    }
    assert!(r.core_events().iter().all(|e| !matches!(
        e,
        CoreEvent::Library(
            tern_api::library::LibraryEvent::ArrHookPreview { .. }
                | tern_api::library::LibraryEvent::ArrHookDone { .. }
        )
    )));
}

/// A Radarr key stays with its server on both paths, the phone's and Settings': an address
/// moved to another host, port or scheme with no key clears the kept one (the page and the
/// UI then show it not set), so it is never sent to the new host.
#[test]
fn a_kept_arr_key_is_cleared_when_the_phone_or_settings_moves_the_address() {
    const KEY: &str = "0123456789abcdef0123456789abcdef";
    let key_set = |r: &Rig| match r
        .ui_settings()
        .get("radarr.api_key")
        .map(|s| s.value.clone())
    {
        Some(Value::Secret { set, .. }) => set,
        other => panic!("{other:?}"),
    };
    let mut r = Rig::new(Options {
        setup: Some(config()),
        ..Options::default()
    });
    r.ask(SetupRequest::Start { id: SetupId(1) });
    let p = port(&r);
    post(
        &mut r,
        p,
        &format!("code=482916&section=radarr&url=http%3A%2F%2F10.77.0.9%3A7878&key={KEY}"),
    );
    r.until("the key kept", key_set);
    // the same server, another base path, the key field empty: kept
    post(
        &mut r,
        p,
        "code=482916&section=radarr&url=http%3A%2F%2F10.77.0.9%3A7878%2Fradarr&key=",
    );
    assert!(key_set(&r));
    // the phone: another host, no key
    let (_, body) = post(
        &mut r,
        p,
        "code=482916&section=radarr&url=http%3A%2F%2F10.77.0.10%3A7878&key=",
    );
    assert!(!body.contains(KEY));
    r.until("the key cleared", |r| !key_set(r));
    r.until("the store saved", |r| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.lines().any(|l| l == "radarr.api_key="))
    });
    assert_eq!(r.shell.settings.prefs().arr().radarr.endpoint(), None);
    // Settings on the TV: the key again, then another port
    r.ask(SettingsRequest::Set {
        id: SettingsId(1),
        key: "radarr.api_key".into(),
        value: Value::Text(KEY.into()),
    });
    assert!(key_set(&r));
    r.ask(SettingsRequest::Set {
        id: SettingsId(2),
        key: "radarr.url".into(),
        value: Value::Text("http://10.77.0.10:7879".into()),
    });
    assert!(!key_set(&r));
    assert!(r.core_events().iter().any(|e| matches!(
        e,
        CoreEvent::Settings(SettingsEvent::Changed { by: Some(SettingsId(2)), changes, .. })
            if changes.iter().any(|c| matches!(c,
                tern_api::settings::Change::Value(k) if k.as_str() == "radarr.api_key"))
    )));
    assert_eq!(r.shell.settings.prefs().arr().radarr.api_key, None);
}

#[test]
fn finish_switches_setup_done_on_in_the_store() {
    let mut r = Rig::new(Options::default());
    r.ask(SetupRequest::Finish { id: SetupId(1) });
    r.until("setup.done kept", |r| {
        r.saved
            .lock()
            .expect("saved")
            .last()
            .is_some_and(|t| t.lines().any(|l| l == "setup.done=on"))
    });
    assert_eq!(
        setup_told(&r),
        [SetupEvent::Done {
            id: SetupId(1),
            done: true
        }]
    );
    assert_eq!(
        r.ui_settings().get("setup.done").map(|s| s.value.clone()),
        Some(Value::Switch(true))
    );
}

#[test]
fn ssh_s_requests_go_through_the_helper_and_no_password_is_told() {
    const PASSWORD: &str = "a very good password";
    let helper = Arc::new(FakeHelper::default());
    let mut r = Rig::new(Options {
        ssh: Some(crate::ssh::SshGate::new(Box::new(helper.clone()))),
        ..Options::default()
    });
    // one at a time, each answered before the next, as a UI's settings page asks: asked at
    // once, the third and fourth could find the helper's queue (`ssh::QUEUE`) still full
    // and be answered `Busy` (which `ssh::tests` covers)
    let requests = [
        SetupRequest::SshStatus { id: SetupId(1) },
        SetupRequest::SshPassword {
            id: SetupId(2),
            password: SecretText::new("short"),
        },
        SetupRequest::SshPassword {
            id: SetupId(3),
            password: SecretText::new(PASSWORD),
        },
        SetupRequest::SshSwitch {
            id: SetupId(4),
            on: false,
        },
    ];
    for (n, request) in requests.into_iter().enumerate() {
        r.ask(request);
        r.until("its answer", |r| setup_told(r).len() == n + 1);
    }
    let default = SshStatus {
        on: true,
        password: SshPassword::Default,
        sharing: SshSharing::Ready,
    };
    assert_eq!(
        setup_told(&r),
        [
            SetupEvent::Ssh {
                id: SetupId(1),
                status: Ok(default)
            },
            SetupEvent::Ssh {
                id: SetupId(2),
                status: Err(SshError::Refused(PasswordProblem::TooShort))
            },
            SetupEvent::Ssh {
                id: SetupId(3),
                status: Ok(SshStatus {
                    password: SshPassword::Changed,
                    ..default
                })
            },
            SetupEvent::Ssh {
                id: SetupId(4),
                status: Ok(SshStatus {
                    on: false,
                    password: SshPassword::Changed,
                    sharing: SshSharing::Ready
                })
            },
        ]
    );
    let calls = helper.state.lock().expect("helper").calls.clone();
    assert_eq!(
        calls,
        [
            "status",
            "set-password (20 bytes)",
            "status",
            "switch false",
            "status"
        ]
    );
    assert!(!format!("{:?}{calls:?}", r.core_events()).contains(PASSWORD));
}

#[test]
fn wireguard_s_requests_go_through_the_helper_and_no_config_is_told() {
    use crate::wireguard::WireGuardGate;
    use crate::wireguard::tests::{CONFIG, FakeWireGuard, SECRETS};
    use tern_api::setup::{WireGuardError, WireGuardProblem, WireGuardState};
    let helper = Arc::new(FakeWireGuard::default());
    let mut r = Rig::new(Options {
        wireguard: Some(WireGuardGate::new(Box::new(helper.clone()))),
        ..Options::default()
    });
    let import = |n| SetupRequest::WireGuardImport {
        id: SetupId(n),
        config: SecretText::new(CONFIG),
    };
    let mut answers = Vec::new();
    let mut ask = |r: &mut Rig, request: SetupRequest| {
        let id = request.id();
        answers.push(id);
        r.ask(request);
        r.until("its answer", |r| setup_told(r).len() == answers.len());
        match setup_told(r).pop() {
            Some(SetupEvent::WireGuard { id: to, status }) => {
                assert_eq!(to, id);
                status.map(|s| (s.enabled, s.state))
            }
            other => panic!("wireguard: {other:?}"),
        }
    };
    let status = |n| SetupRequest::WireGuardStatus { id: SetupId(n) };
    assert_eq!(ask(&mut r, status(1)), Ok((false, WireGuardState::Off)));
    helper.lock().refuse = Some(WireGuardProblem::NotAllTraffic);
    assert_eq!(
        ask(&mut r, import(2)),
        Err(WireGuardError::Refused(WireGuardProblem::NotAllTraffic))
    );
    helper.lock().refuse = None;
    assert_eq!(
        ask(&mut r, import(3)),
        Ok((true, WireGuardState::Connecting))
    );
    // it connects by itself: a UI that asks again sees it
    helper.lock().status.state = WireGuardState::Connected;
    assert_eq!(
        ask(&mut r, status(4)),
        Ok((true, WireGuardState::Connected))
    );
    let off = SetupRequest::WireGuardSwitch {
        id: SetupId(5),
        on: false,
    };
    assert_eq!(ask(&mut r, off), Ok((false, WireGuardState::Off)));
    let remove = SetupRequest::WireGuardRemove { id: SetupId(6) };
    assert_eq!(ask(&mut r, remove), Ok((false, WireGuardState::Off)));
    // nothing asks the helper by itself, however long
    let calls = helper.lock().calls.len();
    r.wait(Duration::from_secs(3600));
    assert_eq!(helper.lock().calls.len(), calls);
    let told = format!("{:?}", r.core_events());
    for secret in SECRETS.iter().chain(&["example.test"]) {
        assert!(!told.contains(secret), "{secret}");
    }
    // no helper at all
    let mut r = Rig::new(Options::default());
    r.ask(import(7));
    assert_eq!(
        setup_told(&r).last(),
        Some(&SetupEvent::WireGuard {
            id: SetupId(7),
            status: Err(WireGuardError::Unavailable)
        })
    );
}
