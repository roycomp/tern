// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home as the core runs it, apart from the threads and GL: the link's events and the GPU
//! plane's, turned into Home's decisions, requests to the core and frames. One frame is in
//! flight at a time: drawn for the display's next flip (its time predicted from the last flip
//! and the period, so motion follows the display's own clock), submitted with its fence, and
//! the next drawn once the core says it is on screen (`Shown`) or gone (`Released`). Frames
//! are drawn only while something changed or moves; at rest nothing is drawn. While a file
//! plays the plane shows only the player's overlay, its thin bar and messages, and is taken
//! off when they are gone.
//!
//! The library's pictures (`crate::pictures`) are uploaded at the start of a frame, at most
//! two a frame, each timed; a frame is drawn while pictures wait to be uploaded or fade in.
//!
//! Every ten seconds in which frames were drawn, a `gpu-home:` line says how smooth they were:
//! frames drawn and shown, GPU time (average and 99th percentile), frames the core showed
//! late, flips missed while moving; and the pictures uploaded (each one's time on the CPU,
//! the most in one frame), the textures' memory and how many were let go.

use std::time::{Duration, Instant};

use tern_api::browse::BrowseEvent;
use tern_api::input::{InputEvent, KeyState};
use tern_api::plane::gpu::{
    BufferId, Flip, GpuEvent, GpuPlane, Output, Release, Revoke, SetId, Submit, SubmitError, Target,
};
use tern_api::plane::{Plane, PlaneError, PlaneEvent, Transfer};
use tern_api::settings::{
    Refusal, SettingKey, SettingsEvent, SettingsId, SettingsRequest, Snapshot, Value,
};
use tern_api::ui::{Next, Start};
use tern_api::{CoreEvent, Request};

use crate::folders::Folders;
use crate::frost::{self, Frost};
use crate::home::{Action, Home};
use crate::layout;
use crate::library::{Library, Update};
use crate::paint::Painter;
use crate::pictures::Pictures;
use crate::settings::Ask;
use crate::text::Fonts;
use crate::view::View;

/// A lend that failed is tried again after this.
const LEND_RETRY: Duration = Duration::from_secs(1);
/// How long the loop waits for the plane while a frame is in flight or due.
const FRAME_WAIT: Duration = Duration::from_millis(4);
/// How long it waits for the link at rest.
const IDLE_WAIT: Duration = Duration::from_millis(250);
/// The smoothness line's period.
pub const REPORT_EVERY: Duration = Duration::from_secs(10);

/// A frame submitted and not yet shown.
#[derive(Clone, Copy, Debug)]
struct InFlight {
    buffer: BufferId,
    /// Drawn straight after the one before, while moving: a gap in the flips is a miss.
    continued: bool,
}

/// The smoothness counts of one report's window.
#[derive(Debug, Default)]
struct Window {
    began: Option<Duration>,
    drawn: u64,
    shown: u64,
    late: u64,
    missed: u64,
    gpu: Vec<f64>,
    cpu: Vec<f64>,
    core_late_at_start: u64,
}

pub struct Front {
    pub home: Home,
    pub view: View,
    library: Library,
    pictures: Pictures,
    /// A picture the last frame drew was still fading in.
    fading: bool,
    folders: Folders,
    fonts: Fonts,
    painter: Box<dyn Painter>,
    set: Option<SetId>,
    /// The set's buffers, and whether each is the UI's to draw into.
    bufs: Vec<(BufferId, bool)>,
    in_flight: Option<InFlight>,
    lend_at: Option<Duration>,
    output: Option<Output>,
    /// Something changed: a frame is due.
    dirty: bool,
    /// The plane is taken off (a file plays, nothing over it).
    hidden: bool,
    /// The view rested at the last frame: the next motion starts a period before its frame.
    resting: bool,
    last_flip: Option<Flip>,
    last_shown: Option<u64>,
    window: Window,
    requests: Vec<Request>,
    /// The frost as the core last said it (none: its settings lack it), what a refused
    /// change goes back to.
    core_frost: Option<Frost>,
    /// The frost changes asked and not answered yet, oldest first: an answer is shown only
    /// once it is the last of them, so held keys never step back.
    frost_asked: Vec<SettingsId>,
    next_settings_id: u64,
    lines: Vec<String>,
    said: Vec<&'static str>,
}

/// A line for the journal: Home's own (`home-ui: `).
fn line(body: &str) -> String {
    format!("home-ui: {body}")
}

impl Front {
    pub fn new(start: &Start, painter: Box<dyn Painter>, fonts: Fonts) -> Front {
        let mut home = Home::with_settings(start.settings.clone());
        home.set_places(&start.roots);
        // the hero's pick differs from one start to the next
        home.set_seed(seed());
        // the frost the core keeps (a core without the setting: Home's default, in memory)
        let core_frost = frost::frost(&start.settings);
        if let Some(f) = core_frost {
            home.take_frost(f);
        }
        let view = View::new(&home);
        Front {
            home,
            view,
            library: Library::new(),
            pictures: Pictures::new(),
            fading: false,
            folders: Folders::new(),
            fonts,
            painter,
            set: None,
            bufs: Vec::new(),
            in_flight: None,
            lend_at: Some(Duration::ZERO),
            output: None,
            dirty: true,
            hidden: false,
            resting: true,
            last_flip: None,
            last_shown: None,
            window: Window::default(),
            requests: Vec::new(),
            core_frost,
            frost_asked: Vec::new(),
            next_settings_id: 1,
            lines: Vec::new(),
            said: Vec::new(),
        }
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        let mut r = std::mem::take(&mut self.requests);
        r.extend(self.library.take_requests());
        r.extend(self.pictures.take_requests());
        r.extend(self.folders.take_requests());
        r
    }

    pub fn take_lines(&mut self) -> Vec<String> {
        let mut l = std::mem::take(&mut self.lines);
        l.extend(self.library.take_lines());
        l.extend(self.pictures.take_lines());
        l
    }

    fn settings_id(&mut self) -> SettingsId {
        let id = SettingsId(self.next_settings_id);
        self.next_settings_id += 1;
        id
    }

    pub fn say(&mut self, body: &str) {
        self.lines.push(line(body));
    }

    fn once(&mut self, key: &'static str, body: &str) {
        if !self.said.contains(&key) {
            self.said.push(key);
            self.say(body);
        }
    }

    fn transfer(&self) -> Transfer {
        self.output.map_or(Transfer::Sdr, |o| o.transfer)
    }

    fn act(&mut self, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Playback(r) => self.requests.push(r.into()),
                Action::Library(r) => {
                    if r == tern_api::library::LibraryRequest::Scan {
                        self.say("library: a scan asked");
                    }
                    self.requests.push(Request::Library(r));
                }
                Action::AskAll { kind, sort } => self.library.ask_all(kind, sort),
                Action::CloseAll => self.library.forget_all(),
                Action::AskEpisodes(show) => self.library.ask_episodes(show),
                Action::CloseEpisodes => self.library.forget_episodes(),
                Action::Power(r) => {
                    self.say(&format!("power: {r:?} asked"));
                    self.requests.push(Request::Power(r));
                }
                Action::Setting(ask) => {
                    let id = self.settings_id();
                    let request = match &ask {
                        Ask::Set { key, value } => SettingsRequest::Set {
                            id,
                            key: key.clone(),
                            value: value.clone(),
                        },
                        Ask::Auto { group, on } => SettingsRequest::Auto {
                            id,
                            group: *group,
                            on: *on,
                        },
                        Ask::Frost(p) => SettingsRequest::Set {
                            id,
                            key: SettingKey::new(frost::KEY),
                            value: Value::Number(i64::from(*p)),
                        },
                    };
                    self.home.settings.asked(id, &ask);
                    self.requests.push(Request::Settings(request));
                }
                Action::Browse(dir) => self.folders.browse(dir),
                Action::Frost(p) => {
                    // a core without the setting: kept in memory only
                    if self.core_frost.is_some() {
                        let id = self.settings_id();
                        self.frost_asked.push(id);
                        self.requests.push(Request::Settings(SettingsRequest::Set {
                            id,
                            key: SettingKey::new(frost::KEY),
                            value: Value::Number(i64::from(p)),
                        }));
                    }
                }
            }
        }
        self.dirty = true;
    }

    /// Something read from the link (not the stop, which the loop handles).
    pub fn on_next(&mut self, next: Next, now: Duration, plane: &mut dyn Plane) {
        match next {
            Next::Event(e) => self.on_event(e, now),
            Next::Plane(PlaneEvent::Ready) => {
                self.dirty = true;
                if self.set.is_none()
                    && let Some(gpu) = plane.gpu()
                {
                    self.lend(now, gpu);
                }
            }
            Next::Plane(PlaneEvent::Redraw) => self.dirty = true,
            Next::Stop => {}
        }
    }

    fn on_event(&mut self, e: CoreEvent, now: Duration) {
        match e {
            CoreEvent::Input(InputEvent::Key(k)) => match k.state {
                // the box going down: no key acts, nothing is drawn again for one
                KeyState::Pressed | KeyState::Repeated if self.home.going_down.is_some() => {}
                KeyState::Pressed | KeyState::Repeated => {
                    let actions = self.home.key(k.key, k.state == KeyState::Repeated, now);
                    self.act(actions);
                }
                KeyState::Released => {}
            },
            CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                if let Some((dir, listing)) = self.folders.on_listed(id, listing) {
                    self.home.browser_listed(&dir, listing);
                    self.dirty = true;
                }
            }
            CoreEvent::Library(e) => {
                if self.pictures.on_event(&e, now) {
                    // a picture to upload: a frame for it
                    self.dirty = true;
                }
                for u in self.library.on_event(e, now) {
                    self.on_library(u, now);
                }
            }
            CoreEvent::Playback(p) => {
                let actions = self.home.on_playback(p, now);
                self.act(actions);
            }
            CoreEvent::Settings(e) => self.on_settings(e, now),
            CoreEvent::Power(p) => {
                self.say(&format!("power: {p:?}"));
                self.home.on_power(p, now);
                self.dirty = true;
            }
            // the core's own policies answer the TV
            CoreEvent::Tv(_) => {}
        }
    }

    /// What came from the library, for Home: drawn again when it changed what shows.
    fn on_library(&mut self, u: Update, now: Duration) {
        match u {
            Update::Row { kind, row, items } => {
                if !self.home.rows_answered(kind, row, items) {
                    return;
                }
            }
            Update::All { kind, sort, list } => self.home.all_answered(kind, sort, list),
            Update::Episodes { show, seasons } => {
                if !self.home.episodes_answered(show, seasons) {
                    return;
                }
            }
            Update::Item(item) => {
                if !self.home.item_changed(&item) {
                    return;
                }
            }
            Update::ListChanged(kind) => {
                if let Some((k, sort)) = self.home.all_open().filter(|(k, _)| *k == kind) {
                    self.library.ask_all(k, sort);
                    if let Some(show) = self.home.show_open() {
                        self.library.ask_episodes(show);
                    }
                }
                return;
            }
            Update::Scanning(counts) => {
                if !self.home.scanning(counts) {
                    return;
                }
            }
            Update::Scanned(counts) => {
                self.say(&format!(
                    "library: scanned, {} files ({} new, {} missing), {} places offline",
                    counts.files, counts.new, counts.missing, counts.offline
                ));
                self.home.scanned(counts, now);
                if let Some((kind, sort)) = self.home.all_open() {
                    self.library.ask_all(kind, sort);
                }
                if let Some(show) = self.home.show_open() {
                    self.library.ask_episodes(show);
                }
            }
            Update::Refused { request, refusal } => {
                self.say(&format!("library: refused ({refusal:?})"));
                self.home.library_refused(&request, refusal, now);
            }
        }
        self.dirty = true;
    }

    /// Whether `id` was the last frost change asked (it is then answered: none is left).
    fn frost_answered(&mut self, id: SettingsId) -> Option<bool> {
        let at = self.frost_asked.iter().position(|a| *a == id)?;
        self.frost_asked.drain(..=at);
        Some(self.frost_asked.is_empty())
    }

    /// The frost as the core now has it, shown unless a later change of Home's is still on
    /// its way.
    fn follow_frost(&mut self, settings: &Snapshot, shown: bool) {
        let Some(f) = frost::frost(settings) else {
            return;
        };
        self.core_frost = Some(f);
        if shown && self.home.take_frost(f) {
            self.dirty = true;
        }
    }

    fn on_settings(&mut self, e: SettingsEvent, now: Duration) {
        match e {
            SettingsEvent::Changed { by, settings, .. } => {
                // a change of the core's own or another's, or the answer to Home's
                let last = match by {
                    Some(id) => self
                        .frost_answered(id)
                        .unwrap_or(self.frost_asked.is_empty()),
                    None => self.frost_asked.is_empty(),
                };
                self.follow_frost(&settings, last);
                self.home.follow_settings(settings, by);
                self.dirty = true;
            }
            SettingsEvent::Unchanged { id } => {
                if self.frost_answered(id).is_none() {
                    self.home.settings.answered(id);
                }
            }
            SettingsEvent::Refused { id, refusal } => {
                let Some(last) = self.frost_answered(id) else {
                    if self.home.settings.answered(id) {
                        // what was shown goes back to the core's; why, for a moment
                        self.say(&format!("a setting's change refused: {refusal:?}"));
                        self.home.setting_refused(&refusal, now);
                        self.dirty = true;
                    }
                    return;
                };
                let fixed = matches!(refusal, Refusal::Fixed { .. } | Refusal::ReadOnly);
                self.say(&format!("the glass frost refused: {refusal:?}"));
                if let Some(f) = self.core_frost.as_mut() {
                    f.fixed |= fixed;
                }
                if last && let Some(f) = self.core_frost {
                    self.home.take_frost(f);
                }
                self.home.frost_refused(fixed, now);
                self.dirty = true;
            }
        }
    }

    pub fn on_gpu(&mut self, e: GpuEvent, now: Duration, gpu: &mut dyn GpuPlane) {
        match e {
            GpuEvent::Shown {
                buffer,
                flip,
                late_by,
            } => {
                self.last_flip = Some(flip);
                if let Some(f) = self.in_flight.filter(|f| f.buffer == buffer) {
                    self.in_flight = None;
                    self.window.shown += 1;
                    if late_by > 0 {
                        self.window.late += 1;
                    }
                    if let (true, Some(prev)) = (f.continued, self.last_shown) {
                        self.window.missed += flip.sequence.saturating_sub(prev + 1);
                    }
                    self.last_shown = Some(flip.sequence);
                }
            }
            GpuEvent::Released { buffer, why } => {
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = true;
                }
                if self.in_flight.is_some_and(|f| f.buffer == buffer) {
                    self.in_flight = None;
                    // never shown: drawn again
                    self.dirty = true;
                }
                match why {
                    Release::OffScreen | Release::Hidden | Release::Replaced => {}
                    Release::Refused { errno } => self.once(
                        "refused",
                        &format!("the display refused a frame's commit (errno {errno:?})"),
                    ),
                }
            }
            GpuEvent::Output(o) => {
                if self.output != Some(o) {
                    self.output = Some(o);
                    self.say(&format!(
                        "output: {} (period {:.3} ms), {:?}",
                        o.mode.text(),
                        o.period.as_secs_f64() * 1000.0,
                        o.transfer
                    ));
                    self.dirty = true;
                }
            }
            GpuEvent::Revoked { set, why } => {
                if self.set != Some(set) {
                    return;
                }
                self.drop_set();
                self.lend_at = match why {
                    Revoke::Mode => Some(now),
                    // nothing to lend until the display is Ready again
                    Revoke::Closed => None,
                };
                if why == Revoke::Mode {
                    self.lend(now, gpu);
                }
            }
            // the tap is never asked for in v1
            GpuEvent::Video(_) => {}
        }
    }

    fn lend(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        self.lend_at = None;
        match gpu.lend() {
            Ok(set) => {
                let id = set.set;
                let bufs: Vec<(BufferId, bool)> =
                    set.buffers.iter().map(|b| (b.info.id, true)).collect();
                let size = set
                    .buffers
                    .first()
                    .map(|b| format!("{}x{}", b.info.width, b.info.height));
                let scale = set
                    .buffers
                    .first()
                    .map_or(1.0, |b| b.info.width as f32 / crate::scene::VIEW_W);
                match self.painter.import_set(set) {
                    Ok(()) => {
                        self.set = Some(id);
                        self.bufs = bufs;
                        self.in_flight = None;
                        self.dirty = true;
                        self.say(&format!(
                            "set {}: {} buffers {} lent and imported",
                            id.0,
                            self.bufs.len(),
                            size.unwrap_or_default()
                        ));
                        if self.output.is_none() {
                            self.output = gpu.output();
                        }
                        // the pictures asked at the buffers' size (again, if it changed)
                        for tex in self.pictures.set_scale(scale) {
                            self.painter.free(tex);
                        }
                    }
                    Err(e) => {
                        self.once("import", &format!("FAILED importing the lent buffers: {e}"));
                        self.lend_at = Some(now + LEND_RETRY);
                    }
                }
            }
            // no display: Ready says when there is one
            Err(PlaneError::NotReady) => {}
            Err(PlaneError::Busy) => self.lend_at = Some(now + LEND_RETRY),
            Err(PlaneError::Failed { errno }) => {
                self.once(
                    "lend",
                    &format!("FAILED the core couldn't lend its buffers (errno {errno:?})"),
                );
                self.lend_at = Some(now + LEND_RETRY);
            }
        }
    }

    fn drop_set(&mut self) {
        self.painter.drop_set();
        self.set = None;
        self.bufs.clear();
        self.in_flight = None;
    }

    /// Whether a frame is in flight or one is wanted: the loop then follows the plane closely.
    pub fn busy(&self) -> bool {
        self.in_flight.is_some()
            || (self.painter.can_draw() && self.set.is_some() && self.wants_frame())
    }

    fn wants_frame(&self) -> bool {
        // pictures to upload or fading in, while Home shows (never over a file playing)
        let pictures = self.home.playing.is_none() && (self.fading || self.pictures.has_uploads());
        self.dirty || self.view.animating() || pictures
    }

    /// How long the loop may wait before it must look again.
    pub fn wait(&self, now: Duration) -> Duration {
        if self.busy() {
            return FRAME_WAIT;
        }
        let mut wait = IDLE_WAIT;
        if let Some(at) = self.home.next_deadline(now) {
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(at) = self.lend_at {
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(at) = self.library.next_deadline() {
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(at) = self.pictures.next_deadline() {
            wait = wait.min(at.saturating_sub(now));
        }
        wait.max(Duration::from_millis(1))
    }

    /// When the next flip is due: the last flip and the period, else now.
    fn next_flip(&self, now: Duration, gpu: &dyn GpuPlane) -> (Duration, Duration) {
        let flip = gpu.last_flip().or(self.last_flip);
        let period = self
            .output
            .map(|o| o.period)
            .or(flip.map(|f| f.period))
            .filter(|p| !p.is_zero())
            .unwrap_or(Duration::from_micros(16_667));
        match flip {
            Some(f) if now >= f.at => {
                let k = (now - f.at).as_nanos() / period.as_nanos().max(1) + 1;
                let ahead = period.as_nanos() * k;
                (f.at + Duration::from_nanos(ahead as u64), period)
            }
            Some(_) | None => (now + period, period),
        }
    }

    /// Moves Home on: lends, ends what ran out, draws and submits a frame when one is due,
    /// takes the plane off when nothing shows over a file.
    pub fn tick(&mut self, now: Duration, plane: &mut dyn Plane) {
        let (changed, actions) = self.home.tick(now);
        if changed {
            self.dirty = true;
        }
        self.library.tick(now);
        self.pictures.pump(now);
        if !actions.is_empty() {
            self.act(actions);
        }
        self.view.sync(&self.home, now);
        let times = self.painter.gpu_times();
        self.window.gpu.extend(times);
        // a file plays with nothing over it: the plane off
        let nothing_over = self.home.playing.is_some()
            && !self.home.player_shows(now)
            && self.home.toast.is_none()
            && !self.view.animating();
        if nothing_over {
            if !self.hidden {
                match plane.hide() {
                    Ok(()) => self.hidden = true,
                    Err(e) => self.once("hide", &format!("the plane couldn't be taken off: {e:?}")),
                }
            }
            self.dirty = false;
            self.report(now, plane);
            return;
        }
        let Some(gpu) = plane.gpu() else {
            self.once(
                "no gpu",
                "FAILED the core offers no GPU plane: nothing is drawn",
            );
            return;
        };
        if self.lend_at.is_some_and(|at| now >= at) && self.set.is_none() {
            self.lend(now, gpu);
        }
        if self.wants_frame() {
            self.draw(now, gpu);
        }
        self.report(now, plane);
    }

    fn draw(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        if !self.painter.can_draw() || self.set.is_none() || self.in_flight.is_some() {
            return;
        }
        let Some(buffer) = self.bufs.iter().find(|(_, ours)| *ours).map(|(b, _)| *b) else {
            return;
        };
        let (at, period) = self.next_flip(now, gpu);
        let continued = !self.resting;
        if self.resting {
            // the motion starts now: its first frame a period in
            self.view.restart(at.saturating_sub(period));
        }
        self.view.step(at);
        // a couple of pictures to the GPU, timed, before the frame that shows them
        let painter = &mut self.painter;
        self.pictures.upload(at, |tex, image| {
            let t0 = Instant::now();
            painter.upload(tex, image)?;
            Ok(t0.elapsed().as_secs_f64() * 1000.0)
        });
        let mut scene = layout::scene_with(
            &self.home,
            &self.view,
            &self.fonts,
            &self.pictures,
            at,
            self.transfer(),
        );
        self.pictures.resolve(&mut scene);
        for tex in self.pictures.evict() {
            self.painter.free(tex);
        }
        self.pictures.pump(now);
        self.fading = self.pictures.animating(at);
        let rendered = match self.painter.render(buffer, &scene) {
            Ok(r) => r,
            Err(e) => {
                self.once("render", &format!("FAILED drawing a frame: {e}"));
                return;
            }
        };
        if let Some(e) = rendered.gl_error {
            self.once("gl error", &format!("GL error {e:#06x} drawing a frame"));
        }
        let submit = Submit {
            buffer,
            fence: rendered.fence,
            target: Target::Next,
        };
        match gpu.submit(submit) {
            Ok(()) => {
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = false;
                }
                self.in_flight = Some(InFlight { buffer, continued });
                self.dirty = false;
                self.hidden = false;
                self.resting = !self.view.animating();
                if self.window.began.is_none() {
                    self.window.began = Some(now);
                    self.window.core_late_at_start = gpu.counters().late;
                }
                self.window.drawn += 1;
                self.window.cpu.push(rendered.cpu_ms);
            }
            Err(SubmitError::InUse) => {
                // the core's until its Released (the CPU path's last frame at the start)
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = false;
                }
            }
            Err(e @ (SubmitError::NotReady | SubmitError::Revoked | SubmitError::Unknown)) => {
                self.say(&format!(
                    "submit refused ({e:?}): the set's imports dropped"
                ));
                self.drop_set();
                self.lend_at = match e {
                    SubmitError::NotReady => None,
                    SubmitError::Revoked | SubmitError::Unknown | SubmitError::InUse => {
                        Some(now + LEND_RETRY)
                    }
                };
            }
        }
    }

    /// The smoothness line, once a window of [`REPORT_EVERY`] with frames in it has passed.
    fn report(&mut self, now: Duration, plane: &mut dyn Plane) {
        let Some(began) = self.window.began else {
            return;
        };
        if now < began + REPORT_EVERY {
            return;
        }
        let core_late = plane.gpu().map(|g| {
            g.counters()
                .late
                .saturating_sub(self.window.core_late_at_start)
        });
        let w = std::mem::take(&mut self.window);
        let period = self.output.map_or(String::from("unknown"), |o| {
            format!("{:.3} ms", o.period.as_secs_f64() * 1000.0)
        });
        let p = self.pictures.take_stats();
        let pictures = format!(
            "; pictures {} uploaded (cpu {} ms, at most {} a frame), {:.1} MB in {} textures, \
             {} let go",
            p.uploads,
            stats(&p.upload_ms),
            p.most_in_a_frame,
            self.pictures.bytes() as f64 / (1024.0 * 1024.0),
            self.pictures.textures(),
            p.evicted,
        );
        self.lines.push(format!(
            "gpu-home: {:.1} s: {} frames drawn, {} shown, {} late (core {}), {} flips missed \
             while moving; gpu {} ms; cpu {} ms; refresh period {period}{pictures}",
            now.saturating_sub(began).as_secs_f64(),
            w.drawn,
            w.shown,
            w.late,
            core_late.map_or("n/a".to_string(), |l| l.to_string()),
            w.missed,
            stats(&w.gpu),
            stats(&w.cpu),
        ));
    }

    /// The plane's buffers given back at the end.
    pub fn finish(&mut self, plane: &mut dyn Plane) {
        self.drop_set();
        if plane.hide().is_err() {
            self.say("the plane couldn't be taken off at the end");
        }
    }

    /// The set's buffers and which are the UI's (for the tests).
    #[cfg(test)]
    pub fn buffers(&self) -> &[(BufferId, bool)] {
        &self.bufs
    }

    #[cfg(test)]
    pub fn in_flight(&self) -> Option<BufferId> {
        self.in_flight.map(|f| f.buffer)
    }

    #[cfg(test)]
    pub fn set(&self) -> Option<SetId> {
        self.set
    }

    #[cfg(test)]
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    #[cfg(test)]
    pub fn current_transfer(&self) -> Transfer {
        self.transfer()
    }
}

/// A number that differs from one start to the next (std's own random hash keys).
fn seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// "avg 2.91, p99 3.40" of a list of milliseconds, or "n/a".
fn stats(v: &[f64]) -> String {
    if v.is_empty() {
        return "n/a".to_string();
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let avg = s.iter().sum::<f64>() / s.len() as f64;
    let p99 = s[((s.len() as f64 * 0.99).ceil() as usize).clamp(1, s.len()) - 1];
    format!("avg {avg:.2}, p99 {p99:.2}")
}

#[cfg(test)]
mod tests;
