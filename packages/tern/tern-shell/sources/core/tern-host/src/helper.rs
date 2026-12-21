// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What the core's root helpers share (`tern-ssh`: `crate::ssh`; `tern-wireguard`:
//! `crate::wireguard`): one run of a helper ([`run`]), and the thread a UI's requests to one
//! wait their turn on ([`Worker`]).
//!
//! A helper is run by its absolute path with no shell and no environment, its verb fixed;
//! what is secret goes on its standard input only (then closed), and its output is read up to
//! [`OUTPUT_MAX`], once it has ended. One that takes longer than it may is killed.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_api::setup::{SetupEvent, SetupId};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// A helper's output, and its error output, at most.
const OUTPUT_MAX: u64 = 4096;
/// A UI's requests waiting for a helper at most.
pub(crate) const QUEUE: usize = 2;
const POLL: Duration = Duration::from_millis(10);

/// How a run ended.
pub(crate) struct Ran {
    /// The exit code; none: killed (its time up, a signal).
    pub(crate) code: Option<i32>,
    pub(crate) out: String,
    /// The error output: the caller's to read, and to log only what can't hold a secret.
    pub(crate) err: String,
}

/// Why a helper wasn't run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotRun {
    /// No such program (a development run).
    Missing,
    CantStart,
}

/// Runs `program` with `args`, `input` on its standard input (at most 64 KB, which the pipe
/// takes whole whether the helper reads it or not), for at most `within`. `who` names it in
/// the journal.
pub(crate) fn run(
    who: &str,
    program: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    within: Duration,
) -> Result<Ran, NotRun> {
    let verb = args.first().copied().unwrap_or("");
    let mut child = Command::new(program)
        .args(args)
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
                NotRun::Missing
            } else {
                log!("{who}: {} {verb} can't start: {e}", program.display());
                NotRun::CantStart
            }
        })?;
    if let Some(bytes) = input {
        let written = child.stdin.take().map(|mut s| s.write_all(bytes));
        if !matches!(written, Some(Ok(()))) {
            log!("{who}: {verb}: its input couldn't be handed over");
        }
        // stdin dropped: closed
    }
    let mut ran = Ran {
        code: None,
        out: String::new(),
        err: String::new(),
    };
    let end = Instant::now() + within;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                ran.code = status.code();
                break;
            }
            Ok(None) if Instant::now() < end => std::thread::sleep(POLL),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                log!("{who}: {verb}: no answer in time");
                // its output isn't waited for: a process it left could hold it open
                return Ok(ran);
            }
        }
    }
    if let Some(s) = child.stdout.take() {
        let _ = s.take(OUTPUT_MAX).read_to_string(&mut ran.out);
    }
    if let Some(s) = child.stderr.take() {
        let _ = s.take(OUTPUT_MAX).read_to_string(&mut ran.err);
    }
    Ok(ran)
}

/// Why a job wasn't queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotAsked {
    /// [`QUEUE`] wait already.
    Busy,
    /// The thread is gone.
    Gone,
}

/// A helper's thread: a UI's requests, one at a time, each answered through `tell`. The loop
/// never waits for it (but at the program's end, for the run under way).
pub(crate) struct Worker<J> {
    tx: Option<SyncSender<(SetupId, J)>>,
    thread: Option<JoinHandle<()>>,
}

impl<J: Send + 'static> Worker<J> {
    /// The thread `name`, which has each job carried out by `answer`.
    pub(crate) fn spawn(
        name: &'static str,
        answer: impl Fn(SetupId, J) -> SetupEvent + Send + 'static,
        tell: Arc<dyn Fn(SetupEvent) + Send + Sync>,
    ) -> std::io::Result<Worker<J>> {
        let (tx, rx) = mpsc::sync_channel::<(SetupId, J)>(QUEUE);
        let thread = crate::threads::spawn(name, move || {
            while let Ok((id, job)) = rx.recv() {
                tell(answer(id, job));
            }
        })?;
        Ok(Worker {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    /// Queued, or refused `Busy` with the queue full (the job, its secrets zeroed, dropped).
    pub(crate) fn ask(&self, id: SetupId, job: J) -> Result<(), NotAsked> {
        let tx = self.tx.as_ref().ok_or(NotAsked::Gone)?;
        tx.try_send((id, job)).map_err(|e| match e {
            TrySendError::Full(_) => NotAsked::Busy,
            TrySendError::Disconnected(_) => NotAsked::Gone,
        })
    }
}

impl<J> Drop for Worker<J> {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
