// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use crate::helper::QUEUE;
use std::sync::mpsc::{self, Receiver};
use tern_api::setup::SetupId;

/// A helper for the tests: answers as set, records each call (a password's length only).
#[derive(Default)]
pub(crate) struct FakeHelper {
    pub(crate) state: Mutex<FakeState>,
}

pub(crate) struct FakeState {
    pub(crate) status: SshStatus,
    pub(crate) fail: Option<SshError>,
    /// `set-password` alone fails so.
    pub(crate) fail_password: Option<SshError>,
    pub(crate) calls: Vec<String>,
    /// Held up until the test lets it go (a slow helper).
    pub(crate) gate: Option<Receiver<()>>,
}

impl Default for FakeState {
    fn default() -> FakeState {
        FakeState {
            status: SshStatus {
                on: true,
                password: SshPassword::Default,
                sharing: SshSharing::Ready,
            },
            fail: None,
            fail_password: None,
            calls: Vec::new(),
            gate: None,
        }
    }
}

impl FakeHelper {
    fn call(&self, what: String) -> Result<std::sync::MutexGuard<'_, FakeState>, SshError> {
        let mut s = self.state.lock().map_err(|_| SshError::Failed)?;
        if let Some(rx) = s.gate.take() {
            drop(s);
            let _ = rx.recv_timeout(Duration::from_secs(10));
            s = self.state.lock().map_err(|_| SshError::Failed)?;
        }
        s.calls.push(what);
        match &s.fail {
            Some(e) => Err(e.clone()),
            None => Ok(s),
        }
    }
}

impl SshHelper for Arc<FakeHelper> {
    fn status(&self) -> Result<SshStatus, SshError> {
        Ok(self.call("status".into())?.status)
    }

    fn switch(&self, on: bool) -> Result<(), SshError> {
        self.call(format!("switch {on}"))?.status.on = on;
        Ok(())
    }

    fn set_password(&self, password: &[u8]) -> Result<(), SshError> {
        let mut s = self.call(format!("set-password ({} bytes)", password.len()))?;
        if let Some(e) = &s.fail_password {
            return Err(e.clone());
        }
        s.status.password = SshPassword::Changed;
        Ok(())
    }
}

#[test]
fn the_helper_s_output_and_refusals_are_read() {
    assert_eq!(
        parse_status("ssh=on\npassword=default\n"),
        Some(SshStatus {
            on: true,
            password: SshPassword::Default,
            sharing: SshSharing::None
        })
    );
    for (line, sharing) in [
        ("sharing=ready", SshSharing::Ready),
        ("sharing=password-needed", SshSharing::PasswordNeeded),
        ("sharing=later", SshSharing::None),
    ] {
        let out = format!("ssh=on\npassword=changed\n{line}\n");
        assert_eq!(parse_status(&out).map(|s| s.sharing), Some(sharing));
    }
    assert_eq!(
        parse_status("ssh=off\npassword=unknown\n").map(|s| s.password),
        Some(SshPassword::Unknown)
    );
    assert_eq!(parse_status("ssh=on\n"), None);
    assert_eq!(parse_status("ssh=maybe\npassword=changed"), None);
    for (err, p) in [
        (
            "tern-ssh: refused: too-short\n",
            Some(PasswordProblem::TooShort),
        ),
        (
            "tern-ssh: refused: too-long",
            Some(PasswordProblem::TooLong),
        ),
        (
            "tern-ssh: refused: bad-character\n",
            Some(PasswordProblem::BadCharacter),
        ),
        ("tern-ssh: refused: other", None),
        ("", None),
    ] {
        assert_eq!(parse_refusal(err), p, "{err:?}");
    }
    assert_eq!(
        said(
            "tern-ssh: oops hunter2hunter2\nmore",
            Some(b"hunter2hunter2")
        ),
        "(a line not shown)"
    );
    assert_eq!(
        said("tern-ssh: chpasswd failed\nmore", Some(b"hunter2hunter2")),
        "tern-ssh: chpasswd failed"
    );
}

/// A scratch folder with a stand-in helper script (sh builtins only: the helper runs with no
/// environment).
pub(crate) struct Script(pub(crate) PathBuf);

impl Script {
    /// `line` tells the tests' folders apart.
    pub(crate) fn new(line: u32, body: &str) -> Script {
        let dir = std::env::temp_dir().join(format!("tern-ssh-test-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("tern-ssh");
        crate::stand_in::script(&path, &format!("#!/bin/sh\n{body}\n"), 0o700);
        Script(dir)
    }

    pub(crate) fn program(&self) -> PathBuf {
        self.0.join("tern-ssh")
    }

    fn helper(&self) -> BoxHelper {
        BoxHelper {
            program: self.program(),
            within: Duration::from_secs(10),
        }
    }

    pub(crate) fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.0.join(name)).ok()
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_box_s_helper_is_run_by_its_verbs_and_exit_codes() {
    if !std::path::Path::new("/bin/sh").exists() {
        return;
    }
    let s = Script::new(
        line!(),
        r#"dir=${0%/*}
case "$1" in
status) echo ssh=on; echo password=default; echo sharing=ready ;;
enable) echo ok ;;
disable) echo "tern-ssh: systemctl failed" >&2; exit 1 ;;
set-password)
  IFS= read -r pw
  printf '%s' "$pw" > "$dir/given"
  if [ ${#pw} -lt 8 ]; then echo "tern-ssh: refused: too-short" >&2; exit 3; fi
  echo ok ;;
*) exit 2 ;;
esac"#,
    );
    let h = s.helper();
    assert_eq!(
        h.status(),
        Ok(SshStatus {
            on: true,
            password: SshPassword::Default,
            sharing: SshSharing::Ready
        })
    );
    assert_eq!(h.switch(true), Ok(()));
    assert_eq!(h.switch(false), Err(SshError::Failed));
    assert_eq!(h.set_password(b"a long password"), Ok(()));
    // on its standard input, as given, and nowhere else
    assert_eq!(s.read("given").as_deref(), Some("a long password"));
    assert_eq!(
        h.set_password(b"short"),
        Err(SshError::Refused(PasswordProblem::TooShort))
    );
    let missing = BoxHelper {
        program: s.0.join("nothing-here"),
        within: Duration::from_secs(1),
    };
    assert_eq!(missing.status(), Err(SshError::Unavailable));
}

#[test]
fn a_status_that_can_t_tell_is_unknown_not_a_failure() {
    if !std::path::Path::new("/bin/sh").exists() {
        return;
    }
    let s = Script::new(
        line!(),
        "echo ssh=off; echo password=unknown; echo sharing=password-needed; exit 1",
    );
    assert_eq!(
        s.helper().status(),
        Ok(SshStatus {
            on: false,
            password: SshPassword::Unknown,
            sharing: SshSharing::PasswordNeeded
        })
    );
    let s = Script::new(line!(), "echo ssh=on; exit 1");
    assert_eq!(s.helper().status(), Err(SshError::Failed));
}

#[test]
fn a_password_is_checked_before_the_helper_and_the_worker_answers_each_request() {
    let fake = Arc::new(FakeHelper::default());
    let gate = SshGate::new(Box::new(fake.clone()));
    assert_eq!(
        gate.set_password(&Wiped::from_str("short")),
        Err(SshError::Refused(PasswordProblem::TooShort))
    );
    assert_eq!(
        gate.set_password(&Wiped::from_str("tab\there and long")),
        Err(SshError::Refused(PasswordProblem::BadCharacter))
    );
    assert!(fake.state.lock().expect("state").calls.is_empty());
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let worker = SshWorker::start(
        gate.clone(),
        Arc::new(move |e| {
            let _ = tx.lock().map(|t| t.send(e));
        }),
    )
    .expect("worker");
    worker
        .ask(
            SetupId(1),
            SshJob::Password(Wiped::from_str("a long password")),
        )
        .expect("queued");
    worker
        .ask(SetupId(2), SshJob::Switch(false))
        .expect("queued");
    let answers: Vec<SetupEvent> = (0..2)
        .map(|_| rx.recv_timeout(Duration::from_secs(10)).expect("answer"))
        .collect();
    assert_eq!(
        answers,
        [
            SetupEvent::Ssh {
                id: SetupId(1),
                status: Ok(SshStatus {
                    on: true,
                    password: SshPassword::Changed,
                    sharing: SshSharing::Ready
                })
            },
            SetupEvent::Ssh {
                id: SetupId(2),
                status: Ok(SshStatus {
                    on: false,
                    password: SshPassword::Changed,
                    sharing: SshSharing::Ready
                })
            },
        ]
    );
    let calls = fake.state.lock().expect("state").calls.clone();
    assert_eq!(
        calls,
        [
            "set-password (15 bytes)",
            "status",
            "switch false",
            "status"
        ]
    );
    // nothing of the password in what was said or answered
    assert!(!format!("{answers:?}{calls:?}").contains("long password"));
    // a slow helper: the queue fills, then Busy
    let (let_go, held) = mpsc::channel();
    fake.state.lock().expect("state").gate = Some(held);
    let mut refused = 0;
    for n in 0..(QUEUE as u64 + 3) {
        if worker.ask(SetupId(10 + n), SshJob::Status) == Err(NotAsked::Busy) {
            refused += 1;
        }
    }
    assert!(refused >= 1);
    let_go.send(()).expect("go");
    drop(worker);
}

#[test]
fn wiped_bytes_are_zeroed() {
    let mut v = b"secret".to_vec();
    wipe(&mut v);
    assert_eq!(v, [0; 6]);
    let mut s = String::from("secret");
    wipe_string(&mut s);
    assert!(s.is_empty());
}
