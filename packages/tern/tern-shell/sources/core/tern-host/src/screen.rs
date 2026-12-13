// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The screen's thread. It opens the display, and keeps trying while there is none to open
//! (no TV, HDMI not up yet), makes the player once the display is there, then draws each
//! view the main loop hands it and gives it to the display.
//!
//! Every call that can wait on the display happens here and not on the main loop, which also
//! answers the TV over CEC: opening it (DRM master, the take-over modeset), `ui_transfer` and
//! `ui_surface` (they take the display's lock, which the player holds through a modeset of
//! several hundred milliseconds), and `submit_ui` (while no presenter drives the display it
//! commits on its own and waits for the flip: up to a refresh, plus up to 200 ms for an
//! earlier flip to settle).
//!
//! The main loop talks to it through a mailbox that keeps only the latest view (a newer one
//! replaces one not drawn yet), so the loop never waits for a frame.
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
use tern_display::{Display, DisplayError, DrmHotplug, Hotplug, UiTransfer};
use tern_text_ui::draw::{Renderer, Shadow};
use tern_text_ui::transfer::Transfer;
use tern_text_ui::view::View;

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

/// While a view waits for a free buffer (one on screen, one waiting for its flip), the
/// thread looks again this often.
const BUFFER_RETRY: Duration = Duration::from_millis(20);
/// After a refused commit, it tries the frame again after this long.
const FAILURE_RETRY: Duration = Duration::from_secs(1);
/// Waiting this long for a buffer is logged (no UI plane, or its buffers can't be made).
const BUFFER_WAIT_LOGGED: Duration = Duration::from_secs(2);

/// The UI's drawing curve for the display's output (tern-text-ui doesn't depend on tern-display).
pub(crate) fn transfer_of(t: UiTransfer) -> Transfer {
    match t {
        UiTransfer::Sdr => Transfer::Sdr,
        UiTransfer::Pq => Transfer::Pq,
        UiTransfer::Hlg => Transfer::Hlg,
    }
}

/// What the screen thread has done, for tests and the log at the end.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ScreenReport {
    pub(crate) display_attempts: u32,
    pub(crate) display_open: bool,
    /// Frames drawn and handed to the display.
    pub(crate) frames: u64,
    /// Times the UI plane was taken off (playback with the overlay hidden).
    pub(crate) hides: u64,
    /// Hot-plugs the display probed for, and what the last one (or look) did.
    pub(crate) hotplugs: u64,
    /// Looks for the TV while the connector had no EDID.
    pub(crate) rechecks: u64,
    pub(crate) last_hotplug: Option<Hotplug>,
    /// Refused commits, failed draws.
    pub(crate) failures: u64,
    /// Rounds a frame waited for a free buffer.
    pub(crate) buffer_waits: u64,
    /// The last view drawn or hidden, and the curve it was drawn for.
    pub(crate) last: Option<View>,
    pub(crate) transfer: Option<Transfer>,
}

/// Hot-plug events kept for the thread at most; more add nothing (one probe sees it all).
const HOTPLUGS_KEPT: usize = 8;

#[derive(Default)]
struct Mail {
    view: Option<View>,
    redraw: bool,
    retry: bool,
    hotplug: Vec<DrmHotplug>,
    /// The latest UI mode asked for.
    ui_mode: Option<Option<ModeKey>>,
    quit: bool,
    reports: Vec<SyncSender<ScreenReport>>,
}

impl Mail {
    fn is_empty(&self) -> bool {
        self.view.is_none()
            && !self.redraw
            && !self.retry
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

    /// Shows `view` (replacing one not drawn yet). Never waits for the drawing.
    pub(crate) fn show(&self, view: View) {
        self.mailbox.put(|m| m.view = Some(view));
    }

    /// Draws the view again even if it didn't change (the output changed under it, or a UI
    /// change may have been left uncommitted by a presenter that stopped).
    pub(crate) fn redraw(&self) {
        self.mailbox.put(|m| m.redraw = true);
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

struct Painter {
    latest: Option<View>,
    renderer: Renderer,
    shadow: Option<Shadow>,
    /// The buffers' size, once one was lent.
    size: (u32, u32),
    /// When to present again though no mail comes (a busy buffer, a refused commit).
    again: Option<Instant>,
    buffer_wait_since: Option<Instant>,
    buffer_wait_logged: bool,
    failures_in_a_row: u32,
    /// What the log last said was on screen, and for which curve.
    described: String,
    report: ScreenReport,
}

fn describe(view: &View) -> String {
    match view {
        View::Files(f) => {
            let mut s = format!("file list \"{}\"", f.title);
            if let Some(n) = &f.notice {
                s.push_str(&format!(" ({n})"));
            }
            if let Some(m) = &f.message {
                s.push_str(&format!(", message \"{m}\""));
            }
            s
        }
        View::Playback(Some(o)) => format!("playback overlay ({})", o.state),
        View::Playback(None) => "playback, overlay hidden (UI plane off)".to_string(),
        View::Settings(v) => format!("settings \"{}\"", v.title),
    }
}

impl Painter {
    fn new() -> Painter {
        Painter {
            latest: None,
            renderer: Renderer::new(),
            shadow: None,
            size: (0, 0),
            again: None,
            buffer_wait_since: None,
            buffer_wait_logged: false,
            failures_in_a_row: 0,
            described: String::new(),
            report: ScreenReport::default(),
        }
    }

    fn absorb(&mut self, mail: &mut Mail) {
        if let Some(v) = mail.view.take() {
            self.latest = Some(v);
        }
        if mail.redraw {
            self.renderer.invalidate();
        }
    }

    fn answer(&self, reports: Vec<SyncSender<ScreenReport>>) {
        for r in reports {
            let _ = r.try_send(self.report.clone());
        }
    }

    fn failed(&mut self, what: String) {
        self.report.failures += 1;
        self.failures_in_a_row += 1;
        log!("{what}");
        self.renderer.invalidate();
        let backoff = FAILURE_RETRY * self.failures_in_a_row.min(10);
        self.again = Some(Instant::now() + backoff);
    }

    fn note(&mut self, view: &View, transfer: Transfer, extra: &str) {
        let what = format!("{} for {transfer:?}", describe(view));
        if what != self.described {
            log!("{what}{extra}");
            self.described = what;
        }
    }

    /// Draws the latest view if it differs from what is on screen (or its curve changed).
    fn present(&mut self, display: &Display) {
        self.again = None;
        let Some(view) = self.latest.clone() else {
            return;
        };
        let transfer = transfer_of(display.ui_transfer());
        let (w, h) = self.size;
        if !self.renderer.needs_frame(&view, transfer, w, h) {
            return;
        }
        if view.is_empty() {
            match display.hide_ui() {
                Ok(()) => {
                    self.report.hides += 1;
                    self.failures_in_a_row = 0;
                    self.note(&view, transfer, "");
                    self.renderer.remember(&view, transfer, w, h);
                    self.report.last = Some(view);
                }
                Err(e) => self.failed(format!("taking the UI plane off failed: {e}")),
            }
            return;
        }
        let Some(mut surface) = display.ui_surface() else {
            let since = *self.buffer_wait_since.get_or_insert_with(Instant::now);
            self.report.buffer_waits += 1;
            if since.elapsed() >= BUFFER_WAIT_LOGGED && !self.buffer_wait_logged {
                log!(
                    "no free UI buffer for {} s (no UI plane, or its buffers can't be made: see the display's lines); still trying",
                    since.elapsed().as_secs()
                );
                self.buffer_wait_logged = true;
            }
            let wait = if since.elapsed() >= BUFFER_WAIT_LOGGED {
                FAILURE_RETRY
            } else {
                BUFFER_RETRY
            };
            self.again = Some(Instant::now() + wait);
            return;
        };
        if self.buffer_wait_logged {
            log!("a UI buffer is free again");
        }
        self.buffer_wait_since = None;
        self.buffer_wait_logged = false;
        let (w, h) = (surface.width(), surface.height());
        let stride = surface.stride() as usize;
        let t0 = Instant::now();
        let shadow = match &mut self.shadow {
            Some(s) if s.size() == (w, h) => s,
            slot => slot.insert(Shadow::new(w, h)),
        };
        match shadow.canvas(transfer) {
            Ok(mut canvas) => self.renderer.draw(&view, &mut canvas, transfer),
            Err(e) => {
                // the surface goes back unshown when dropped
                self.failed(format!("can't draw into a {w}x{h} frame: {e}"));
                return;
            }
        }
        if let Err(e) = shadow.copy_to(surface.pixels(), stride) {
            self.failed(format!(
                "can't copy the frame into the UI buffer ({w}x{h}, stride {stride}): {e}"
            ));
            return;
        }
        let drawn_ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.size = (w, h);
        match display.submit_ui(surface) {
            Ok(()) => {
                self.report.frames += 1;
                self.failures_in_a_row = 0;
                self.note(
                    &view,
                    transfer,
                    &format!(" ({w}x{h}, drawn in {drawn_ms:.1} ms)"),
                );
                self.report.last = Some(view);
                self.report.transfer = Some(transfer);
            }
            Err(e) => self.failed(format!("UI submit failed: {e}")),
        }
    }
}

/// A hot-plug while the display is open: when it may concern the display's connector, the
/// display probes it and follows the TV; a file whose mode the TV no longer takes is the
/// main loop's to stop. The UI's buffers keep their size (`TERN_UI_SIZE`, scaled by the
/// plane): a new mode refits the plane in the same modeset, so nothing is drawn again.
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
    let mut painter = Painter::new();
    // reports asked for with a reason to try at once are answered after that attempt, so
    // they count it
    let mut waiting = Vec::new();
    // the UI mode asked for before the display opened
    let mut wish: Option<Option<ModeKey>> = None;
    let display = loop {
        painter.report.display_attempts += 1;
        let attempt = painter.report.display_attempts;
        log!("opening the display (attempt {attempt})");
        let tried = Instant::now();
        match open() {
            Ok(d) => break Arc::new(d),
            Err(e) => {
                painter.answer(std::mem::take(&mut waiting));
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
                    painter.absorb(&mut mail);
                    if let Some(w) = mail.ui_mode.take() {
                        wish = Some(w);
                    }
                    if mail.quit {
                        painter.answer(std::mem::take(&mut mail.reports));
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
                    painter.answer(std::mem::take(&mut mail.reports));
                }
            }
        }
    };
    painter.report.display_open = true;
    let out = display.output();
    log!(
        "display open after {} attempt(s): {} {:?}, the UI drawn for {:?}",
        painter.report.display_attempts,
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
        painter.present(&display);
        painter.answer(std::mem::take(&mut waiting));
        looking.schedule(&display);
        let now = Instant::now();
        let wait = [painter.again, looking.next]
            .into_iter()
            .flatten()
            .min()
            .map(|t| t.saturating_duration_since(now));
        let mut mail = mailbox.take(wait);
        painter.absorb(&mut mail);
        if mail.quit {
            painter.answer(std::mem::take(&mut mail.reports));
            break;
        }
        if let Some(w) = mail.ui_mode.take() {
            display.set_ui_mode(w);
        }
        if !mail.hotplug.is_empty() {
            follow_the_tv(&display, &mail.hotplug, &notes, &mut painter.report);
        }
        if looking.next.is_some_and(|t| Instant::now() >= t) {
            looking.look(&display, &notes, &mut painter.report);
        }
        if !mail.reports.is_empty() {
            tell_the_ui_mode(&display, &notes, &mut told);
            painter.present(&display);
            painter.answer(std::mem::take(&mut mail.reports));
        }
    }
    let r = &painter.report;
    log!(
        "stopped: {} frames, {} hides, {} failures, {} waits for a buffer",
        r.frames,
        r.hides,
        r.failures,
        r.buffer_waits
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_mailbox_keeps_the_latest_view() {
        let mb = Mailbox::default();
        mb.put(|m| m.view = Some(View::Playback(None)));
        mb.put(|m| m.redraw = true);
        let mail = mb.take(Some(Duration::ZERO));
        assert_eq!(mail.view, Some(View::Playback(None)));
        assert!(mail.redraw);
        let t0 = Instant::now();
        let empty = mb.take(Some(Duration::from_millis(20)));
        assert!(empty.is_empty());
        assert!(t0.elapsed() >= Duration::from_millis(15), "waited");
    }
}
