// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! SSH's choice (docs/decisions/0017-phone-setup-first-boot-and-ssh.md, point 4), through the
//! root helper `tern-ssh` (packages/tern/tern-ssh; its script's header is the interface): run
//! by its absolute path with no shell, one command a call, within [`ANSWER_WITHIN`].
//!
//! - `tern-ssh status`: `ssh=on|off` and `password=default|changed` on its output, exit 0;
//!   `password=unknown` with exit 1 when the shadow file has no root entry it can read (the
//!   core says it can't tell: [`SshPassword::Unknown`]).
//! - `tern-ssh enable` / `disable`: exit 0 done, 1 a step failed.
//! - `tern-ssh set-password`: the password on its standard input only (then the input
//!   closed), never on its command line or in its environment; exit 3 with
//!   `tern-ssh: refused: too-short|too-long|bad-character` on its error output when it refuses
//!   it (nothing changed).
//!
//! The password passes through memory only: a copy made for the helper is zeroed once
//! written ([`Wiped`]), it is never logged, kept or put in an error, and a line of the
//! helper's error output that held it would not be logged either. A UI's requests run on a
//! thread of their own ([`SshWorker`], `ssh-helper`), one at a time from a queue of
//! [`QUEUE`] (more: `Busy`), so the loop never waits on the helper; the setup page's server
//! calls the helper on its own thread. [`SshGate`] keeps the two from running it at once.
//! Tests give a fake helper ([`SshHelper`]).

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_api::setup::{PasswordProblem, SetupEvent, SetupId, SshError, SshPassword, SshStatus};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// The helper on the box.
pub(crate) const HELPER: &str = "/usr/bin/tern-ssh";
/// How long a call may take: the helper starts or stops a service at most.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(20);
/// A UI's SSH requests waiting at most.
pub(crate) const QUEUE: usize = 2;
const POLL: Duration = Duration::from_millis(10);

/// Bytes zeroed when dropped (a password, a request's body).
#[derive(Default)]
pub(crate) struct Wiped(pub(crate) Vec<u8>);

impl Wiped {
    pub(crate) fn from_str(s: &str) -> Wiped {
        Wiped(s.as_bytes().to_vec())
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Zeroes `bytes` (kept from being optimised away).
pub(crate) fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// Zeroes a string's bytes and empties it.
pub(crate) fn wipe_string(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    wipe(&mut bytes);
}

/// What the core asks of the helper.
pub(crate) trait SshHelper: Send + Sync {
    fn status(&self) -> Result<SshStatus, SshError>;
    /// SSH on or off.
    fn switch(&self, on: bool) -> Result<(), SshError>;
    /// Root's password (its bytes; the caller zeroes them).
    fn set_password(&self, password: &[u8]) -> Result<(), SshError>;
}

/// The helper, one call at a time.
pub(crate) struct SshGate {
    helper: Box<dyn SshHelper>,
    busy: Mutex<()>,
}

impl SshGate {
    pub(crate) fn new(helper: Box<dyn SshHelper>) -> Arc<SshGate> {
        Arc::new(SshGate {
            helper,
            busy: Mutex::new(()),
        })
    }

    fn with<T>(
        &self,
        f: impl FnOnce(&dyn SshHelper) -> Result<T, SshError>,
    ) -> Result<T, SshError> {
        let _held = self.busy.lock().map_err(|_| SshError::Failed)?;
        f(&*self.helper)
    }

    pub(crate) fn status(&self) -> Result<SshStatus, SshError> {
        self.with(|h| h.status())
    }

    /// On or off, then the status after.
    pub(crate) fn switch(&self, on: bool) -> Result<SshStatus, SshError> {
        self.with(|h| {
            h.switch(on)?;
            h.status()
        })
    }

    /// The password checked as the helper checks it, set, then the status after.
    pub(crate) fn set_password(&self, password: &Wiped) -> Result<SshStatus, SshError> {
        let text = std::str::from_utf8(&password.0)
            .map_err(|_| SshError::Refused(PasswordProblem::BadCharacter))?;
        tern_api::setup::check_ssh_password(text).map_err(SshError::Refused)?;
        self.with(|h| {
            h.set_password(&password.0)?;
            h.status()
        })
    }
}

/// The helper on the box ([`HELPER`]).
pub(crate) struct BoxHelper {
    pub(crate) program: PathBuf,
    pub(crate) within: Duration,
}

impl BoxHelper {
    pub(crate) fn on_the_box() -> BoxHelper {
        BoxHelper {
            program: PathBuf::from(HELPER),
            within: ANSWER_WITHIN,
        }
    }

    /// Runs `verb` (with `input` on its standard input): its exit code (none: killed or not
    /// waited for), its output, its error output.
    fn run(
        &self,
        verb: &str,
        input: Option<&[u8]>,
    ) -> Result<(Option<i32>, String, String), SshError> {
        let mut child = Command::new(&self.program)
            .arg(verb)
            .env_clear()
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    SshError::Unavailable
                } else {
                    log!("ssh: {} {verb} can't start: {e}", self.program.display());
                    SshError::Failed
                }
            })?;
        if let Some(bytes) = input {
            let written = child.stdin.take().map(|mut s| s.write_all(bytes));
            if !matches!(written, Some(Ok(()))) {
                log!("ssh: {verb}: the password couldn't be handed over");
            }
            // stdin dropped: closed
        }
        let end = Instant::now() + self.within;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) if Instant::now() < end => std::thread::sleep(POLL),
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    log!("ssh: {verb}: no answer in time");
                    break None;
                }
            }
        };
        let mut out = String::new();
        let mut err = String::new();
        if let Some(mut s) = child.stdout.take() {
            let _ = s.by_ref().take(4096).read_to_string(&mut out);
        }
        if let Some(mut s) = child.stderr.take() {
            let _ = s.by_ref().take(4096).read_to_string(&mut err);
        }
        Ok((code, out, err))
    }
}

/// The helper's error output for the journal: its first line, unless it holds `secret`.
fn said(err: &str, secret: Option<&[u8]>) -> String {
    let line = err.lines().next().unwrap_or("").trim();
    let leaks =
        secret.is_some_and(|s| !s.is_empty() && line.as_bytes().windows(s.len()).any(|w| w == s));
    if leaks {
        "(a line not shown)".into()
    } else {
        line.chars().take(200).collect()
    }
}

/// `status`'s output.
pub(crate) fn parse_status(out: &str) -> Option<SshStatus> {
    let mut on = None;
    let mut password = None;
    for line in out.lines() {
        match line.trim() {
            "ssh=on" => on = Some(true),
            "ssh=off" => on = Some(false),
            "password=default" => password = Some(SshPassword::Default),
            "password=changed" => password = Some(SshPassword::Changed),
            "password=unknown" => password = Some(SshPassword::Unknown),
            _ => {}
        }
    }
    Some(SshStatus {
        on: on?,
        password: password?,
    })
}

/// `set-password`'s refusal (exit 3): its reason.
pub(crate) fn parse_refusal(err: &str) -> Option<PasswordProblem> {
    let reason = err
        .lines()
        .find_map(|l| l.trim().strip_prefix("tern-ssh: refused: "))?;
    match reason.trim() {
        "too-short" => Some(PasswordProblem::TooShort),
        "too-long" => Some(PasswordProblem::TooLong),
        "bad-character" => Some(PasswordProblem::BadCharacter),
        _ => None,
    }
}

impl SshHelper for BoxHelper {
    fn status(&self) -> Result<SshStatus, SshError> {
        let (code, out, err) = self.run("status", None)?;
        match (code, parse_status(&out)) {
            (Some(0), Some(s)) => Ok(s),
            // no readable root entry: it can't tell
            (Some(1), Some(s)) if s.password == SshPassword::Unknown => Ok(s),
            _ => {
                log!("ssh: status failed ({code:?}): {}", said(&err, None));
                Err(SshError::Failed)
            }
        }
    }

    fn switch(&self, on: bool) -> Result<(), SshError> {
        let verb = if on { "enable" } else { "disable" };
        let (code, _, err) = self.run(verb, None)?;
        if code == Some(0) {
            log!("ssh: {verb}d");
            Ok(())
        } else {
            log!("ssh: {verb} failed ({code:?}): {}", said(&err, None));
            Err(SshError::Failed)
        }
    }

    fn set_password(&self, password: &[u8]) -> Result<(), SshError> {
        let (code, _, err) = self.run("set-password", Some(password))?;
        match code {
            Some(0) => {
                log!("ssh: root's password changed");
                Ok(())
            }
            Some(3) => match parse_refusal(&err) {
                Some(p) => {
                    log!("ssh: the new password was refused ({p:?})");
                    Err(SshError::Refused(p))
                }
                None => Err(SshError::Failed),
            },
            _ => {
                log!(
                    "ssh: set-password failed ({code:?}): {}",
                    said(&err, Some(password))
                );
                Err(SshError::Failed)
            }
        }
    }
}

/// A UI's SSH request for the worker.
pub(crate) enum SshJob {
    Status,
    Switch(bool),
    Password(Wiped),
}

/// The `ssh-helper` thread: a UI's SSH requests, one at a time; each answered through `tell`.
pub(crate) struct SshWorker {
    tx: Option<SyncSender<(SetupId, SshJob)>>,
    thread: Option<JoinHandle<()>>,
}

impl SshWorker {
    pub(crate) fn start(
        gate: Arc<SshGate>,
        tell: Arc<dyn Fn(SetupEvent) + Send + Sync>,
    ) -> std::io::Result<SshWorker> {
        let (tx, rx) = mpsc::sync_channel::<(SetupId, SshJob)>(QUEUE);
        let thread = crate::threads::spawn("ssh-helper", move || {
            while let Ok((id, job)) = rx.recv() {
                let status = match &job {
                    SshJob::Status => gate.status(),
                    SshJob::Switch(on) => gate.switch(*on),
                    SshJob::Password(p) => gate.set_password(p),
                };
                drop(job);
                tell(SetupEvent::Ssh { id, status });
            }
        })?;
        Ok(SshWorker {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    /// Queued, or refused `Busy` with the queue full (the job, its password zeroed, dropped).
    pub(crate) fn ask(&self, id: SetupId, job: SshJob) -> Result<(), SshError> {
        let Some(tx) = &self.tx else {
            return Err(SshError::Unavailable);
        };
        match tx.try_send((id, job)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(SshError::Busy),
            Err(TrySendError::Disconnected(_)) => Err(SshError::Failed),
        }
    }
}

impl Drop for SshWorker {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
