// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The text UI as a front end (`tern_api::ui::Ui`): the core runs [`TextUi::run`] on the
//! `ui` thread, and this loop drives the model, its timers and the drawing there.
//!
//! One round: wait for the core's next event (or, with none, the model's next deadline: the
//! overlay, the thin bar or a message timing out, their clock; or the painter's retry), take
//! it and everything else waiting into the model, let the time act (`App::update`: the
//! progress asked for again an interval later), and send what the model asks. Then wait a
//! little for the core to carry that out ([`CATCH_UP`] at most), so what it answers at once
//! (a setting, a refusal, the progress) is taken in before drawing, as it was when the core
//! called the model; then build the view and draw it if it changed ([`Painter`]). Nothing
//! wakes the thread while nothing changes: the file list or a paused overlay costs nothing.
//!
//! The plane is the core's (`tern_api::plane::Plane`): the frame is drawn in a [`Shadow`] in
//! ordinary memory and copied into the buffer the plane lends, which goes out with the next
//! commit. The journal's lines are the front end's own, under its name: `text-ui: page: …`
//! for a change of page, `text-ui: screen: …` for the drawing (until ADR-0011's step 10 they
//! carried the core's `tern-shell:`, from when the core drew).

use std::time::{Duration, Instant};

use tern_api::plane::{Frame, Plane, PlaneError, PlaneEvent};
use tern_api::ui::{Core, Next, Start, Ui};

use crate::app::{App, Screen};
use crate::draw::{Renderer, Shadow};
use crate::transfer::Transfer;
use crate::view::View;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("text-ui: {}", format!($($arg)*)) };
}

macro_rules! screen_log {
    ($($arg:tt)*) => { eprintln!("text-ui: screen: {}", format!($($arg)*)) };
}

/// How long a round waits for the core to carry out what the model asked before drawing
/// anyway (the core's loop takes a request within a millisecond unless it is busy).
pub const CATCH_UP: Duration = Duration::from_millis(100);
/// Rounds of answers taken in before a frame is drawn regardless (answers that ask again,
/// again answered at once, would otherwise hold the frame back).
const ROUNDS: usize = 8;

/// While a view waits for a free buffer (one on screen, one waiting for its flip), the
/// painter looks again this often.
const BUFFER_RETRY: Duration = Duration::from_millis(20);
/// After a refused commit, it tries the frame again after this long.
const FAILURE_RETRY: Duration = Duration::from_secs(1);
/// Waiting this long for a buffer is logged (no UI plane, or its buffers can't be made).
const BUFFER_WAIT_LOGGED: Duration = Duration::from_secs(2);

impl From<tern_api::plane::Transfer> for Transfer {
    fn from(t: tern_api::plane::Transfer) -> Transfer {
        match t {
            tern_api::plane::Transfer::Sdr => Transfer::Sdr,
            tern_api::plane::Transfer::Pq => Transfer::Pq,
            tern_api::plane::Transfer::Hlg => Transfer::Hlg,
        }
    }
}

/// The text UI, the core's own front end.
#[derive(Default)]
pub struct TextUi;

impl TextUi {
    pub fn new() -> TextUi {
        TextUi
    }
}

impl Ui for TextUi {
    fn name(&self) -> &'static str {
        "text"
    }

    fn run(self: Box<Self>, start: Start, core: Core, mut plane: Box<dyn Plane>) {
        let mut front = Front::new(start);
        while front.round(&core, plane.as_mut()) {}
        front.painter.stopped();
    }
}

fn page_name(p: Screen) -> &'static str {
    match p {
        Screen::Files => "file list",
        Screen::Library => "library",
        Screen::Playback => "playback",
        Screen::Settings => "settings",
        Screen::Power => "power",
    }
}

/// The model, the painter and what the journal last said of the page.
pub struct Front {
    app: App,
    painter: Painter,
    page: Screen,
}

impl Front {
    pub fn new(start: Start) -> Front {
        Front {
            app: App::new(start.roots, start.settings),
            painter: Painter::new(),
            page: Screen::Files,
        }
    }

    pub fn app(&self) -> &App {
        &self.app
    }

    pub fn painter(&self) -> &Painter {
        &self.painter
    }

    /// One round (the module's comment); false once the core said stop.
    pub fn round(&mut self, core: &Core, plane: &mut dyn Plane) -> bool {
        let now = core.now();
        let deadline = [
            self.app.next_deadline(now).map(|t| t.saturating_sub(now)),
            self.painter
                .again
                .map(|t| t.saturating_duration_since(Instant::now())),
        ]
        .into_iter()
        .flatten()
        .min();
        let mut next = core.next(deadline);
        let mut rounds = 0;
        loop {
            let now = core.now();
            while let Some(n) = next.take() {
                if !self.take(n, core, now) {
                    return false;
                }
                next = core.next(Some(Duration::ZERO));
            }
            for r in self.app.update(now) {
                core.ask(r);
            }
            rounds += 1;
            if !core.catch_up(CATCH_UP) || rounds >= ROUNDS {
                break;
            }
            next = core.next(Some(Duration::ZERO));
            if next.is_none() {
                break;
            }
        }
        if self.app.screen() != self.page {
            log!(
                "page: {} -> {}",
                page_name(self.page),
                page_name(self.app.screen())
            );
            self.page = self.app.screen();
        }
        let view = View::build(&self.app, core.now());
        self.painter.show(view, plane);
        true
    }

    /// One thing read from the core into the model (its requests sent) or the painter; false
    /// for the stop.
    fn take(&mut self, next: Next, core: &Core, now: Duration) -> bool {
        match next {
            Next::Event(e) => {
                for r in self.app.handle_event(e, now) {
                    core.ask(r);
                }
            }
            // the display opened, or what the plane shows may be stale: draw again
            Next::Plane(PlaneEvent::Ready | PlaneEvent::Redraw) => self.painter.invalidate(),
            Next::Stop => return false,
        }
        true
    }
}

/// What the painter has done, for tests and the log at the end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintReport {
    /// Frames drawn and shown.
    pub frames: u64,
    /// Times the plane was taken off (playback with the overlay hidden).
    pub hides: u64,
    /// Refused commits, failed draws.
    pub failures: u64,
    /// Rounds a frame waited for a free buffer.
    pub buffer_waits: u64,
    /// The last view drawn or hidden, and the curve it was drawn for.
    pub last: Option<View>,
    pub transfer: Option<Transfer>,
}

/// Draws the latest view on the plane when it changed (or its curve or size did), and
/// tries again when no buffer was free or the commit was refused.
pub struct Painter {
    latest: Option<View>,
    renderer: Renderer,
    shadow: Option<Shadow>,
    /// When to present again though nothing changes (a busy buffer, a refused commit).
    again: Option<Instant>,
    buffer_wait_since: Option<Instant>,
    buffer_wait_logged: bool,
    failures_in_a_row: u32,
    /// What the log last said was on screen, and for which curve.
    described: String,
    report: PaintReport,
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
        // once as it comes up, not at each second it shows
        View::Bar(_) => "playback bar".to_string(),
        View::Subtitles(v) => format!("\"{}\" over the video", v.title),
        View::Settings(v) => format!("settings \"{}\"", v.title),
    }
}

/// How a frame went, from inside the plane's lending.
enum Drawn {
    Done {
        millis: f64,
        width: u32,
        height: u32,
        transfer: Transfer,
    },
    Failed(String),
}

impl Default for Painter {
    fn default() -> Self {
        Painter::new()
    }
}

impl Painter {
    pub fn new() -> Painter {
        Painter {
            latest: None,
            renderer: Renderer::new(),
            shadow: None,
            again: None,
            buffer_wait_since: None,
            buffer_wait_logged: false,
            failures_in_a_row: 0,
            described: String::new(),
            report: PaintReport::default(),
        }
    }

    pub fn report(&self) -> &PaintReport {
        &self.report
    }

    /// Draws the next view again even if it is the same.
    pub fn invalidate(&mut self) {
        self.renderer.invalidate();
    }

    /// The thread ends: what it did, for the journal.
    pub fn stopped(&self) {
        let r = &self.report;
        screen_log!(
            "stopped: {} frames, {} hides, {} failures, {} waits for a buffer",
            r.frames,
            r.hides,
            r.failures,
            r.buffer_waits
        );
    }

    fn failed(&mut self, what: Option<String>) {
        self.report.failures += 1;
        self.failures_in_a_row += 1;
        // the plane's own failures are in the journal already, in the display's words
        if let Some(what) = what {
            screen_log!("{what}");
        }
        self.renderer.invalidate();
        let backoff = FAILURE_RETRY * self.failures_in_a_row.min(10);
        self.again = Some(Instant::now() + backoff);
    }

    fn note(&mut self, view: &View, transfer: Transfer, extra: &str) {
        let what = format!("{} for {transfer:?}", describe(view));
        if what != self.described {
            screen_log!("{what}{extra}");
            self.described = what;
        }
    }

    fn waiting_for_a_buffer(&mut self) {
        let since = *self.buffer_wait_since.get_or_insert_with(Instant::now);
        self.report.buffer_waits += 1;
        if since.elapsed() >= BUFFER_WAIT_LOGGED && !self.buffer_wait_logged {
            screen_log!(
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
    }

    /// Shows `view`: drawn if it differs from what is on the plane (or the plane's curve or
    /// size changed), the plane taken off for an empty one. Until the plane can be drawn on,
    /// nothing (its `Ready` comes).
    pub fn show(&mut self, view: View, plane: &mut dyn Plane) {
        self.latest = Some(view);
        self.again = None;
        let Some(view) = self.latest.clone() else {
            return;
        };
        let Some(info) = plane.info() else {
            return;
        };
        let transfer = Transfer::from(info.transfer);
        let (w, h) = (info.width, info.height);
        if !self.renderer.needs_frame(&view, transfer, w, h) {
            return;
        }
        if view.is_empty() {
            match plane.hide() {
                Ok(()) => {
                    self.report.hides += 1;
                    self.failures_in_a_row = 0;
                    self.note(&view, transfer, "");
                    self.renderer.remember(&view, transfer, w, h);
                    self.report.last = Some(view);
                }
                Err(PlaneError::NotReady) => {}
                Err(PlaneError::Busy | PlaneError::Failed { .. }) => self.failed(None),
            }
            return;
        }
        let mut drawn = None;
        let renderer = &mut self.renderer;
        let shadow = &mut self.shadow;
        let out = plane.present(&mut |frame: &mut Frame<'_>| {
            let (fw, fh) = (frame.width(), frame.height());
            let stride = frame.stride() as usize;
            let t0 = Instant::now();
            let shadow = match &mut *shadow {
                Some(s) if s.size() == (fw, fh) => s,
                slot => slot.insert(Shadow::new(fw, fh)),
            };
            let transfer = Transfer::from(frame.transfer());
            match shadow.canvas(transfer) {
                Ok(mut canvas) => renderer.draw(&view, &mut canvas, transfer),
                Err(e) => {
                    drawn = Some(Drawn::Failed(format!(
                        "can't draw into a {fw}x{fh} frame: {e}"
                    )));
                    return false;
                }
            }
            if let Err(e) = shadow.copy_to(frame.pixels(), stride) {
                drawn = Some(Drawn::Failed(format!(
                    "can't copy the frame into the UI buffer ({fw}x{fh}, stride {stride}): {e}"
                )));
                return false;
            }
            drawn = Some(Drawn::Done {
                millis: t0.elapsed().as_secs_f64() * 1000.0,
                width: fw,
                height: fh,
                transfer,
            });
            true
        });
        match (out, drawn) {
            (Err(PlaneError::NotReady), _) => {}
            (Err(PlaneError::Busy), None) => self.waiting_for_a_buffer(),
            (Err(PlaneError::Busy | PlaneError::Failed { .. }), _) => self.failed(None),
            (Ok(_), Some(Drawn::Failed(what))) => self.failed(Some(what)),
            (
                Ok(_),
                Some(Drawn::Done {
                    millis,
                    width,
                    height,
                    transfer,
                }),
            ) => {
                if self.buffer_wait_logged {
                    screen_log!("a UI buffer is free again");
                }
                self.buffer_wait_since = None;
                self.buffer_wait_logged = false;
                self.report.frames += 1;
                self.failures_in_a_row = 0;
                self.note(
                    &view,
                    transfer,
                    &format!(" ({width}x{height}, drawn in {millis:.1} ms)"),
                );
                self.report.last = Some(view);
                self.report.transfer = Some(transfer);
            }
            // a plane that showed nothing without drawing: as a failure
            (Ok(_), None) => self.failed(None),
        }
    }
}

#[cfg(test)]
mod tests;
