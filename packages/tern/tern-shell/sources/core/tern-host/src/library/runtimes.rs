// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The lengths of a film's versions (docs/decisions/0018-versions-and-collections.md), read
//! before they are played: on the TMDB thread, after each of its rounds (a scan's new files
//! and the films just matched among them), each version not read yet of the films with two
//! or more on the box (`Library::versions_to_probe`; a film alone has TMDB's runtime) is read
//! by the file's probe (`super::probe`: one file at a time, at nice 19, in the queue a UI's
//! `FileInfo` waits in) and its length kept with the size and time it was read at
//! (`Library::put_runtime`), so `Version::runtime` is there when a UI shows the choice.
//!
//! - **Never while a file plays:** it steps back when one plays or anything would start a
//!   round (a scan's kick, new settings, artwork or an Explore list asked, the end), before
//!   each file and while it waits for one; the TMDB thread goes on with it once the file
//!   stops and nothing else waits ([`Step::stepped_back`]). A probe under way when a file
//!   starts isn't waited for: it ends on the probe's own thread at the lowest priority
//!   (FFmpeg's read can't be cut short) and its answer, kept there, comes at once next time.
//! - **Failures:** a file that isn't media is kept as read with no length (not asked again);
//!   one that can't be read or found is left until the program starts again; a probe that
//!   timed out (a share slow or stuck) ends the step until the next round, as does the queue
//!   full (a UI's asks go first); a build without the probe asks nothing more.
//! - **Told:** once some are kept, the films' rows and list are said changed (each film's
//!   versions come with its item).
//!
//! The journal says counts, never a path or a title.

use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use tern_api::library::{LibraryError, ProbeError, QueryId};
use tern_library::store::{FileId, Library};

use super::probe::{ProbeAsk, ProbeJob};
use crate::api as conv;

/// The files asked of the store at a time.
const PAGE: usize = 32;
/// How long past the probe's own wait an answer is waited for (the probe answers `TimedOut`
/// within it; this only covers its thread being slow to say so).
const SLACK: Duration = Duration::from_secs(5);
/// How often `step_back` is asked while an answer is waited for.
const LOOK: Duration = Duration::from_millis(100);

/// What a step did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Step {
    /// Lengths kept (a file with none included).
    pub(super) kept: usize,
    /// Files that couldn't be read this time.
    pub(super) failed: usize,
    /// It stepped back before the end (`step_back`): the rest is to be read once nothing
    /// stands in the way. (Stopped by a failure, the rest waits for the next round.)
    pub(super) stepped_back: bool,
}

/// The versions' reader, kept by the TMDB thread across its rounds.
pub(super) struct Runtimes {
    /// The probe's queue (none: no probe in this build, or it has gone).
    ask: Option<ProbeAsk>,
    /// How long one answer is waited for: the probe's own wait, and [`SLACK`].
    wait: Duration,
    /// Files that couldn't be read in this run: not asked again until the program starts
    /// again (a file that can't be opened stays so).
    failed: HashSet<FileId>,
}

impl Runtimes {
    pub(super) fn new(ask: Option<ProbeAsk>, probe_within: Duration) -> Runtimes {
        Runtimes {
            ask,
            wait: probe_within + SLACK,
            failed: HashSet::new(),
        }
    }

    /// Reads the lengths not known yet, one file at a time, until none is left or
    /// `step_back` says to (asked before each file, and while an answer is waited for: the
    /// probe goes on, and its answer, kept by the probe's threads, is there at once next
    /// time).
    pub(super) fn step(&mut self, lib: &mut Library, step_back: &dyn Fn() -> bool) -> Step {
        let mut done = Step::default();
        loop {
            let Some(ask) = self.ask.clone() else {
                return done;
            };
            let page = match lib.versions_to_probe(PAGE + self.failed.len()) {
                Ok(p) => p,
                Err(e) => {
                    log!("library: the versions to read can't be listed: {e}");
                    return done;
                }
            };
            let todo: Vec<_> = page
                .into_iter()
                .filter(|v| !self.failed.contains(&v.file))
                .collect();
            if todo.is_empty() {
                return done;
            }
            for v in todo {
                if step_back() {
                    done.stepped_back = true;
                    return done;
                }
                let (tx, rx) = mpsc::sync_channel(1);
                let job = ProbeJob {
                    id: QueryId(0),
                    item: conv::library::item_id(v.file),
                    file: v.file,
                    path: v.path,
                    size: v.size,
                    mtime_ns: v.mtime_ns,
                    reply: Some(tx),
                };
                match ask.ask(job) {
                    Ok(()) => {}
                    // a UI's asks fill the queue: theirs first
                    Err(LibraryError::Busy) => return done,
                    Err(_) => {
                        self.ask = None;
                        return done;
                    }
                }
                let end = Instant::now() + self.wait;
                let answer = loop {
                    let left = end.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(left.min(LOOK)) {
                        Ok(a) => break a,
                        Err(RecvTimeoutError::Timeout) if !left.is_zero() => {
                            if step_back() {
                                done.stepped_back = true;
                                return done;
                            }
                        }
                        // the probe's threads gone (the end), or far slower than they say
                        Err(_) => return done,
                    }
                };
                let runtime_ms = match answer {
                    Ok(info) => Some(
                        info.duration
                            .and_then(|d| i64::try_from(d.as_millis()).ok())
                            .filter(|&ms| ms > 0),
                    ),
                    Err(LibraryError::Probe(ProbeError::NotMedia)) => Some(None),
                    Err(LibraryError::Probe(ProbeError::NoProbe)) => {
                        log!("library: no probe in this build: the versions' lengths aren't read");
                        self.ask = None;
                        return done;
                    }
                    Err(LibraryError::Probe(ProbeError::TimedOut)) => {
                        // a share slow or stuck: the rest waits for the next round
                        self.failed.insert(v.file);
                        done.failed += 1;
                        return done;
                    }
                    Err(_) => None,
                };
                match runtime_ms {
                    Some(ms) => match lib.put_runtime(v.file, v.size, v.mtime_ns, ms) {
                        Ok(true) => done.kept += 1,
                        // changed since it was listed: listed again as it is now
                        Ok(false) => {}
                        Err(e) => {
                            log!("library: a version's length can't be kept: {e}");
                            return done;
                        }
                    },
                    None => {
                        self.failed.insert(v.file);
                        done.failed += 1;
                    }
                }
            }
        }
    }
}
