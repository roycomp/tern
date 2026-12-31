// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The front end's thread, `ui` (ADR-0011, step 8): the core runs the front end the binary
//! names there (`tern_api::ui::Ui::run`) and keeps the core's end of their link
//! (`tern_api::ui::Link`). The main loop sends the UI its events and takes its requests on
//! its passes, and asks this module on each pass whether the UI is still there:
//!
//! - ended: its `run` returned before the stop, or its thread panicked (in a build that
//!   unwinds; the release build aborts on any panic, after the panic hook has put the display
//!   back in SDR). A guard on the UI's thread says so as the thread ends, whatever ended it,
//!   and wakes the loop.
//! - hung: an event sent before the loop's last pass still unread [`FrontConfig::hang_after`]
//!   later, or its queue found full (`tern_api::ui::EVENTS` unread). The loop wakes for the
//!   first only while such an event waits ([`Front::deadline`]), so an idle program doesn't
//!   wake for it. A UI that hangs while nothing is sent to it shows at the next event (a key,
//!   the player, the TV); one that loops but reads its events isn't found (that would take a
//!   watchdog the UI answers).
//!
//! Either ends the program (ADR-0011, point 4): the main loop stops playback and exits with
//! [`UI_ENDED`] or [`UI_HUNG`], and systemd starts it again 2 s later. At the end the UI
//! goes first: [`Front::stop`] asks it to stop and waits [`FrontConfig::stop_within`] at most,
//! then joins its thread, or leaves it to end with the process.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tern_api::plane::Plane;
use tern_api::ui::{self, Core, Link, Start, Ui};

use crate::threads;
use crate::wake::Waker;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// The exit code when the UI ended on its own (returned early, or panicked).
pub(crate) const UI_ENDED: u8 = 3;
/// The exit code when the UI hung (stopped reading its events, or didn't stop when told).
pub(crate) const UI_HUNG: u8 = 4;

/// The bounds the core holds a UI to: tern-api's, shorter in tests.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrontConfig {
    pub(crate) hang_after: Duration,
    pub(crate) stop_within: Duration,
}

impl Default for FrontConfig {
    fn default() -> Self {
        FrontConfig {
            hang_after: ui::HANG_AFTER,
            stop_within: ui::STOP_WITHIN,
        }
    }
}

/// How the UI's thread ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// `run` returned: before the stop, an early return; after it, as asked.
    Returned,
    Panicked,
}

/// What the loop finds of the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Health {
    Running,
    Ended(Ended),
    /// An event unread this long.
    Unread(Duration),
    /// Its queue full.
    Full,
}

#[derive(Default)]
struct Done {
    ended: Mutex<Option<Ended>>,
    cv: Condvar,
}

impl Done {
    fn lock(&self) -> MutexGuard<'_, Option<Ended>> {
        self.ended.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Says the UI's thread has ended, however it ended (a return or an unwinding panic), and
/// wakes the loop.
struct EndGuard {
    done: Arc<Done>,
    waker: Waker,
}

impl Drop for EndGuard {
    fn drop(&mut self) {
        let how = if thread::panicking() {
            Ended::Panicked
        } else {
            Ended::Returned
        };
        *self.done.lock() = Some(how);
        self.done.cv.notify_all();
        self.waker.wake();
    }
}

/// How the UI stopped at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Its thread ended and was joined.
    Joined,
    /// It didn't end in time: left to end with the process.
    Left,
}

/// The core's hold on the front end: the link's core end and the UI's thread.
pub(crate) struct Front {
    name: &'static str,
    link: Link,
    done: Arc<Done>,
    thread: Option<JoinHandle<()>>,
    cfg: FrontConfig,
    /// Sends before the loop's current pass began.
    mark: u64,
    /// When the box last woke from a sleep, on the link's clock ([`Front::woke`]).
    woke: Duration,
}

impl Front {
    /// Starts `ui` on the `ui` thread with its start, its end of the link and its plane.
    pub(crate) fn start(
        ui: Box<dyn Ui>,
        start: Start,
        (link, core): (Link, Core),
        plane: Box<dyn Plane>,
        waker: Waker,
        cfg: FrontConfig,
    ) -> std::io::Result<Front> {
        let name = ui.name();
        let done = Arc::new(Done::default());
        let guard = EndGuard {
            done: done.clone(),
            waker,
        };
        let thread = threads::spawn("ui", move || {
            let _guard = guard;
            ui.run(start, core, plane);
        })?;
        Ok(Front {
            name,
            link,
            done,
            thread: Some(thread),
            cfg,
            mark: 0,
            woke: Duration::ZERO,
        })
    }

    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    pub(crate) fn link(&self) -> &Link {
        &self.link
    }

    /// A pass of the loop begins: what is sent from now on is this pass's.
    pub(crate) fn begin_pass(&mut self) {
        self.mark = self.link.sent();
    }

    /// The box slept: an event sent before that counts as unread from now on. The clock stands
    /// still in a sleep, but it runs while the kernel stops the program and the devices and
    /// starts them again.
    pub(crate) fn woke(&mut self) {
        self.woke = self.link.now();
    }

    /// Whether the UI is still there ([`Health`]).
    pub(crate) fn health(&self) -> Health {
        if let Some(how) = *self.done.lock() {
            return Health::Ended(how);
        }
        if self.link.overflowed() {
            return Health::Full;
        }
        match self.link.unread_since(self.mark) {
            Some(at) => {
                let unread = self.link.now().saturating_sub(at.max(self.woke));
                if unread >= self.cfg.hang_after {
                    Health::Unread(unread)
                } else {
                    Health::Running
                }
            }
            None => Health::Running,
        }
    }

    /// How long until an event sent before this pass would have waited too long, while one
    /// waits; none otherwise (nothing to wake for).
    pub(crate) fn deadline(&self) -> Option<Duration> {
        let at = self.link.unread_since(self.mark)?;
        Some((at.max(self.woke) + self.cfg.hang_after).saturating_sub(self.link.now()))
    }

    /// Asks the UI to stop and waits for its thread to end, [`FrontConfig::stop_within`] at
    /// most: joined, or left to end with the process.
    pub(crate) fn stop(&mut self) -> Stopped {
        self.link.stop();
        let done = self.done.lock();
        let (done, _) = self
            .done
            .cv
            .wait_timeout_while(done, self.cfg.stop_within, |d| d.is_none())
            .unwrap_or_else(|p| p.into_inner());
        let ended = done.is_some();
        drop(done);
        let Some(thread) = self.thread.take() else {
            return Stopped::Joined;
        };
        if !ended {
            log!(
                "the UI ({}) didn't stop within {:.1} s: left to end with the program",
                self.name,
                self.cfg.stop_within.as_secs_f64()
            );
            return Stopped::Left;
        }
        if thread.join().is_err() {
            log!("the UI's thread ({}) panicked", self.name);
        }
        Stopped::Joined
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop();
        }
    }
}
