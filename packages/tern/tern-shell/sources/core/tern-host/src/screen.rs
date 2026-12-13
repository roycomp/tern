// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The screen's thread. It opens the display, and keeps trying while there is none to open
//! (no TV, HDMI not up yet), makes the player once the display is there, then follows the TV
//! and sets the UI mode.
//!
//! Every call that can wait on the display happens here (or, the UI's drawing, on the UI's
//! thread: `plane`) and not on the main loop, which also answers the TV over CEC: opening it
//! (DRM master, the take-over modeset), probing its connector, setting the UI mode (the
//! display's lock is held through a modeset of several hundred milliseconds).
//!
//! The main loop talks to it through a mailbox that keeps only the latest of each thing, so
//! the loop never waits for the thread.
//!
//! Hot-plug (the TV coming on or going to standby, a new EDID): the main loop passes the
//! kernel's events on; before the display is open they are a reason to try at once, after it
//! the display probes its connector and follows the TV ([`Display::hotplug`]). When the TV
//! no longer takes the mode a file plays in, the loop hears of it and stops the file. While
//! the connector has no EDID and no file plays, the thread also looks for the TV every
//! `TERN_EDID_RECHECK_MS` (a TV may wake without a hot-plug event).
//!
//! The UI mode (the settings' Resolution and Refresh rate): the loop hands the choice over
//! at start and at each change, the thread gives it to the display
//! ([`Display::set_ui_mode`]: at once when no file plays), and tells the loop what became
//! of it whenever that changes (a refusal, a TV that lacks the mode, a new TV).

use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tern_core::mode::{ModeKey, UiModeOutcome};
use tern_core::prefs::{Detected, detect};
use tern_core::status::PlayerControl;
use tern_display::{Display, DisplayError, DrmHotplug, Hotplug};

use crate::plane::transfer_of;
use crate::shell::{Note, Notifier};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: screen: {}", format!($($arg)*)) };
}

/// Opens the display (`Display::open` on the Pi, a fake in tests).
pub(crate) type OpenDisplay = Box<dyn FnMut() -> Result<Display, DisplayError> + Send>;
/// Makes the player on the display, once it is open.
pub(crate) type MakePlayer =
    Box<dyn FnOnce(Arc<Display>) -> Result<Box<dyn PlayerControl + Send>, String> + Send>;
/// Told about the display once it is open (the panic guard watches it).
pub(crate) type OnDisplay = Box<dyn Fn(&Arc<Display>) + Send>;

/// How the screen thread tries to open the display.
pub(crate) struct ScreenConfig {
    /// The waits between attempts; the last one repeats.
    pub(crate) retry: Vec<Duration>,
    /// An early attempt asked for (the TV came on) comes at most this soon after the last.
    pub(crate) min_gap: Duration,
    pub(crate) on_display: Option<OnDisplay>,
}

/// What the screen thread has done, for tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ScreenReport {
    pub(crate) display_attempts: u32,
    pub(crate) display_open: bool,
    /// Hot-plugs the display probed for, and what the last one (or look) did.
    pub(crate) hotplugs: u64,
    /// Looks for the TV while the connector had no EDID.
    pub(crate) rechecks: u64,
    pub(crate) last_hotplug: Option<Hotplug>,
}

/// Hot-plug events kept for the thread at most; more add nothing (one probe sees it all).
const HOTPLUGS_KEPT: usize = 8;

#[derive(Default)]
struct Mail {
    retry: bool,
    hotplug: Vec<DrmHotplug>,
    /// The latest UI mode asked for.
    ui_mode: Option<Option<ModeKey>>,
    quit: bool,
    reports: Vec<SyncSender<ScreenReport>>,
}

impl Mail {
    fn is_empty(&self) -> bool {
        !self.retry
            && self.hotplug.is_empty()
            && self.ui_mode.is_none()
            && !self.quit
            && self.reports.is_empty()
    }
}

#[derive(Default)]
struct Mailbox {
    mail: Mutex<Mail>,
    cv: Condvar,
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, Mail> {
        // a panic aborts the release build; in tests take the data as it is
        self.mail.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn put(&self, f: impl FnOnce(&mut Mail)) {
        f(&mut self.lock());
        self.cv.notify_one();
    }

    /// Takes what is there, waiting up to `timeout` (None: until something comes).
    fn take(&self, timeout: Option<Duration>) -> Mail {
        let mut mail = self.lock();
        if mail.is_empty() {
            mail = match timeout {
                Some(t) => {
                    self.cv
                        .wait_timeout_while(mail, t, |m| m.is_empty())
                        .unwrap_or_else(|p| p.into_inner())
                        .0
                }
                None => self
                    .cv
                    .wait_while(mail, |m| m.is_empty())
                    .unwrap_or_else(|p| p.into_inner()),
            };
        }
        std::mem::take(&mut *mail)
    }
}

/// The main loop's handle on the screen thread. Dropping it stops and joins the thread.
pub(crate) struct Screen {
    mailbox: Arc<Mailbox>,
    thread: Option<JoinHandle<()>>,
}

impl Screen {
    pub(crate) fn start(
        open: OpenDisplay,
        make_player: MakePlayer,
        notes: Notifier,
        cfg: ScreenConfig,
    ) -> std::io::Result<Screen> {
        let mailbox = Arc::new(Mailbox::default());
        let mb = mailbox.clone();
        let thread = thread::Builder::new()
            .name("screen".into())
            .spawn(move || run(&mb, open, make_player, notes, cfg))?;
        Ok(Screen {
            mailbox,
            thread: Some(thread),
        })
    }

    /// Tries to open the display now, if it isn't open (the TV came on).
    pub(crate) fn retry_display(&self) {
        self.mailbox.put(|m| m.retry = true);
    }

    /// The kernel reported hot-plugs: the display follows the TV (or, not open yet, is
    /// tried at once).
    pub(crate) fn hotplug(&self, events: Vec<DrmHotplug>) {
        self.mailbox.put(|m| {
            for ev in events {
                if m.hotplug.len() < HOTPLUGS_KEPT && !m.hotplug.contains(&ev) {
                    m.hotplug.push(ev);
                }
            }
        });
    }

    /// The UI mode the settings ask for (none: the TV's preferred): the display takes it, at
    /// once or as soon as it is open.
    pub(crate) fn set_ui_mode(&self, wish: Option<ModeKey>) {
        self.mailbox.put(|m| m.ui_mode = Some(wish));
    }

    /// What the thread has done, once it has handled everything sent before; None when it
    /// doesn't answer within `timeout`.
    #[cfg(test)]
    pub(crate) fn report(&self, timeout: Duration) -> Option<ScreenReport> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.mailbox.put(|m| m.reports.push(tx));
        rx.recv_timeout(timeout).ok()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.mailbox.put(|m| m.quit = true);
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            log!("the screen thread panicked");
        }
    }
}

/// Answers the reports asked for.
fn answer(report: &ScreenReport, reports: Vec<SyncSender<ScreenReport>>) {
    for r in reports {
        let _ = r.try_send(report.clone());
    }
}

/// A hot-plug while the display is open: when it may concern the display's connector, the
/// display probes it and follows the TV; a file whose mode the TV no longer takes is the
/// main loop's to stop. The UI's buffers keep their size (`TERN_UI_SIZE`, scaled by the
/// plane): a new mode refits the plane in the same modeset, so the UI draws nothing for it.
fn follow_the_tv(
    display: &Display,
    events: &[DrmHotplug],
    notes: &Notifier,
    report: &mut ScreenReport,
) {
    let id = display.connector_id();
    if !events.iter().any(|e| e.concerns(id)) {
        log!(
            "hot-plug on another connector ({}); the display's is {id}",
            events
                .iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        );
        return;
    }
    report.hotplugs += 1;
    match display.hotplug() {
        Ok(outcome) => {
            if let Hotplug::PlayingModeGone { .. } = &outcome {
                notes.send(Note::Display(outcome.clone()));
            }
            tell_the_sink(display, &outcome, notes);
            report.last_hotplug = Some(outcome);
        }
        // logged by the display; the next hot-plug tries again
        Err(e) => log!("following the TV failed: {e}"),
    }
}

/// Looking for the TV while the connector has no EDID ([`Display::edid_recheck`]): the TV
/// may wake without a hot-plug event. One line when the looking starts, one (the display's)
/// when it finds the TV; none per look.
#[derive(Default)]
struct Looking {
    /// The next look, while looking.
    next: Option<Instant>,
    /// The last look's error, said once.
    error: Option<String>,
}

impl Looking {
    fn schedule(&mut self, display: &Display) {
        match (display.edid_recheck(), self.next) {
            (Some(every), None) => {
                log!(
                    "no EDID on the display's connector (the TV is off or in standby): looking for it every {:.1} s",
                    every.as_secs_f64()
                );
                self.next = Some(Instant::now() + every);
            }
            (Some(_), Some(_)) => {}
            (None, _) => self.next = None,
        }
    }

    fn look(&mut self, display: &Display, notes: &Notifier, report: &mut ScreenReport) {
        report.rechecks += 1;
        match display.recheck() {
            Ok(None) => self.error = None,
            Ok(Some(outcome)) => {
                self.error = None;
                if let Hotplug::PlayingModeGone { .. } = &outcome {
                    notes.send(Note::Display(outcome.clone()));
                }
                tell_the_sink(display, &outcome, notes);
                report.last_hotplug = Some(outcome);
            }
            Err(e) => {
                let text = e.to_string();
                if self.error.as_ref() != Some(&text) {
                    log!("looking for the TV failed: {text}; looking on");
                    self.error = Some(text);
                }
            }
        }
        self.next = display.edid_recheck().map(|every| Instant::now() + every);
    }
}

/// What the TV takes, for the settings' Auto groups: read from the display's mode list and
/// the sink's EDID whenever there is a TV (at open, and after each hot-plug or look that
/// found one, the same TV again included: every connection re-detects).
fn sink(display: &Display) -> Option<Detected> {
    let edid = display.sink_edid()?;
    let (modes, _) = display.mode_list();
    Some(detect(&modes, &edid))
}

fn tell_the_sink(display: &Display, outcome: &Hotplug, notes: &Notifier) {
    if matches!(outcome, Hotplug::NoSink { .. }) {
        notes.send(Note::SinkGone);
        return;
    }
    if let Some(d) = sink(display) {
        notes.send(Note::Sink(d));
    }
}

/// Tells the loop what became of the settings' UI mode when that changed since it was last
/// told (a switch made or refused, a TV without the mode, a file's end that gave way).
fn tell_the_ui_mode(display: &Display, notes: &Notifier, told: &mut Option<UiModeOutcome>) {
    let now = display.ui_mode_outcome();
    if now.is_some() && now != *told {
        *told = now;
        if let Some(o) = now {
            notes.send(Note::UiMode(o));
        }
    }
}

fn retry_delay(cfg: &ScreenConfig, attempt: u32) -> Duration {
    let i = (attempt.max(1) - 1) as usize;
    cfg.retry
        .get(i)
        .or(cfg.retry.last())
        .copied()
        .unwrap_or(Duration::from_secs(5))
}

fn run(
    mailbox: &Mailbox,
    mut open: OpenDisplay,
    make_player: MakePlayer,
    notes: Notifier,
    cfg: ScreenConfig,
) {
    let mut report = ScreenReport::default();
    // reports asked for with a reason to try at once are answered after that attempt, so
    // they count it
    let mut waiting = Vec::new();
    // the UI mode asked for before the display opened
    let mut wish: Option<Option<ModeKey>> = None;
    let display = loop {
        report.display_attempts += 1;
        let attempt = report.display_attempts;
        log!("opening the display (attempt {attempt})");
        let tried = Instant::now();
        match open() {
            Ok(d) => break Arc::new(d),
            Err(e) => {
                answer(&report, std::mem::take(&mut waiting));
                let delay = retry_delay(&cfg, attempt);
                log!(
                    "no display: {e}; next attempt in {:.1} s, or sooner when the TV comes on",
                    delay.as_secs_f64()
                );
                let until = tried + delay;
                loop {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    let mut mail = mailbox.take(Some(left));
                    if let Some(w) = mail.ui_mode.take() {
                        wish = Some(w);
                    }
                    if mail.quit {
                        answer(&report, std::mem::take(&mut mail.reports));
                        log!("stopping before the display opened");
                        return;
                    }
                    let plugged = !mail.hotplug.is_empty();
                    if (mail.retry || plugged) && tried.elapsed() >= cfg.min_gap {
                        log!(
                            "the TV may be there now{}: trying at once",
                            if plugged { " (a hot-plug)" } else { "" }
                        );
                        waiting = std::mem::take(&mut mail.reports);
                        break;
                    }
                    answer(&report, std::mem::take(&mut mail.reports));
                }
            }
        }
    };
    report.display_open = true;
    let out = display.output();
    log!(
        "display open after {} attempt(s): {} {:?}, the UI drawn for {:?}",
        report.display_attempts,
        out.mode,
        out.dynamic,
        transfer_of(display.ui_transfer())
    );
    if let Some(f) = &cfg.on_display {
        f(&display);
    }
    let player = make_player(display.clone());
    notes.send(Note::Ready {
        display: display.clone(),
        player,
    });
    if let Some(d) = sink(&display) {
        notes.send(Note::Sink(d));
    }
    if let Some(w) = wish {
        display.set_ui_mode(w);
    }
    let mut told: Option<UiModeOutcome> = None;
    let mut looking = Looking::default();
    loop {
        tell_the_ui_mode(&display, &notes, &mut told);
        answer(&report, std::mem::take(&mut waiting));
        looking.schedule(&display);
        let wait = looking
            .next
            .map(|t| t.saturating_duration_since(Instant::now()));
        let mut mail = mailbox.take(wait);
        if mail.quit {
            answer(&report, std::mem::take(&mut mail.reports));
            break;
        }
        if let Some(w) = mail.ui_mode.take() {
            display.set_ui_mode(w);
        }
        if !mail.hotplug.is_empty() {
            follow_the_tv(&display, &mail.hotplug, &notes, &mut report);
        }
        if looking.next.is_some_and(|t| Instant::now() >= t) {
            looking.look(&display, &notes, &mut report);
        }
        if !mail.reports.is_empty() {
            tell_the_ui_mode(&display, &notes, &mut told);
            answer(&report, std::mem::take(&mut mail.reports));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::plane::Transfer;
    use tern_display::UiTransfer;

    #[test]
    fn the_display_s_curve_is_the_ui_s() {
        assert_eq!(transfer_of(UiTransfer::Sdr), Transfer::Sdr);
        assert_eq!(transfer_of(UiTransfer::Pq), Transfer::Pq);
        assert_eq!(transfer_of(UiTransfer::Hlg), Transfer::Hlg);
    }

    #[test]
    fn retries_slow_down_to_the_last_wait() {
        let cfg = ScreenConfig {
            retry: vec![Duration::from_secs(1), Duration::from_secs(5)],
            min_gap: Duration::ZERO,
            on_display: None,
        };
        assert_eq!(retry_delay(&cfg, 1), Duration::from_secs(1));
        assert_eq!(retry_delay(&cfg, 2), Duration::from_secs(5));
        assert_eq!(retry_delay(&cfg, 9), Duration::from_secs(5));
    }

    /// (Named for what it kept before the views went to the UI's thread: now the UI mode.)
    #[test]
    fn the_mailbox_keeps_the_latest_view() {
        let mb = Mailbox::default();
        let key = ModeKey {
            width: 1920,
            height: 1080,
            millihertz: 50_000,
        };
        mb.put(|m| m.ui_mode = Some(Some(key)));
        mb.put(|m| m.ui_mode = Some(None));
        mb.put(|m| m.retry = true);
        let mail = mb.take(Some(Duration::ZERO));
        assert_eq!(mail.ui_mode, Some(None), "the latest wish");
        assert!(mail.retry);
        let t0 = Instant::now();
        let empty = mb.take(Some(Duration::from_millis(20)));
        assert!(empty.is_empty());
        assert!(t0.elapsed() >= Duration::from_millis(15), "waited");
    }
}
