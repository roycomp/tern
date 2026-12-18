// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The box's time zone as the user picks it (`interface.time_zone`,
//! `tern_core::prefs::INTERFACE_TIME_ZONE`), carried out on the box. The zone itself is set by
//! the `tern-timezone` service (packages/tern/tern-timezone): it takes the user's choice from
//! a one-line file on the box's own storage ([`CHOICE`]; empty or missing: automatic, looked
//! up from where the box is) before anything else, and makes it the system's
//! (`/var/run/localtime`, which `/etc/localtime` points to).
//!
//! What the core does here:
//! - lists the system's zones once at start ([`zones`]), which the setting offers;
//! - at start, makes the setting show the choice the box has ([`TimeZone::follow_choice`]):
//!   the file is what the service goes by, so the setting follows it, not the other way
//!   round (a file written by hand, or a settings store restored without it);
//! - at every set or reset of the setting (the zone shown picked again included), checks the system has the zone ([`has_zone`]: a TZif file under the zoneinfo
//!   folder, as the service checks it), writes the choice atomically (`tern_core::store::save`:
//!   a temporary file beside it, flushed, renamed over it; refused under the shares) and asks
//!   the service's tool to apply it at once (`tern-timezone once`) on a thread of its own, so
//!   the loop never waits for it. The tool may look the zone up over the network (automatic):
//!   it is stopped after [`RUN_WITHIN`]. Its output is not read; how it ended is logged.
//!
//! A zone the system lacks, or a choice that can't be written, is refused (`Invalid`, or
//! `Failed` for a write, the reason in the journal) before the setting changes. Paths and
//! the tool are the config's, so tests use a folder of their own and a harmless stand-in.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_core::prefs::{INTERFACE_TIME_ZONE, Prefs, Refusal, Value, valid_time_zone};
use tern_core::store;

use crate::threads;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// The system's zones (LibreELEC's `tz` package).
pub(crate) const ZONEINFO: &str = "/usr/share/zoneinfo";
/// The user's choice, as `tern-timezone` reads it first: one line, a zone's name; empty:
/// automatic. On the box's own storage.
pub(crate) const CHOICE: &str = "/storage/.config/tern-timezone";
/// The service's tool (packages/tern/tern-timezone/package.mk installs it there).
pub(crate) const TOOL: &str = "/usr/bin/tern-timezone";
/// How long `tern-timezone once` may take: a zone by hand is set in well under a second; a
/// lookup asks a service over HTTPS (about 15 s at most each).
pub(crate) const RUN_WITHIN: Duration = Duration::from_secs(20);
/// The most zones offered (tzdata has about 600 files, under 450 of them named
/// `Region/City`).
pub(crate) const MAX_ZONES: usize = 1000;
/// The deepest a zone's name goes (`America/Argentina/Buenos_Aires`).
const MAX_DEPTH: usize = 3;
/// What isn't offered at the top of the folder: other copies of the zones, and files that are
/// no zone of a place.
const SKIPPED: [&str; 5] = ["posix", "right", "posixrules", "localtime", "Factory"];
/// The most of the choice file read (as `tern-timezone` reads it).
const CHOICE_MAX: u64 = 4096;
/// How often the run looks at the tool.
const POLL: Duration = Duration::from_millis(50);

/// Whether the system has the zone `name`: a name the rule takes (not empty), and under
/// `zoneinfo` a regular file of that name starting with the TZif magic; a link counts when it
/// stays inside `zoneinfo` (as `tern-timezone`'s `is_zone`).
pub(crate) fn has_zone(zoneinfo: &Path, name: &str) -> bool {
    if name.is_empty() || !valid_time_zone(name) {
        return false;
    }
    let path = zoneinfo.join(name);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        let (Ok(real), Ok(base)) = (
            std::fs::canonicalize(&path),
            std::fs::canonicalize(zoneinfo),
        ) else {
            return false;
        };
        if !real.starts_with(&base) {
            return false;
        }
    }
    let Ok(mut file) = std::fs::File::open(&path) else {
        return false;
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).is_ok() && &magic == b"TZif"
}

/// The system's zones to offer, sorted: every zone ([`has_zone`]) named `Region/City` (up to
/// [`MAX_DEPTH`] parts), and `UTC`; the old single names (`Japan`, `EST5EDT`) and [`SKIPPED`]
/// left out. At most [`MAX_ZONES`]; none when the folder can't be read.
pub(crate) fn zones(zoneinfo: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(zoneinfo, zoneinfo, "", 1, &mut out);
    if has_zone(zoneinfo, "UTC") {
        out.push("UTC".into());
    }
    out.sort();
    out.dedup();
    out.truncate(MAX_ZONES);
    out
}

fn walk(zoneinfo: &Path, dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_ZONES * 2 {
            return;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if depth == 1 && SKIPPED.contains(&name.as_str()) {
            continue;
        }
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if !valid_time_zone(&rel) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth < MAX_DEPTH {
                walk(zoneinfo, &entry.path(), &rel, depth + 1, out);
            }
        } else if depth > 1 && has_zone(zoneinfo, &rel) {
            out.push(rel);
        }
    }
}

/// Where the choice goes and what applies it.
#[derive(Clone, Debug)]
pub(crate) struct TimeZoneConfig {
    pub(crate) zoneinfo: PathBuf,
    pub(crate) choice: PathBuf,
    /// Run as `<tool> once`.
    pub(crate) tool: PathBuf,
    pub(crate) within: Duration,
}

impl TimeZoneConfig {
    /// The box's: [`ZONEINFO`], [`CHOICE`], [`TOOL`], [`RUN_WITHIN`].
    pub(crate) fn on_the_box() -> TimeZoneConfig {
        TimeZoneConfig {
            zoneinfo: ZONEINFO.into(),
            choice: CHOICE.into(),
            tool: TOOL.into(),
            within: RUN_WITHIN,
        }
    }
}

/// Carries out a change of the time zone (the module's comment).
pub(crate) struct TimeZone {
    cfg: TimeZoneConfig,
    /// The tool's thread, started at the first change.
    runner: Option<Runner>,
}

impl TimeZone {
    pub(crate) fn new(cfg: TimeZoneConfig) -> TimeZone {
        TimeZone { cfg, runner: None }
    }

    /// The zones to offer (read now: once, at start).
    pub(crate) fn zones(&self) -> Vec<String> {
        zones(&self.cfg.zoneinfo)
    }

    /// The zone the box has by the user's choice, read as `tern-timezone` reads it (its
    /// `manual`): the choice file's first line with something on it (a `#` and what follows
    /// it dropped, spaces trimmed), when it names a zone the system has ([`has_zone`]); else
    /// empty, automatic: no file, nothing in it, or a name the service would pass over too
    /// (it looks the zone up then).
    pub(crate) fn chosen(&self) -> String {
        let Ok(file) = std::fs::File::open(&self.cfg.choice) else {
            return String::new();
        };
        let mut bytes = Vec::new();
        if file.take(CHOICE_MAX).read_to_end(&mut bytes).is_err() {
            return String::new();
        }
        let text = String::from_utf8_lossy(&bytes);
        let first = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or_default().trim())
            .find(|l| !l.is_empty());
        match first {
            Some(z) if has_zone(&self.cfg.zoneinfo, z) => z.to_string(),
            _ => String::new(),
        }
    }

    /// Makes the setting show the choice the box has ([`TimeZone::chosen`]), when it shows
    /// another: the file wins, since it is what the service sets the zone by. Changes the
    /// settings in memory only; the store keeps it from the next change saved. True when it
    /// changed the setting.
    pub(crate) fn follow_choice(&self, prefs: &mut Prefs) -> bool {
        let zone = self.chosen();
        if prefs.time_zone() == zone {
            return false;
        }
        match prefs.set(INTERFACE_TIME_ZONE, &Value::Text(zone.clone())) {
            Ok(_) => {
                let shown = if zone.is_empty() { "automatic" } else { &zone };
                log!(
                    "time zone: the setting follows {}: {shown}",
                    self.cfg.choice.display()
                );
                true
            }
            Err(r) => {
                log!("time zone: the setting can't follow the choice ({r:?})");
                false
            }
        }
    }

    /// Makes `zone` the user's choice (empty: automatic) and asks the tool to apply it.
    /// Refused `Invalid` when the rule doesn't take the name or the system lacks the zone,
    /// `Failed` when the choice can't be written; nothing is written or run then.
    pub(crate) fn apply(&mut self, zone: &str) -> Result<(), Refusal> {
        if !valid_time_zone(zone) {
            return Err(Refusal::Invalid);
        }
        if !zone.is_empty() && !has_zone(&self.cfg.zoneinfo, zone) {
            log!(
                "time zone {zone}: no such zone in {}; not set",
                self.cfg.zoneinfo.display()
            );
            return Err(Refusal::Invalid);
        }
        let text = if zone.is_empty() {
            String::new()
        } else {
            format!("{zone}\n")
        };
        if let Err(e) = store::save(&self.cfg.choice, &text) {
            log!("time zone: writing the choice failed: {e}; not set");
            return Err(Refusal::Failed);
        }
        match zone {
            "" => log!("time zone: automatic; asking tern-timezone to look it up"),
            z => log!("time zone: {z}; asking tern-timezone to set it"),
        }
        self.run();
        Ok(())
    }

    /// The tool asked to run on its thread (started now if it isn't yet): a run already
    /// waiting reads the choice just written, so none more is queued.
    fn run(&mut self) {
        if self.runner.is_none() {
            match Runner::start(self.cfg.tool.clone(), self.cfg.within) {
                Ok(r) => self.runner = Some(r),
                Err(e) => {
                    log!(
                        "time zone: no thread for tern-timezone ({e}); the service applies the choice within a minute"
                    );
                    return;
                }
            }
        }
        if let Some(r) = &self.runner {
            r.ask();
        }
    }
}

/// The thread that runs the tool, one run at a time; stopped (a run under way killed) and
/// joined on drop.
struct Runner {
    tx: Option<SyncSender<()>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Runner {
    fn start(tool: PathBuf, within: Duration) -> std::io::Result<Runner> {
        let (tx, rx) = sync_channel::<()>(1);
        let stop = Arc::new(AtomicBool::new(false));
        let theirs = stop.clone();
        let thread = threads::spawn("time-zone", move || serve(&rx, &tool, within, &theirs))?;
        Ok(Runner {
            tx: Some(tx),
            stop,
            thread: Some(thread),
        })
    }

    fn ask(&self) {
        let Some(tx) = &self.tx else { return };
        match tx.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => {}
            Err(TrySendError::Disconnected(())) => {
                log!(
                    "time zone: the tern-timezone thread is gone; the service applies the choice within a minute"
                );
            }
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.tx.take());
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            log!("time zone: the tern-timezone thread panicked");
        }
    }
}

fn serve(rx: &Receiver<()>, tool: &Path, within: Duration, stop: &AtomicBool) {
    while rx.recv().is_ok() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match run(tool, within, stop) {
            Ran::Done(0) => log!("time zone: tern-timezone set it"),
            Ran::Done(1) => log!("time zone: tern-timezone found no zone yet; it tries again"),
            Ran::Done(code) => log!("time zone: tern-timezone failed ({code})"),
            Ran::Killed => log!("time zone: tern-timezone ended by a signal"),
            Ran::TooLong => log!(
                "time zone: tern-timezone stopped after {} s; the service goes on trying",
                within.as_secs()
            ),
            Ran::Stopped => return,
            Ran::NotStarted(e) => log!("time zone: tern-timezone didn't start: {e}"),
        }
    }
}

/// How a run of the tool ended.
#[derive(Debug, PartialEq, Eq)]
enum Ran {
    /// Its exit code.
    Done(i32),
    /// Ended by a signal (not ours).
    Killed,
    /// Still running after `within`: killed.
    TooLong,
    /// The program stopping: killed.
    Stopped,
    NotStarted(String),
}

/// `<tool> once`, no input, its output dropped, waited for up to `within` (or until `stop`),
/// else killed; always reaped.
fn run(tool: &Path, within: Duration, stop: &AtomicBool) -> Ran {
    let mut child = match Command::new(tool)
        .arg("once")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Ran::NotStarted(e.to_string()),
    };
    let end = Instant::now() + within;
    loop {
        let late = Instant::now() >= end;
        let stopping = stop.load(Ordering::Relaxed);
        match child.try_wait() {
            Ok(Some(status)) => return status.code().map_or(Ran::Killed, Ran::Done),
            Ok(None) if !late && !stopping => std::thread::sleep(POLL),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return if stopping { Ran::Stopped } else { Ran::TooLong };
            }
        }
    }
}

#[cfg(test)]
mod tests;
