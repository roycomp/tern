// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The probe's course, as data and decisions; no GL call (that is the [`Painter`]'s) and no
//! wait (that is `run`'s): every method takes the time now and the GPU plane, and leaves its
//! requests and its lines to be taken.
//!
//! 1. **Setup:** lend the plane's buffers once the display is there, import them, turn the
//!    video tap on (before any file opens, so the decoder is made with room for it), and draw
//!    the glass over a still backdrop at the display's rate from then on (phase `idle`).
//! 2. **A file:** the one named by [`FILE_VAR`], else the videos the walk finds
//!    (`crate::walk`), opened one after another until one is 2160p HEVC (the listing doesn't
//!    say; its [`PlaybackEvent::Media`] does), at most [`MAX_TRIES`]; none: the first that
//!    played. No line names it: its index and its stream's facts only.
//! 3. **The phases**, while it plays: the glass over a still backdrop, then over the tapped
//!    video, each in rgba8 and rgba16f; deliberately slow frames; frames submitted with no
//!    fence while the GPU renders them; a seek and then a stop, each with a tap held. A
//!    phase's line has its GPU and CPU times, what the core said of its frames (`Shown` and
//!    how late, flips missed, the core's counters) and what the video did meanwhile (the
//!    player's counters, asked before and after).
//! 4. **The end:** the tap off, every import dropped, the plane taken off (`run`), and `run`
//!    returns: the probe's work is done (the host's part is in the log of phase 2b).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tern_api::browse::Root;
use tern_api::plane::PlaneError;
use tern_api::plane::PlaneEvent;
use tern_api::plane::gpu::{
    BufferId, Flip, GpuCounters, GpuEvent, GpuPlane, Output, Release, Revoke, SetId, Submit,
    SubmitError, Target,
};
use tern_api::plane::tap::{TapError, TapEvent, TapFrame, TapId, Unavailable};
use tern_api::playback::status::{Counters, Decoding, Media};
use tern_api::playback::{End, PlaybackEvent, PlaybackRequest, SessionId};
use tern_api::ui::Next;
use tern_api::{BrowseEvent, CoreEvent, Request};

use crate::paint::{Backdrop, Job, Painter, Precision, TapImport};
use crate::procinfo;
use crate::report::{Samples, failed, fourcc_text, line, skipped};
use crate::walk::Walk;

/// The environment variable naming a file to play (its path as the core lists it); unset or
/// empty, the probe finds one.
pub const FILE_VAR: &str = "TERN_PROBE_FILE";
/// Files opened at most to find a 2160p HEVC one.
pub const MAX_TRIES: usize = 4;
/// How long the display may take to come before the probe gives up.
const READY_WITHIN: Duration = Duration::from_secs(60);
/// How long the walk may take.
const WALK_WITHIN: Duration = Duration::from_secs(30);
/// How long a file may take to start.
const OPEN_WITHIN: Duration = Duration::from_secs(20);
/// The whole probe, from its start.
const BUDGET: Duration = Duration::from_secs(180);
/// A failed lend is tried again after this, this many times.
const LEND_RETRY: Duration = Duration::from_millis(200);
const LEND_TRIES: u32 = 10;
/// The seek's step.
const SEEK_BY_MS: i64 = 30_000;
/// The seek and the stop wait this long for a tap to hold before going ahead without one.
const HOLD_WAIT: Duration = Duration::from_secs(1);
/// The seek's and the stop's lines come once all is seen, or this long after the request.
const TRACK_WITHIN: Duration = Duration::from_secs(4);
/// The slow frames' GPU time aimed at, and the frames with no fence'.
const SLOW_MS: f64 = 40.0;
const NO_FENCE_MS: f64 = 20.0;
/// The slow pass's rounds before its cost is known.
const FIRST_ROUNDS: u32 = 64;
const MAX_ROUNDS: u32 = 200_000;
/// The video's counters are asked again this long after a special frame.
const AFTER_SPECIAL: Duration = Duration::from_millis(300);
/// A special frame's line comes at the latest this long after its submission.
const SPECIAL_WITHIN: Duration = Duration::from_secs(3);

/// What the probe is measuring now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Phase {
    /// Before the file plays: the glass over a still backdrop, nothing under it.
    Idle,
    Still8,
    Still16,
    Video8,
    Video16,
    Slow,
    NoFence,
    Seek,
    Stop,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Still8 => "still rgba8",
            Phase::Still16 => "still rgba16f",
            Phase::Video8 => "video rgba8",
            Phase::Video16 => "video rgba16f",
            Phase::Slow => "slow frames",
            Phase::NoFence => "frames with no fence",
            Phase::Seek => "seek",
            Phase::Stop => "stop",
        }
    }

    /// How long it runs (the seek and the stop: until their line).
    fn length(self) -> Duration {
        let ms = match self {
            Phase::Idle | Phase::Seek | Phase::Stop => return Duration::MAX,
            Phase::Still8 | Phase::Still16 | Phase::NoFence => 2000,
            Phase::Video8 | Phase::Video16 | Phase::Slow => 3000,
        };
        Duration::from_millis(ms)
    }

    fn next(self) -> Option<Phase> {
        match self {
            Phase::Idle => Some(Phase::Still8),
            Phase::Still8 => Some(Phase::Still16),
            Phase::Still16 => Some(Phase::Video8),
            Phase::Video8 => Some(Phase::Video16),
            Phase::Video16 => Some(Phase::Slow),
            Phase::Slow => Some(Phase::NoFence),
            Phase::NoFence => Some(Phase::Seek),
            Phase::Seek => Some(Phase::Stop),
            Phase::Stop => None,
        }
    }

    fn precision(self) -> Precision {
        match self {
            Phase::Still16 | Phase::Video16 => Precision::Rgba16f,
            Phase::Idle
            | Phase::Still8
            | Phase::Video8
            | Phase::Slow
            | Phase::NoFence
            | Phase::Seek
            | Phase::Stop => Precision::Rgba8,
        }
    }

    fn backdrop(self) -> Backdrop {
        match self {
            Phase::Idle | Phase::Still8 | Phase::Still16 => Backdrop::Still,
            Phase::Video8
            | Phase::Video16
            | Phase::Slow
            | Phase::NoFence
            | Phase::Seek
            | Phase::Stop => Backdrop::Video,
        }
    }

    /// Whether it holds a tap through its request (the seek, the stop).
    fn holds_tap(self) -> bool {
        matches!(self, Phase::Seek | Phase::Stop)
    }

    /// Its special frames: when (from its start), and which.
    fn specials(self) -> &'static [(u64, Special)] {
        match self {
            Phase::Slow => &[
                (400, Special::Slow),
                (1100, Special::Slow),
                (1800, Special::Slow),
                (2500, Special::Slow),
            ],
            Phase::NoFence => &[(400, Special::NoFence), (1200, Special::NoFence)],
            Phase::Idle
            | Phase::Still8
            | Phase::Still16
            | Phase::Video8
            | Phase::Video16
            | Phase::Seek
            | Phase::Stop => &[],
        }
    }

    /// What its frames are, for its line.
    fn what(self) -> &'static str {
        match self {
            Phase::Idle => "4 glass panels over a still backdrop blurred once, no video",
            Phase::Still8 | Phase::Still16 => {
                "4 glass panels over a still backdrop blurred once, the video playing under them"
            }
            Phase::Video8 | Phase::Video16 => {
                "4 glass panels over the tapped video: each new picture drawn into a 1/4-size \
                 copy and blurred (down to 1/8, up to 1/4)"
            }
            Phase::Slow => "as video rgba8, with deliberately slow frames among them",
            Phase::NoFence => "as video rgba8, with slow frames submitted with no fence",
            Phase::Seek => "as video rgba8, a tap held through a seek",
            Phase::Stop => "as video rgba8, a tap held through the stop",
        }
    }
}

/// A frame made to test the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    /// A slow GPU frame ([`SLOW_MS`]), fenced.
    Slow,
    /// A slower one ([`NO_FENCE_MS`]) submitted with no fence while the GPU renders it.
    NoFence,
}

/// Where the probe is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Waiting for the display and lending.
    Setup,
    Walk,
    /// A file opening, to see what it is.
    Trying,
    Playing,
    Done,
}

/// A phase's measurements.
#[derive(Debug, Default)]
struct Stats {
    began: Option<Duration>,
    ended: Option<Duration>,
    frames: u64,
    gpu: Samples,
    /// Of `gpu`, the frames that drew a new tapped picture.
    gpu_tap: Samples,
    cpu: Samples,
    shown: u64,
    late: u64,
    max_late: u64,
    missed: u64,
    in_use: u64,
    interval: Samples,
    last_shown: Option<Flip>,
    pictures: u64,
    taps: u64,
    imports: Samples,
    import_failed: u64,
    refused: BTreeMap<&'static str, u64>,
    core_start: GpuCounters,
    core_end: GpuCounters,
    video_start: Option<Counters>,
}

/// A special frame and what came of it.
#[derive(Debug)]
struct Mark {
    kind: Special,
    /// Its count in its phase, from 1.
    k: usize,
    phase: Phase,
    rounds: u32,
    buffer: Option<BufferId>,
    tag: u64,
    submitted: Duration,
    gpu_ms: Option<f64>,
    shown: Option<(u64, u64)>,
    before: Option<Option<Counters>>,
    after: Option<Option<Counters>>,
    after_asked: bool,
    told: bool,
}

/// What a progress answer is for.
#[derive(Clone, Copy, Debug)]
enum Want {
    /// A phase ended and another began: the video's counters between.
    Boundary {
        ended: Option<Phase>,
        started: Option<Phase>,
    },
    Before(usize),
    After(usize),
}

/// A frame's GPU time, when it comes back: whose it is.
#[derive(Clone, Copy, Debug)]
struct Tag {
    phase: Phase,
    tapped: bool,
    mark: Option<usize>,
}

/// The seek or the stop, as it went.
#[derive(Debug, Default)]
struct Track {
    asked: Option<Duration>,
    held: Option<TapId>,
    seeking: Option<Duration>,
    revoked: Option<Duration>,
    seeked: Option<Duration>,
    picture: Option<Duration>,
    tap_after: Option<String>,
    stopped: Option<Duration>,
    ended: Option<(Duration, End)>,
}

pub struct Probe {
    painter: Box<dyn Painter>,
    file: Option<PathBuf>,
    walk: Walk,
    stage: Stage,
    t0: Duration,
    stage_at: Duration,
    /// The plane.
    set: Option<SetId>,
    lend_at: Option<Duration>,
    lend_failures: u32,
    /// The lent buffers, and whether each is the UI's now.
    bufs: Vec<(BufferId, bool)>,
    waiting: Option<BufferId>,
    output: Option<Output>,
    tap_on: bool,
    /// The tap.
    picture_waiting: bool,
    imported: Option<TapId>,
    held: Vec<TapId>,
    hold: Option<TapId>,
    taps_imported: u64,
    tap_format: Option<(u32, u64)>,
    tap_news: Option<String>,
    /// Playback.
    sessions: u64,
    session: Option<SessionId>,
    candidates: Vec<PathBuf>,
    index: usize,
    first_playable: Option<usize>,
    accepted: bool,
    /// The phases.
    phase: Phase,
    phase_at: Duration,
    stats: BTreeMap<Phase, Stats>,
    wants: VecDeque<Want>,
    asked: bool,
    marks: Vec<Mark>,
    ms_per_round: Option<f64>,
    frame: u64,
    tags: BTreeMap<u64, Tag>,
    track: Track,
    /// Out.
    requests: Vec<Request>,
    lines: Vec<String>,
    said: BTreeSet<String>,
    /// The phases whose line has been said.
    told: BTreeSet<Phase>,
}

impl Probe {
    /// A probe drawing with `painter`, finding a file among `roots` (or playing `file`),
    /// starting at `now`.
    pub fn new(
        painter: Box<dyn Painter>,
        roots: &[Root],
        file: Option<PathBuf>,
        now: Duration,
    ) -> Probe {
        Probe {
            painter,
            walk: Walk::new(roots),
            stage: Stage::Setup,
            t0: now,
            stage_at: now,
            set: None,
            lend_at: Some(now),
            lend_failures: 0,
            bufs: Vec::new(),
            waiting: None,
            output: None,
            tap_on: false,
            picture_waiting: false,
            imported: None,
            held: Vec::new(),
            hold: None,
            taps_imported: 0,
            tap_format: None,
            tap_news: None,
            sessions: 0,
            session: None,
            candidates: file.iter().cloned().collect(),
            file,
            index: 0,
            first_playable: None,
            accepted: false,
            phase: Phase::Idle,
            phase_at: now,
            stats: BTreeMap::new(),
            wants: VecDeque::new(),
            asked: false,
            marks: Vec::new(),
            ms_per_round: None,
            frame: 0,
            tags: BTreeMap::new(),
            track: Track::default(),
            requests: Vec::new(),
            lines: Vec::new(),
            said: BTreeSet::new(),
            told: BTreeSet::new(),
        }
    }

    pub fn done(&self) -> bool {
        self.stage == Stage::Done
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// Lines of the probe's own (made by `run` before it starts).
    pub fn say(&mut self, body: &str) {
        self.lines.push(line(body));
    }

    /// A line said once only, however often its cause comes.
    fn once(&mut self, key: &str, text: String) {
        if self.said.insert(key.to_string()) {
            self.lines.push(text);
        }
    }

    fn ask(&mut self, r: impl Into<Request>) {
        self.requests.push(r.into());
    }

    fn stats(&mut self) -> &mut Stats {
        self.stats.entry(self.phase).or_default()
    }

    fn memory(&mut self, stage: &str) {
        let m = procinfo::memory();
        self.say(&procinfo::memory_text(stage, &m));
    }

    // ---- the link's events ----

    pub fn on_next(&mut self, next: Next, now: Duration, gpu: &mut dyn GpuPlane) {
        match next {
            Next::Event(e) => self.on_event(e, now, gpu),
            Next::Plane(PlaneEvent::Ready) => {
                if self.set.is_none() {
                    self.lend_at = Some(now);
                    self.lend(now, gpu);
                }
            }
            // the GPU path draws every refresh: nothing to draw again
            Next::Plane(PlaneEvent::Redraw) => {}
            // `run` ends the probe
            Next::Stop => {}
        }
    }

    fn on_event(&mut self, e: CoreEvent, now: Duration, gpu: &mut dyn GpuPlane) {
        match e {
            CoreEvent::Input(_)
            | CoreEvent::Settings(_)
            | CoreEvent::Power(_)
            | CoreEvent::Library(_)
            // the probe asks nothing of the media sources, the setup nor subtitles online
            | CoreEvent::Sources(_)
            | CoreEvent::Setup(_)
 | CoreEvent::Backup(_)
            | CoreEvent::Subtitles(_) => {}
            CoreEvent::Tv(tv) => self.say(&format!("tv: {tv:?}")),
            CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                self.walk.on_listed(id, &listing);
            }
            CoreEvent::Playback(p) => self.on_playback(p, now, gpu),
        }
    }

    fn on_playback(&mut self, p: PlaybackEvent, now: Duration, gpu: &mut dyn GpuPlane) {
        if self.session != Some(p.session()) {
            // a replaced candidate's end, a refusal of an old request
            return;
        }
        match p {
            PlaybackEvent::Opening { .. }
            | PlaybackEvent::Paused { .. }
            | PlaybackEvent::Resumed { .. }
            | PlaybackEvent::Audio { .. }
            | PlaybackEvent::Subtitles { .. }
            | PlaybackEvent::SubtitleTracks { .. } => {}
            PlaybackEvent::Media { media, .. } => self.on_media(&media, now),
            PlaybackEvent::Decoding { decoding, .. } => {
                let how = match decoding {
                    Decoding::Hardware => "in hardware".to_string(),
                    Decoding::Software(s) => {
                        format!("in software ({}, {} threads)", s.decoder, s.threads)
                    }
                };
                self.say(&format!("file {}: decoded {how}", self.index + 1));
            }
            PlaybackEvent::Output { output, .. } => {
                let m = output.mode;
                let rate = m
                    .refresh
                    .map(|r| format!("{:.3} Hz", r.num() as f64 / r.den() as f64))
                    .unwrap_or_else(|| "rate unknown".to_string());
                self.say(&format!(
                    "file {}: the display set to {}x{} at {rate}, {:?}{}",
                    self.index + 1,
                    m.width,
                    m.height,
                    output.dynamic,
                    output
                        .sdr
                        .map(|why| format!(" (SDR: {why:?})"))
                        .unwrap_or_default(),
                ));
            }
            PlaybackEvent::Fallback {
                fallback, errno, ..
            } => self.say(&format!(
                "file {}: fallback {fallback:?} ({errno:?})",
                self.index + 1
            )),
            PlaybackEvent::Started { .. } => self.on_started(now, gpu),
            PlaybackEvent::Seeking { .. } => {
                if self.phase == Phase::Seek {
                    self.track.seeking.get_or_insert(now);
                }
            }
            PlaybackEvent::Seeked { .. } => {
                if self.phase == Phase::Seek {
                    self.track.seeked.get_or_insert(now);
                }
            }
            PlaybackEvent::Progress { progress, .. } => self.answered(Some(progress.counters)),
            PlaybackEvent::Ended { end, .. } => self.on_ended(end, now, gpu),
            PlaybackEvent::Refused { request, refusal } => match request {
                PlaybackRequest::Progress { .. } => self.answered(None),
                PlaybackRequest::Open { .. }
                | PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
                | PlaybackRequest::SeekBy { .. }
                | PlaybackRequest::Chapter { .. }
                | PlaybackRequest::Stop { .. }
                | PlaybackRequest::CycleSubtitles { .. }
                | PlaybackRequest::CycleAudio { .. }
                | PlaybackRequest::SelectAudio { .. }
                | PlaybackRequest::SelectSubtitles { .. }
                | PlaybackRequest::SetSubtitles { .. } => {
                    let what = request_name(&request);
                    self.say(&format!("the core refused the {what}: {refusal:?}"));
                }
            },
        }
    }

    fn on_media(&mut self, media: &Media, now: Duration) {
        if self.stage != Stage::Trying {
            return;
        }
        let v = &media.video;
        let fps = v
            .frame_rate
            .map(|r| format!("{:.3} fps", r.num() as f64 / r.den() as f64))
            .unwrap_or_else(|| "rate unknown".to_string());
        self.say(&format!(
            "file {} of {}: {} {}x{}, {} bits, {fps}, {:?}{}",
            self.index + 1,
            self.candidates.len(),
            v.codec,
            v.width,
            v.height,
            v.bit_depth,
            v.dynamic,
            v.dolby_vision
                .map(|d| format!(" (Dolby Vision profile {})", d.profile))
                .unwrap_or_default(),
        ));
        if self.accepted {
            return;
        }
        let uhd_hevc = v.codec == "hevc" && v.height >= 2160;
        if self.file.is_some() || uhd_hevc {
            self.accepted = true;
            return;
        }
        let first = *self.first_playable.get_or_insert(self.index);
        let next = self.index + 1;
        if next < self.candidates.len() && next < MAX_TRIES {
            self.open(next, now);
        } else if first != self.index {
            self.say(&format!(
                "no 2160p HEVC file among the {} tried: playing file {}",
                self.index + 1,
                first + 1
            ));
            self.accepted = true;
            self.open(first, now);
        } else {
            self.accepted = true;
        }
    }

    fn on_started(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        if self.stage != Stage::Trying || !self.accepted {
            return;
        }
        self.say(&format!(
            "file {}: playing; the phases begin",
            self.index + 1
        ));
        self.stage = Stage::Playing;
        self.stage_at = now;
        let core = gpu.counters();
        self.end_phase(now, Some(core));
    }

    fn on_ended(&mut self, end: End, now: Duration, gpu: &mut dyn GpuPlane) {
        self.session = None;
        // what waits for the video's counters gets none
        self.asked = false;
        while let Some(w) = self.wants.pop_front() {
            self.handle(w, None);
        }
        match self.stage {
            Stage::Trying => {
                self.say(&format!("file {}: ended {end:?}", self.index + 1));
                self.next_candidate(now);
            }
            Stage::Playing if self.phase == Phase::Stop => {
                self.track.ended.get_or_insert((now, end));
            }
            Stage::Playing => {
                self.say(&format!(
                    "SKIPPED the phases after {}: the file ended {end:?}",
                    self.phase.name()
                ));
                let core = gpu.counters();
                self.close_phase(now, Some(core));
                self.stage = Stage::Done;
            }
            Stage::Setup | Stage::Walk | Stage::Done => {}
        }
    }

    // ---- the plane's events ----

    pub fn on_gpu(&mut self, e: GpuEvent, now: Duration, gpu: &mut dyn GpuPlane) {
        match e {
            GpuEvent::Shown {
                buffer,
                flip,
                late_by,
            } => self.on_shown(buffer, flip, late_by),
            GpuEvent::Released { buffer, why } => {
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = true;
                }
                if self.waiting == Some(buffer) {
                    self.waiting = None;
                }
                match why {
                    Release::OffScreen | Release::Hidden => {}
                    Release::Replaced => self.once(
                        "replaced",
                        line("a frame was replaced unshown by a newer one"),
                    ),
                    Release::Refused { errno } => self.once(
                        "refused",
                        line(&format!(
                            "the display refused a frame's commit (errno {errno:?})"
                        )),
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
                }
            }
            GpuEvent::Revoked { set, why } => {
                if self.set != Some(set) {
                    return;
                }
                self.drop_imports();
                self.say(&format!(
                    "revoked: set {} ({why:?}): every import dropped, the tap off",
                    set.0
                ));
                self.lend_at = match why {
                    Revoke::Mode => Some(now),
                    // nothing to lend until the display is Ready again
                    Revoke::Closed => None,
                };
                if why == Revoke::Mode {
                    self.lend(now, gpu);
                }
            }
            GpuEvent::Video(t) => self.on_tap_event(t, now),
        }
    }

    fn on_shown(&mut self, buffer: BufferId, flip: Flip, late_by: u64) {
        if self.waiting == Some(buffer) {
            self.waiting = None;
        }
        let s = self.stats();
        s.shown += 1;
        if late_by > 0 {
            s.late += 1;
        }
        s.max_late = s.max_late.max(late_by);
        if let Some(prev) = s.last_shown {
            let d = flip.sequence.saturating_sub(prev.sequence);
            if d > 0 {
                s.missed += d - 1;
                let per = flip.at.saturating_sub(prev.at).as_secs_f64() * 1000.0 / d as f64;
                s.interval.push(per);
            }
        }
        s.last_shown = Some(flip);
        if let Some(m) = self
            .marks
            .iter_mut()
            .find(|m| m.buffer == Some(buffer) && m.shown.is_none())
        {
            m.shown = Some((late_by, flip.sequence));
        }
    }

    fn on_tap_event(&mut self, t: TapEvent, now: Duration) {
        match t {
            TapEvent::Picture { .. } => {
                self.picture_waiting = true;
                self.stats().pictures += 1;
                if self.phase == Phase::Seek && self.track.seeked.is_some() {
                    self.track.picture.get_or_insert(now);
                }
                self.news("pictures");
            }
            TapEvent::Stopped => {
                self.picture_waiting = false;
                if self.phase == Phase::Stop {
                    self.track.stopped.get_or_insert(now);
                }
                self.news("stopped (no video shows)");
            }
            TapEvent::Unavailable(why) => {
                self.picture_waiting = false;
                let why = match why {
                    Unavailable::Software => "unavailable: decoded in software",
                    Unavailable::NoRoom => {
                        "unavailable: the decoder was opened before the tap, with no room"
                    }
                };
                self.news(why);
            }
            TapEvent::Revoked { tap } => {
                self.held.retain(|&h| h != tap);
                if self.hold == Some(tap) {
                    self.hold = None;
                    self.painter.drop_tap();
                    self.track.revoked.get_or_insert(now);
                }
                if self.imported == Some(tap) {
                    self.imported = None;
                    self.painter.drop_tap();
                }
            }
        }
    }

    /// The tap's state, said when it changes.
    fn news(&mut self, what: &str) {
        if self.tap_news.as_deref() != Some(what) {
            self.tap_news = Some(what.to_string());
            self.say(&format!("tap: {what}"));
        }
    }

    // ---- the plane ----

    fn lend(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        self.lend_at = None;
        match gpu.lend() {
            Ok(set) => {
                let id = set.set;
                let n = set.buffers.len();
                let desc = set.buffers.first().map(|b| {
                    let i = b.info;
                    format!(
                        "{}x{} {} modifier {:#x} pitch {}",
                        i.width,
                        i.height,
                        fourcc_text(i.format.fourcc()),
                        i.modifier.value(),
                        i.pitch
                    )
                });
                let bufs = set.buffers.iter().map(|b| (b.info.id, true)).collect();
                let t = Instant::now();
                match self.painter.import_set(set) {
                    Ok(()) => {
                        self.set = Some(id);
                        self.bufs = bufs;
                        self.waiting = None;
                        self.say(&format!(
                            "set {}: {n} buffers lent ({}), imported in {:.2} ms",
                            id.0,
                            desc.unwrap_or_default(),
                            t.elapsed().as_secs_f64() * 1000.0
                        ));
                        if self.said.insert("memory set".to_string()) {
                            self.memory("with the set imported");
                        }
                        self.tap_on = gpu.set_tap(true);
                        self.say(if self.tap_on {
                            "tap: on (asked before any file opens)"
                        } else {
                            "tap: not offered by the core"
                        });
                    }
                    Err(e) => {
                        self.lines.push(failed("importing the lent buffers", &e));
                        self.retry_lend(now);
                    }
                }
            }
            // the display isn't there: Ready says when
            Err(PlaneError::NotReady) => {}
            Err(PlaneError::Busy) => {
                self.once("lend busy", line("lend: busy, tried again"));
                self.retry_lend(now);
            }
            Err(PlaneError::Failed { errno }) => {
                self.lines.push(failed(
                    "lend",
                    &format!("the core couldn't lend (errno {errno:?})"),
                ));
                self.retry_lend(now);
            }
        }
    }

    fn retry_lend(&mut self, now: Duration) {
        self.lend_failures += 1;
        if self.lend_failures < LEND_TRIES {
            self.lend_at = Some(now + LEND_RETRY);
        }
    }

    /// Every import of the set and the taps dropped: the set is gone (or the end).
    fn drop_imports(&mut self) {
        self.painter.drop_tap();
        self.imported = None;
        self.held.clear();
        self.hold = None;
        self.painter.drop_set();
        self.set = None;
        self.bufs.clear();
        self.waiting = None;
        self.tap_on = false;
    }

    // ---- the course ----

    /// Moves the probe on: lends, walks, opens, draws and submits a frame when one is due,
    /// ends phases.
    pub fn tick(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        if self.lend_at.is_some_and(|at| now >= at) && self.set.is_none() {
            self.lend(now, gpu);
        }
        if now.saturating_sub(self.t0) > BUDGET && self.stage != Stage::Done {
            self.lines
                .push(skipped("the rest", "the probe's time budget ran out"));
            let core = gpu.counters();
            self.close_phase(now, Some(core));
            self.stage = Stage::Done;
        }
        match self.stage {
            Stage::Setup => self.setup(now),
            Stage::Walk => self.walking(now),
            Stage::Trying => {
                if now.saturating_sub(self.stage_at) > OPEN_WITHIN {
                    self.say(&format!("file {}: didn't start in time", self.index + 1));
                    self.stop_session();
                    self.next_candidate(now);
                }
            }
            Stage::Playing => self.playing(now, gpu),
            Stage::Done => {}
        }
        self.collect_gpu_times();
        self.draw(now, gpu);
        self.tell_marks(now);
    }

    fn setup(&mut self, now: Duration) {
        let waited = now.saturating_sub(self.t0);
        let gave_up = self.lend_at.is_none() && self.lend_failures >= LEND_TRIES;
        if self.set.is_some() || gave_up || waited > READY_WITHIN {
            if self.set.is_none() {
                self.lines.push(skipped(
                    "the GPU plane",
                    "no set lent: nothing is drawn and the tap is off",
                ));
            }
            self.stage_at = now;
            if self.file.is_some() {
                self.say("file: named by the environment, no walk");
                self.stage = Stage::Trying;
                self.open(0, now);
            } else {
                self.stage = Stage::Walk;
            }
        }
    }

    fn walking(&mut self, now: Duration) {
        if let Some(r) = self.walk.next_request() {
            self.ask(r);
        }
        let late = now.saturating_sub(self.stage_at) > WALK_WITHIN;
        if !self.walk.finished() && !late {
            return;
        }
        self.say(&format!("walk: {}", self.walk.summary()));
        self.candidates = self.walk.found().iter().take(MAX_TRIES).cloned().collect();
        if self.candidates.is_empty() {
            self.lines
                .push(skipped("playback", "no video found through the places"));
            self.stage = Stage::Done;
            return;
        }
        self.stage = Stage::Trying;
        self.open(0, now);
    }

    fn open(&mut self, index: usize, now: Duration) {
        let Some(path) = self.candidates.get(index).cloned() else {
            return;
        };
        self.sessions += 1;
        let session = SessionId(self.sessions);
        self.session = Some(session);
        self.index = index;
        self.stage_at = now;
        self.ask(PlaybackRequest::Open { session, path });
    }

    fn stop_session(&mut self) {
        if let Some(session) = self.session {
            self.ask(PlaybackRequest::Stop { session });
        }
    }

    fn next_candidate(&mut self, now: Duration) {
        let next = self.index + 1;
        if !self.accepted && next < self.candidates.len() && next < MAX_TRIES {
            self.open(next, now);
        } else if let Some(first) = self.first_playable.filter(|&f| f != self.index) {
            self.accepted = true;
            self.open(first, now);
        } else {
            self.lines.push(skipped("playback", "no file played"));
            self.stage = Stage::Done;
        }
    }

    fn playing(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        let elapsed = now.saturating_sub(self.phase_at);
        match self.phase {
            Phase::Seek | Phase::Stop => self.track_tick(now, gpu),
            Phase::Idle
            | Phase::Still8
            | Phase::Still16
            | Phase::Video8
            | Phase::Video16
            | Phase::Slow
            | Phase::NoFence => {
                if elapsed >= self.phase.length() {
                    if self.phase == Phase::Video16 {
                        self.memory("playing, glass over the tapped video");
                    }
                    let core = gpu.counters();
                    self.end_phase(now, Some(core));
                }
            }
        }
        // the video's counters after each special frame
        let due: Vec<usize> = self
            .marks
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.after_asked && now >= m.submitted + AFTER_SPECIAL)
            .map(|(i, _)| i)
            .collect();
        for i in due {
            self.marks[i].after_asked = true;
            self.want(Want::After(i));
        }
    }

    /// The phase ends; the next begins (with the core's counters now, when known).
    fn end_phase(&mut self, now: Duration, core: Option<GpuCounters>) {
        let ended = self.phase;
        let next = ended.next();
        if let Some(c) = core {
            self.stats().core_end = c;
        }
        self.stats().ended = Some(now);
        match next {
            Some(p) => {
                self.phase = p;
                self.phase_at = now;
                self.track = Track::default();
                let s = self.stats();
                s.began = Some(now);
                if let Some(c) = core {
                    s.core_start = c;
                }
            }
            None => self.stage = Stage::Done,
        }
        if ended == Phase::Idle {
            // nothing played under it: its line now
            self.phase_line(ended, None, false);
            self.want(Want::Boundary {
                ended: None,
                started: next,
            });
        } else {
            self.want(Want::Boundary {
                ended: Some(ended),
                started: next,
            });
        }
    }

    /// The phase ends with nothing after it (the file ended, the budget ran out).
    fn close_phase(&mut self, now: Duration, core: Option<GpuCounters>) {
        if let Some(c) = core {
            self.stats().core_end = c;
        }
        self.stats().ended = Some(now);
        let p = self.phase;
        let video = self.session.is_some() && p != Phase::Idle;
        if video {
            self.want(Want::Boundary {
                ended: Some(p),
                started: None,
            });
        } else {
            self.phase_line(p, None, false);
        }
    }

    /// The seek or the stop: a tap held, the request, what came of it.
    fn track_tick(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        let since = now.saturating_sub(self.phase_at);
        match self.track.asked {
            None => {
                if self.hold.is_none() && since < HOLD_WAIT {
                    return;
                }
                self.track.asked = Some(now);
                self.track.held = self.hold;
                let Some(session) = self.session else {
                    return;
                };
                if self.phase == Phase::Seek {
                    self.ask(PlaybackRequest::SeekBy {
                        session,
                        millis: SEEK_BY_MS,
                    });
                } else {
                    self.ask(PlaybackRequest::Stop { session });
                }
            }
            Some(asked) => {
                let t = &self.track;
                let held_gone = t.held.is_none() || t.revoked.is_some();
                let seen = match self.phase {
                    Phase::Seek => {
                        t.seeked.is_some()
                            && t.picture.is_some()
                            && t.tap_after.is_some()
                            && held_gone
                    }
                    Phase::Stop => t.ended.is_some() && held_gone,
                    Phase::Idle
                    | Phase::Still8
                    | Phase::Still16
                    | Phase::Video8
                    | Phase::Video16
                    | Phase::Slow
                    | Phase::NoFence => true,
                };
                if seen || now.saturating_sub(asked) > TRACK_WITHIN {
                    self.track_line(asked);
                    let core = gpu.counters();
                    self.end_phase(now, Some(core));
                }
            }
        }
    }

    fn track_line(&mut self, asked: Duration) {
        let t = &self.track;
        // times from the request
        let after = |at: Option<Duration>| match at {
            Some(at) => format!("+{:.1} ms", at.saturating_sub(asked).as_secs_f64() * 1e3),
            None => "never".to_string(),
        };
        let held = match t.held {
            Some(tap) => format!("tap {} held", tap.0),
            None => "no tap held (none came in time)".to_string(),
        };
        let text = match self.phase {
            Phase::Seek => format!(
                "seek by {} s, {held} (times from the request): Seeking {}, the held tap \
                 Revoked {}, Seeked {}, the next picture {}; the first tap after Seeked: {}",
                SEEK_BY_MS / 1000,
                after(t.seeking),
                after(t.revoked),
                after(t.seeked),
                after(t.picture),
                t.tap_after.as_deref().unwrap_or("none taken"),
            ),
            Phase::Idle
            | Phase::Still8
            | Phase::Still16
            | Phase::Video8
            | Phase::Video16
            | Phase::Slow
            | Phase::NoFence
            | Phase::Stop => format!(
                "stop, {held} (times from the request): the held tap Revoked {}, the tap's \
                 Stopped {}, the session Ended {}{}",
                after(t.revoked),
                after(t.stopped),
                after(t.ended.map(|e| e.0)),
                t.ended.map(|e| format!(" ({:?})", e.1)).unwrap_or_default(),
            ),
        };
        self.say(&text);
    }

    // ---- the video's counters ----

    fn want(&mut self, w: Want) {
        self.wants.push_back(w);
        self.pump();
    }

    /// Asks for the progress the first want waits for; with no session, answers it with none.
    fn pump(&mut self) {
        while !self.asked {
            let Some(&w) = self.wants.front() else {
                return;
            };
            match self.session {
                Some(session) => {
                    self.ask(PlaybackRequest::Progress { session });
                    self.asked = true;
                }
                None => {
                    self.wants.pop_front();
                    self.handle(w, None);
                }
            }
        }
    }

    fn answered(&mut self, counters: Option<Counters>) {
        self.asked = false;
        if let Some(w) = self.wants.pop_front() {
            self.handle(w, counters);
        }
        self.pump();
    }

    fn handle(&mut self, w: Want, counters: Option<Counters>) {
        match w {
            Want::Boundary { ended, started } => {
                if let Some(p) = ended {
                    self.phase_line(p, counters, true);
                }
                if let Some(p) = started {
                    self.stats.entry(p).or_default().video_start = counters;
                }
            }
            Want::Before(i) => {
                if let Some(m) = self.marks.get_mut(i) {
                    m.before = Some(counters);
                }
            }
            Want::After(i) => {
                if let Some(m) = self.marks.get_mut(i) {
                    m.after = Some(counters);
                }
            }
        }
    }

    // ---- the frames ----

    fn draw(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        if !self.painter.can_draw() || self.set.is_none() || self.waiting.is_some() {
            return;
        }
        if self.stage == Stage::Done {
            return;
        }
        let Some(buffer) = self.bufs.iter().find(|(_, ours)| *ours).map(|(b, _)| *b) else {
            return;
        };
        if self.phase == Phase::Idle && self.stats().began.is_none() {
            let core = gpu.counters();
            let s = self.stats();
            s.began = Some(now);
            s.core_start = core;
        }
        let tapped = self.take_tap(gpu);
        let mark = self.due_mark(now);
        let (heavy, fence) = match mark {
            Some(i) => {
                let m = &self.marks[i];
                (Some(m.rounds), m.kind != Special::NoFence)
            }
            None => (None, true),
        };
        let job = Job {
            t: now.saturating_sub(self.t0).as_secs_f64(),
            precision: self.phase.precision(),
            backdrop: self.phase.backdrop(),
            tap: tapped,
            heavy,
            fence,
        };
        self.frame += 1;
        let tag = self.frame;
        let rendered = self.painter.render(buffer, &job, tag);
        let rendered = match rendered {
            Ok(r) => r,
            Err(e) => {
                self.once("render", failed("drawing a frame", &e));
                self.give_back_tap(gpu, None);
                return;
            }
        };
        self.tags.insert(
            tag,
            Tag {
                phase: self.phase,
                tapped,
                mark,
            },
        );
        self.stats().cpu.push(rendered.cpu_ms);
        if let Some(e) = rendered.gl_error {
            self.once(
                "gl error",
                failed("GL", &format!("error {e:#06x} drawing a frame")),
            );
        }
        if tapped {
            self.give_back_tap(gpu, rendered.tap_fence);
        }
        let submit = Submit {
            buffer,
            fence: rendered.fence,
            target: Target::Next,
        };
        match gpu.submit(submit) {
            Ok(()) => {
                self.waiting = Some(buffer);
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = false;
                }
                self.stats().frames += 1;
                if let Some(i) = mark {
                    let m = &mut self.marks[i];
                    m.buffer = Some(buffer);
                    m.tag = tag;
                    m.submitted = now;
                }
            }
            Err(SubmitError::InUse) => {
                // the core's until its Released (the CPU path's last frame at the start)
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = false;
                }
                self.stats().in_use += 1;
                self.once(
                    "in use",
                    line("submit: a buffer was the core's still (InUse)"),
                );
            }
            Err(e @ (SubmitError::NotReady | SubmitError::Revoked | SubmitError::Unknown)) => {
                self.say(&format!("submit refused {e:?}: the set's imports dropped"));
                self.drop_imports();
                self.lend_at = match e {
                    SubmitError::NotReady => None,
                    SubmitError::Revoked | SubmitError::Unknown | SubmitError::InUse => {
                        Some(now + LEND_RETRY)
                    }
                };
            }
        }
    }

    /// The tap drawn this frame is given back with its fence, or held on purpose (the seek,
    /// the stop).
    fn give_back_tap(&mut self, gpu: &mut dyn GpuPlane, fence: Option<std::os::fd::OwnedFd>) {
        let Some(tap) = self.imported.take() else {
            return;
        };
        if self.phase.holds_tap() && self.hold.is_none() && self.track.asked.is_none() {
            // kept, imported, until the core revokes it
            self.hold = Some(tap);
            return;
        }
        gpu.untap(tap, fence);
        self.held.retain(|&h| h != tap);
        self.painter.drop_tap();
    }

    /// Takes and imports the picture on screen, if a new one is there and the phase draws
    /// the video; whether one is ready to draw.
    fn take_tap(&mut self, gpu: &mut dyn GpuPlane) -> bool {
        if !self.tap_on
            || !self.picture_waiting
            || self.imported.is_some()
            || self.hold.is_some()
            || self.phase.backdrop() != Backdrop::Video
        {
            return false;
        }
        self.picture_waiting = false;
        let after_seek = self.phase == Phase::Seek
            && self.track.seeked.is_some()
            && self.track.tap_after.is_none();
        match gpu.tap() {
            Ok(frame) => {
                let tap = frame.tap;
                let first = self.taps_imported == 0;
                let format = (frame.fourcc, frame.modifier);
                let described = (self.tap_format != Some(format)).then(|| describe(&frame));
                let imp = self.painter.import_tap(frame, first);
                self.taps_imported += 1;
                self.held.push(tap);
                let s = self.stats();
                s.taps += 1;
                s.imports.push(imp.cpu_ms);
                if let Some(d) = described {
                    self.tap_format = Some(format);
                    self.say(&format!("tap import: {d}; {}", import_text(&imp)));
                }
                if first {
                    self.memory("with the first tap imported");
                }
                if after_seek {
                    self.track.tap_after = Some(if imp.usable() {
                        "taken and imported".to_string()
                    } else {
                        "taken, not imported".to_string()
                    });
                }
                if imp.usable() {
                    self.imported = Some(tap);
                    true
                } else {
                    self.stats().import_failed += 1;
                    gpu.untap(tap, None);
                    self.held.retain(|&h| h != tap);
                    self.painter.drop_tap();
                    false
                }
            }
            Err(e) => {
                let name = tap_error_name(e);
                *self.stats().refused.entry(name).or_default() += 1;
                if after_seek {
                    self.track.tap_after = Some(format!("refused {name}"));
                }
                false
            }
        }
    }

    /// The special frame due now in this phase, made (its counters asked before it).
    fn due_mark(&mut self, now: Duration) -> Option<usize> {
        if self.stage != Stage::Playing {
            return None;
        }
        let elapsed = now.saturating_sub(self.phase_at);
        let phase = self.phase;
        let done = self.marks.iter().filter(|m| m.phase == phase).count();
        let &(at, kind) = phase.specials().get(done)?;
        if elapsed < Duration::from_millis(at) {
            return None;
        }
        let target = match kind {
            Special::Slow => SLOW_MS,
            Special::NoFence => NO_FENCE_MS,
        };
        let rounds = match self.ms_per_round {
            Some(per) if per > 0.0 => ((target / per).round() as u32).clamp(1, MAX_ROUNDS),
            Some(_) | None => FIRST_ROUNDS,
        };
        self.marks.push(Mark {
            kind,
            k: done + 1,
            phase,
            rounds,
            buffer: None,
            tag: 0,
            submitted: now,
            gpu_ms: None,
            shown: None,
            before: None,
            after: None,
            after_asked: false,
            told: false,
        });
        let i = self.marks.len() - 1;
        self.want(Want::Before(i));
        Some(i)
    }

    fn collect_gpu_times(&mut self) {
        for (tag, ms) in self.painter.gpu_times() {
            let Some(t) = self.tags.remove(&tag) else {
                continue;
            };
            match t.mark {
                Some(i) => {
                    let base = self
                        .stats
                        .get(&t.phase)
                        .and_then(|s| s.gpu.avg())
                        .unwrap_or(0.0);
                    if let Some(m) = self.marks.get_mut(i) {
                        m.gpu_ms = Some(ms);
                        // the slow pass's cost per round, for the next one
                        let per = (ms - base).max(0.01) / f64::from(m.rounds.max(1));
                        self.ms_per_round = Some(per);
                    }
                }
                None => {
                    let s = self.stats.entry(t.phase).or_default();
                    s.gpu.push(ms);
                    if t.tapped {
                        s.gpu_tap.push(ms);
                    }
                }
            }
        }
        // the tags of frames whose time never came (no timer) don't pile up
        while self.tags.len() > 512 {
            self.tags.pop_first();
        }
    }

    fn tell_marks(&mut self, now: Duration) {
        for i in 0..self.marks.len() {
            let m = &self.marks[i];
            let complete = m.after.is_some() && m.shown.is_some() && m.gpu_ms.is_some();
            if m.told || !(complete || now.saturating_sub(m.submitted) > SPECIAL_WITHIN) {
                continue;
            }
            let of = m.phase.specials().len();
            let what = match m.kind {
                Special::Slow => format!(
                    "slow frame {} of {of} (a full-frame pass of {} rounds before the glass, \
                     aimed at {SLOW_MS} ms on the GPU; fenced)",
                    m.k, m.rounds
                ),
                Special::NoFence => format!(
                    "frame with no fence {} of {of} (a pass of {} rounds aimed at \
                     {NO_FENCE_MS} ms; submitted with no fence while the GPU renders it)",
                    m.k, m.rounds
                ),
            };
            let gpu = m
                .gpu_ms
                .map_or("not measured".to_string(), |v| format!("{v:.2} ms"));
            let shown = match m.shown {
                Some((late, seq)) => {
                    format!("shown {late} refreshes after its target (flip {seq})")
                }
                None => "not shown (yet)".to_string(),
            };
            let video = match (m.before, m.after) {
                (Some(Some(b)), Some(Some(a))) => counters_delta(&b, &a),
                (Some(_), Some(_)) | (None, _) | (_, None) => "not known".to_string(),
            };
            let text = format!(
                "{what}: gpu {gpu}; {shown}; the video over the {} ms after it: {video}",
                AFTER_SPECIAL.as_millis()
            );
            self.marks[i].told = true;
            self.say(&text);
        }
    }

    fn phase_line(&mut self, p: Phase, end: Option<Counters>, video: bool) {
        if !self.told.insert(p) {
            return;
        }
        let Some(s) = self.stats.get(&p) else {
            return;
        };
        let secs = match (s.began, s.ended) {
            (Some(b), Some(e)) => e.saturating_sub(b).as_secs_f64(),
            (Some(_), None) | (None, _) => 0.0,
        };
        let core = core_delta(&s.core_start, &s.core_end);
        let refused = if s.refused.is_empty() {
            String::new()
        } else {
            let r: Vec<String> = s.refused.iter().map(|(k, v)| format!("{k} {v}")).collect();
            format!(", refused: {}", r.join(", "))
        };
        let period = self
            .output
            .map(|o| format!(" (the period {:.3} ms)", o.period.as_secs_f64() * 1000.0))
            .unwrap_or_default();
        let video = if !video {
            "no video".to_string()
        } else {
            match (s.video_start, end) {
                (Some(a), Some(b)) => counters_delta(&a, &b),
                (Some(_), None) | (None, _) => "not known (no answer)".to_string(),
            }
        };
        let text = format!(
            "phase {} ({:.1} s, {}): {} frames submitted; gpu {}; of which with a new tap {}; \
             cpu {}; shown {}, late {} (at most {} refreshes), flips without a new frame {}, \
             in use {}; refresh interval {}{period}; the core's counts: {core}; tap pictures {}, \
             taken {}, import {}, imports failed {}{refused}; the video: {video}",
            p.name(),
            secs,
            p.what(),
            s.frames,
            s.gpu.text(),
            s.gpu_tap.text(),
            s.cpu.text(),
            s.shown,
            s.late,
            s.max_late,
            s.missed,
            s.in_use,
            s.interval.text(),
            s.pictures,
            s.taps,
            s.imports.text(),
            s.import_failed,
        );
        self.say(&text);
    }

    /// The end: the tap off, every import dropped, the session stopped if one plays. `run`
    /// takes the plane off after.
    pub fn finish(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        if self.tap_on {
            gpu.set_tap(false);
        }
        self.drop_imports();
        if self.stage != Stage::Done {
            self.lines
                .push(skipped("the rest", "the core stopped the program first"));
            self.stage = Stage::Done;
        }
        let c = gpu.counters();
        // the phase the probe ended in, if its line hasn't come (nothing played, the stop)
        if !self.told.contains(&self.phase) {
            let s = self.stats();
            s.ended.get_or_insert(now);
            s.core_end = c;
            let playing = self.session.is_some() && self.phase != Phase::Idle;
            self.phase_line(self.phase, None, playing);
        }
        if let Some(session) = self.session.take() {
            self.ask(PlaybackRequest::Stop { session });
        }
        self.memory("at the end, every import dropped");
        self.say(&format!(
            "done in {:.1} s: the core's counts over the run: submitted {}, shown {}, late {}, \
             replaced {}, refused {}",
            now.saturating_sub(self.t0).as_secs_f64(),
            c.submitted,
            c.shown,
            c.late,
            c.replaced,
            c.refused
        ));
    }
}

/// A tapped picture, for its import's line.
fn describe(f: &TapFrame) -> String {
    let m = f.modifier;
    let layout = if m >> 56 == 0x07 && m & 0xff == 4 {
        format!(
            " (Broadcom SAND128, column height {})",
            (m >> 8) & ((1 << 48) - 1)
        )
    } else if m == 0 {
        " (linear)".to_string()
    } else {
        String::new()
    };
    let planes: Vec<String> = f
        .planes
        .iter()
        .map(|p| format!("object {} offset {} pitch {}", p.object, p.offset, p.pitch))
        .collect();
    let objects: Vec<String> = f
        .objects
        .iter()
        .map(|o| format!("{} bytes", o.size))
        .collect();
    let c = &f.colour.tags;
    format!(
        "picture {}: {} modifier {m:#018x}{layout}, {}x{} (visible {}x{} at {},{}, pixel \
         aspect {}:{}), {} object(s) ({}), planes [{}]; colour {:?} {:?} {:?} {:?}{}",
        f.picture.0,
        fourcc_text(f.fourcc),
        f.width,
        f.height,
        f.crop.width,
        f.crop.height,
        f.crop.left,
        f.crop.top,
        f.pixel_aspect.0,
        f.pixel_aspect.1,
        f.objects.len(),
        objects.join(", "),
        planes.join("; "),
        c.matrix,
        c.range,
        c.transfer,
        c.primaries,
        f.colour
            .hdr
            .map(|h| format!(", HDR (MaxCLL {}, MaxFALL {})", h.max_cll, h.max_fall))
            .unwrap_or_default(),
    )
}

/// An import's outcome, for its line.
fn import_text(i: &TapImport) -> String {
    let r = |r: &Result<(), String>| match r {
        Ok(()) => "ok".to_string(),
        Err(e) => format!("FAILED ({e})"),
    };
    format!(
        "EGLImage {}; external texture {}{}; import {:.2} ms",
        r(&i.image),
        r(&i.external),
        i.texture_2d
            .as_ref()
            .map(|t| format!("; 2D texture {}", r(t)))
            .unwrap_or_default(),
        i.cpu_ms
    )
}

fn tap_error_name(e: TapError) -> &'static str {
    match e {
        TapError::Off => "Off",
        TapError::NoPicture => "NoPicture",
        TapError::Unavailable(Unavailable::Software) => "Unavailable(Software)",
        TapError::Unavailable(Unavailable::NoRoom) => "Unavailable(NoRoom)",
        TapError::Limit => "Limit",
        TapError::NotReady => "NotReady",
        TapError::Failed { .. } => "Failed",
    }
}

fn request_name(r: &PlaybackRequest) -> &'static str {
    match r {
        PlaybackRequest::Open { .. } => "open",
        PlaybackRequest::Play { .. } => "play",
        PlaybackRequest::Pause { .. } => "pause",
        PlaybackRequest::SeekBy { .. } => "seek",
        PlaybackRequest::Chapter { .. } => "chapter step",
        PlaybackRequest::Stop { .. } => "stop",
        PlaybackRequest::CycleSubtitles { .. }
        | PlaybackRequest::SelectSubtitles { .. }
        | PlaybackRequest::SetSubtitles { .. } => "subtitles' request",
        PlaybackRequest::CycleAudio { .. } | PlaybackRequest::SelectAudio { .. } => {
            "audio's request"
        }
        PlaybackRequest::Progress { .. } => "progress",
    }
}

/// The player's counters from `a` to `b`.
fn counters_delta(a: &Counters, b: &Counters) -> String {
    let d = |x: u64, y: u64| y.saturating_sub(x);
    format!(
        "shown +{}, dropped +{} (decoding {}, in jumps {}), repeated +{}, late commits +{}, \
         corrupt +{}, decode errors +{}, audio underruns +{}",
        d(a.shown, b.shown),
        d(a.dropped, b.dropped),
        d(a.dropped_decoding, b.dropped_decoding),
        d(a.dropped_in_jumps, b.dropped_in_jumps),
        d(a.repeated, b.repeated),
        d(a.late, b.late),
        d(a.corrupt, b.corrupt),
        d(a.decode_errors, b.decode_errors),
        d(a.audio_underruns, b.audio_underruns),
    )
}

/// The GPU path's counters from `a` to `b`.
fn core_delta(a: &GpuCounters, b: &GpuCounters) -> String {
    let d = |x: u64, y: u64| y.saturating_sub(x);
    format!(
        "submitted +{}, shown +{}, late +{}, replaced +{}, refused +{}",
        d(a.submitted, b.submitted),
        d(a.shown, b.shown),
        d(a.late, b.late),
        d(a.replaced, b.replaced),
        d(a.refused, b.refused),
    )
}

#[cfg(test)]
mod tests;
