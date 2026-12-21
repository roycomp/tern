// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use crate::ssh::tests::Script;
use std::sync::mpsc;
use tern_api::setup::SetupId;

/// A config whose keys are plainly none (43 of one letter and `=`), for the tests that look
/// for any of it where it must not be.
pub(crate) const CONFIG: &str = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n\
Address = 10.99.0.2/32\nPostUp = touch /tmp/never\n\n[Peer]\n\
PublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=\n\
AllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vpn.example.test:51820\n";
/// What of [`CONFIG`] must show nowhere.
pub(crate) const SECRETS: [&str; 3] = ["AAAAAAAA", "BBBBBBBB", "10.99.0.2"];

/// A helper for the tests: answers as set, records each call (a config's length only), keeps
/// the last config given.
pub(crate) struct FakeWireGuard {
    pub(crate) state: Mutex<FakeState>,
}

pub(crate) struct FakeState {
    pub(crate) status: WireGuardStatus,
    /// Every call fails so.
    pub(crate) fail: Option<WireGuardError>,
    /// An import is refused so.
    pub(crate) refuse: Option<WireGuardProblem>,
    pub(crate) calls: Vec<String>,
    pub(crate) given: Vec<u8>,
}

impl Default for FakeWireGuard {
    fn default() -> FakeWireGuard {
        FakeWireGuard {
            state: Mutex::new(FakeState {
                status: WireGuardStatus::none(),
                fail: None,
                refuse: None,
                calls: Vec::new(),
                given: Vec::new(),
            }),
        }
    }
}

impl FakeWireGuard {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().expect("state")
    }

    fn call(&self, what: String) -> Result<std::sync::MutexGuard<'_, FakeState>, WireGuardError> {
        let mut s = self.lock();
        s.calls.push(what);
        match s.fail {
            Some(e) => Err(e),
            None => Ok(s),
        }
    }
}

impl WireGuardHelper for Arc<FakeWireGuard> {
    fn status(&self) -> Result<WireGuardStatus, WireGuardError> {
        Ok(self.call("status".into())?.status.clone())
    }

    fn import(&self, config: &[u8]) -> Result<(), WireGuardError> {
        let mut s = self.call(format!("import ({} bytes)", config.len()))?;
        s.given = config.to_vec();
        if let Some(p) = s.refuse {
            return Err(WireGuardError::Refused(p));
        }
        s.status = WireGuardStatus {
            config: WireGuardConfig::Ok,
            enabled: true,
            state: WireGuardState::Connecting,
            endpoint: Some("vpn.example.test:51820".into()),
            ignored: vec!["PostUp".into()],
            ..WireGuardStatus::none()
        };
        Ok(())
    }

    fn switch(&self, on: bool) -> Result<(), WireGuardError> {
        let mut s = self.call(format!("switch {on}"))?;
        s.status.enabled = on;
        s.status.state = if on {
            WireGuardState::Connecting
        } else {
            WireGuardState::Off
        };
        Ok(())
    }

    fn remove(&self) -> Result<(), WireGuardError> {
        self.call("remove".into())?.status = WireGuardStatus::none();
        Ok(())
    }
}

#[test]
fn a_status_is_read_line_by_line() {
    assert_eq!(
        parse_status("config=none\nenabled=no\nstate=off\n"),
        Some(WireGuardStatus::none())
    );
    assert_eq!(
        parse_status(
            "config=ok\nenabled=yes\nstate=connected\nendpoint=[2001:db8::1]:51820\n\
handshake=17\nignored=PostUp,PostDown\nnews=later\n"
        ),
        Some(WireGuardStatus {
            config: WireGuardConfig::Ok,
            enabled: true,
            state: WireGuardState::Connected,
            trouble: None,
            endpoint: Some("[2001:db8::1]:51820".into()),
            handshake: Some(Duration::from_secs(17)),
            ignored: vec!["PostUp".into(), "PostDown".into()],
        })
    );
    let failed = |problem: &str| {
        parse_status(&format!(
            "config=ok\nenabled=yes\nstate=failed\nproblem={problem}\n"
        ))
        .and_then(|s| s.trouble)
    };
    for (name, want) in [
        ("no-network", Some(WireGuardTrouble::NoNetwork)),
        ("endpoint-lookup", Some(WireGuardTrouble::EndpointLookup)),
        ("no-handshake", Some(WireGuardTrouble::NoHandshake)),
        ("internal", Some(WireGuardTrouble::Internal)),
        ("a-new-one", None),
    ] {
        assert_eq!(failed(name), want, "{name}");
    }
    for (reason, want) in [
        ("reason=no-peer\n", WireGuardProblem::NoPeer),
        ("reason=a-new-one\n", WireGuardProblem::Other),
        ("reason=\n", WireGuardProblem::Other),
        ("", WireGuardProblem::Other),
    ] {
        assert_eq!(
            parse_status(&format!(
                "config=invalid\n{reason}enabled=yes\nstate=failed\n"
            ))
            .map(|s| s.config),
            Some(WireGuardConfig::Invalid(want))
        );
    }
    // without the three every status has, or with a word it doesn't know: none
    for bad in [
        "",
        "config=ok\nenabled=yes\n",
        "config=ok\nstate=off\n",
        "enabled=no\nstate=off\n",
        "config=ok\nenabled=maybe\nstate=off\n",
        "config=ok\nenabled=yes\nstate=dancing\n",
        "config\nenabled\nstate\n",
    ] {
        assert_eq!(parse_status(bad), None, "{bad:?}");
    }
    // strange values are dropped, not shown
    let odd = parse_status(&format!(
        "config=ok\nenabled=yes\nstate=connected\nendpoint=a b\nhandshake=-3\nignored=,<b>,Table,{}\n",
        "x".repeat(IGNORED_MAX + 1)
    ))
    .expect("status");
    assert_eq!((odd.endpoint, odd.handshake), (None, None));
    assert_eq!(odd.ignored, ["Table"]);
}

#[test]
fn every_reason_of_the_helper_has_its_refusal() {
    let reasons = [
        "too-big",
        "not-a-config",
        "bad-private-key",
        "bad-address",
        "no-peer",
        "many-peers",
        "bad-public-key",
        "bad-preshared-key",
        "bad-endpoint",
        "not-all-traffic",
        "bad-value",
        "something-new",
    ];
    for (reason, want) in reasons.iter().zip(WireGuardProblem::ALL) {
        assert_eq!(
            parse_refusal(&format!("a line\ntern-wireguard: refused: {reason}\n")),
            Some(want),
            "{reason}"
        );
    }
    assert_eq!(parse_refusal("tern-wireguard: not root\n"), None);
    assert_eq!(parse_refusal(""), None);
}

#[test]
fn the_box_s_helper_gets_the_config_on_its_input_only() {
    if !std::path::Path::new("/bin/sh").exists() {
        return;
    }
    let s = Script::new(
        100_000 + line!(),
        r#"dir=${0%/*}
echo "$*" >> "$dir/args"
case "$1" in
status) echo config=ok; echo enabled=yes; echo state=connecting ;;
import)
  [ "$2" = - ] || exit 2
  : > "$dir/given"
  while IFS= read -r line; do printf '%s\n' "$line" >> "$dir/given"; done
  if [ -e "$dir/refuse" ]; then
    echo "tern-wireguard: refused: not-all-traffic" >&2; exit 3
  fi ;;
on) ;;
off) echo "tern-wireguard: systemctl failed" >&2; exit 1 ;;
remove) exit 3 ;;
*) exit 2 ;;
esac"#,
    );
    let h = BoxWireGuard::at(s.program(), Duration::from_secs(10));
    assert_eq!(h.import(CONFIG.as_bytes()), Ok(()));
    assert_eq!(s.read("given").as_deref(), Some(CONFIG));
    assert_eq!(
        h.status().map(|s| (s.enabled, s.state)),
        Ok((true, WireGuardState::Connecting))
    );
    assert_eq!(h.switch(true), Ok(()));
    assert_eq!(h.switch(false), Err(WireGuardError::Failed));
    assert_eq!(
        h.remove(),
        Err(WireGuardError::Failed),
        "3 without a reason"
    );
    std::fs::write(s.0.join("refuse"), "").expect("refuse");
    assert_eq!(
        h.import(CONFIG.as_bytes()),
        Err(WireGuardError::Refused(WireGuardProblem::NotAllTraffic))
    );
    assert_eq!(
        s.read("args").as_deref(),
        Some("import -\nstatus\non\noff\nremove\nimport -\n")
    );
    let missing = BoxWireGuard::at(s.0.join("nothing-here"), Duration::from_secs(1));
    assert_eq!(missing.status(), Err(WireGuardError::Unavailable));
    assert_eq!(
        missing.import(CONFIG.as_bytes()),
        Err(WireGuardError::Unavailable)
    );
}

/// The largest config goes to a helper that reads none of it, and one that never ends is
/// given up on: neither holds the caller.
#[test]
fn a_helper_that_doesn_t_read_or_doesn_t_end_is_bounded() {
    if !std::path::Path::new("/bin/sh").exists() {
        return;
    }
    let big = vec![b'x'; WIREGUARD_CONFIG_MAX];
    let s = Script::new(
        100_000 + line!(),
        "echo 'tern-wireguard: refused: too-big' >&2; exit 3",
    );
    assert_eq!(
        BoxWireGuard::at(s.program(), Duration::from_secs(10)).import(&big),
        Err(WireGuardError::Refused(WireGuardProblem::TooBig))
    );
    let s = Script::new(100_000 + line!(), "while :; do :; done");
    let started = std::time::Instant::now();
    assert_eq!(
        BoxWireGuard::at(s.program(), Duration::from_millis(100)).import(&big),
        Err(WireGuardError::Failed)
    );
    assert!(started.elapsed() < Duration::from_secs(8));
}

#[test]
fn the_gate_checks_first_and_the_worker_answers_with_the_status_after() {
    let fake = Arc::new(FakeWireGuard::default());
    let gate = WireGuardGate::new(Box::new(fake.clone()));
    for (config, p) in [
        (Vec::new(), WireGuardProblem::NotAConfig),
        (b" \r\n\t".to_vec(), WireGuardProblem::NotAConfig),
        (
            vec![b'x'; WIREGUARD_CONFIG_MAX + 1],
            WireGuardProblem::TooBig,
        ),
    ] {
        assert_eq!(gate.import(&Wiped(config)), Err(WireGuardError::Refused(p)));
    }
    assert!(fake.lock().calls.is_empty(), "the helper not even asked");
    assert_eq!(gate.switch(true), Err(WireGuardError::NoConfig));
    assert_eq!(
        std::mem::take(&mut fake.lock().calls),
        ["status"],
        "nothing switched"
    );
    fake.lock().status.config = WireGuardConfig::Invalid(WireGuardProblem::BadEndpoint);
    assert_eq!(
        gate.switch(true),
        Err(WireGuardError::Refused(WireGuardProblem::BadEndpoint))
    );
    fake.lock().calls.clear();

    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let worker = WireGuardWorker::start(
        gate,
        Arc::new(move |e| {
            let _ = tx.lock().map(|t| t.send(e));
        }),
    )
    .expect("worker");
    let mut answers = Vec::new();
    for (n, job) in [
        WireGuardJob::Import(Wiped::from_str(CONFIG)),
        WireGuardJob::Status,
        WireGuardJob::Switch(false),
        WireGuardJob::Switch(true),
        WireGuardJob::Remove,
    ]
    .into_iter()
    .enumerate()
    {
        let id = SetupId(n as u64 + 1);
        worker.ask(id, job).expect("queued");
        match rx.recv_timeout(Duration::from_secs(10)).expect("answer") {
            SetupEvent::WireGuard {
                id: to,
                status: Ok(s),
            } => {
                assert_eq!(to, id);
                answers.push(s);
            }
            other => panic!("wireguard: {other:?}"),
        }
    }
    use WireGuardState as S;
    let states: Vec<_> = answers.iter().map(|s| (s.enabled, s.state)).collect();
    assert_eq!(
        states,
        [
            (true, S::Connecting),
            (true, S::Connecting),
            (false, S::Off),
            (true, S::Connecting),
            (false, S::Off)
        ]
    );
    assert_eq!(answers[4], WireGuardStatus::none());
    let state = fake.lock();
    assert_eq!(state.given, CONFIG.as_bytes(), "the bytes as given");
    let shown = format!("{answers:?}{:?}", state.calls);
    for secret in SECRETS {
        assert!(!shown.contains(secret), "{secret}");
    }
}
